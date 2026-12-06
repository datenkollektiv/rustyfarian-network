//! The ESP-IDF half of the cross-tier check of the encrypted NVS stores on the ESP32-S3 (ADR 029), bench only.
//!
//! The same job as `idf_esp32s3_nvs_store`, on the test partition `nvs_enc` with the throwaway bench key (`NvsProtection::BenchKey`, feature `nvs-encryption-bench-key`, key from `NVS_BENCH_KEY` at build time), mounted by ESP-IDF's own NVS encryption.
//! The image carries its own partition table (`partitions.nvs-enc-bench.csv`, chosen by `scripts/flash.sh`); the default `nvs` is never encrypted.
//! The build-time switches of the first job and of the refusal jobs are in `examples/common/nvs_store.rs`; the job order in `bench/<board>/nvs-store-enc.toml`.

use rustyfarian_esp_idf_network::nvs::NvsProtection;

#[path = "common/nvs_store.rs"]
mod nvs_store;
#[path = "../../../examples-shared/nvs_store_app.rs"]
mod nvs_store_app;

fn main() {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));
    nvs_store::run(NvsProtection::BenchKey)
}
