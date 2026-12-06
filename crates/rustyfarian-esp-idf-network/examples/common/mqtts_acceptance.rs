//! The checks of the ESP-IDF `mqtts://` hardware acceptance (ADR 028, D8), shared by `idf_c3_mqtts_acceptance`, `idf_c6_mqtts_acceptance` and `idf_esp32s3_mqtts_acceptance`.
//!
//! Each image includes this file next to `common/env.rs` (the shared Wi-Fi and MQTT settings) and calls [`run`].
//! The esp-hal twins run the same checks and log the same `[accept]` lines, so one bench check judges both tiers with the same steps.
//! Each check logs one `[accept] <check>: PASS|FAIL|SKIP` line, and the run ends with one summary line, `[accept] MQTT TLS acceptance: PASS|FAIL|INCOMPLETE`, followed by the free heap.
//! A missing or invalid build-time value logs one `[app] refusing to start` line instead, and the device stays idle (no restart).
//!
//! # Acceptance mode (`MQTTS_ACCEPT_REFUSAL` unset), in order
//!
//! | Check | What must happen |
//! |---|---|
//! | `clock-gate` | with the anchor set and the system clock still in 1970 (no SNTP), the session stays disconnected for 8 s after Wi-Fi is up; the library logs its once-per-boot WARN `mqtts:// attempt skipped: the wall clock is not set` |
//! | `mqtts-connect` | after `settimeofday` from `DDI_WALL_CLOCK_SECS`, the session connects within 30 s |
//! | `roundtrip-20` | 20 numbered QoS 1 messages published back to back on `<client-id>/accept` come back on the builder subscription exactly once, in order and intact, within 30 s |
//! | `large-payload` | one 256-byte message (the esp-hal `MAX_PAYLOAD_LEN`) comes back intact within 15 s |
//!
//! A duplicate fails `roundtrip-20` on purpose although QoS 1 allows one: no message should need a resend on a quiet link, so a duplicate is a retransmission to investigate (on ESP-IDF an esp-mqtt resend after a PUBACK took over 1 s, on esp-hal a resend by the writer).
//!
//! # Refusal mode (`MQTTS_ACCEPT_REFUSAL=1`)
//!
//! The clock is set first, then the session targets a listener whose certificate is issued by another CA (`wrong-ca` of `just ddi-lab-ca`, port 8449).
//! `wrong-ca` passes when the session never connects within 30 s; esp-tls logs each refused handshake as `mbedtls_ssl_handshake returned -0x2700` (`MBEDTLS_ERR_X509_CERT_VERIFY_FAILED`).
//!
//! The client id is `idf-mqtts-` and the last three bytes of the SoftAP MAC, so boards that run at the same time never share a session; `MQTT_CLIENT_ID` is ignored.
//! The system clock may survive a software reset, so a clock that is already set at the start is set back to 1970 before the clock gate.

use std::convert::Infallible;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use esp_idf_svc::eventloop::EspSystemEventLoop;
use esp_idf_svc::hal::peripherals::Peripherals;
use juggler::tls::WALL_CLOCK_FLOOR_SECS;
use rustyfarian_esp_idf_network::mqtt::{MqttBuilder, MqttConfig, MqttHandle, QoS, TrustAnchor};
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsPartition, NvsProtection};
use rustyfarian_esp_idf_network::wifi::{softap_mac, WiFiConfig, WiFiManager};

/// The one trust anchor of the image: the CA certificate file `DDI_CA_CERT` named at build time, with the NUL mbedTLS needs after a PEM text.
const CA_PEM: &str = concat!(include_str!(concat!(env!("OUT_DIR"), "/ddi_ca.pem")), "\0");

/// TLS port of the broker when `MQTTS_PORT` is unset: the lab listener with the `valid-ip` leaf.
const DEFAULT_MQTTS_PORT: u16 = 8448;

/// One wait for the station's IP address.
const WIFI_WAIT_MS: u64 = 10_000;

/// How long the start waits for Wi-Fi before it gives up.
const WIFI_DEADLINE: Duration = Duration::from_secs(60);

/// How long the clock gate must keep the session disconnected (the session retries every 5 s).
const CLOCK_GATE_WINDOW: Duration = Duration::from_secs(8);

/// How long the session gets to connect once the clock is set.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// Messages of the round trip.
const ROUNDTRIP_COUNT: usize = 20;

