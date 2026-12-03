//! The SNTP wall clock of the esp-hal examples: asks an NTP server and hands the answer to `tls::set_wall_clock`.
//!
//! This tier has no wall clock of its own, and a TLS connect is refused with `ClockNotSet` until the app set one; ESP-IDF examples call `esp-idf-svc`'s `EspSntp` instead, so on both tiers the app owns SNTP.
//! The helper is an example helper, not library API: an app copies it or calls its own time source.
//! The pure rules (the `host[:port]` spec, the floor and the ceiling of a plausible answer) are `juggler::sntp`, host-tested; the UDP exchange is `sntpc` over an `embassy-net` socket.
//!
//! Each image includes this file with `#[path = "common/sntp.rs"] mod sntp;` next to `common/env.rs`, which reads `NTP_SERVER`, and needs the `mqtt-tls` features (`tls` for `set_wall_clock`, `dns` for names).
//! `sntpc`, `sntpc-net-embassy` and `smoltcp` are dev-dependencies of the C3, C6 and S3 target triples only, so the helper builds for those three chips.
//! The `hal_*_sntp` smoke images call [`sync_wall_clock`] once; the `hal_*_ddi_tls` release images call [`set_clock_and_keep_syncing`].
//!
//! # Trust in the time
//!
//! SNTP is unauthenticated: an attacker on the path can answer any time, and the TLS certificate check reads the clock this helper sets.
//! Once an answer set the clock, a later answer may pull it back by at most `juggler::sntp::MAX_NTP_STEP_BACK` (`juggler::sntp::check_ntp_step`), so the hourly re-sync cannot be used to make an expired certificate valid again; a forward step is always taken.
//! The first answer of a boot is only held to the floor and the ceiling, so an attacker on the path at that moment still chooses the time from 2024-01-01 on; closing that needs an authenticated time source (NTS, Roughtime) or a trusted lower bound kept across reboots, which this helper does not have (bug 026).
//! A clock pushed too far forward by that first answer stays ahead until the next boot, which refuses TLS connects (a denial of service, not a weaker certificate check).
//!
//! # Environment variable (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `NTP_SERVER` | `pool.ntp.org` | NTP server as `host` or `host:port` (port 123 by default); an IPv4 literal or a DNS name, no IPv6; an invalid value is an error of [`server`] |
//!
//! The helper never waits without a deadline: a lookup, a query and the pause between attempts are bounded, and a failure is logged with the server and the reason and returned.
//! It panics only where `embassy-net` does: each query opens one UDP socket, and `UdpSocket::new` panics when the stack has no free socket slot.
//! The station stack keeps one UDP slot for it (`wifi::STA_SOCKET_COUNT`), and the helper drops its socket after each query, so an image must not hold a UDP socket of its own while a query runs.

use core::cell::Cell;
use core::fmt;
use core::net::{Ipv4Addr, SocketAddr};

use embassy_executor::Spawner;
use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, Stack};
use embassy_time::{with_timeout, Duration, Instant, Timer};
use juggler::sntp::{
    check_ntp_step, check_ntp_time, ClockStepBack, ImplausibleTime, NtpHost, NtpServer,
    NtpServerError, SyncBackoff, SyncOutcome,
};
use juggler::tls::{WallClockAnchor, WALL_CLOCK_FLOOR_SECS};
use rustyfarian_esp_hal_network::tls::set_wall_clock;
use sntpc::{get_time, NtpContext, NtpTimestampGenerator};
use sntpc_net_embassy::UdpSocketWrapper;

/// Attempts of one [`sync_wall_clock`] call.
const ATTEMPTS: u8 = 3;

/// How long one DNS lookup may take.
const DNS_TIMEOUT: Duration = Duration::from_secs(5);

/// How long one query waits for the answer.
const QUERY_TIMEOUT: Duration = Duration::from_secs(4);

/// The pause between two attempts.
const RETRY_PAUSE: Duration = Duration::from_secs(2);

/// The most IPv4 addresses kept from one lookup; the examples set `smoltcp`'s `dns-max-result-count-4` to match, and `pool.ntp.org` answers four.
const MAX_ADDRESSES: usize = 4;

/// The clock the last accepted answer of this boot set, so [`sync_wall_clock`] can refuse a later answer that pushes it back.
///
/// It is the helper's own record, not the TLS clock: an app that also sets the TLS clock from a trusted source (an RTC, a GNSS fix) keeps that right, and only network time is held to the rule.
static SNTP_CLOCK: SntpClock = SntpClock(critical_section::Mutex::new(Cell::new(None)));

