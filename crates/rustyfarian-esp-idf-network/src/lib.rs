//! ESP-IDF (std) network drivers for ESP32.
//!
//! This crate consolidates six ESP-IDF networking domains into one, each
//! gated behind a Cargo feature:
//!
//! | Feature | Domain |
//! |:--------|:-------|
//! | `wifi` | Wi-Fi STA connection manager + SoftAP lifecycle manager |
//! | `mqtt` | MQTT builder + handle, auto-reconnecting background event loop |
//! | `lora` | SX1262 radio driver + LoRaWAN Class A adapter for lorawan-device 0.12 |
//! | `espnow` | ESP-NOW peer-to-peer driver with channel scanning |
//! | `ota` | OTA boot-slot control (mark valid, roll back), NVS record store |
//! | `ota-ddi` | credential-bound DDI transport and polling runtime (ADR 027) |
//! | `provisioning` | SoftAP captive-portal provisioning (requires `wifi`) |
//! | `nvs-encryption` | ESP-IDF NVS encryption with the HMAC eFuse key scheme, behind the NVS guard (experimental, unverified on hardware) |
//!
//! Enable only the features you need; `default = []` so no domain code is
//! compiled unless explicitly opted in.
//! The NVS partition handle ([`nvs::NvsPartition`]) is always compiled: every store and radio manager takes it, or ESP-IDF's handle from it.
//!
//! ## Cargo features
//!
//! ### Domain features (opt-in)
//!
//! - **`wifi`** — Wi-Fi connection manager and SoftAP lifecycle handler via `esp-idf-svc`.
//!   Provides [`wifi::WiFiManager`] for STA mode and [`wifi::SoftApManager`] for AP mode.
//!
//! - **`mqtt`** — Auto-reconnecting MQTT client with builder API and background event loop.
//!   Provides [`mqtt::MqttBuilder`] and [`mqtt::MqttHandle`]. **This feature compiles
//!   without `wifi`** — the MQTT client is transport-agnostic at the type level.
//!   (Note: bundled examples additionally depend on `wifi` because they must bring up
//!   Wi-Fi before connecting to MQTT; see [`[[example]]` `required-features`](https://docs.rs/cargo/1.0.0/cargo/reference/manifest.html#example)
//!   entries in `Cargo.toml`). You may depend on `features = ["mqtt"]` alone if you
//!   provide your own transport layer.
//!
//! - **`mqtt-tls`** — `mqtts://` for the MQTT client, implies `mqtt` (experimental).
//!   `mqtt::MqttBuilder::with_trust_anchor` takes the one compiled-in CA (`mqtt::TrustAnchor`, the type the DDI transport takes);
//!   the session is then `mqtts://` only, verifies the broker's host name and waits for the wall clock before every connect.
//!   The image must be built with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, or `build` refuses the anchor.
//!
//! - **`lora`** — SX1262 radio driver and LoRaWAN Class A adapter. Implements
//!   [`lora::sx1262_driver::EspIdfLoraRadio`] for use with `lorawan-device 0.12`.
//!   Provides full initialization, RX/TX, and LoRaWAN protocol bindings.
//!   The firmware must enable exactly one `critical-section` provider — `esp-idf-hal`'s
//!   `critical-section` feature or `rustyfarian-esp-idf-power`'s `critical-section-impl`;
//!   this feature selects none.
//!
//! - **`espnow`** — ESP-NOW peer driver with automatic channel scanning. Provides
//!   [`espnow::EspIdfEspNow`] for point-to-point frame exchange.
//!
//! - **`ota`** — OTA boot-slot control. Provides [`ota::OtaSession`] (mark valid, roll back),
//!   the NVS record store ([`ota::EspNvsKv`]) and the update decisions.
//!   Downloads need `ota-ddi`.
//!
//! - **`ota-ddi`** — the credential-bound DDI transport and the DDI OTA runtime (ADR 027, experimental), implies `ota`.
//!   Provides `ota::ddi::DdiTransport` (one blocking method per DDI endpoint), `ota::ddi::DdiRuntime` and `ota::ddi::DdiHandle` (the `ota-worker` thread and the health hook) and `ota::ddi::DdiNudge` (the MQTT nudge hook; the `mqtt` feature is not required).
//!   HTTPS is the default transport: an `https://` base URL is verified against one compiled-in trust anchor (`ota::ddi::TrustAnchor`), with host name verification, TLS 1.2 or later and a wall-clock gate before every connect.
//!   The image must be built with `CONFIG_MBEDTLS_HAVE_TIME_DATE=y`, or `https://` is refused.
//!
//! - **`ota-ddi-insecure-http`** — lab opt-in for an `http://` DDI base URL, implies `ota-ddi`; release images leave it out.
//!   An `https://` base URL never falls back to plain HTTP, with or without it.
//!
//! - **`provisioning`** — SoftAP captive-portal provisioning for Wi-Fi and
//!   LoRaWAN credentials. Requires `wifi` feature (SoftAP setup). Provides
//!   [`provisioning::ProvisioningBuilder`] and [`provisioning::ProvisioningSession`].
//!
//! - **`nvs-encryption`** — [`nvs::NvsProtection::HmacKey`]: ESP-IDF's NVS encryption with the HMAC eFuse key scheme, behind the guard of [`nvs::NvsPartition::open`] (experimental: never run on hardware, no eFuse key has been burned).
//!   The image needs `sdkconfig.nvs-enc-hmac.defaults` and the key block; ESP32-C3, C6 and S3 only.
//!   Nothing here generates or burns a key.
//!
//! - **`nvs-encryption-bench-key`** — bench only, never in a release image: a throwaway key from `NVS_BENCH_KEY` at build time on the test partition `nvs_enc`.
//!
//! ## Re-export patterns
//!
//! Each domain module in this crate re-exports the corresponding types from
//! [`juggler`] (the platform-agnostic core) for consumer convenience:
//!
//! - `wifi::*` exports [`wifi::WiFiConfig`], [`wifi::LinkMachine`], etc. from `juggler::wifi`
//! - `mqtt::*` exports [`mqtt::MqttConnectionState`], validation functions, etc. from `juggler::mqtt`
//!   and the config types shared with the bare-metal tier — [`mqtt::QoS`],
//!   [`mqtt::MqttConfig`], [`mqtt::LwtConfig`], [`mqtt::TryPublishError`]; raw
//!   `EspMqttClient` calls convert QoS with [`mqtt::to_esp_qos`]
//! - `lora::*` exports [`lora::LoraRadio`], [`lora::LorawanPhy`], [`lora::LorawanTimeline`], [`lora::Region`], etc. from `juggler::lora`
//! - `espnow::*` exports [`espnow::EspNowDriver`], [`espnow::ScanConfig`], etc. from `juggler::espnow`
//! - `ota::*` exports [`ota::OtaError`], [`ota::StreamingVerifier`], etc. from `juggler::ota`
//! - `provisioning::*` exports [`provisioning::ProvisioningState`], [`provisioning::SchemaProfile`], etc. from `juggler::provisioning`

