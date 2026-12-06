//! The esp-hal half of the cross-tier check of the encrypted NVS stores on the ESP32-S3 (ADR 029), bench only.
//!
//! The same job as `hal_esp32s3_nvs_store`, on the test partition `nvs_enc` with the throwaway bench key (`NvsProtection::BenchKey`, feature `nvs-encryption-bench-key`, key from `NVS_BENCH_KEY` at build time).
//! The image carries its own partition table (`partitions.nvs-enc-bench.csv`, chosen by `scripts/flash.sh`); the default `nvs` is never encrypted.
//! Built with `NVS_STORE_EXPECT=refused` and a second key it is the refusal job: the open must refuse and change neither partition.
//! Job order and the shared body: `examples-shared/nvs_store_app.rs`.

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

    nvs_store::run(peripherals.FLASH, NvsProtection::BenchKey).await
}
