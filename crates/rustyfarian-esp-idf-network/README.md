# rustyfarian-esp-idf-network

ESP-IDF (std) drivers for Wi-Fi, MQTT, LoRa, ESP-NOW, OTA, and provisioning on ESP32.

This crate provides tested, production-ready implementations for connectivity on ESP-IDF targets (ESP32, ESP32-C3, ESP32-C6, ESP32-S3).
All features are **opt-in** and fully compatible with each other.

**Tier:** ESP-IDF (std, FreeRTOS-based)

## Features

Domain features are opt-in; `default = []` means you explicitly declare which domains you need:

| Feature        | What it gates                                                  | Enables juggler feature | Chip support | Notes                                                      |
|:---------------|:---------------------------------------------------------------|:------------------------|:-------------|:-----------------------------------------------------------|
| `wifi`         | Wi-Fi STA/AP manager, LED status feedback                      | `wifi`                  | All          | Blocking and async API; includes softAP lifecycle.         |
| `mqtt`         | MQTT client with builder and automatic reconnection            | `mqtt`, `std`           | All          | Requires `wifi` for bootstrap (compile-checked).           |
| `mqtt-tls`     | `mqtts://` verified against one compiled-in CA                 | via `mqtt`              | All          | Experimental; see [HTTPS and `mqtts://`](#https-and-mqtts). |
| `lora`         | SX1262 radio driver, LoRaWAN OTAA/ADR support                  | `lora`                  | All          | Firmware selects one `critical-section` provider (below).  |
| `espnow`       | ESP-NOW peer-to-peer messaging, broadcast mode                 | `espnow`                | All          | No Wi-Fi required; works in AP or isolation.               |
| `ota`          | OTA boot-slot control (mark valid, roll back), record store    | `ota`                   | All          | Blocking API; downloads need `ota-ddi` (ADR 027).          |
| `ota-ddi`      | DDI OTA client (transport, runtime, MQTT nudge hook)           | `ota-ddi`               | All          | Experimental; HTTPS by default, implies `ota`.             |
| `ota-ddi-insecure-http` | Lab opt-in for an `http://` DDI base URL              | via `ota-ddi`           | All          | Leave out of release images.                               |
| `provisioning` | SoftAP captive-portal Wi-Fi and device credential provisioning | `provisioning`          | All          | Requires `wifi` feature; NVS credential store.             |
| `nvs-encryption` | ESP-IDF NVS encryption, `NvsProtection::HmacKey` (ADR 029) | `nvs-encryption`        | C3, C6, S3   | Experimental; unverified on hardware; image needs `sdkconfig.nvs-enc-hmac.defaults`. |

**Special notes:**

- Wi-Fi, MQTT and ESP-NOW offer async methods next to the blocking API (`WiFiManager::wait_connected`, `MqttHandle::receive`, `EspNowLink`); the firmware brings the executor (ADR 021).
- OTA and provisioning are blocking only.
- `mqtt` and `provisioning` implicitly depend on `wifi` for bootstrap (compile error if `wifi` is omitted).
- Dual SPI support via `esp-idf-hal` abstractions; no board-specific SPI routing code needed.
- `lora` needs exactly one `critical-section` provider, selected by the firmware: `esp-idf-hal`'s `critical-section` feature (a recursive FreeRTOS mutex) or `rustyfarian-esp-idf-power`'s `critical-section-impl` (interrupt masking).

## ⚠️ Required `sdkconfig.defaults` for SoftAP provisioning

**If you enable the `provisioning` feature, you must raise the ESP-IDF httpd header limit**, or the captive portal will not work.

OS captive-portal browsers send request headers larger than the ESP-IDF httpd default (512 B).
Without this setting, the provisioning portal's `GET /` is rejected with `431 Request Header Fields Too Large` and the sign-in page never renders (the device connects but no portal appears).
Add to your **workspace-root** `sdkconfig.defaults`:

```text
CONFIG_HTTPD_MAX_REQ_HDR_LEN=2048
```

`2048` matches this workspace's default and the esp-hal portal's request-size cap.
After editing `sdkconfig.defaults`, clean the `esp-idf-sys-*` build directory (or run `cargo clean`) so CMake reconfigures.

## Cargo.toml

Add to your `Cargo.toml`:

```toml
[dependencies]
rustyfarian-esp-idf-network = { version = "0.10", features = ["wifi", "mqtt"] }
```

## ESP-IDF v6.1 build setup

The crate builds against ESP-IDF v6.1; set it in the `[env]` of your `.cargo/config.toml`:

```toml
[env]
ESP_IDF_VERSION = "v6.1"
```

ESP-IDF v6 moved esp-mqtt into the managed component `espressif/mqtt`, which this crate declares in its `package.metadata.esp-idf-sys.extra_components`.
esp-idf-sys reads that entry only from the direct dependencies of the root crate.
A standalone firmware crate that depends on this crate directly needs nothing more.
In a workspace with a virtual root manifest there is no root crate, the component is skipped without an error, and the build fails with `cannot find mqtt in esp_idf_svc` inside this crate.
Name a workspace member that depends on this crate directly; add `CARGO_WORKSPACE_DIR` only if the target directory lies outside the workspace:

```toml
[env]
ESP_IDF_SYS_ROOT_CRATE = "my-firmware"
CARGO_WORKSPACE_DIR = { value = "", relative = true }
```

After changing these values, delete the `esp-idf-sys-*` build directories once so CMake reconfigures.

The build writes `components_<chip>.lock` to the workspace root.
Commit these files in a firmware repository, or the `^1.0.0` requirement on `espressif/mqtt` resolves to the newest 1.x on every clean build.

ESP-IDF v6.1 defaults to picolibc (`CONFIG_LIBC_PICOLIBC=y`).
Every firmware without `CONFIG_LIBC_NEWLIB=y` in its `sdkconfig.defaults` becomes a picolibc build, including one that sets no libc keys at all.
Re-check task stack sizes tuned under ESP-IDF v5.3.3, and note that newlib-only keys such as `CONFIG_NEWLIB_NANO_FORMAT` are silently ignored under picolibc.

## Example: Wi-Fi + MQTT

Register subscriptions on the builder; publish retained status from `on_connect` using its `client` argument.
Never call `MqttHandle` methods from any callback.
`QoS`, `MqttConfig` and `LwtConfig` come from `juggler` and are shared with the bare-metal tier; the raw `client` passed to `on_connect` is an `EspMqttClient`, so convert with `to_esp_qos`.

```rust
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsPartition, NvsProtection};
use rustyfarian_esp_idf_network::wifi::{WiFiManager, WiFiConfig};
use rustyfarian_esp_idf_network::mqtt::{to_esp_qos, MqttBuilder, MqttConfig, QoS};

let nvs = NvsPartition::open(NvsHardware::new(), NvsProtection::Plaintext)?;
let wifi_config = WiFiConfig::new("MyNetwork", "password123");
let wifi = WiFiManager::new(
    modem,
    sys_loop,
    nvs.esp_partition(),
    wifi_config,
    None::<&mut MyLed>
)?;

if let Some(ip) = wifi.get_ip(10000)? {
    println!("Connected: {}", ip);
}

let mqtt_config = MqttConfig::new("mqtt.example.com", 1883, "my-device");
let mqtt = MqttBuilder::new(mqtt_config)
    .subscribe("commands/#", QoS::AtMostOnce)
    .on_connect(|client, _clean_session| {
        client.enqueue("status", to_esp_qos(QoS::AtLeastOnce), true, b"online")?;
        Ok(())
    })
    .on_message(|topic, data| {
        println!("Message on {}: {:?}", topic, data);
    })
    .build(&wifi)?;

while !mqtt.is_connected() {
    std::thread::sleep(std::time::Duration::from_millis(100));
}
```

## HTTPS and `mqtts://`

The DDI transport (`ota-ddi`) and the MQTT client (`mqtt-tls`) verify their server against one CA certificate compiled into the image ([ADR 027](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/027-ddi-transport-scope.md), [ADR 028](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/028-esp-hal-ddi-tls-stack.md)).
Both check the server's host name and never fall back to plain `http://` or `mqtt://`; the DDI transport also requires TLS 1.2 or later.

mbedTLS ignores certificate dates unless the image enables them, and the option is off by default in ESP-IDF.
Add it to your workspace-root `sdkconfig.defaults`:

```text
CONFIG_MBEDTLS_HAVE_TIME_DATE=y
```

Without it, `MqttBuilder::build` refuses the trust anchor and the DDI transport refuses an `https://` base URL.

`TrustAnchor::from_pem` takes exactly one PEM `CERTIFICATE` block with a trailing NUL, so a bundle, a chain or a private key is refused.
The same anchor serves both clients: `MqttBuilder::with_trust_anchor` for the broker and `DdiTransportConfig::with_trust_anchor` for the DDI server.

```rust
use esp_idf_svc::sntp::EspSntp;
use rustyfarian_esp_idf_network::mqtt::{MqttBuilder, MqttConfig, TrustAnchor};

const CA_PEM: &str = concat!(include_str!("ca.pem"), "\0");

let anchor = TrustAnchor::from_pem(CA_PEM.as_bytes())?;
let sntp = EspSntp::new_default()?;

let mqtt = MqttBuilder::new(MqttConfig::new("broker.example.com", 8883, "my-device"))
    .with_trust_anchor(anchor)
    .build(&wifi)?;
```

Every TLS connect waits until the wall clock is set, so start SNTP after Wi-Fi and keep the `EspSntp` value alive.
An unset clock delays the connect; it never skips the certificate date check.
The examples `idf_c3_ddi_tls` and `idf_c6_ddi_tls` show the full DDI wiring with an `https://` base URL and the `mqtts://` nudge.

## Example: SX1262 LoRa with OTAA Join

```rust
use rustyfarian_esp_idf_network::lora::EspIdfLoraRadio;
use lorawan_device::nb::Device;

let spi = SpiDeviceDriver::new(spi_master, Some(cs_pin))?;
let radio = EspIdfLoraRadio::new(spi, (rst_pin, busy_pin, antenna_pin, dio1_pin))?;

let mut device = Device::new(config, (), EspRng);
let join_result = device.join(join_mode)?;

loop {
    match device.process_event(next_response) {
        Ok(Next::Send(TxConfig { .. })) => { /* send the packet */ }
        Ok(Next::Recv(RxConfig { .. })) => { /* set up RX window */ }
        Ok(Response::RxComplete(_)) => { /* join accepted or downlink rx'd */ }
        Err(_) => { /* handle error */ }
    }
}
```

## Example: ESP-NOW coordinator, peer and scouts

The ESP-IDF ESP-NOW examples talk to each other across two boards.
`idf_c3_espnow_coordinator` (ESP32-C3 Super Mini) and `idf_c6_espnow_coordinator` (ESP32-C6 DevKit, no status LED) are associated stations with ESP-NOW alongside; both run the shared echo app in `examples-shared/espnow_echo_app.rs`, which answers scan probes with the current channel and echoes every other frame.
`idf_c3_espnow_peer` (ESP32-C3 Super Mini) owns its radio as a hidden SoftAP (`EspIdfEspNow::init_with_radio`) and runs the shared peer app in `examples-shared/espnow_peer_app.rs` on a `PeerSession` (`espnow::{PeerSession, PeerLinkConfig, EmbassyClock}`), the twin of `hal_c3_espnow_peer`: the session scans for the coordinator and rescans after 20 consecutive unacknowledged sends, and the app sends an 8-byte frame every 100 ms and logs its counters every 10 s.
`idf_c3_espnow_scout` (SoftAP channel lock), `idf_c3_espnow_scout_promisc` (STA plus promiscuous bracket) and `idf_c3_espnow_sta_scout` are demos of the blocking API (`scan_for_peer_blocking`, `send_and_wait`): they scan for the coordinator and send a frame every second.

```bash
WIFI_SSID="MyNetwork" WIFI_PASS="secret" just build-example idf_c6_espnow_coordinator
ESPNOW_PEER_MAC="aa:bb:cc:dd:ee:ff" just build-example idf_c3_espnow_peer
COORDINATOR_MAC="aa:bb:cc:dd:ee:ff" just build-example idf_c3_espnow_scout
```

The coordinator prints its station MAC at boot (`Coordinator STA MAC: …`); pass it to the peer as `ESPNOW_PEER_MAC` (it also accepts `COORDINATOR_MAC`) and to the scouts as `COORDINATOR_MAC`.
The coordinator and peer examples are excluded from the published crate because they include a file outside the package.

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

## Integration with juggler

This crate re-exports all domain modules from `juggler`, so you can import validation logic and types directly:

```rust
use rustyfarian_esp_idf_network::wifi::WiFiConfig;
use rustyfarian_esp_idf_network::mqtt::MqttConnectionState;
```

## Resources

- [Workspace repository](https://github.com/datenkollektiv/rustyfarian-network)
- [ADR 016: Crate Consolidation for Publishing](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/adr/016-crate-consolidation-for-publishing.md)
- [Feature doc: 3-Crate Consolidation v1](https://github.com/datenkollektiv/rustyfarian-network/blob/main/docs/features/archive/crate-consolidation-3-crates-v1.md)

## License

MIT or Apache-2.0