/// How long the round trip waits for its messages, counted from the first publish.
const ROUNDTRIP_TIMEOUT: Duration = Duration::from_secs(30);

/// How long the round trip keeps listening after the last message, to catch a duplicate.
const DUPLICATE_GRACE: Duration = Duration::from_secs(2);

/// Prefix of every round-trip payload, so a late round-trip message never counts as the large one.
const ROUNDTRIP_PREFIX: &str = "accept-";

/// Size of the large message: the esp-hal `MAX_PAYLOAD_LEN`, the largest payload both tiers carry.
const LARGE_PAYLOAD_LEN: usize = 256;

/// How long the large message gets to come back.
const LARGE_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(15);

/// How long refusal mode watches the session.
const REFUSAL_WINDOW: Duration = Duration::from_secs(30);

/// Poll period of the waits on the session state.
const POLL: Duration = Duration::from_millis(250);

/// Period of the status line after the summary.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// What the image checks, chosen by `MQTTS_ACCEPT_REFUSAL` at build time.
#[derive(Clone, Copy)]
enum Mode {
    /// The clock gate, the connect and the round trips against an accepted leaf.
    Acceptance,
    /// The refusal of a leaf issued by another CA.
    Refusal,
}

/// The build-time settings; no credential lives here.
struct Settings {
    ssid: &'static str,
    host: &'static str,
    port: u16,
    anchor: TrustAnchor,
    clock_secs: u64,
    mode: Mode,
}

impl Settings {
    /// Reads and checks every value; the first missing or invalid one is the error.
    fn from_build() -> anyhow::Result<Self> {
        let ssid = required("WIFI_SSID", Some(crate::env::WIFI_SSID))?;
        let host = required("MQTT_HOST", Some(crate::env::MQTT_HOST))?;
        host.parse::<std::net::Ipv4Addr>().map_err(|_| {
            anyhow::anyhow!(
                "MQTT_HOST '{host}' is not an IPv4 literal (the valid-ip leaf names one)"
            )
        })?;
        let port = match option_env!("MQTTS_PORT") {
            None | Some("") => DEFAULT_MQTTS_PORT,
            Some(text) => text
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or_else(|| anyhow::anyhow!("MQTTS_PORT '{text}' is not a port number"))?,
        };
        if CA_PEM.len() == 1 {
            anyhow::bail!("DDI_CA_CERT is not set; the image needs the lab CA as its trust anchor");
        }
        let anchor = TrustAnchor::from_pem(CA_PEM.as_bytes())
            .map_err(|e| anyhow::anyhow!("DDI_CA_CERT refused: {e}"))?;
        let clock_text = required("DDI_WALL_CLOCK_SECS", option_env!("DDI_WALL_CLOCK_SECS"))?;
        let clock_secs = clock_text
            .parse::<u64>()
            .ok()
            .filter(|secs| *secs >= WALL_CLOCK_FLOOR_SECS)
            .ok_or_else(|| {
                anyhow::anyhow!("DDI_WALL_CLOCK_SECS '{clock_text}' is not a Unix time at or after 2024-01-01; build with DDI_WALL_CLOCK_SECS=$(date +%s)")
            })?;
        let mode = match option_env!("MQTTS_ACCEPT_REFUSAL") {
            None | Some("") => Mode::Acceptance,
            Some("1") => Mode::Refusal,
            Some(other) => anyhow::bail!("MQTTS_ACCEPT_REFUSAL must be 1 or unset, got '{other}'"),
        };
        Ok(Self {
            ssid,
            host,
            port,
            anchor,
            clock_secs,
            mode,
        })
    }
}

