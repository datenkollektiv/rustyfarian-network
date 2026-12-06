//! The esp-hal half of the cross-tier check of the NVS stores on the ESP32-C6 (ADR 029), bench only.
//!
//! It reads and writes the OTA record store (namespace `ota`) and the provisioning store (namespace `rf_prov`) of the `nvs` partition, between two jobs of the ESP-IDF twin on the same board, and restores the board's values at the end.
//! The job order and the shared body: `examples-shared/nvs_store_app.rs`; this tier's glue: `examples/common/nvs_store.rs`.
//! Every line of interest starts with `NVSSTORE`; the verdict line repeats every 5 s.

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use rustyfarian_esp_hal_network::nvs::NvsProtection;

#[path = "common/nvs_store.rs"]
mod nvs_store;
#[path = "../../../examples-shared/nvs_store_app.rs"]
mod nvs_store_app;

esp_bootloader_esp_idf::esp_app_desc!();

#[esp_rtos::main]
async fn main(_spawner: Spawner) {
    esp_println::logger::init_logger(log::LevelFilter::Info);
    log::info!("[app] start {} (esp-hal)", env!("CARGO_CRATE_NAME"));

    let peripherals = esp_hal::init(esp_hal::Config::default());
    // `esp-nvs` keeps its page index on the heap: set it up before the open.
    esp_alloc::heap_allocator!(size: 72 * 1024);
    let timg0 = TimerGroup::new(peripherals.TIMG0);
    esp_rtos::start(timg0.timer0, peripherals.FROM_CPU_INTR0);

    nvs_store::run(peripherals.FLASH, NvsProtection::Plaintext).await
}
