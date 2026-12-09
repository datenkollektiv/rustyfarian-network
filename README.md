# Rustyfarian Network

<p align="center">
  <img
    src="docs/steampunk-meets-future-in-network-lab.png"
    alt="juggler — networking &amp; messaging. A steampunk fairground (no_std / esp-hal) and a
    futuristic network-operations dashboard (std / esp-idf), with the rustyfarian juggler mascot
    juggling TCP, UDP, MQTT, and WiFi between two ESP32-C6 boards. One chip. Two universes."
    width="720">
</p>

[![CI](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/rust.yml/badge.svg)](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/rust.yml)
[![License](https://img.shields.io/badge/license-MIT%2FApache--2.0-blue.svg)](#license)
[![Rust](https://img.shields.io/badge/rust-1.95%2B-orange.svg)](https://www.rust-lang.org)
[![cargo fmt](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/fmt.yml/badge.svg)](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/fmt.yml)
[![cargo clippy](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/clippy.yml/badge.svg)](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/clippy.yml)
[![cargo audit](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/audit.yml/badge.svg)](https://github.com/datenkollektiv/rustyfarian-network/actions/workflows/audit.yml)

Wi-Fi, MQTT, LoRa, ESP-NOW, and OTA support libraries for ESP32 projects.

> **Note:** Large parts of this library (and its documentation) were developed with the assistance of AI tools.
> All generated code has been reviewed and curated by the maintainer.

## Vision

> Any ESP32-IDF project can add Wi-Fi and MQTT in minutes, with confidence.

**We are building this for:** ESP32-IDF Rust firmware developers — internal projects first, clean enough for anyone to adopt.

**Long-term goals:**
- Reliable, thin hardware wrappers that stay focused on connectivity — nothing more
- A platform-independent layer (`juggler`) with per-domain features, unit-tested on the host — all tiers consolidated and feature-gated (Phases 1–3 complete)
- Minimal friction: a few lines of `Cargo.toml` and no surprises

**Out of scope:** General-purpose application-layer clients (HTTP, CoAP, WebSocket) and BLE provisioning flows.

- The DDI OTA client (`ota-ddi`, both tiers) carries a credential-bound transport that speaks only the DDI endpoints of one configured server ([ADR 027](docs/adr/027-ddi-transport-scope.md)).
- The DDI OTA client is not published as a reusable HTTP API.
- HTTPS with one compiled-in trust anchor is its default transport: both tiers serve it, the esp-hal tier over Mbed TLS ([ADR 028](docs/adr/028-esp-hal-ddi-tls-stack.md)).
- Plain `http://` exists only behind the `ota-ddi-insecure-http` lab feature.
- SoftAP captive-portal provisioning ships with two `SchemaProfile`s — `LorawanFieldDevice` and `WifiMqttDevice`.
- The two `SchemaProfile`s are specified under [ADR 013](docs/adr/013-softap-provisioning-acceptance.md) (acceptance, 2026-06-11) and [ADR 014](docs/adr/014-wifi-mqtt-provisioning-profile.md) (Wi-Fi + MQTT generalisation, 2026-06-12).
- The captive-portal HTTP server follows the same internal-transport pattern as the OTA client.

*Full vision, success signals, and open questions: [VISION.md](./VISION.md)*

## Rustyfarian Philosophy

This library embodies the principle of **extracting testable pure logic from hardware-specific code** —
a pattern common in application development but rare in embedded Rust.

- Pure logic belongs in `juggler` — a consolidated, feature-gated, platform-independent crate with no ESP-IDF or hardware dependency
- Examples: SSID and password validation, connection timeout arithmetic, backoff calculations, MQTT state machines
- If you can unit-test it without hardware, it should be in `juggler` (feature-gated by domain: `wifi`, `mqtt`, `lora`, etc.)
- The ESP-IDF and esp-hal wrappers are thin layers that delegate logic downward and handle the hardware lifecycle

`juggler` can be fully unit-tested on your laptop without an ESP32 or ESP toolchain (via `just test`).

## Rustyfarian Family

`rustyfarian-network` is one repo in the **rustyfarian** family — composable embedded-Rust libraries for battery-powered ESP32 field deployments (e.g. remote beehive monitoring over LoRaWAN).

```mermaid
graph TD
    app["rustyfarian-rgb-clock<br/>reference application"]
    net["rustyfarian-network<br/>Wi-Fi · MQTT · LoRa · ESP-NOW · OTA<br/>(this repo)"]
    leds["rustyfarian-ws2812<br/>WS2812 / NeoPixel effects"]
    pwr["rustyfarian-power<br/>battery · deep sleep · rail gating"]
    periph["rustyfarian-peripherals<br/>pins · debounce · encoders · buttons · tones"]
    app --> leds
    app --> net
    app -.-> pwr
    app -.-> periph
    net --> leds
    net -.->|PowerRailGate| pwr
```

Solid edge: depends on it today.
Dotted edge: a natural fit, not adopted yet.

| Repo                                                                             | Role                                                    |
|:---------------------------------------------------------------------------------|:--------------------------------------------------------|
| [rustyfarian-ws2812](https://github.com/datenkollektiv/rustyfarian-ws2812)       | WS2812 / NeoPixel LED effects and drivers               |
| **rustyfarian-network** (this repo)                                              | Wi-Fi, MQTT, LoRa, ESP-NOW, OTA                         |
| [rustyfarian-peripherals][repo-peripherals] | Pins, debounce, encoders, buttons, tones            |
| [rustyfarian-power](https://github.com/datenkollektiv/rustyfarian-power)         | Battery monitoring, deep sleep, power rail gating       |
| [rustyfarian-rgb-clock](https://github.com/datenkollektiv/rustyfarian-rgb-clock) | Reference application tying the libraries together      |

## Crates

**Three publishable crates — one per HAL tier, all with feature-gated domain selection:**

| Crate                                                               | Tier               | Description                                                                  | crates.io                              | Docs                                 |
|:--------------------------------------------------------------------|:-------------------|:-----------------------------------------------------------------------------|:---------------------------------------|:-------------------------------------|
| [`juggler`](crates/juggler)                                         | Pure (no_std)      | Platform-independent types, validation, state machines — fully host-testable | [![crates.io][cio-juggler]][cl-juggler] | [![docs.rs][dr-juggler]][dl-juggler] |
| [`rustyfarian-esp-idf-network`](crates/rustyfarian-esp-idf-network) | ESP-IDF (std)      | ESP-IDF drivers with blocking APIs and LED status feedback                   | [![crates.io][cio-idf]][cl-idf]        | [![readme][dr-idf]][rl-idf]          |
| [`rustyfarian-esp-hal-network`](crates/rustyfarian-esp-hal-network) | Bare-metal (async) | Bare-metal `esp-hal` drivers with async/await via `embassy`                  | [![crates.io][cio-hal]][cl-hal]        | [![docs.rs][dr-hal]][dl-hal]         |

[cio-juggler]: https://img.shields.io/crates/v/juggler.svg
[cl-juggler]: https://crates.io/crates/juggler
[dr-juggler]: https://img.shields.io/docsrs/juggler
[dl-juggler]: https://docs.rs/juggler
[cio-idf]: https://img.shields.io/crates/v/rustyfarian-esp-idf-network.svg
[cl-idf]: https://crates.io/crates/rustyfarian-esp-idf-network
[dr-idf]: https://img.shields.io/badge/docs-readme-blue
[rl-idf]: crates/rustyfarian-esp-idf-network/README.md
[cio-hal]: https://img.shields.io/crates/v/rustyfarian-esp-hal-network.svg
[cl-hal]: https://crates.io/crates/rustyfarian-esp-hal-network
[dr-hal]: https://img.shields.io/docsrs/rustyfarian-esp-hal-network
[dl-hal]: https://docs.rs/rustyfarian-esp-hal-network
[repo-peripherals]: https://github.com/datenkollektiv/rustyfarian-peripherals

The following diagram shows the dependency hierarchy across tiers and which domains each provides:

```mermaid
graph TB
    app["ESP32 firmware application"]

    juggler["juggler (Pure tier)<br/>wifi, mqtt, lora, espnow, ota, provisioning<br/>(no_std, host-testable)"]

    idfnet["rustyfarian-esp-idf-network (ESP-IDF tier)<br/>wifi, mqtt, lora, espnow, ota, provisioning<br/>(std, FreeRTOS)"]

    halnet["rustyfarian-esp-hal-network (Bare-metal tier)<br/>wifi, mqtt, lora, espnow, ota, provisioning<br/>(no_std, async+embassy)"]

    espidf["esp-idf-svc<br/>esp-idf-hal"]

    halupstream["esp-hal, esp-radio, esp-rtos<br/>embassy-net, embassy-executor, embassy-time"]

    app -->|"std, blocking"| idfnet
    app -->|"no_std, async"| halnet
    app -->|"pure logic"| juggler

    idfnet --> juggler
    idfnet --> espidf

    halnet --> juggler
    halnet --> halupstream

    classDef pureStyle fill:#e8f4f8,stroke:#0066cc,stroke-width:2px,color:#000
    classDef idfStyle fill:#fff0e6,stroke:#ff9900,stroke-width:2px,color:#000
    classDef halStyle fill:#e6ffe6,stroke:#00cc00,stroke-width:2px,color:#000
    classDef upstreamStyle fill:#f9f9f9,stroke:#999,stroke-width:1px,color:#333

    class juggler pureStyle
    class idfnet idfStyle
    class halnet halStyle
    class espidf,halupstream upstreamStyle
```

> Domain features (`wifi`, `mqtt`, `lora`, `espnow`, `ota`, `provisioning`) and chip features (`esp32c3`/`c6`/`s3`/`esp32`) are selected per dependency; `default = []`.
> `rustyfarian-esp-idf-network` links to its crate README rather than docs.rs — `esp-idf-sys` cannot build in the docs.rs sandbox.

**See each crate's README for complete feature tables and usage examples.**
**For migration from the old per-domain crates, see the [Migration Guide](docs/features/archive/crate-consolidation-3-crates-v1.md#migration-guide--old-paths-to-new-paths).**

## Usage

Choose one of the three crates based on your target platform and add it with the domains you need:

**ESP-IDF (std, FreeRTOS):**

```toml
[dependencies]
rustyfarian-esp-idf-network = { version = "0.10", features = ["wifi", "mqtt"] }
```

**Bare-metal (no_std, async with esp-hal):**

```toml
[dependencies]
rustyfarian-esp-hal-network = { version = "0.10", features = ["wifi", "esp32c6", "embassy", "rt"] }
```

**Pure logic only (host-testable):**

```toml
[dependencies]
juggler = { version = "0.10", features = ["wifi", "mqtt"] }
```

## Example

```rust
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsPartition, NvsProtection};
use rustyfarian_esp_idf_network::wifi::{WiFiManager, WiFiConfig};
use rustyfarian_esp_idf_network::mqtt::{MqttBuilder, MqttConfig, QoS};

let nvs = NvsPartition::open(NvsHardware::new(), NvsProtection::Plaintext)?;
let wifi_config = WiFiConfig::new("MyNetwork", "password123");
let wifi = WiFiManager::new(modem, sys_loop, nvs.esp_partition(), wifi_config, None::<&mut MyLed>)?;

if let Some(ip) = wifi.get_ip(10000)? {
    println!("Connected with IP: {}", ip);
}

let mqtt_config = MqttConfig::new("192.168.1.100", 1883, "my-device");
let mqtt = MqttBuilder::new(mqtt_config)
    .subscribe("commands", QoS::AtMostOnce)
    .on_message(|topic, data| {
        println!("Received on {}: {:?}", topic, data);
    })
    .build(&wifi)?;

mqtt.enqueue("status", b"online", QoS::AtMostOnce, false)?;
```

### LWT and Retained Messages

The retained-status idiom publishes `"online"` from `on_connect` using its `client` argument when the connection is first established.
The LWT automatically sends `"offline"` if the TCP connection drops.

```rust
use rustyfarian_esp_idf_network::mqtt::{to_esp_qos, LwtConfig, MqttBuilder, MqttConfig, QoS};

let lwt = LwtConfig::new("device/status", b"offline", QoS::AtLeastOnce, true);
let mqtt_config = MqttConfig::new("192.168.1.100", 1883, "my-device")
    .with_lwt(lwt);

let mqtt = MqttBuilder::new(mqtt_config)
    .subscribe("commands", QoS::AtMostOnce)
    .on_connect(|client, _clean_session| {
        client.enqueue("device/status", to_esp_qos(QoS::AtLeastOnce), true, b"online")?;
        Ok(())
    })
    .on_message(|topic, data| {
        println!("Received on {}: {:?}", topic, data);
    })
    .build(&wifi)?;
```

## LED Status Feedback

The Wi-Fi manager supports optional LED status feedback during connection.
For boards with a simple on/off LED (not RGB), use `SimpleLed`:

```rust
use rustyfarian_esp_idf_network::wifi::{WiFiManager, WiFiConfig};
use pennant::SimpleLed;
use esp_idf_hal::gpio::PinDriver;

let pin = PinDriver::output(peripherals.pins.gpio8)?;
let mut led = SimpleLed::new(pin);

let wifi_config = WiFiConfig::new("MyNetwork", "password123");
let wifi = WiFiManager::new(modem, sys_loop, nvs.esp_partition(), wifi_config, Some(&mut led))?;
```

For RGB LEDs, implement the `StatusLed` trait from `pennant`.

## Hardware Examples

Each crate includes runnable examples for specific ESP32 targets.
List all examples with `just` and build one with:

```bash
just build-example idf_c3_connect
```

To flash to a connected board:

```bash
just flash idf_c3_connect
```

See `crates/*/examples/` for the full set, including Wi-Fi, MQTT, and LoRaWAN OTAA join demos.

Bare-metal ESP-NOW (feature `espnow`, ESP32-C3 and ESP32-C6) has two examples that talk to each other.
The C6 coordinator is an associated station with ESP-NOW alongside, and it echoes frames.
The C3 peer uses an owned radio and runs the shared peer app on a `PeerSession`, which scans for the coordinator, sends a frame every 100 ms and rescans after 20 unacknowledged sends; `idf_c3_espnow_peer` is its ESP-IDF twin.

```bash
just build-example hal_c6_espnow_sta_coordinator
ESPNOW_PEER_MAC="aa:bb:cc:dd:ee:ff" just build-example hal_c3_espnow_peer
```

The coordinator prints its station MAC at boot; pass it to the peer as `ESPNOW_PEER_MAC`.
The Wi-Fi credentials of the coordinator are compile-time only (`WIFI_SSID`, `WIFI_PASS`) and are never logged.

## Development Setup

After cloning, run the one-time setup before building or running examples:

```bash
just setup esp
```

The committed `.cargo/config.toml` pins ESP-IDF v6.1 and configures the linker and target-specific flags for every ESP-IDF and bare-metal target.
Cargo never reads it when this workspace is a dependency, so it does not affect consumers.
Override a value locally with an environment variable (`MCU=esp32c3`) or a `--config <file>` overlay instead of editing it.

### Build target isolation (optional RAM disk)

Bare-metal (`esp-hal`) and ESP-IDF (`std`) builds use separate target directories —
`target/hal` and `target/idf` — because their artefacts are incompatible and a shared
`target/` forces a full rebuild on every switch between the two.
Host and IDE builds use `target/ide`.
This isolation is always active and needs no setup.

On macOS you can optionally back the embedded target directories with a RAM disk for
faster, SSD-sparing builds:

```bash
just doctor           # show RAM disk status, resolved target dirs, sccache, and MQTT broker reachability (.env)
just ramdisk attach   # create and mount the RAM disk (idempotent, 6 GB default)
just ramdisk detach   # eject the RAM disk
```

When the RAM disk is detached, builds fall back to `target/hal` / `target/idf` on disk —
isolation is preserved, builds are just slower.

## License

Licensed under either of

- [Apache License, Version 2.0](LICENSE-APACHE)
- [MIT License](LICENSE-MIT)

at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in the work by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
