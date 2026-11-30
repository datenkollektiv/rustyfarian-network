//! The checks of the esp-hal `mqtts://` hardware acceptance (ADR 028, D8), shared by `hal_c3_mqtts_acceptance`, `hal_c6_mqtts_acceptance` and `hal_esp32s3_mqtts_acceptance`.
//!
//! Each image includes this file next to `common/env.rs` (the shared Wi-Fi and MQTT settings), sets up the heap and the scheduler and calls [`run`].
//! The ESP-IDF twins run the same checks and log the same `[accept]` lines, so one bench check judges both tiers with the same steps.
//! Each check logs one `[accept] <check>: PASS|FAIL|SKIP` line, and the run ends with one summary line, `[accept] MQTT TLS acceptance: PASS|FAIL|INCOMPLETE`, followed by the free heap.
//! A missing or invalid build-time value logs one `[app] refusing to start` line instead, and the device stays idle (no restart).
//!
//! # Acceptance mode (`MQTTS_ACCEPT_REFUSAL` unset), in order
//!
//! | Check | What must happen |
//! |---|---|
//! | `clock-gate` | with the anchor set and `tls::set_wall_clock` not yet called, the session stays disconnected for 8 s after Wi-Fi is up; the library logs its once-per-boot WARN `mqtts:// attempt skipped: the wall clock is not set` |
//! | `mqtts-connect` | after `tls::set_wall_clock` from `DDI_WALL_CLOCK_SECS`, the session connects within 30 s |
//! | `roundtrip-20` | 20 numbered QoS 1 messages published back to back on `<client-id>/accept` come back on the builder subscription exactly once, in order and intact, within 30 s |
//! | `large-payload` | one 256-byte message (`MAX_PAYLOAD_LEN`) comes back intact within 15 s |
//!
//! The round trip publishes through `MqttHandle::try_publish` as fast as the four-slot publish queue takes the messages, while a second future drains `MqttHandle::receive`, so publishes race the runner's poll of the inbound stream.
//! A duplicate fails `roundtrip-20` on purpose although QoS 1 allows one: no message should need a resend on a quiet link, so a duplicate is a retransmission to investigate (on ESP-IDF an esp-mqtt resend after a PUBACK took over 1 s, on esp-hal a resend by the writer).
//!
//! # Refusal mode (`MQTTS_ACCEPT_REFUSAL=1`)
//!
//! The clock is set first, then the session targets a listener whose certificate is issued by another CA (`wrong-ca` of `just ddi-lab-ca`, port 8449).
//! `wrong-ca` passes when the session never connects within 30 s; the runner logs each refused handshake with its verify result.
//!
//! The client id is `hal-mqtts-` and the last three bytes of the SoftAP MAC, so boards that run at the same time never share a session; `MQTT_CLIENT_ID` is ignored.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use core::convert::Infallible;

use embassy_executor::Spawner;
use embassy_futures::join::join;
use embassy_time::{with_deadline, with_timeout, Duration, Instant, Timer};
use esp_radio::wifi::Interface;
use juggler::tls::WALL_CLOCK_FLOOR_SECS;
use rustyfarian_esp_hal_network::mqtt::{
    InboundMessage, MqttBuilder, MqttConfig, MqttHandle, MqttRunner, QoS, TrustAnchor,
    TryPublishError,
};
use rustyfarian_esp_hal_network::tls::set_wall_clock;
use rustyfarian_esp_hal_network::wifi::{
    link_task, softap_mac, AsyncWifiHandle, WiFiConfig, WiFiConfigExt, WiFiManager,
};
use static_cell::StaticCell;

/// The one trust anchor of the image: the CA certificate file `DDI_CA_CERT` named at build time, with the NUL Mbed TLS needs after a PEM text.
const CA_PEM: &str = concat!(include_str!(concat!(env!("OUT_DIR"), "/ddi_ca.pem")), "\0");

/// TLS port of the broker when `MQTTS_PORT` is unset: the lab listener with the `valid-ip` leaf.
const DEFAULT_MQTTS_PORT: u16 = 8448;

/// One wait for the link (associated with an IP).
const WIFI_WAIT: Duration = Duration::from_secs(10);

/// How long the start waits for Wi-Fi before it gives up.
const WIFI_DEADLINE: Duration = Duration::from_secs(60);

