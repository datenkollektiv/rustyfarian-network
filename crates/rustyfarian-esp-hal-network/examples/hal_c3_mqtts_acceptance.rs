//! Bench image of the esp-hal `mqtts://` hardware acceptance on the ESP32-C3 Super Mini (ADR 028, D8): the session verified against one compiled-in CA, gated on the wall clock.
//!
//! The checks are `examples/common/mqtts_acceptance.rs` (the list is in its module docs); this file only sizes the heap and starts the scheduler.
//! It logs one `[accept] <check>: PASS|FAIL|SKIP` line per check and one `[accept] MQTT TLS acceptance: PASS|FAIL|INCOMPLETE` summary, the same lines as its ESP-IDF twin `idf_c3_mqtts_acceptance`.
//! `hal_c6_mqtts_acceptance` and `hal_esp32s3_mqtts_acceptance` run the same checks on the other bench boards.
//!
//! # Bench only
//!
//! It is never a release image: the wall clock comes from `DDI_WALL_CLOCK_SECS`, a value fixed when the image is built, because this tier has no SNTP yet.
//!
//! # Lab setup
//!
//! ```sh
//! just ddi-lab-ca <dns-name> <ipv4>
//! LOCAL_MQTT_TLS=1 just mosquitto restart
//! ```
//!
//! The broker then serves the `valid-ip` leaf on 8448 and the `wrong-ca` leaf on 8449, next to the plain listener on 1883.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `MQTT_HOST` | (required) | IPv4 literal of the broker, the address the `valid-ip` leaf names |
//! | `MQTTS_PORT` | `8448` | TLS port of the broker, `8449` for refusal mode; an invalid value refuses the start |
//! | `DDI_CA_CERT` | (required) | PEM file of the lab CA (`tmp/ddi-lab-ca/ca.pem`), compiled in as the trust anchor; an absolute path, or one relative to the workspace root |
//! | `DDI_WALL_CLOCK_SECS` | (required) | Unix time in seconds, inside the lab leaves' windows; build with `DDI_WALL_CLOCK_SECS=$(date +%s)` |
//! | `MQTTS_ACCEPT_REFUSAL` | unset | `1` runs refusal mode (the `wrong-ca` listener) instead of the acceptance checks; any other value refuses the start |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device stays idle.
//! `MQTT_PORT`, `MQTT_CLIENT_ID`, `MQTT_USER` and `MQTT_PASS` are ignored: the broker is anonymous and the client id is derived from the MAC.
//! `just` loads `.env` automatically (`set dotenv-load`); a shell export takes precedence over `.env`, so keep each key in one place.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example hal_c3_mqtts_acceptance
//! DDI_WALL_CLOCK_SECS=$(date +%s) MQTTS_ACCEPT_REFUSAL=1 MQTTS_PORT=8449 just build-example hal_c3_mqtts_acceptance
//! ```

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;

#[path = "common/env.rs"]
mod env;
#[path = "common/mqtts_acceptance.rs"]
mod mqtts_acceptance;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // The heap of `hal_c3_tls_acceptance`: 72 KiB plus 32 KiB for one TLS session.
    esp_alloc::heap_allocator!(size: 104 * 1024);

    // The firmware owns the scheduler (ADR 021): started before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    mqtts_acceptance::run(spawner, peripherals.WIFI).await
}