/// The anchor of [`SNTP_CLOCK`] behind a critical section (the ESP32-C3 has no atomic 64-bit store).
struct SntpClock(critical_section::Mutex<Cell<Option<WallClockAnchor>>>);

impl SntpClock {
    /// Records `unix_secs` as the time now.
    fn set(&self, unix_secs: u64) {
        let anchor = WallClockAnchor::new(unix_secs, uptime());
        critical_section::with(|cs| self.0.borrow(cs).set(Some(anchor)));
    }

    /// The recorded clock read now, `None` before the first accepted answer.
    fn secs(&self) -> Option<u64> {
        critical_section::with(|cs| self.0.borrow(cs).get()).map(|anchor| anchor.now(uptime()))
    }
}

/// The monotonic time since boot.
fn uptime() -> core::time::Duration {
    core::time::Duration::from_micros(Instant::now().as_micros())
}

/// Why the clock was not set.
#[derive(Debug)]
#[allow(dead_code)]
pub enum SntpError {
    /// `NTP_SERVER` is not a valid server spec.
    Server(NtpServerError),
    /// The name has no A record, or the lookup failed.
    Resolve,
    /// The lookup or every query ran into its deadline.
    Timeout,
    /// The exchange failed; `sntpc` names the reason.
    Query(sntpc::Error),
    /// Every address of the server sent a kiss-of-death; `sntpc` names the last one.
    Refused(sntpc::Error),
    /// The server answered a time outside the floor and the ceiling of `juggler::sntp`.
    Implausible(ImplausibleTime),
    /// The server answered a time that would move the clock an earlier answer set back by more than `juggler::sntp::MAX_NTP_STEP_BACK`.
    SteppedBack(ClockStepBack),
}

impl fmt::Display for SntpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(e) => write!(f, "invalid NTP_SERVER: {e}"),
            Self::Resolve => f.write_str("no IPv4 address for the NTP host"),
            Self::Timeout => f.write_str("no answer within the deadline"),
            Self::Query(e) => write!(f, "query failed: {e:?}"),
            Self::Refused(e) => write!(f, "every address sent a kiss-of-death, the last: {e:?}"),
            Self::Implausible(e) => write!(f, "{e}"),
            Self::SteppedBack(e) => write!(f, "{e}"),
        }
    }
}

/// The client clock of `sntpc`: the clock floor of `juggler::tls` plus the monotonic uptime.
///
/// The device has no wall clock yet; `sntpc` takes the server's transmit time as the answer and uses the client clock only to pick the NTP era and to measure the round trip.
/// Counting from the floor, not from 1970, pins the era to the one around the floor whatever the uptime; `check_ntp_time` refuses the rest.
#[derive(Clone, Copy, Default)]
struct ReferenceClock {
    micros: u64,
}

impl NtpTimestampGenerator for ReferenceClock {
    fn init(&mut self) {
        self.micros = Instant::now().as_micros();
    }

    fn timestamp_sec(&self) -> u64 {
        WALL_CLOCK_FLOOR_SECS + self.micros / 1_000_000
    }

    fn timestamp_subsec_micros(&self) -> u32 {
        // The remainder of a division by 1e6 always fits.
        (self.micros % 1_000_000) as u32
    }
}

/// The server of this build: `NTP_SERVER`, or `pool.ntp.org` when it is unset or empty.
///
/// An invalid value is an error the app should log and treat as a refusal to start.
#[allow(dead_code)]
pub fn server() -> Result<NtpServer<'static>, SntpError> {
    NtpServer::parse(crate::env::NTP_SERVER).map_err(SntpError::Server)
}

/// The IPv4 addresses of one lookup, at most [`MAX_ADDRESSES`]; never empty once built.
struct Addresses {
    ips: [Ipv4Addr; MAX_ADDRESSES],
    len: usize,
}

impl Addresses {
    /// The address at position `n`, wrapping around the list so a retry asks the next server.
    fn nth(&self, n: usize) -> Ipv4Addr {
        self.ips[n % self.len]
    }

    /// Drops the address at position `n` (wrapping like [`nth`](Self::nth)), so `n` then names the one after it; `false` when no address is left.
    fn remove(&mut self, n: usize) -> bool {
        let index = n % self.len;
        self.ips.copy_within(index + 1..self.len, index);
        self.len -= 1;
        self.len > 0
    }
}

