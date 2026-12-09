# rustyfarian-esp-hal-network

Bare-metal (esp-hal) async drivers for Wi-Fi, LoRa, OTA, and provisioning on ESP32-C3, ESP32-C6, ESP32-S3, and ESP32.

This crate provides `no_std` async implementations for embedded projects targeting bare-metal ESP32 variants.
It uses `embassy-executor` for async task scheduling and `embassy-net` for TCP/IP.

**Tier:** Bare-metal `esp-hal` (no_std, async-only)

## Features

Domain and chip features are **independently opt-in**; `default = []` means you explicitly declare both domains and target chip:

### Domain Features

| Feature        | What it gates                                             | Requires `embassy` | Notes                                                 |
|:---------------|:----------------------------------------------------------|:-------------------|:------------------------------------------------------|
| `wifi`         | Async Wi-Fi STA/AP via `esp-radio 1.0.0-beta.1`           | Yes                | Implies `embassy`; auto-enables it.                   |
| `mqtt`         | Async MQTT 5 client via `minimq 0.13.5` (ADR 019)         | Yes                | Implies `wifi` + `embassy`; IPv4 broker literal.      |
| `mqtt-tls`     | `mqtts://` verified against one compiled-in CA            | Yes                | Implies `mqtt` + `tls`; `esp32c3`, `esp32c6`, `esp32s3` only. |
| `espnow`       | ESP-NOW driver `EspHalEspNow` (ADR 020)                   | Yes                | Implies `wifi` + `embassy`; `esp32c3`/`esp32c6` only. |
| `lora`         | Synchronous LoRa radio stub (hardware driver in progress) | No                 | Non-async; blocking radio via embedded-hal.           |
| `ota`          | OTA boot-slot control (mark valid, roll back)             | Yes                | Downloads need `ota-ddi`.                             |
| `ota-ddi`      | DDI (hawkBit DDI v1) OTA client (ADR 027)                 | Yes                | Build tools below; `https://` over Mbed TLS (ADR 028). |
| `provisioning` | Async SoftAP captive-portal provisioning                  | Yes                | Requires `wifi` + `embassy`; NVS storage (RISC-V).    |
| `nvs`          | `nvs::NvsPartition` over `esp-nvs` (ADR 029)              | No                 | Implied by `ota-ddi` and `provisioning`.              |
| `nvs-encryption` | `NvsProtection::HmacKey` (ESP-IDF NVS encryption)       | No                 | `esp32c3`, `esp32c6`, `esp32s3`; experimental, unverified on hardware. |