/// A build-time value that must be set and non-empty.
fn required(name: &str, value: Option<&'static str>) -> anyhow::Result<&'static str> {
    match value {
        Some(text) if !text.is_empty() => Ok(text),
        _ => anyhow::bail!(
            "{name} is not set; put it in .env (just loads it at build time) and rebuild"
        ),
    }
}

/// The `[accept]` lines of one run and the names of the checks that failed or did not run.
#[derive(Default)]
struct Report {
    failed: Vec<&'static str>,
    skipped: Vec<&'static str>,
}

impl Report {
    fn pass(&mut self, check: &'static str) {
        log::info!("[accept] {check}: PASS");
    }

    fn fail(&mut self, check: &'static str, why: &str) {
        log::error!("[accept] {check}: FAIL ({why})");
        self.failed.push(check);
    }

    fn skip(&mut self, check: &'static str, why: &str) {
        log::warn!("[accept] {check}: SKIP ({why})");
        self.skipped.push(check);
    }

    /// Logs the summary line: FAIL names the failed checks, INCOMPLETE the ones that did not run.
    fn finish(self) {
        if !self.failed.is_empty() {
            log::error!(
                "[accept] MQTT TLS acceptance: FAIL ({})",
                self.failed.join(", ")
            );
        } else if !self.skipped.is_empty() {
            log::warn!(
                "[accept] MQTT TLS acceptance: INCOMPLETE (not run: {})",
                self.skipped.join(", ")
            );
        } else {
            log::info!("[accept] MQTT TLS acceptance: PASS");
        }
    }
}

/// The whole image; it never returns (see the module docs).
pub fn run() -> ! {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));

    let error = match app() {
        Ok(never) => match never {},
        Err(error) => error,
    };
    log::error!("[app] refusing to start: {error:#}");
    flush_console();
    loop {
        std::thread::sleep(HEARTBEAT);
        log::info!("[app] idle after the refusal");
        flush_console();
    }
}

/// The start, the checks and the idle loop; returns only with the error that stopped the start.
fn app() -> anyhow::Result<Infallible> {
    let settings = Settings::from_build()?;
    let mac = softap_mac()?;
    let client_id = format!("idf-mqtts-{:02x}{:02x}{:02x}", mac[3], mac[4], mac[5]);
    let topic = format!("{client_id}/accept");
    log::info!(
        "[app] MQTT TLS acceptance ({}): ssid={} broker=mqtts://{}:{} client_id={client_id}",
        match settings.mode {
            Mode::Acceptance => "acceptance",
            Mode::Refusal => "refusal",
        },
        settings.ssid,
        settings.host,
        settings.port
    );

    let peripherals = Peripherals::take()?;
    let sys_loop = EspSystemEventLoop::take()?;
    let nvs = NvsPartition::open(NvsHardware::new(), NvsProtection::Plaintext)?;
    let wifi_config = WiFiConfig::new(settings.ssid, crate::env::wifi_pass());
    let wifi = WiFiManager::new_without_led(
        peripherals.modem,
        sys_loop,
        nvs.esp_partition(),
        wifi_config,
    )?;
    let started = Instant::now();
    let ip = loop {
        match wifi.wait_connected_timeout(WIFI_WAIT_MS) {
            Ok(ip) => break Some(ip),
            Err(_) if started.elapsed() < WIFI_DEADLINE => {
                log::warn!(
                    "[app] Wi-Fi not up {} s after the start; still waiting",
                    started.elapsed().as_secs()
                );
            }
            Err(_) => break None,
        }
    };
    let Some(ip) = ip else {
        log::error!(
            "[accept] MQTT TLS acceptance: INCOMPLETE (Wi-Fi did not come up within {} s)",
            WIFI_DEADLINE.as_secs()
        );
        log_heap();
        idle(None);
    };
    log::info!("Wi-Fi connected — IP: {ip}");

    let (sender, inbox) = mpsc::channel::<(String, Vec<u8>)>();
    let config = MqttConfig::new(settings.host, settings.port, &client_id);
    let builder = MqttBuilder::new(config)
        .subscribe(topic.clone(), QoS::AtLeastOnce)
        .on_message(move |topic, payload| {
            // The main thread may have stopped listening; a message then has nowhere to go.
            let _ = sender.send((topic.to_owned(), payload.to_vec()));
        })
        .with_trust_anchor(settings.anchor);

    let mut report = Report::default();
    let handle = match settings.mode {
        Mode::Acceptance => {
            unset_clock_if_set()?;
            let handle = builder.build(&wifi)?;
            acceptance(&settings, &handle, &topic, &inbox, &mut report)?;
            handle
        }
        Mode::Refusal => {
            set_wall_clock(settings.clock_secs)?;
            let handle = builder.build(&wifi)?;
            if wait_until(REFUSAL_WINDOW, || {
                handle.is_connected() || handle.connect_count() > 0
            }) {
                report.fail(
                    "wrong-ca",
                    "connected to a listener whose certificate the anchor did not issue",
                );
            } else {
                report.pass("wrong-ca");
            }
            handle
        }
    };
    report.finish();
    log_heap();
    idle(Some(&handle));
}

