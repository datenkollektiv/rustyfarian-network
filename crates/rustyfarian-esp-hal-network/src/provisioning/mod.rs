//! NVS credential store and SoftAP captive-portal provisioning.
//!
//! This module provides:
//!
//! 1. An NVS-backed store ([`ProvisioningStore`], ADR 029) that persists a
//!    [`ProvisioningConfig`] in the namespace `rf_prov` of the
//!    [`NvsPartition`](crate::nvs::NvsPartition), the namespace and keys of the
//!    ESP-IDF tier.
//!
//! 2. A SoftAP captive-portal provisioning substrate ([`ProvisioningBuilder`])
//!    that spawns the DHCP, DNS, and HTTP tasks and returns a
//!    [`ProvisioningSession`] the caller waits on.
//!
//! # No-std
//!
//! This crate is `#![no_std]` + `alloc`. The record rules of the store and their
//! host tests live in `juggler::provisioning::kv_store` (`just test-provisioning`).
//! The embassy tasks require `features = ["esp32c3", "embassy", "rt"]` (or
//! `esp32c6` / `esp32s3`).
//!
//! # Migration from 0.9
//!
//! The two-sector TLV store at a caller-chosen flash offset is gone; nothing of
//! it is read or erased. An esp-hal device is re-provisioned once (ADR 029).

/// Minimal DHCP server substrate for the SoftAP captive-portal.
pub(crate) mod dhcp;
/// DNS catch-all server substrate for the SoftAP captive-portal.
pub(crate) mod dns_catchall;
/// Captive-portal HTTP router (replaces the generic `http_server` spike).
pub(crate) mod portal;
/// Public provisioning builder / session API.
pub mod session;

/// The NVS-backed store (ADR 029).
#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
mod store;
#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
pub use store::ProvisioningStore;

pub use juggler::provisioning::FailureCounts;

// ── Public session API ─────────────────────────────────────────────────────────

pub use session::{
    PortalConfig, ProvisioningBuilder, ProvisioningError, ProvisioningEvent, ProvisioningOutcome,
    ProvisioningSession,
};

// ── Re-exports from juggler::provisioning ────────────────────────────────────

pub use juggler::provisioning::{
    derive_device_name, derive_softap_ssid, gate_reentry, resolve_softap_ssid, DeviceName, Field,
    FieldError, IdentityRule, LoraFields, MqttFields, PortalDefaults, ProvisioningConfig,
    ProvisioningState, ReentryGate, ReentryRequest, SchemaProfile, ValidationError, DDI_TOKEN_KEY,
};