/// How long the clock gate must keep the session disconnected (the session retries every 10 s).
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

/// Size of the large message: `MAX_PAYLOAD_LEN`, the largest payload both tiers carry.
const LARGE_PAYLOAD_LEN: usize = rustyfarian_esp_hal_network::mqtt::MAX_PAYLOAD_LEN;

/// How long the large message gets to come back.
const LARGE_PAYLOAD_TIMEOUT: Duration = Duration::from_secs(15);

/// How long refusal mode watches the session.
const REFUSAL_WINDOW: Duration = Duration::from_secs(30);

/// Poll period of the waits on the session state.
const POLL: Duration = Duration::from_millis(250);

/// Wait before a publish the full queue refused is offered again.
const QUEUE_RETRY: Duration = Duration::from_millis(5);

/// Period of the status line after the summary.
const HEARTBEAT: Duration = Duration::from_secs(30);

/// The station link the supervisor task keeps up.
static LINK: WiFiManager = WiFiManager::new();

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
    fn from_build() -> Result<Self, String> {
        let ssid = required("WIFI_SSID", Some(crate::env::WIFI_SSID))?;
        let host = required("MQTT_HOST", Some(crate::env::MQTT_HOST))?;
        host.parse::<core::net::Ipv4Addr>().map_err(|_| {
            format!("MQTT_HOST '{host}' is not an IPv4 literal (the valid-ip leaf names one)")
        })?;
        let port = match option_env!("MQTTS_PORT") {
            None | Some("") => DEFAULT_MQTTS_PORT,
            Some(text) => text
                .parse::<u16>()
                .ok()
                .filter(|port| *port != 0)
                .ok_or_else(|| format!("MQTTS_PORT '{text}' is not a port number"))?,
        };
        if CA_PEM.len() == 1 {
            return Err(String::from(
                "DDI_CA_CERT is not set; the image needs the lab CA as its trust anchor",
            ));
        }
        let anchor = TrustAnchor::from_pem(CA_PEM.as_bytes())
            .map_err(|e| format!("DDI_CA_CERT refused: {e}"))?;
        let clock_text = required("DDI_WALL_CLOCK_SECS", option_env!("DDI_WALL_CLOCK_SECS"))?;
        let clock_secs = clock_text
            .parse::<u64>()
            .ok()
            .filter(|secs| *secs >= WALL_CLOCK_FLOOR_SECS)
            .ok_or_else(|| {
                format!("DDI_WALL_CLOCK_SECS '{clock_text}' is not a Unix time at or after 2024-01-01; build with DDI_WALL_CLOCK_SECS=$(date +%s)")
            })?;
        let mode = match option_env!("MQTTS_ACCEPT_REFUSAL") {
            None | Some("") => Mode::Acceptance,
            Some("1") => Mode::Refusal,
            Some(other) => {
                return Err(format!(
                    "MQTTS_ACCEPT_REFUSAL must be 1 or unset, got '{other}'"
                ))
            }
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
fn required(name: &str, value: Option<&'static str>) -> Result<&'static str, String> {
    match value {
        Some(text) if !text.is_empty() => Ok(text),
        _ => Err(format!(
            "{name} is not set; put it in .env (just loads it at build time) and rebuild"
        )),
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

/// The whole image, called once the heap and the scheduler are up; it never returns (see the module docs).
pub async fn run(spawner: Spawner, wifi: esp_hal::peripherals::WIFI<'static>) -> ! {
    let error = match app(spawner, wifi).await {
        Ok(never) => match never {},
        Err(error) => error,
    };
    log::error!("[app] refusing to start: {error}");
    loop {
        Timer::after(HEARTBEAT).await;
        log::info!("[app] idle after the refusal");
    }
}

/// The start, the checks and the idle loop; returns only with the error that stopped the start.
async fn app(
    spawner: Spawner,
    wifi: esp_hal::peripherals::WIFI<'static>,
) -> Result<Infallible, String> {
    static CLIENT_ID: StaticCell<String> = StaticCell::new();
    static TOPIC: StaticCell<String> = StaticCell::new();

    let settings = Settings::from_build()?;
    let mac = softap_mac();
    let client_id = CLIENT_ID
        .init(format!(
            "hal-mqtts-{:02x}{:02x}{:02x}",
            mac[3], mac[4], mac[5]
        ))
        .as_str();
    let topic = TOPIC.init(format!("{client_id}/accept")).as_str();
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

    let wifi_config =
        WiFiConfig::new(settings.ssid, crate::env::wifi_pass()).with_wifi_scheduler_running(wifi);
    let AsyncWifiHandle {
        controller,
        stack,
        runner,
    } = WiFiManager::init_async(wifi_config).map_err(|e| format!("Wi-Fi init failed: {e}"))?;
    spawner.spawn(link_task(&LINK, controller, stack).unwrap());
    spawner.spawn(net_task(runner).unwrap());
    let started = Instant::now();
    let up = loop {
        match with_timeout(WIFI_WAIT, LINK.wait_connected()).await {
            Ok(()) => break true,
            Err(_) if started.elapsed() < WIFI_DEADLINE => {
                log::warn!(
                    "[app] Wi-Fi not up {} s after the start; still waiting",
                    started.elapsed().as_secs()
                );
            }
            Err(_) => break false,
        }
    };
    if !up {
        log::error!(
            "[accept] MQTT TLS acceptance: INCOMPLETE (Wi-Fi did not come up within {} s)",
            WIFI_DEADLINE.as_secs()
        );
        log_heap();
        idle(None).await;
    }
    if let Some(v4) = stack.config_v4() {
        log::info!("Wi-Fi connected — IP: {}", v4.address);
    }

    let config = MqttConfig::new(settings.host, settings.port, client_id);
    let builder = MqttBuilder::new(config)
        .subscribe(topic, QoS::AtLeastOnce)
        .with_trust_anchor(settings.anchor);

    let mut report = Report::default();
    let handle = match settings.mode {
        Mode::Acceptance => {
            let handle = start_session(spawner, builder, stack)?;
            acceptance(settings.clock_secs, handle, topic, &mut report).await;
            handle
        }
        Mode::Refusal => {
            set_clock(settings.clock_secs);
            let handle = start_session(spawner, builder, stack)?;
            if wait_until(REFUSAL_WINDOW, || {
                handle.is_connected() || handle.connect_count() > 0
            })
            .await
            {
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
    idle(Some(handle)).await
}

/// Builds the session and spawns its runner.
fn start_session(
    spawner: Spawner,
    builder: MqttBuilder,
    stack: embassy_net::Stack<'static>,
) -> Result<MqttHandle, String> {
    let (handle, runner) = builder
        .build(stack)
        .map_err(|e| format!("MQTT build failed: {e}"))?;
    spawner.spawn(mqtt_task(runner).unwrap());
    Ok(handle)
}

/// The acceptance-mode checks, run on a session started with the anchor while the clock is unset.
async fn acceptance(clock_secs: u64, handle: MqttHandle, topic: &str, report: &mut Report) {
    Timer::after(CLOCK_GATE_WINDOW).await;
    if handle.is_connected() || handle.connect_count() > 0 {
        report.fail("clock-gate", "connected while the wall clock was unset");
    } else {
        report.pass("clock-gate");
    }

    set_clock(clock_secs);
    if with_timeout(CONNECT_TIMEOUT, handle.wait_connected())
        .await
        .is_err()
    {
        report.fail(
            "mqtts-connect",
            &format!(
                "not connected {} s after the clock was set",
                CONNECT_TIMEOUT.as_secs()
            ),
        );
        report.skip("roundtrip-20", "not connected");
        report.skip("large-payload", "not connected");
        return;
    }
    report.pass("mqtts-connect");

    match roundtrip(handle, topic).await {
        Ok(elapsed) => {
            log::info!(
                "[app] {ROUNDTRIP_COUNT} messages back in {} ms",
                elapsed.as_millis()
            );
            report.pass("roundtrip-20");
        }
        Err(why) => report.fail("roundtrip-20", &why),
    }
    match large_payload(handle, topic).await {
        Ok(()) => report.pass("large-payload"),
        Err(why) => report.fail("large-payload", &why),
    }
}

/// Publishes the numbered messages back to back and checks that each comes back once, in order and intact; `Ok` holds the time until the last one.
///
/// The publisher and the receiver run as two futures of one task, so the four-slot inbound queue is drained while the publishes go out.
async fn roundtrip(handle: MqttHandle, topic: &str) -> Result<Duration, String> {
    while handle.try_receive().is_some() {}
    let start = Instant::now();
    let deadline = start + ROUNDTRIP_TIMEOUT;

    let publisher = async {
        for index in 0..ROUNDTRIP_COUNT {
            let payload = roundtrip_payload(index);
            enqueue(handle, topic, payload.as_bytes(), deadline)
                .await
                .map_err(|why| format!("publish {}: {why}", index + 1))?;
        }
        Ok::<(), String>(())
    };
    let receiver = async {
        let mut received: Vec<Vec<u8>> = Vec::with_capacity(ROUNDTRIP_COUNT);
        while received.len() < ROUNDTRIP_COUNT {
            match receive_on(handle, topic, deadline).await {
                Some(payload) => received.push(payload),
                None => break,
            }
        }
        received
    };
    let (published, mut received) = join(publisher, receiver).await;
    let elapsed = start.elapsed();
    published?;
    let grace = Instant::now() + DUPLICATE_GRACE;
    while let Some(payload) = receive_on(handle, topic, grace).await {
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
    let dropped = handle.dropped_inbound();
    if dropped > 0 {
        return Err(format!("the inbound queue dropped {dropped} messages"));
    }
    Ok(elapsed)
}

/// Publishes one [`LARGE_PAYLOAD_LEN`]-byte message and checks that it comes back intact.
async fn large_payload(handle: MqttHandle, topic: &str) -> Result<(), String> {
    let payload: Vec<u8> = (0..LARGE_PAYLOAD_LEN)
        .map(|i| b'A' + (i % 26) as u8)
        .collect();
    let deadline = Instant::now() + LARGE_PAYLOAD_TIMEOUT;
    enqueue(handle, topic, &payload, deadline).await?;
    loop {
        match receive_on(handle, topic, deadline).await {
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

/// Offers one QoS 1 publish to `MqttHandle::try_publish` until the queue takes it or `deadline` passes.
async fn enqueue(
    handle: MqttHandle,
    topic: &str,
    payload: &[u8],
    deadline: Instant,
) -> Result<(), String> {
    loop {
        match handle.try_publish(topic, payload) {
            Ok(()) => return Ok(()),
            Err(TryPublishError::WouldBlock) if Instant::now() < deadline => {
                Timer::after(QUEUE_RETRY).await;
            }
            Err(TryPublishError::WouldBlock) => {
                return Err(format!(
                    "not accepted before the deadline (mqtt {:?})",
                    handle.state()
                ))
            }
            Err(TryPublishError::Other(e)) => return Err(format!("refused: {e}")),
        }
    }
}

/// Payload of round-trip message `index` (zero-based).
fn roundtrip_payload(index: usize) -> String {
    format!("{ROUNDTRIP_PREFIX}{:02}", index + 1)
}

/// The next payload on `topic`, or `None` once `deadline` passes; messages on other topics are skipped.
async fn receive_on(handle: MqttHandle, topic: &str, deadline: Instant) -> Option<Vec<u8>> {
    loop {
        let message: InboundMessage = with_deadline(deadline, handle.receive()).await.ok()?;
        if message.topic() == topic {
            return Some(message.payload().to_vec());
        }
    }
}

/// Polls `done` until it holds (`true`) or `window` passes (`false`).
async fn wait_until(window: Duration, mut done: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    loop {
        if done() {
            return true;
        }
        if start.elapsed() >= window {
            return false;
        }
        Timer::after(POLL).await;
    }
}

/// Sets the wall clock the library's TLS clock gate and Mbed TLS read.
fn set_clock(secs: u64) {
    set_wall_clock(secs);
    log::info!("[app] wall clock set to {secs} (DDI_WALL_CLOCK_SECS)");
}

/// Logs the free heap.
fn log_heap() {
    log::info!("[app] heap free {} B", esp_alloc::HEAP.free());
}

/// Keeps the session (if any) open and logs a status line every [`HEARTBEAT`].
async fn idle(handle: Option<MqttHandle>) -> ! {
    loop {
        Timer::after(HEARTBEAT).await;
        log::info!(
            "[app] idle: mqtt connected {}, heap free {} B",
            handle.is_some_and(|handle| handle.is_connected()),
            esp_alloc::HEAP.free()
        );
    }
}

#[embassy_executor::task]
async fn mqtt_task(runner: MqttRunner) -> ! {
    runner.run().await
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, Interface>) -> ! {
    runner.run().await
}
