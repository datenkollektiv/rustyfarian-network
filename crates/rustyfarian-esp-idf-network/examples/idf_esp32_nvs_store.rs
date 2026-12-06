//! The ESP-IDF half of the cross-tier check of the NVS stores on the classic ESP32 (ADR 029), bench only.
//!
//! It reads and writes the OTA record store (namespace `ota`) and the provisioning store (namespace `rf_prov`) of the `nvs` partition, around a job of the esp-hal twin on the same board, and restores the board's values at the end.
//! The job order and the shared body: `examples-shared/nvs_store_app.rs`; this tier's glue: `examples/common/nvs_store.rs`.
//! Every line of interest starts with `NVSSTORE`; the verdict line repeats every 5 s.

use rustyfarian_esp_idf_network::nvs::NvsProtection;

#[path = "common/nvs_store.rs"]
mod nvs_store;
#[path = "../../../examples-shared/nvs_store_app.rs"]
mod nvs_store_app;

fn main() {
    esp_idf_svc::sys::link_patches();
    esp_idf_svc::log::EspLogger::initialize_default();
    log::info!("[app] start {} (esp-idf)", env!("CARGO_CRATE_NAME"));
    nvs_store::run(NvsProtection::Plaintext)
}
