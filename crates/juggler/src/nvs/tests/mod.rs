//! Host tests of the NVS module, run by `just test-nvs`; the known-answer check against the ESP-IDF generator runs by `just nvs-kat`.

mod guard;
#[cfg(feature = "nvs-encryption")]
mod kat;
#[cfg(feature = "nvs-encryption")]
mod keys;
#[cfg(feature = "nvs-encryption")]
mod layer_nvs;
mod legacy;
mod premount;
mod probe;
mod support;