/// The NVS partition of this boot (ADR 029): the guarded open every store takes.
pub mod nvs;

/// Wi-Fi STA connection manager and SoftAP lifecycle manager.
#[cfg(feature = "wifi")]
pub mod wifi;

/// The Wi-Fi country adapter shared by the Wi-Fi and ESP-NOW drivers.
#[cfg(any(feature = "wifi", feature = "espnow"))]
mod regulatory;

/// MQTT builder, handle, and background event loop.
#[cfg(feature = "mqtt")]
pub mod mqtt;

/// SX1262 LoRa radio driver and LoRaWAN Class A adapter.
#[cfg(feature = "lora")]
pub mod lora;

/// ESP-NOW peer-to-peer driver.
#[cfg(feature = "espnow")]
pub mod espnow;

/// OTA firmware update driver.
#[cfg(feature = "ota")]
pub mod ota;

// The TLS rules the DDI transport and the `mqtts://` session share.
#[cfg(any(feature = "ota-ddi", feature = "mqtt"))]
mod tls;

/// SoftAP captive-portal provisioning driver.
#[cfg(all(feature = "provisioning", esp_idf_esp_wifi_softap_support))]
pub mod provisioning;

// The captive-portal `provisioning` feature drives `SoftApManager`, which is
// only compiled when the linked ESP-IDF has SoftAP support. Emit one clear
// error naming the fix instead of a wall of unresolved-import errors.
#[cfg(all(feature = "provisioning", not(esp_idf_esp_wifi_softap_support)))]
compile_error!(
    "the `provisioning` feature requires SoftAP support; enable CONFIG_ESP_WIFI_SOFTAP_SUPPORT in the ESP-IDF sdkconfig used for this build (see docs/features/archive/wifi-softap-cfg-gate-v1.md)"
);