/// The IPv4 addresses of the host: the literal as it is, a name through `Stack::dns_query` (A records) within [`DNS_TIMEOUT`].
async fn resolve(stack: Stack<'static>, host: NtpHost<'_>) -> Result<Addresses, SntpError> {
    let mut found = Addresses {
        ips: [Ipv4Addr::UNSPECIFIED; MAX_ADDRESSES],
        len: 0,
    };
    match host {
        NtpHost::Ip(ip) => {
            found.ips[0] = ip;
            found.len = 1;
        }
        NtpHost::Name(name) => {
            match with_timeout(DNS_TIMEOUT, stack.dns_query(name, DnsQueryType::A)).await {
                Err(_) => return Err(SntpError::Timeout),
                Ok(Err(e)) => {
                    log::warn!("[sntp] DNS lookup of {name} failed: {e:?}");
                    return Err(SntpError::Resolve);
                }
                Ok(Ok(answers)) => {
                    for answer in answers.iter() {
                        let ip = match answer {
                            IpAddress::Ipv4(ip) => *ip,
                            #[allow(unreachable_patterns)]
                            _ => continue,
                        };
                        if found.len == MAX_ADDRESSES {
                            break;
                        }
                        found.ips[found.len] = ip;
                        found.len += 1;
                    }
                }
            }
        }
    }
    if found.len == 0 {
        return Err(SntpError::Resolve);
    }
    Ok(found)
}

/// One query of `addr` on a fresh socket, so a late answer of an earlier attempt never reaches it.
async fn query_once(stack: Stack<'static>, addr: SocketAddr) -> Result<u64, SntpError> {
    let mut rx_meta = [PacketMetadata::EMPTY; 1];
    let mut rx_buffer = [0u8; 128];
    let mut tx_meta = [PacketMetadata::EMPTY; 1];
    let mut tx_buffer = [0u8; 128];
    let mut socket = UdpSocket::new(
        stack,
        &mut rx_meta,
        &mut rx_buffer,
        &mut tx_meta,
        &mut tx_buffer,
    );
    socket
        .bind(0)
        .map_err(|_| SntpError::Query(sntpc::Error::Network))?;
    let socket = UdpSocketWrapper::from(socket);
    let context = NtpContext::new(ReferenceClock::default());
    match with_timeout(QUERY_TIMEOUT, get_time(addr, &socket, context)).await {
        Err(_) => Err(SntpError::Timeout),
        Ok(Err(e)) => Err(SntpError::Query(e)),
        Ok(Ok(result)) => Ok(result.sec()),
    }
}

/// Asks `server` for the time, up to [`ATTEMPTS`] times, and on success sets the wall clock of the TLS sessions (`tls::set_wall_clock`) and returns the Unix seconds.
///
/// A name is looked up once, and each retry asks the next of its addresses; a failed lookup takes one attempt and is repeated in the next.
/// An address that answers with a kiss-of-death is never asked again in this call and the next attempt asks the next address; the call ends early only when no address is left.
/// An answer outside `juggler::tls::WALL_CLOCK_FLOOR_SECS` and `juggler::sntp::WALL_CLOCK_CEILING_SECS` counts as a failed attempt and does not touch the clock.
/// So does an answer that would move the clock an earlier answer of this boot set back by more than `juggler::sntp::MAX_NTP_STEP_BACK` ([`SntpError::SteppedBack`], `juggler::sntp::check_ntp_step`): SNTP is unauthenticated, and a clock pushed back would make an expired certificate look valid again.
/// Every failure is logged with the server and the reason; the last one is returned, so the app decides (a TLS connect stays refused with `ClockNotSet` until the clock is set).
/// The wait is bounded: at most `ATTEMPTS` times `QUERY_TIMEOUT` plus the lookup and the pauses.
#[allow(dead_code)]
pub async fn sync_wall_clock(
    stack: Stack<'static>,
    server: NtpServer<'_>,
) -> Result<u64, SntpError> {
    let mut last = SntpError::Timeout;
    let mut addresses: Option<Addresses> = None;
    let mut next = 0;
    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            Timer::after(RETRY_PAUSE).await;
        }
        if addresses.is_none() {
            match resolve(stack, server.host).await {
                Ok(found) => addresses = Some(found),
                Err(e) => {
                    log::warn!("[sntp] attempt {attempt}/{ATTEMPTS} to {server} failed: {e}");
                    last = e;
                    continue;
                }
            }
        }
        let Some(found) = addresses.as_mut() else {
            continue;
        };
        let ip = found.nth(next);
        let outcome = match query_once(stack, SocketAddr::new(ip.into(), server.port)).await {
            Ok(secs) => check_ntp_time(secs)
                .map_err(SntpError::Implausible)
                .and_then(|secs| {
                    check_ntp_step(secs, SNTP_CLOCK.secs()).map_err(SntpError::SteppedBack)
                }),
            Err(e) => Err(e),
        };
        match outcome {
            Ok(secs) => {
                set_wall_clock(secs);
                SNTP_CLOCK.set(secs);
                return Ok(secs);
            }
            Err(SntpError::Query(kod @ sntpc::Error::KissOfDeath(_))) => {
                if !found.remove(next) {
                    log::error!(
                        "[sntp] {server} ({ip}) sent a kiss-of-death and no other address is left: {kod:?}"
                    );
                    return Err(SntpError::Refused(kod));
                }
                log::warn!(
                    "[sntp] attempt {attempt}/{ATTEMPTS}: {server} ({ip}) sent a kiss-of-death, moving on to the next address: {kod:?}"
                );
                last = SntpError::Query(kod);
            }
            Err(e) => {
                log::warn!("[sntp] attempt {attempt}/{ATTEMPTS} to {server} ({ip}) failed: {e}");
                next += 1;
                last = e;
            }
        }
    }
    log::error!("[sntp] wall clock not set from {server}: {last}");
    Err(last)
}

