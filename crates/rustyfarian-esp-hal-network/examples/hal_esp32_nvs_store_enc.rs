//! The esp-hal half of the encrypted NVS store check on the classic ESP32 (ADR 029), bench only: the refusal of NVS encryption.
//!
//! The classic ESP32 has no HMAC peripheral, so `NvsPartition::open` with `NvsProtection::HmacKey` must be refused with `Unsupported::NoHmacPeripheral` before anything is read or written.
//! Built with the `nvs-encryption` feature and `NVS_STORE_EXPECT=refused-unsupported`; any other build of it refuses to run, and no eFuse is ever read.
//! It hashes the regions at `0x9000` (`nvs`) and `0x12000` (`nvs_enc` of its table, `partitions.nvs-enc-bench.csv`, chosen by `scripts/flash.sh`) before and after the open; the job order is in `bench/esp32/nvs-store-enc.toml`.

#![no_std]
#![no_main]

extern crate alloc;

use embassy_executor::Spawner;
use esp_backtrace as _;
use esp_hal::timer::timg::TimerGroup;
use rustyfarian_esp_hal_network::nvs::{HmacKeyId, NvsProtection};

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

    let block = HmacKeyId::new(0).expect("key block 0 exists");
    nvs_store::run(peripherals.FLASH, NvsProtection::HmacKey(block)).await
}
