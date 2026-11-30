//! Bench image of the esp-hal `mqtts://` hardware acceptance on the ESP32-C6-DevKitC-1 (ADR 028, D8): the session verified against one compiled-in CA, gated on the wall clock.
//!
//! The twin of `hal_c3_mqtts_acceptance`, whose module docs hold the lab setup and the environment table; this file only sizes the heap and starts the scheduler.
//! The checks are `examples/common/mqtts_acceptance.rs`; the `[accept]` lines are the same as those of its ESP-IDF twin `idf_c6_mqtts_acceptance`.
//! It is a bench image only, never a release image.
//!
//! # Build
//!
//! ```sh
//! DDI_WALL_CLOCK_SECS=$(date +%s) just build-example hal_c6_mqtts_acceptance
//! DDI_WALL_CLOCK_SECS=$(date +%s) MQTTS_ACCEPT_REFUSAL=1 MQTTS_PORT=8449 just build-example hal_c6_mqtts_acceptance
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

    // The two heap regions of `hal_c6_tls_acceptance`: reclaimed IRAM for the Wi-Fi DMA buffers,
    // DRAM for the rest, with 32 KiB of it for one TLS session.
    esp_alloc::heap_allocator!(#[esp_hal::ram(reclaimed)] size: 64 * 1024);
    esp_alloc::heap_allocator!(size: 68 * 1024);

    // The firmware owns the scheduler (ADR 021): started before Wi-Fi.
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    mqtts_acceptance::run(spawner, peripherals.WIFI).await
}