/// The clock step of the `hal_*_ddi_tls` images, the counterpart of ESP-IDF's `EspSntp`: one [`sync_wall_clock`] call now, then a task that keeps the clock in sync.
///
/// The pauses follow `juggler::sntp::SyncBackoff`: every `SYNC_RESYNC_PERIOD` once the clock is set, which also corrects the drift of the monotonic clock the wall clock counts on.
/// After a failed call it asks again after `SYNC_RETRY_FIRST`, doubling the pause up to `SYNC_RESYNC_PERIOD`; only a kiss-of-death of every address ([`SntpError::Refused`]) waits the whole `SYNC_RESYNC_PERIOD`, and a call that mixed timeouts with a kiss-of-death counts as a failed one.
/// It returns once the first call ended, set or not; an invalid `NTP_SERVER` is the error, which the image treats as a refusal to start (the image parses it before the boot is recorded, so this is a second line of defence).
///
/// Until a call sets the clock, every TLS connect waits at the clock gate (`ClockNotSet`).
/// On an image that already passed its health check that only delays the DDI polls and the `mqtts://` session.
/// On a new image that awaits its health check, the health predicate needs the `mqtts://` session, so no answer before the failure deadline rolls the image back, as on ESP-IDF; the board then refuses that version `previously_rolled_back` until another version passes.
/// The task holds the UDP slot only while a query runs.
#[allow(dead_code)]
pub async fn set_clock_and_keep_syncing(
    spawner: Spawner,
    stack: Stack<'static>,
) -> Result<(), SntpError> {
    let server = server()?;
    let mut backoff = SyncBackoff::new();
    let first = sync_wall_clock(stack, server).await;
    match &first {
        Ok(secs) => log::info!("[sntp] wall clock set to {secs} from {server}"),
        Err(_) => log::warn!("[sntp] TLS connects wait for the wall clock"),
    }
    let pause = next_pause(&mut backoff, &first);
    log::info!("[sntp] next sync with {server} in {} s", pause.as_secs());
    match keep_in_sync(stack, server, pause, backoff) {
        Ok(task) => spawner.spawn(task),
        Err(_) => log::error!("[sntp] the background sync is already running"),
    }
    Ok(())
}

/// The pause before the next call of the background sync, after `result` (`juggler::sntp::SyncBackoff`).
fn next_pause(backoff: &mut SyncBackoff, result: &Result<u64, SntpError>) -> Duration {
    let outcome = match result {
        Ok(_) => SyncOutcome::Set,
        Err(SntpError::Refused(_)) => SyncOutcome::Refused,
        Err(_) => SyncOutcome::Failed,
    };
    Duration::from_secs(backoff.after(outcome).as_secs())
}

/// The background sync of [`set_clock_and_keep_syncing`]: one [`sync_wall_clock`] call after each pause, for as long as the image runs.
#[embassy_executor::task]
async fn keep_in_sync(
    stack: Stack<'static>,
    server: NtpServer<'static>,
    mut pause: Duration,
    mut backoff: SyncBackoff,
) {
    loop {
        Timer::after(pause).await;
        let result = sync_wall_clock(stack, server).await;
        pause = next_pause(&mut backoff, &result);
        match result {
            Ok(secs) => log::info!(
                "[sntp] wall clock set to {secs} from {server}; next sync in {} s",
                pause.as_secs()
            ),
            Err(_) => log::warn!(
                "[sntp] no time from {server}; next sync in {} s",
                pause.as_secs()
            ),
        }
    }
}
