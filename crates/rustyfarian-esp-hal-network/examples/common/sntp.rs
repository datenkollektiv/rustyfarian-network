//! The SNTP wall clock of the esp-hal examples: asks an NTP server and hands the answer to `tls::set_wall_clock`.
//!
//! This tier has no wall clock of its own, and a TLS connect is refused with `ClockNotSet` until the app set one; ESP-IDF examples call `esp-idf-svc`'s `EspSntp` instead, so on both tiers the app owns SNTP.
//! The helper is an example helper, not library API: an app copies it or calls its own time source.
//! The pure rules (the `host[:port]` spec, the floor and the ceiling of a plausible answer) are `juggler::sntp`, host-tested; the UDP exchange is `sntpc` over an `embassy-net` socket.
//!
//! Each image includes this file with `#[path = "common/sntp.rs"] mod sntp;` and needs the `mqtt-tls` features (`tls` for `set_wall_clock`, `dns` for names).
//!
//! # Environment variable (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `NTP_SERVER` | `pool.ntp.org` | NTP server as `host` or `host:port` (port 123 by default); an IPv4 literal or a DNS name, no IPv6; an invalid value is an error of [`server`] |
//!
//! The helper never panics and never waits without a deadline: a lookup, a query and the pause between attempts are bounded, and a failure is logged with the server and the reason and returned.

use core::fmt;
use core::net::{Ipv4Addr, SocketAddr};

use embassy_net::dns::DnsQueryType;
use embassy_net::udp::{PacketMetadata, UdpSocket};
use embassy_net::{IpAddress, Stack};
use embassy_time::{with_timeout, Duration, Instant, Timer};
use juggler::sntp::{check_ntp_time, ImplausibleTime, NtpHost, NtpServer, NtpServerError};
use juggler::tls::WALL_CLOCK_FLOOR_SECS;
use rustyfarian_esp_hal_network::tls::set_wall_clock;
use sntpc::{get_time, NtpContext, NtpTimestampGenerator};
use sntpc_net_embassy::UdpSocketWrapper;

/// The server the build asked for, or the pool default.
const BUILD_SERVER: &str = match option_env!("NTP_SERVER") {
    Some(spec) if !spec.is_empty() => spec,
    _ => juggler::sntp::DEFAULT_NTP_SERVER,
};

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
    /// The server answered a time outside the floor and the ceiling of `juggler::sntp`.
    Implausible(ImplausibleTime),
}

impl fmt::Display for SntpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Server(e) => write!(f, "invalid NTP_SERVER: {e}"),
            Self::Resolve => f.write_str("no IPv4 address for the NTP host"),
            Self::Timeout => f.write_str("no answer within the deadline"),
            Self::Query(e) => write!(f, "query failed: {e:?}"),
            Self::Implausible(e) => write!(f, "{e}"),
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
    NtpServer::parse(BUILD_SERVER).map_err(SntpError::Server)
}

/// The IPv4 addresses of one lookup, at most [`MAX_ADDRESSES`]; never empty once built.
struct Addresses {
    ips: [Ipv4Addr; MAX_ADDRESSES],
    len: usize,
}

impl Addresses {
    /// The address for the `n`th query, rotating through the list so a retry asks the next server.
    fn nth(&self, n: usize) -> Ipv4Addr {
        self.ips[n % self.len]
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
/// An answer outside `juggler::tls::WALL_CLOCK_FLOOR_SECS` and `juggler::sntp::WALL_CLOCK_CEILING_SECS` counts as a failed attempt and does not touch the clock.
/// Every failure is logged with the server and the reason; the last one is returned, so the app decides (a TLS connect stays refused with `ClockNotSet` until the clock is set).
/// The wait is bounded: at most `ATTEMPTS` times `QUERY_TIMEOUT` plus the lookup and the pauses.
#[allow(dead_code)]
pub async fn sync_wall_clock(
    stack: Stack<'static>,
    server: NtpServer<'_>,
) -> Result<u64, SntpError> {
    let mut last = SntpError::Timeout;
    let mut addresses: Option<Addresses> = None;
    let mut queries = 0;
    let mut asked: Option<Ipv4Addr> = None;
    for attempt in 1..=ATTEMPTS {
        if attempt > 1 {
            Timer::after(RETRY_PAUSE).await;
        }
        let outcome = async {
            let ip = match &addresses {
                Some(found) => found.nth(queries),
                None => {
                    let found = resolve(stack, server.host).await?;
                    let ip = found.nth(0);
                    addresses = Some(found);
                    ip
                }
            };
            queries += 1;
            asked = Some(ip);
            let secs = query_once(stack, SocketAddr::new(ip.into(), server.port)).await?;
            check_ntp_time(secs).map_err(SntpError::Implausible)
        }
        .await;
        match outcome {
            Ok(secs) => {
                set_wall_clock(secs);
                return Ok(secs);
            }
            Err(e @ SntpError::Query(sntpc::Error::KissOfDeath(_))) => {
                log::error!("[sntp] {server} sent a kiss-of-death, not retrying: {e}");
                return Err(e);
            }
            Err(e) => {
                match asked.take() {
                    Some(ip) => log::warn!(
                        "[sntp] attempt {attempt}/{ATTEMPTS} to {server} ({ip}) failed: {e}"
                    ),
                    None => {
                        log::warn!("[sntp] attempt {attempt}/{ATTEMPTS} to {server} failed: {e}")
                    }
                }
                last = e;
            }
        }
    }
    log::error!("[sntp] wall clock not set from {server}: {last}");
    Err(last)
}