/// The acceptance-mode checks, run on a session built with the anchor while the clock is unset.
fn acceptance(
    settings: &Settings,
    handle: &MqttHandle,
    topic: &str,
    inbox: &Receiver<(String, Vec<u8>)>,
    report: &mut Report,
) -> anyhow::Result<()> {
    std::thread::sleep(CLOCK_GATE_WINDOW);
    if handle.is_connected() || handle.connect_count() > 0 {
        report.fail("clock-gate", "connected while the wall clock was unset");
    } else {
        report.pass("clock-gate");
    }

    set_wall_clock(settings.clock_secs)?;
    if !wait_until(CONNECT_TIMEOUT, || handle.is_connected()) {
        report.fail(
            "mqtts-connect",
            &format!(
                "not connected {} s after the clock was set",
                CONNECT_TIMEOUT.as_secs()
            ),
        );
        report.skip("roundtrip-20", "not connected");
        report.skip("large-payload", "not connected");
        return Ok(());
    }
    report.pass("mqtts-connect");

    match roundtrip(handle, topic, inbox) {
        Ok(elapsed) => {
            log::info!(
                "[app] {ROUNDTRIP_COUNT} messages back in {} ms",
                elapsed.as_millis()
            );
            report.pass("roundtrip-20");
        }
        Err(why) => report.fail("roundtrip-20", &why),
    }
    match large_payload(handle, topic, inbox) {
        Ok(()) => report.pass("large-payload"),
        Err(why) => report.fail("large-payload", &why),
    }
    Ok(())
}

/// Publishes the numbered messages back to back and checks that each comes back once, in order and intact; `Ok` holds the time until the last one.
fn roundtrip(
    handle: &MqttHandle,
    topic: &str,
    inbox: &Receiver<(String, Vec<u8>)>,
) -> Result<Duration, String> {
    while inbox.try_recv().is_ok() {}
    let start = Instant::now();
    for index in 0..ROUNDTRIP_COUNT {
        handle
            .enqueue(
                topic,
                roundtrip_payload(index).as_bytes(),
                QoS::AtLeastOnce,
                false,
            )
            .map_err(|e| format!("publish {} refused: {e:#}", index + 1))?;
    }

    let mut received = Vec::with_capacity(ROUNDTRIP_COUNT);
    let deadline = start + ROUNDTRIP_TIMEOUT;
    while received.len() < ROUNDTRIP_COUNT {
        match receive_on(inbox, topic, deadline) {
            Some(payload) => received.push(payload),
            None => break,
        }
    }
    let elapsed = start.elapsed();
    let grace = Instant::now() + DUPLICATE_GRACE;
    while let Some(payload) = receive_on(inbox, topic, grace) {
        received.push(payload);
    }

    for (index, payload) in received.iter().enumerate() {
        if index >= ROUNDTRIP_COUNT {
            return Err(format!(
                "{} messages came back, expected {ROUNDTRIP_COUNT}",
                received.len()
            ));
        }
        let expected = roundtrip_payload(index);
        if payload.as_slice() != expected.as_bytes() {
            return Err(format!(
                "message {} is '{}', expected '{expected}'",
                index + 1,
                String::from_utf8_lossy(payload)
            ));
        }
    }
    if received.len() < ROUNDTRIP_COUNT {
        return Err(format!(
            "{} of {ROUNDTRIP_COUNT} messages came back within {} s",
            received.len(),
            ROUNDTRIP_TIMEOUT.as_secs()
        ));
    }
    let dropped = handle.dropped_publish();
    if dropped > 0 {
        return Err(format!("the session dropped {dropped} publishes"));
    }
    Ok(elapsed)
}

/// Publishes one [`LARGE_PAYLOAD_LEN`]-byte message and checks that it comes back intact.
fn large_payload(
    handle: &MqttHandle,
    topic: &str,
    inbox: &Receiver<(String, Vec<u8>)>,
) -> Result<(), String> {
    let payload: Vec<u8> = (0..LARGE_PAYLOAD_LEN)
        .map(|i| b'A' + (i % 26) as u8)
        .collect();
    handle
        .enqueue(topic, &payload, QoS::AtLeastOnce, false)
        .map_err(|e| format!("publish refused: {e:#}"))?;
    let deadline = Instant::now() + LARGE_PAYLOAD_TIMEOUT;
    loop {
        match receive_on(inbox, topic, deadline) {
            None => {
                return Err(format!(
                    "not back within {} s",
                    LARGE_PAYLOAD_TIMEOUT.as_secs()
                ))
            }
            Some(echo) if echo.starts_with(ROUNDTRIP_PREFIX.as_bytes()) => {}
            Some(echo) if echo == payload => return Ok(()),
            Some(echo) => {
                return Err(format!(
                    "{} B came back that differ from the {LARGE_PAYLOAD_LEN} B sent",
                    echo.len()
                ))
            }
        }
    }
}

