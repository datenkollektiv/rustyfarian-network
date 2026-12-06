//! NVS-backed persistence for committed provisioning configuration (ADR 029).
//!
//! [`ProvisioningStore`] owns the namespace `rf_prov` of the [`NvsPartition`], the namespace and keys of the ESP-IDF tier, so a record written by one tier reads on the other.
//! Every record rule (key names, read and write order, the `schema_ver` torn-write guard, the profile migration) lives in [`juggler::provisioning::KvProvisioningStore`], where it is host-tested.
//! This module supplies only the `esp-nvs` backend ([`NvsProvisioningKv`]).
//!
//! Same names, arguments and return types as the ESP-IDF tier's store (ADR 022).

use juggler::provisioning::{FailureCounts, KvProvisioningStore, ProvisioningConfig};

use crate::nvs::{NvsPartition, NvsProvisioningKv};

/// Experimental: API may change before 1.0.
///
/// NVS-backed store for committed provisioning configuration, in the namespace `rf_prov`.
///
/// Every method delegates to [`KvProvisioningStore`] over the NVS backend; errors name the key, never a value.
pub struct ProvisioningStore {
    inner: KvProvisioningStore<NvsProvisioningKv>,
}

impl core::fmt::Debug for ProvisioningStore {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("ProvisioningStore").finish_non_exhaustive()
    }
}

impl ProvisioningStore {
    /// Experimental: API may change before 1.0.
    ///
    /// Opens the store on the namespace `rf_prov` of `nvs`; reads and writes nothing.
    ///
    /// # Errors
    ///
    /// None on this tier today; the `Result` is the ESP-IDF tier's signature (ADR 022).
    pub fn open(nvs: &NvsPartition) -> anyhow::Result<Self> {
        Ok(Self::on(nvs))
    }

    /// The store on `nvs`, infallibly (what [`open`](Self::open) returns).
    pub(crate) fn on(nvs: &NvsPartition) -> Self {
        Self {
            inner: KvProvisioningStore::new(NvsProvisioningKv::open(nvs)),
        }
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Reports whether a complete provisioning record is present: both the `schema_ver` guard (written last on a commit) and the Wi-Fi SSID.
    /// See [`KvProvisioningStore::is_provisioned`].
    pub fn is_provisioned(&self) -> anyhow::Result<bool> {
        self.inner.is_provisioned()
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Loads the stored configuration, or `None` if the device is not provisioned.
    /// See [`KvProvisioningStore::load`].
    pub fn load(&self) -> anyhow::Result<Option<ProvisioningConfig>> {
        self.inner.load()
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Writes a validated configuration in one logical commit, the `schema_ver` guard last, and clears the portal-fallback counters.
    /// See [`KvProvisioningStore::save`].
    pub fn save(&mut self, config: &ProvisioningConfig) -> anyhow::Result<()> {
        self.inner.save(config)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Replaces only the Wi-Fi SSID and password, journaled so a failure leaves the old record readable.
    /// See [`KvProvisioningStore::save_wifi_credentials`].
    pub fn save_wifi_credentials(&mut self, ssid: &str, password: &str) -> anyhow::Result<()> {
        self.inner.save_wifi_credentials(ssid, password)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Removes every provisioning key, the `schema_ver` guard first.
    /// See [`KvProvisioningStore::erase_all`].
    ///
    /// The removed values, the Wi-Fi and MQTT passwords and the DDI token included, stay readable on flash until `esp-nvs` reclaims their page, because the plaintext mount runs with purge off (ADR 029, decision 11); the same holds for a value that `save` or `save_wifi_credentials` replaced.
    /// For a factory reset or a device hand-over that must leave no credential on flash, erase the `nvs` row (`espflash erase-parts` with the label `nvs`).
    /// That is complete only for a device provisioned through NVS alone.
    /// A device upgraded from esp-hal firmware before 0.10.0 may still hold its old provisioning record (the TLV store) at the raw offset that firmware chose, which this crate never reads or erases: wipe that region as well, or erase the whole chip and re-provision when the offset is unknown.
    ///
    /// # Errors
    ///
    /// Returns `Err` when a removal fails; the erase is then incomplete, and a retry finishes it.
    pub fn erase_all(&mut self) -> anyhow::Result<()> {
        self.inner.erase_all()
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Reads the portal-fallback counters; absent keys read as zero.
    /// See [`KvProvisioningStore::load_failure_counts`].
    pub fn load_failure_counts(&self) -> anyhow::Result<FailureCounts> {
        self.inner.load_failure_counts()
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Writes the portal-fallback counters; a zero counter removes its key.
    /// See [`KvProvisioningStore::save_failure_counts`].
    pub fn save_failure_counts(&mut self, counts: FailureCounts) -> anyhow::Result<()> {
        self.inner.save_failure_counts(counts)
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Clears the portal-fallback counters; the stored record is untouched.
    /// See [`KvProvisioningStore::clear_failure_counts`].
    pub fn clear_failure_counts(&mut self) -> anyhow::Result<()> {
        self.inner.clear_failure_counts()
    }
}
