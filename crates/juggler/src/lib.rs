//! Platform-agnostic types, validation, and state machines for Wi-Fi, MQTT,
//! LoRa, ESP-NOW, OTA, and provisioning on ESP32.
//!
//! This crate is `no_std` by default. Enable domain features to compile
//! the corresponding module:
//!
//! | Feature | Module | External deps |
//! |:--------|:-------|:--------------|
//! | (always) | `backoff`, `status_colors` | none |
//! | `wifi` | `wifi` | none |
//! | `mqtt` | `mqtt` (no_std subset) | none |
//! | `std` | `mqtt` (full, incl. `CallbackScope`, `SubscribeClient`, `Outbox`, `PendingAcks`) | `anyhow` |
//! | `lora` | `lora` | `heapless`, `nb`, `lorawan-device`, `sx126x`, `embedded-hal` |
//! | `espnow` | `espnow` | none (implies wifi, for the country channel set) |
//! | `ota` | `ota` (incl. `ota::persist`, `ota::health`, `FailReason`, `RollbackReason`) | `heapless`, `sha2` |
//! | `ota-ddi` | `ota::ddi` | `serde`, `serde_json`, `zeroize` (implies `ota` and `tls`, needs `alloc`) |
//! | `tls` | `tls::ServerName` (the rest of `tls` is always compiled) | none (needs `alloc`) |
//! | `provisioning` | `provisioning` | `heapless`, `zeroize` (implies wifi+mqtt) |
//! | `provisioning-kv` | `provisioning::kv_store` | `anyhow` without `std` (implies `provisioning`, needs `alloc`) |
//! | `nvs` | `nvs` (probe, page parsing, old-log sweep, shared values) | `embedded-storage` (no `alloc`) |
//! | `nvs-encryption` | `nvs` cipher, key derivation, encrypting layer (experimental, HMAC key path unverified on hardware) | `aes`, `zeroize` (implies `nvs`, no `alloc`) |
//! | `nvs-encryption-bench-key` | `nvs::NvsProtection::BenchKey` (bench only) | none (implies `nvs-encryption`) |
//! | `embassy` | `espnow::EmbassyClock` | `embassy-time` (no time driver, ADR 021) |
//! | `mock` | `wifi::mock`, `lora::mock`, `espnow::mock` | (implies wifi+lora+espnow) |
//!
//! ## Cargo features
//!
//! ### Domain features
//!
//! - **`wifi`** — Wi-Fi STA configuration, scanning, connection validation, and
//!   SoftAP lifecycle primitives. Zero external dependencies; `no_std` compatible.
//!
//! - **`mqtt`** — MQTT topic/client-ID validation and connection state machine.
//!   No external dependencies in the `no_std` subset. Requires `std` feature to
//!   unlock the `std`-specific helpers (see `std` feature below).
//!
//! - **`lora`** — LoRa radio primitives, regional config, and LoRaWAN Class A
//!   protocol state machine. Requires `heapless`, `nb`, `lorawan-device`,
//!   `sx126x`, and `embedded-hal`.
//!
//! - **`espnow`** — ESP-NOW peer tracking, command parsing, and liveness
//!   detection. Zero external dependencies.
//!
//! - **`ota`** — OTA metadata parsing, streaming SHA-256 verification, version
//!   comparison, decisions, the persisted record store (`ota::persist`), the
//!   pure health policy (`ota::health`) and the frozen `failed` and rollback
//!   reason codes. Requires `heapless` and `sha2`.
//!
//! - **`ota-ddi`** — the sans-IO DDI client (`ota::ddi`: `PollMachine`,
//!   deployment admission, `VerdictSender`, `CancelMachine`, `DdiSettings`, the
//!   nudge topic) and its JSON codec (`ota::ddi::wire`): the poll, deployment
//!   and cancel documents of the hawkBit DDI v1 profile, the bounded feedback
//!   encoder and the profile codes, and the zeroizing target token
//!   `ota::ddi::DdiToken`, plus the serde forms of the reason codes. Requires
//!   `serde`, `serde_json` (no default features, `alloc`) and `zeroize`;
//!   implies `ota`. The base `ota` feature stays free of all three.
//!
//! - **`provisioning`** — SoftAP captive-portal form parsing, field validation,
//!   and provisioning state machine. **This is a meta-feature that enables
//!   `wifi` and `mqtt`** because the two shipped `SchemaProfile`s
//!   — `WifiMqttDevice` and `LorawanFieldDevice` — reuse validation types from
//!   those domains and are part of the public provisioning API. `lora` is not
//!   implied, so a Wi-Fi + MQTT device does not pull `lorawan-device`; enable it
//!   alongside for `LoraFields::to_lora_config`. Requires `heapless` and `zeroize`.
//!
//! - **`provisioning-kv`** — the shared provisioning record store
//!   (`provisioning::KvProvisioningStore` over the key-level
//!   `provisioning::ProvisioningKv` trait), the same on both tiers (ADR 029).
//!   `no_std` + `alloc`; errors are `anyhow::Error` without `std`. Implies
//!   `provisioning`; `std` does not imply it.
//!
//! - **`nvs`** — the pure half of the tier-neutral NVS store (ADR 029): the
//!   read-only pre-mount probe, NVS page and entry parsing, the recognition and
//!   sweep of the old esp-hal record log, and the values both tiers'
//!   `NvsPartition::open` share (`NvsProtection`, the refusal types). `no_std`,
//!   no `alloc`, no cryptography.
//!
//! - **`nvs-encryption`** — ESP-IDF v6.1 NVS encryption in software: the
//!   XTS-AES-256 entry cipher, the HMAC key derivation over a tier's
//!   `nvs::HmacUpstream`, and the encrypting `NorFlash` layer under `esp-nvs`.
//!   Implies `nvs`; no `alloc`.
//!   Experimental: the HMAC key path has not run on hardware on either tier (ADR 029).
//!
//! - **`nvs-encryption-bench-key`** — bench only: the throwaway key of
//!   `NvsProtection::BenchKey`, read from `NVS_BENCH_KEY` at build time.
//!   Never part of a release image.
//!
//! ### Utility features
//!
//! - **`std`** — Enables the MQTT support that requires the standard library:
//!   [`mqtt::CallbackScope`] (the callback-context guard), the
//!   [`mqtt::SubscribeClient`] trait, [`mqtt::Outbox`] and [`mqtt::PendingAcks`]
//!   (the shared publish path with its PUBACK waiters), plus
//!   [`mqtt::format_broker_url`]. These need `std::sync`, `std::thread`, and the
//!   `anyhow` crate. The thread helpers `spawn_connect_thread` and
//!   `spawn_subscriber_thread` are also behind it, but both are deprecated and
//!   unused by either tier. **Implies `mqtt` feature.**
//!   Everything else in `juggler` is `no_std`; this flag does not affect other
//!   domains. Pure MQTT validation and state machines compile under `mqtt` alone.
//!
//! - **`mock`** — Exposes test-double implementations for unit testing:
//!   [`wifi::mock::MockLink`], [`lora::mock::MockLoraRadio`], and
//!   [`espnow::mock::MockEspNowDriver`]. These mocks implement the driver traits
//!   so your application code can be tested against a deterministic, hardware-free
//!   environment on the host. **Implies `wifi`, `lora`, and `espnow` features.**
//!   Part of the public, semver-tracked API; safe for downstream production tests.
//!
//! ## Re-export patterns
//!
//! Each domain module re-exports its primary types at the crate root for ergonomic imports:
//! - `wifi::*` exports [`WiFiConfig`](wifi::WiFiConfig), [`LinkMachine`](wifi::LinkMachine), etc.
//! - `mqtt::*` exports [`MqttConnectionState`](mqtt::MqttConnectionState), validation functions, etc.
//! - `lora::*` exports [`LoraRadio`](lora::LoraRadio), [`LorawanPhy`](lora::LorawanPhy), [`LorawanTimeline`](lora::LorawanTimeline), etc.
//! - `espnow::*` exports [`EspNowDriver`](espnow::EspNowDriver), [`PeerTracker`](espnow::PeerTracker), etc.
//! - `ota::*` exports [`OtaError`](ota::OtaError), [`StreamingVerifier`](ota::StreamingVerifier), etc.
//! - `provisioning::*` exports [`ProvisioningState`](provisioning::ProvisioningState), [`SchemaProfile`](provisioning::SchemaProfile), etc.