/// Payload of round-trip message `index` (zero-based).
fn roundtrip_payload(index: usize) -> String {
    format!("{ROUNDTRIP_PREFIX}{:02}", index + 1)
}

/// The next payload on `topic`, or `None` once `deadline` passes; messages on other topics are skipped.
fn receive_on(
    inbox: &Receiver<(String, Vec<u8>)>,
    topic: &str,
    deadline: Instant,
) -> Option<Vec<u8>> {
    loop {
        let left = deadline.checked_duration_since(Instant::now())?;
        match inbox.recv_timeout(left) {
            Ok((on, payload)) if on == topic => return Some(payload),
            Ok(_) => {}
            Err(_) => return None,
        }
    }
}

/// Polls `done` until it holds (`true`) or `window` passes (`false`).
fn wait_until(window: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= window {
            return false;
        }
        std::thread::sleep(POLL);
    }
}

/// The system clock in seconds since the Unix epoch; 0 before 1970.
fn wall_clock_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Sets the system clock, which the library's TLS clock gate and mbedTLS read.
fn set_wall_clock(secs: u64) -> anyhow::Result<()> {
    let time = esp_idf_svc::sys::timeval {
        tv_sec: secs
            .try_into()
            .context("the clock value does not fit time_t")?,
        tv_usec: 0,
    };
    // SAFETY: `time` is a valid `timeval` for the whole call, and a null time zone is allowed.
    let rc = unsafe { esp_idf_svc::sys::settimeofday(&time, core::ptr::null()) };
    if rc != 0 {
        anyhow::bail!("settimeofday failed ({rc})");
    }
    log::info!("[app] wall clock set to {secs} (DDI_WALL_CLOCK_SECS)");
    Ok(())
}

/// Sets the clock back to 1970 when it survived a reset, so the clock gate starts with an unset clock.
fn unset_clock_if_set() -> anyhow::Result<()> {
    let now = wall_clock_secs();
    if now < WALL_CLOCK_FLOOR_SECS {
        return Ok(());
    }
    let time = esp_idf_svc::sys::timeval {
        tv_sec: 0,
        tv_usec: 0,
    };
    // SAFETY: as in `set_wall_clock`.
    let rc = unsafe { esp_idf_svc::sys::settimeofday(&time, core::ptr::null()) };
    if rc != 0 {
        anyhow::bail!("settimeofday failed ({rc})");
    }
    log::info!("[app] wall clock {now} survived the reset; set back to 1970 for the clock gate");
    Ok(())
}

/// Logs the free heap and its low-water mark since boot.
fn log_heap() {
    // SAFETY: read-only queries of the heap allocator.
    let (free, minimum) = unsafe {
        (
            esp_idf_svc::sys::esp_get_free_heap_size(),
            esp_idf_svc::sys::esp_get_minimum_free_heap_size(),
        )
    };
    log::info!("[app] heap free {free} B, minimum since boot {minimum} B");
    flush_console();
}

/// Flushes the console: the USB Serial/JTAG console hands a partial 64-byte packet to the host only on a flush.
fn flush_console() {
    // SAFETY: `fsync` on the console file descriptor has no memory-safety preconditions.
    unsafe {
        esp_idf_svc::sys::fsync(1);
    }
}

/// Keeps the session (if any) open and logs a status line every [`HEARTBEAT`].
fn idle(handle: Option<&MqttHandle>) -> ! {
    loop {
        std::thread::sleep(HEARTBEAT);
        // SAFETY: a read-only query of the heap allocator.
        let free = unsafe { esp_idf_svc::sys::esp_get_free_heap_size() };
        log::info!(
            "[app] idle: mqtt connected {}, heap free {free} B",
            handle.is_some_and(MqttHandle::is_connected)
        );
        flush_console();
    }
}