- `mqtt-tls` needs esp-clang, like `ota-ddi`; see [HTTPS and `mqtts://`](#https-and-mqtts).
- `ota-ddi`: `http://` needs `ota-ddi-insecure-http`.

### Dependency pins and MSRV

Exact pins are public API (wave 2026-12): `esp-hal =1.2.3`, `esp-rtos =0.4.0`, `esp-radio =1.0.0-beta.1` (pre-release; re-pins to `1.0.0` on release), `esp-alloc =0.11.0`, `esp-bootloader-esp-idf =0.6.0`, `esp-storage =0.10.0`, `embassy-executor =0.10.0`, `embassy-net =0.9.1`, `embassy-sync =0.8.0`, `embassy-time =0.5.1`.
Minimum Rust is 1.95.

### Chip Features

Select **exactly one** of the following:

| Feature   | Target            | Compiles                                                      |
|:----------|:------------------|:--------------------------------------------------------------|
| `esp32c3` | ESP32-C3 (RISC-V) | All domains ✓                                                |
| `esp32c6` | ESP32-C6 (RISC-V) | All domains ✓                                                |
| `esp32s3` | ESP32-S3 (Xtensa) | All domains ✓                                                |
| `esp32`   | ESP32 (Xtensa)    | `wifi`, `mqtt`, `lora` and `ota` (no provisioning or ESP-NOW) |

The chip features touch neither `esp-println` nor `esp-backtrace`; this crate depends on neither.
The firmware adds both and selects exactly one console (`auto`, `jtag-serial`, `uart`, `no-op`) and the panic handler itself (ADR 021).

### Support Features

| Feature    | What it gates                                      | Notes                                                   |
|:-----------|:---------------------------------------------------|:--------------------------------------------------------|
| `embassy`  | Async executor, network stack, timers              | Required for `wifi`, `ota`, `provisioning`.             |
| `unstable` | `esp-hal` unstable features (GPIO, SPI access)     | Used internally; rarely needed by consumers.            |
| `rt`       | Runtime startup / reset handler                    | Needed for all examples.                                |
| `ws2812`   | RGB LED support (via `rustyfarian-esp-hal-ws2812`) | Optional; gates the `hal_c6_connect_async_led` example. |

## Cargo.toml

Add to your `Cargo.toml`; the firmware adds `esp-println` (with the chip and exactly one console) and `esp-backtrace` (with the chip and the panic handler) itself, because this crate depends on neither.
`auto` prints over USB-Serial-JTAG when a USB host is attached, else UART0; the binary links the panic handler with `use esp_backtrace as _;`.

```toml
[dependencies]
rustyfarian-esp-hal-network = { version = "0.10", features = ["wifi", "esp32c6", "embassy", "rt"] }
esp-println = { version = "=0.18.0", default-features = false, features = ["esp32c6", "auto", "log-04"] }
esp-backtrace = { version = "=0.20.0", default-features = false, features = ["esp32c6", "panic-handler", "println"] }
```

Up to `0.6.x` the chip features selected the console themselves (`jtag-serial` for `esp32c6`, `uart` elsewhere); since `0.7.0` the firmware selects it as shown above.

**Chip + domain matrix examples:**

```toml
# Wi-Fi on ESP32-C3
rustyfarian-esp-hal-network = { version = "0.10", features = ["wifi", "esp32c3", "embassy", "rt"] }

# LoRa on ESP32-S3 (no async needed)
rustyfarian-esp-hal-network = { version = "0.10", features = ["lora", "esp32s3", "rt"] }

# Wi-Fi on ESP32-S3
rustyfarian-esp-hal-network = { version = "0.10", features = ["wifi", "esp32s3", "embassy", "rt"] }

# MQTT (with Wi-Fi) on ESP32-S3
rustyfarian-esp-hal-network = { version = "0.10", features = ["mqtt", "esp32s3", "embassy", "rt"] }

# Wi-Fi + MQTT + DDI OTA client on ESP32-C6
rustyfarian-esp-hal-network = { version = "0.10", features = ["wifi", "mqtt", "ota-ddi", "esp32c6", "embassy", "rt", "unstable"] }

# SoftAP provisioning on ESP32-C3
rustyfarian-esp-hal-network = { version = "0.10", features = ["provisioning", "esp32c3", "embassy", "rt"] }
```

The `ota-ddi` feature builds Mbed TLS from source through `mbedtls-rs` `=0.4.0` (ADR 028), so a build for `esp32c3`, `esp32c6` or `esp32s3` with `ota-ddi` needs a clang that has that target's back end, CMake 3.19 or newer and `make` (ninja is optional).
Point `CLANG_PATH` at such a clang, or run `just setup clang` in the repository to install Espressif's esp-clang.
Builds without `ota-ddi` need none of these tools.
The classic `esp32` with `ota-ddi` has not been built yet.

## Example: Async Wi-Fi Connect

Condensed from `examples/hal_c3_connect_async.rs`.
`init_async` is synchronous: with `with_peripherals` it starts the `esp-rtos` scheduler, then it configures the radio and builds the `embassy-net` stack, but does not associate.
A firmware that already started the scheduler builds the config with `with_wifi_scheduler_running(peripherals.WIFI)` instead of `with_peripherals`, and `init_async` then starts nothing (see `examples/hal_esp32s3_mqtt_lwt.rs`).
The caller spawns one task that hands the `WifiController` to `link_task` and one that drives the network `Runner`; `stack` is `Copy` and is used for sockets.
`LINK` performs the initial association and reconnects after any link loss with a 1 s back-off doubling to 30 s; `LINK.is_connected()` and `LINK.connect_count()` are readable from any task.

```rust
use embassy_executor::Spawner;
use esp_radio::wifi::Interface;
use rustyfarian_esp_hal_network::wifi::{
    link_task, AsyncWifiHandle, WiFiConfig, WiFiConfigExt, WiFiManager,
};

static LINK: WiFiManager = WiFiManager::new();

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    esp_alloc::heap_allocator!(size: 72 * 1024);

    let config = WiFiConfig::new("MyNetwork", "password123").with_peripherals(
        peripherals.TIMG0,
        peripherals.FROM_CPU_INTR0,
        peripherals.WIFI,
    );
    let AsyncWifiHandle { controller, stack, runner } =
        WiFiManager::init_async(config).expect("Wi-Fi init failed");

    spawner.spawn(link_task(&LINK, controller, stack).unwrap());
    spawner.spawn(net_task(runner).unwrap());

    LINK.wait_connected().await;
    let v4 = stack.config_v4().expect("no IPv4 config");
    esp_println::println!("connected, IP {}", v4.address);
}

#[embassy_executor::task]
async fn net_task(mut runner: embassy_net::Runner<'static, Interface>) -> ! {
    runner.run().await
}
```

The ESP32-C6 needs two heap regions (a 64 KiB `#[esp_hal::ram(reclaimed)]` region for the radio plus 36 KiB of DRAM); see `examples/hal_c6_connect_async_led.rs`.

## Example: MQTT with LWT

Condensed from `examples/hal_c6_mqtt_lwt.rs` (`hal_esp32s3_mqtt_lwt` is the S3 twin).
The runner owns the `minimq` session and reconnects by itself; the handle is `Copy` and never blocks unless you call an `async` method.
`MqttConfig`, `LwtConfig` and `QoS` are the same types as on the ESP-IDF tier (`juggler::mqtt`).

When the Wi-Fi link or the IP configuration drops, the runner ends the session within about 0.5 s, `state()` leaves `Connected`, and `try_publish` returns `WouldBlock` until the next connect; while the network is up, the socket timeout (1.5 × keep-alive, 45 s by default) covers a silent broker whose TCP reset can be routed and a runner-side stall deadline (socket timeout + keep-alive, 75 s by default) one whose reset cannot, so a silent broker ends the session within roughly 2.5 × keep-alive of its last packet.
`Ok(())` means accepted into the 4-slot runner queue; queue entries survive a reconnect and go out in order, messages already handed to the session but not yet acknowledged by the broker do not (one at most when the network drops, more if the broker itself dies) — QoS 1 is at-least-once within one broker session only.

```rust
use rustyfarian_esp_hal_network::mqtt::{LwtConfig, MqttBuilder, MqttConfig, MqttRunner, QoS, TryPublishError};

let lwt = LwtConfig::new("knob/status", b"offline", QoS::AtLeastOnce, true);
let config = MqttConfig::new("192.168.1.10", 1883, "knob-01").with_lwt(lwt);
let (mqtt, runner) = MqttBuilder::new(config)
    .with_startup_message("knob/status", b"online", QoS::AtLeastOnce, true)
    .subscribe("knob/cmd", QoS::AtLeastOnce)
    .build(stack)?;
spawner.spawn(mqtt_task(runner).unwrap());

loop {
    match mqtt.try_publish("knob/pos", b"42") {
        Ok(()) => {}
        Err(TryPublishError::WouldBlock) => {}
        Err(TryPublishError::Other(e)) => log::warn!("publish rejected: {}", e),
    }
    if let Some(msg) = mqtt.try_receive() {
        log::info!("rx {} ({} bytes)", msg.topic, msg.payload.len());
    }
    Timer::after(Duration::from_secs(5)).await;
}

#[embassy_executor::task]
async fn mqtt_task(runner: MqttRunner) -> ! {
    runner.run().await
}
```

Everything the builder keeps must be `'static`; the example builds its topics into `StaticCell`s.
The broker host is an IPv4 literal (connected directly) or a DNS name (resolved on every connect, IPv6 is not supported), runtime topics are added with `MqttHandle::subscribe` (up to 8, re-subscribed after each reconnect), payloads are capped at 256 bytes, and all buffers are static — no heap use.
The hardware procedure lives in `docs/runbooks/esp-hal-mqtt-hardware-test.md` (T5 covers Wi-Fi loss with an AP power-off and a router-pause variant).

## HTTPS and `mqtts://`

The DDI transport (`ota-ddi`) and the MQTT client (`mqtt-tls`) verify their server against one CA certificate compiled into the image ([ADR 027](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/027-ddi-transport-scope.md), [ADR 028](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/028-esp-hal-ddi-tls-stack.md)).
Both check the server's host name and never fall back to plain `http://` or `mqtt://`.

`TrustAnchor::from_pem` takes exactly one PEM CA certificate with a trailing NUL, so a bundle, a chain or a private key is refused.
The same anchor serves both clients: `MqttBuilder::with_trust_anchor` for the broker and `DdiTransportConfig::with_trust_anchor` for the DDI server.

Spawn the `MqttRunner` in a task as in the MQTT example above; the TLS session runs under `minimq` on the same socket.

```rust
use rustyfarian_esp_hal_network::mqtt::{MqttBuilder, MqttConfig, TrustAnchor};

const CA_PEM: &str = concat!(include_str!("ca.pem"), "\0");

let anchor = TrustAnchor::from_pem(CA_PEM.as_bytes()).expect("one CA certificate");
let (mqtt, runner) = MqttBuilder::new(MqttConfig::new("broker.example.com", 8883, "my-device"))
    .with_trust_anchor(anchor)
    .build(stack)
    .expect("MQTT build");
```

Every TLS connect waits until the wall clock is set, and an unset clock delays the connect instead of skipping the certificate date check.
Set the clock with `rustyfarian_esp_hal_network::tls::set_wall_clock(unix_secs)`, which is also reachable as `ota::ddi::set_wall_clock`; the library never queries NTP itself.
The SNTP example helper (`examples/common/sntp.rs`) shows one way to set it from an NTP server.
SNTP is unauthenticated, so the helper refuses a re-sync that moves the clock back by more than 5 s once an answer has set it in this boot, but the first answer of a boot is trusted above the 2024-01-01 floor (bug 026 in `docs/bugs/`), so an app with a trusted time source should prefer it.

Before each `mqtts://` attempt the client checks that 36 KiB of heap is free (`DEFAULT_MQTT_TLS_HEAP_RESERVE`), and `MqttConfig::with_tls_heap_reserve` changes that threshold; the check reserves nothing.
An `mqtts://` session and a DDI `https://` session can run at once, and the firmware sizes its heap for both, since the library does not size it.

The release images `hal_c3_ddi_tls`, `hal_c6_ddi_tls` and `hal_esp32s3_ddi_tls` show the full wiring: an `https://` DDI base URL with the CA from `DDI_CA_CERT`, the `mqtts://` nudge, and an SNTP wall clock set before the first `https://` connect and re-synced hourly.

## Example: ESP-NOW (coordinator and peer)

Two examples form a pair (feature `espnow`, ESP32-C3 and ESP32-C6; ADR 020):

* `examples/hal_c6_espnow_sta_coordinator.rs` (C6): the station associates and gets a DHCP lease first, then `EspHalEspNow::from_controller(&mut controller, EspNowConfig::default())` starts ESP-NOW on the settled channel (A-MPDU off in the Wi-Fi config).
  Each received frame registers its sender as a peer and is echoed back; counters (including `oversize_dropped`) are logged every 10 s, and the station MAC is printed once at boot.
* `examples/hal_c3_espnow_peer.rs` (C3): `EspHalEspNow::new_owned(WIFI, EspNowConfig::default().with_tx_power(TxPowerLevel::Medium))` starts an unassociated station at 13 dBm (52 quarter-dBm) after `esp_rtos::start`.
  Its default scenario runs the shared peer app in `examples-shared/espnow_peer_app.rs` on a `PeerSession` (`espnow::{PeerSession, PeerLinkConfig, EmbassyClock}`, the twin of `idf_c3_espnow_peer`): the session scans for the coordinator (`ESPNOW_PEER_MAC`, optional `ESPNOW_CHANNEL` as first pin) and rescans after 20 consecutive unacknowledged sends, and the app sends a frame every 100 ms with the ACK counted and the failure rate logged every 10 s.
  This is the traffic pattern of hardware gate G-E1 (see `docs/ROADMAP.md`); `ESPNOW_SCENARIO` selects a gate scenario instead.

Async sends and scan probes need the sender runner: spawn `espnow.run_sender()` once in an `embassy_executor::task` (both examples do) before the first `send_acked` or `scan_for_peer`.
Without it they return `NoSenderRunner`; the sync `send` / `send_and_wait` work without it.
`EspHalEspNow` implements the shared `juggler::espnow::EspNowLink` (`send_acked`, `receive`, `scan_for_peer`, `pinned_channel`), so generic code runs on both tiers.
The peer-link helper `PeerSession` (with `PeerLinkConfig`, `PeerLinkState`, `Clock`, `EmbassyClock` and `PeerSendError`) is re-exported from `espnow` on both tiers.
`send_acked` refuses the broadcast address (`Broadcast`), and any application send during a scan fails with `ScanInProgress`.
`scan_for_peer(&mac, &config)` needs a `new_owned` handle (`ControllerNotOwned` otherwise) and the driver keeps the pinned channel.

```bash
WIFI_SSID="MyNetwork" WIFI_PASS="secret" just build-example hal_c6_espnow_sta_coordinator
ESPNOW_PEER_MAC="aa:bb:cc:dd:ee:ff" just build-example hal_c3_espnow_peer
```

Credentials are read with `option_env!` at build time and never logged.
The receive queue of `esp-radio` holds 10 frames and drops the oldest, and frames above 250 B are dropped and counted, so drain with `receive` in a dedicated task.

## Example: Async SoftAP + Provisioning

Condensed from `examples/hal_c6_provision_mqtt.rs`.
`ProvisioningBuilder::start` brings the SoftAP up itself from `PortalConfig` (SSID `{prefix}-{MAC}` or `ssid_override`, channel, password) and spawns the DHCP, DNS and HTTP tasks.
The credential store is the namespace `rf_prov` of the standard `nvs` partition, the same record the ESP-IDF tier reads (ADR 029); open the partition after the heap, because `esp-nvs` keeps its page index there.
The library never reboots or erases on its own; the host acts on the `ProvisioningOutcome`.

```rust
use embassy_executor::Spawner;
use rustyfarian_esp_hal_network::nvs::{NvsHardware, NvsPartition, NvsProtection, SharedFlash};
use rustyfarian_esp_hal_network::provisioning::{
    DeviceName, PortalConfig, PortalDefaults, ProvisioningBuilder, ProvisioningOutcome,
    ProvisioningStore, SchemaProfile,
};

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    esp_alloc::heap_allocator!(size: 72 * 1024);

    let flash = SharedFlash::new(peripherals.FLASH).expect("shared flash");
    let nvs = NvsPartition::open(NvsHardware::new(flash), NvsProtection::Plaintext)
        .expect("NVS partition open");
    let store = ProvisioningStore::open(&nvs).expect("provisioning store open");

    let rng = esp_hal::rng::Rng::new();

    let portal_config = PortalConfig {
        ssid_prefix: "rustyfarian",
        ssid_override: None,
        ap_password: None,
        channel: 1,
        device_name: DeviceName::MacSuffixed("field-device"),
        firmware_version: env!("CARGO_PKG_VERSION"),
        profile: SchemaProfile::WifiMqttDevice,
        defaults: PortalDefaults::default(),
    };

    let session = ProvisioningBuilder::new(portal_config)
        .start(
            spawner,
            peripherals.TIMG0,
            peripherals.FROM_CPU_INTR0,
            peripherals.WIFI,
            &nvs,
            rng,
        )
        .expect("provisioning start");

    match session.wait_outcome().await {
        ProvisioningOutcome::Committed(cfg) => {
            esp_println::println!("committed for SSID of {} bytes", cfg.wifi_ssid().len());
        }
        ProvisioningOutcome::FactoryResetRequested => {}
        ProvisioningOutcome::HostAborted => {}
    }
}
```

The already-provisioned boot path must not `.await` before Wi-Fi is up when it builds its config with `with_peripherals` / `with_ap_peripherals`: `esp_rtos::start` runs inside `init_async` / `init_softap_async`, and the executor panics on its first park without it.
A firmware that calls `esp_rtos::start` itself in `main` may await freely and passes only `WIFI` through `with_wifi_scheduler_running` / `with_ap_wifi_scheduler_running`.
With the scheduler started in `main`, the portal is started with `ProvisioningBuilder::start_scheduler_running(spawner, peripherals.WIFI, &nvs, rng)`, as `examples/hal_c3_provision_mqtt.rs` does.
The full example shows the `is_provisioned()` branch, the `on_event` hook, and the build-time-seeded `PortalDefaults`.

## Tier capability differences

The tiers share one API ([ADR 022](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/022-tier-parity-one-async-api.md)).
The differences below are capabilities, not API differences.
Design detail: [Wi-Fi suspend, resume and deep sleep](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/wifi-suspend-and-deep-sleep.md).

| Capability             | `rustyfarian-esp-idf-network`                                                          | `rustyfarian-esp-hal-network`                                    |
|:-----------------------|:---------------------------------------------------------------------------------------|:-----------------------------------------------------------------|
| Radio while suspended  | Stopped (`esp_wifi_stop`)                                                              | Powered, station disconnected                                    |
| Broker address         | Hostname or IPv4 (DNS via lwIP)                                                        | IPv4 literal or DNS name (no IPv6)                               |
| Inbound messages       | `on_message` callback and/or the `receive()` queue                                     | `receive()` channel; no callback                                 |
| Inbound retain and QoS | Not reported (retain is always false, QoS always `AtMostOnce`)                         | Reported                                                         |
| MQTT lifecycle hooks   | `on_connect` and `on_disconnect` callbacks                                             | None; watch `state()` and `connect_count()`                      |
| MQTT message limits    | Payload up to `MAX_INBOUND_PAYLOAD_LEN` (16 KiB) | Topic `MAX_TOPIC_LEN` (64 B), payload `MAX_PAYLOAD_LEN` (256 B) |
| MQTT sync publish      | `enqueue` does not wait for queue room | None; `try_publish` refuses with `WouldBlock`                    |
| Acknowledged publish   | `publish_acked` blocks until the broker's PUBACK (QoS 1)                               | None; `publish` returning `Ok` means queued                      |
| MQTT setup             | `build(&wifi)` returns the handle; `build_and_wait` blocks with a status LED           | `build(stack)` once per boot returns the handle and an `MqttRunner` |
| MQTT stop              | The client stops when the last `MqttHandle` clone drops                                | Never; `MqttRunner::run` does not return                         |
| Executor               | std threads; `block_on` for the async app                                              | `esp-rtos` plus the embassy executor                             |
| Suspend call           | Blocking; radio stopped on return, `wait_suspended()` ready at once | Non-blocking signal; `wait_suspended()` completes once suspended |
| ESP-NOW sender         | Worker thread `espnow-tx` (6 KiB stack)    | `run_sender()` in a firmware task |
| ESP-NOW sync send      | `send_and_wait(mac, data, timeout_ms)` queues behind async sends | `send_and_wait(mac, data)`, no timeout |
| ESP-NOW blocking scan  | `scan_for_peer_blocking`, `init_with_radio_scanning`                                   | Async `scan_for_peer` only                                       |
| ESP-NOW receive queue  | 32 frames by default (`init_with_capacity` sets it) | 10 frames, fixed by `esp-radio`; drops the oldest |
| ESP-NOW `try_recv`     | Draws from the same queue as `receive`   | Returns `None`                                                   |
| ESP-NOW stop           | `shutdown()` or drop                                                                   | `shutdown()` only; no `Drop`, because futures borrow the handle  |
| DDI setup              | `DdiRuntime::start(records)` returns the handle | `start(records, stack)` returns the handle and a `DdiRunner` |
| DDI nudge              | `MqttBuilder::on_message` hands each topic to `DdiNudge::on_message`                   | App subscribes `nudge.topic()`; feeds `on_message` from its `receive()` loop |
| DDI gaps               | None of these                                                                          | No wall clock, no IPv6 server, `stack_high_water()` always `None` |

- MQTT message limits: IDF `INBOUND_QUEUE_DEPTH` is 8, and there is no topic cap.
- MQTT message limits: HAL `INBOUND_QUEUE_DEPTH` is 4.
- MQTT sync publish: IDF `enqueue` drops the oldest held message when the queue is full.
- MQTT sync publish: IDF `enqueue` can block on esp-mqtt's lock during a reconnect.
- MQTT setup: HAL `MqttRunner` is for a firmware task.
- MQTT setup: HAL config and topics are `'static`.
- MQTT setup: HAL handle is `Copy`.
- ESP-NOW sender: IDF starts the `espnow-tx` worker from the constructors and joins it on drop.
- ESP-NOW sender: without `run_sender()`, async sends and scans fail with `NoSenderRunner`.
- ESP-NOW sync send: IDF `send` gives up after `SEND_QUEUE_DEADLINE` (1 s).
- ESP-NOW sync send: HAL `send_and_wait` bypasses the queue and returns `Busy` while a send is in flight.
- ESP-NOW receive queue: IDF drops a frame that arrives at a full queue and counts it in a warning.
- ESP-NOW `try_recv`: on IDF, a frame taken there is not seen by `receive`.
- DDI setup: IDF runs worker threads, and its records are in NVS.
- DDI setup: HAL `DdiRunner` is for a firmware task.
- DDI setup: both tiers keep the records in NVS namespace `ota` of the `nvs` partition and open them with `open_records(&nvs)` (ADR 029).
- DDI gaps: without a wall clock, HAL feedback has no timestamps, and `Retry-After` dates are ignored.

## Integration with juggler

This crate re-exports all domain modules from `juggler`, so you can import validation logic and types directly:

```rust
use rustyfarian_esp_hal_network::wifi::WiFiConfig;
use rustyfarian_esp_hal_network::lora::LoraConfig;
```

## Chip Support Caveats

- **ESP32** (Xtensa LX6): Wi-Fi, MQTT, LoRa and OTA; provisioning and ESP-NOW are not wired in this crate yet.
- The `esp32` feature forwards the chip to `esp-radio`, `esp-rtos` and `esp-alloc`, which `esp-radio 1.0.0-beta.1` supports on the ESP32.
- **ESP32-S3** (Xtensa LX7): Full support for Wi-Fi, LoRa, OTA, and provisioning; flash with the IDF-built bootloader (`just flash` does this).
- **ESP32-C3 and ESP32-C6** (RISC-V): Full support for Wi-Fi, LoRa, OTA, provisioning, and ESP-NOW (`espnow`).
- The firmware selects the `esp-println` console and the panic handler (`esp-backtrace` or its own `#[panic_handler]`); this crate depends on neither crate.
  `auto` is the right choice for USB-only boards (Super Mini, CrowPanel): USB-Serial-JTAG when a USB host is attached, UART0 otherwise (on the classic ESP32 `auto` is the UART printer).

## docs.rs Build Note

This crate targets bare-metal ESP32 chips and does not build documentation on docs.rs (which uses a POSIX Linux build environment by default).
Documentation is available in the [workspace repository](https://github.com/datenkollektiv/rustyfarian-network/tree/main/crates/rustyfarian-esp-hal-network) and via `cargo doc --open` on your local development machine.

## Resources

- [Workspace repository](https://github.com/datenkollektiv/rustyfarian-network)
- [ADR 016: Crate Consolidation for Publishing](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/016-crate-consolidation-for-publishing.md)
- [Feature doc: 3-Crate Consolidation v1](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/features/archive/crate-consolidation-3-crates-v1.md)

## License

MIT or Apache-2.0