#![cfg_attr(not(feature = "std"), no_std)]

// alloc is needed in tests (provisioning + espnow mocks use alloc::format! etc.)
// and by the `ota-ddi` JSON types (String, serde_json), and by `tls::ServerName` (`tls`).
// The shared provisioning store (`provisioning-kv`) and the NVS test flash (`nvs` + `mock`) need it too.
#[cfg(any(
    test,
    feature = "ota-ddi",
    feature = "tls",
    feature = "std",
    feature = "provisioning-kv",
    all(feature = "mock", feature = "mqtt"),
    all(feature = "mock", feature = "nvs")
))]
extern crate alloc;

// Shared test fixtures; every user sits under `wifi`, `mqtt` (provisioning implies both), `espnow` or `nvs`.
#[cfg(all(
    test,
    any(
        feature = "wifi",
        feature = "mqtt",
        feature = "espnow",
        feature = "nvs"
    )
))]
pub(crate) mod test_support;

// ── Always-available (no feature gate) ──────────────────────────────────────
// backoff and status_colors are used across wifi+mqtt and have zero external deps.
pub mod backoff;
// The device identity grammar of the fleet DDI profile, shared by `ota::ddi` and `provisioning`.
pub mod identity;
// The NTP server spec and the plausibility rule of an SNTP answer (the esp-hal examples' wall clock).
pub mod sntp;
pub mod status_colors;
pub mod tls;
#[cfg(feature = "std")]
pub mod wait_list;
pub mod waker_slots;

// ── Domain modules (feature-gated) ──────────────────────────────────────────

#[cfg(feature = "wifi")]
pub mod wifi;

#[cfg(any(feature = "mqtt", feature = "std"))]
pub mod mqtt;

#[cfg(feature = "lora")]
pub mod lora;

#[cfg(feature = "espnow")]
pub mod espnow;

#[cfg(feature = "ota")]
pub mod ota;

#[cfg(feature = "provisioning")]
pub mod provisioning;

#[cfg(feature = "nvs")]
pub mod nvs;
