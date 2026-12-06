//! The ESP-IDF half of the encrypted NVS store check on the classic ESP32 (ADR 029), bench only: the refusal of NVS encryption.
//!
//! The classic ESP32 has no HMAC peripheral, so `NvsPartition::open` with `NvsProtection::HmacKey` must be refused with `Unsupported::NoHmacPeripheral` before anything is read or written.
//! Built with the `nvs-encryption` feature and `NVS_STORE_EXPECT=refused-unsupported`; any other build of it refuses to run, and no eFuse is ever read.
//! It hashes `nvs` (and `nvs_enc` of its table, `partitions.nvs-enc-bench.csv`, chosen by `scripts/flash.sh`) before and after the open; the job order is in `bench/esp32/nvs-store-enc.toml`.

use rustyfarian_esp_idf_network::nvs::{HmacKeyId, NvsProtection};

#[path = "common/nvs_store.rs"]
mod nvs_store;
#[path = "../../../examples-shared/nvs_store_app.rs"]
mod nvs_store_app;

fn main() {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));
    let block = HmacKeyId::new(0).expect("key block 0 exists");
    nvs_store::run(NvsProtection::HmacKey(block))
}
