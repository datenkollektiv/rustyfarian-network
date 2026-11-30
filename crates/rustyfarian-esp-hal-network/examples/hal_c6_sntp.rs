//! Smoke image of the SNTP wall clock on the ESP32-C6-DevKitC-1: Wi-Fi up, one query of an NTP server, `tls::set_wall_clock`, then a heartbeat.
//!
//! The helper is `examples/common/sntp.rs`, the body `examples/common/sntp_app.rs`; this file only sizes the heap and starts the scheduler.
//! It logs `[sntp] wall clock set to <secs> (<civil time>) from <server>`, or the failure of every attempt followed by `[sntp] wall clock not set from <server>: <reason>`.
//! `hal_c3_sntp` and `hal_esp32s3_sntp` run the same body on the other boards.
//! The `hal_*_ddi_tls` images call the same helper (`sntp::set_clock_and_keep_syncing`) before the first `https://` connect.
//!
//! # Environment variables (set at compile time)
//!
//! | Variable | Default | Description |
//! |---|---|---|
//! | `WIFI_SSID` | (required) | Wi-Fi network name |
//! | `WIFI_PASS` | `""` | Wi-Fi password |
//! | `NTP_SERVER` | `pool.ntp.org` | NTP server as `host` or `host:port` (port 123 by default); an IPv4 literal or a DNS name, no IPv6; an invalid value refuses the start |
//!
//! A missing or invalid value refuses the start with one `[app] refusing to start` line, and the device stays idle.
//! `just` loads the dotenv file automatically (`set dotenv-load`); a shell export takes precedence over it, so keep each key in one place.
//!
//! # Build
//!
//! ```sh
//! just build-example hal_c6_sntp
//! ```

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;

#[path = "common/env.rs"]
mod env;
#[path = "common/sntp.rs"]
mod sntp;
#[path = "common/sntp_app.rs"]
mod sntp_app;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());

    // The two heap regions of `hal_c6_tls_acceptance`, so the image sizes like the ones that call the helper.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 68 * 1024);

    // The firmware owns the scheduler (ADR 021): started before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    sntp_app::run(spawner, peripherals.WIFI).await
}
