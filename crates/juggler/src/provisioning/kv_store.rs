//! Key-value persistence for committed provisioning configuration.
//!
//! [`KvProvisioningStore`] holds every record rule of the provisioning
//! namespace — key names, read and write order, the torn-write guard and the
//! v1 → v2 profile migration — as pure code over the key-level
//! [`ProvisioningKv`] trait, so the on-flash layout is host-tested.
//! A platform crate supplies only the backend: the NVS namespace
//! [`NVS_NAMESPACE`] of the standard `nvs` partition on both tiers (ADR 029),
//! wrapped by each tier's `provisioning::ProvisioningStore::open(&nvs)`.
//! ESP-IDF's own NVS backs it on the ESP-IDF tier, `esp-nvs` on the esp-hal
//! tier, so the layout below is a cross-tier contract: a record one tier
//! saved is the record the other tier loads after a tier switch.
//!
//! # Plaintext or encrypted storage
//!
//! This store writes plain values; the tier's `NvsPartition` decides whether
//! they reach flash in plaintext (`NvsProtection::Plaintext`, the default) or
//! with ESP-IDF's NVS encryption (`NvsProtection::HmacKey`, opt-in per image).
//!
//! # Save is not atomic
//!
//! [`save`](KvProvisioningStore::save) over an existing record replaces the
//! fields one commit at a time while `schema_ver` stays set, so a power cut
//! can leave a readable record that mixes old and new fields (for example a
//! new SSID with the old password). The record stays readable on both tiers.
//!
//! # Layout
//!
//! Single namespace `rf_prov` with one key per canonical field, a `profile`
//! discriminator (`"lorawan"` / `"wifi_mqtt"`), and a `schema_ver` (`u8`, value
//! `2`) guard. Opaque extras are stored as `x_{name}` with `name` capped at 13
//! bytes so the `x_` prefix keeps the total under the 15-byte NVS key limit.
//! Because `EspNvs` on `esp-idf-svc` (0.52 and 0.53) cannot enumerate keys portably, an
//! `extras_idx` key holds the comma-joined extra names so
//! [`erase_all`](KvProvisioningStore::erase_all) can find and remove them. This
//! deviates from the feature-doc sketch's pure one-key-per-field layout — the
//! deviation is recorded in the Session Log.
//!
//! # Reserved keys
//!
//! The canonical field keys, the `profile` discriminator, the `schema_ver`
//! guard, and the `extras_idx` bookkeeping key are reserved (ADR 014 §4). Host
//! extensions must use the `x_*` extras prefix so they never collide with a
//! current or future canonical key.
//!
//! The library-owned portal-fallback counters `wifi_fail_cred` and
//! `wifi_fail_noap` (`u8`, see [`FailureCounts`]) are reserved too. They are not
//! part of the record: [`load`](KvProvisioningStore::load) never reads them, a
//! record without them (0.6.x) reads as zero counts, and 0.6.x firmware ignores
//! them. [`save`](KvProvisioningStore::save) and
//! [`erase_all`](KvProvisioningStore::erase_all) remove them.
//!
//! # Profiles and the v1 → v2 migration
//!
//! The on-flash schema version is `2`. Two profiles share this namespace
//! ([`SchemaProfile`]): `LorawanFieldDevice` writes the
//! LoRaWAN keys (`lora_dev_eui` / `lora_join_eui` / `lora_app_key`),
//! `WifiMqttDevice` writes the MQTT keys (`mqtt_host` / `mqtt_port` /
//! `mqtt_user` / `mqtt_pass` / `mqtt_client`); each writes only its active
//! group, and the Core (`wifi_ssid` / `wifi_pass` / `dev_name`) and OTA
//! (`ota_url`) keys are common to both. [`load`](KvProvisioningStore::load) reads
//! the `profile` key first; a `schema_ver == 1` record (or any record with the
//! `profile` key absent) is read as
//! [`SchemaProfile::LorawanFieldDevice`],
//! so downstream LoRaWAN devices provisioned under v1 are never re-provisioned.

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use anyhow::Context as _;

use crate::provisioning::{
    ExtraField, FailureCounts, LoraFields, MqttFields, ProvisioningConfig, SchemaProfile,
    EXTRA_FIELDS_MAX,
};

/// The NVS namespace holding every provisioning value.
pub const NVS_NAMESPACE: &str = "rf_prov";

/// Current on-flash layout version. Written last on every commit.
///
/// Bumped from `1` to `2` when the second provisioning profile landed (ADR
/// 014). A `schema_ver == 1` record predates the `profile` discriminator and is
/// read as the LoRaWAN profile (see the module docs).
const SCHEMA_VERSION: u8 = 2;

/// The `schema_ver` guard key.
const KEY_SCHEMA_VER: &str = "schema_ver";
/// Profile discriminator key (`"lorawan"` / `"wifi_mqtt"`).
const KEY_PROFILE: &str = "profile";
/// Wi-Fi SSID key.
const KEY_WIFI_SSID: &str = "wifi_ssid";
/// Wi-Fi password key.
const KEY_WIFI_PASS: &str = "wifi_pass";
/// LoRaWAN DevEUI key.
const KEY_DEV_EUI: &str = "lora_dev_eui";
/// LoRaWAN JoinEUI key.
const KEY_JOIN_EUI: &str = "lora_join_eui";
/// LoRaWAN AppKey key.
const KEY_APP_KEY: &str = "lora_app_key";
/// MQTT broker host key.
const KEY_MQTT_HOST: &str = "mqtt_host";
/// MQTT broker port key (stored as a string per ADR 014 §4).
const KEY_MQTT_PORT: &str = "mqtt_port";
/// MQTT username key.
const KEY_MQTT_USER: &str = "mqtt_user";
/// MQTT password key (secret).
const KEY_MQTT_PASS: &str = "mqtt_pass";
/// MQTT client-ID key.
const KEY_MQTT_CLIENT: &str = "mqtt_client";
/// OTA URL key.
const KEY_OTA_URL: &str = "ota_url";
/// Device name key.
const KEY_DEV_NAME: &str = "dev_name";
/// Comma-joined index of the extra-field names currently stored.
const KEY_EXTRAS_IDX: &str = "extras_idx";
/// Comma-joined names of the extras a save in progress may write or leave
/// behind (the previous and the new set); written before the first extra and
/// removed when the save finishes, so [`KvProvisioningStore::erase_all`] finds
/// every extra an interrupted save left. [`KvProvisioningStore::load`] never
/// reads it.
const KEY_EXTRAS_GC: &str = "extras_gc";
/// Portal-fallback credential-failure counter (`u8`, library-owned).
const KEY_FAIL_CRED: &str = "wifi_fail_cred";
/// Portal-fallback network-absent counter (`u8`, library-owned).
const KEY_FAIL_NOAP: &str = "wifi_fail_noap";
/// Backup of the committed SSID while a Wi-Fi replacement is pending.
const KEY_WIFI_SSID_OLD: &str = "wifi_ssid_old";
/// Backup of the committed Wi-Fi password while a replacement is pending.
const KEY_WIFI_PASS_OLD: &str = "wifi_pass_old";
/// Marker (`u8`) of an unfinished Wi-Fi replacement: while set, the backups
/// are the committed pair.
const KEY_WIFI_PENDING: &str = "wifi_pending";

/// Every canonical value key plus the `profile` discriminator, the
/// portal-fallback counters and the Wi-Fi replacement journal, used by
/// [`KvProvisioningStore::erase_all`] so a reset clears both profiles' groups
/// regardless of which one the device was provisioned under, and leaves no
/// failure count or backed-up password behind.
const CANONICAL_KEYS: [&str; 18] = [
    KEY_PROFILE,
    KEY_WIFI_SSID,
    KEY_WIFI_PASS,
    KEY_DEV_EUI,
    KEY_JOIN_EUI,
    KEY_APP_KEY,
    KEY_MQTT_HOST,
    KEY_MQTT_PORT,
    KEY_MQTT_USER,
    KEY_MQTT_PASS,
    KEY_MQTT_CLIENT,
    KEY_OTA_URL,
    KEY_DEV_NAME,
    KEY_FAIL_CRED,
    KEY_FAIL_NOAP,
    KEY_WIFI_SSID_OLD,
    KEY_WIFI_PASS_OLD,
    KEY_WIFI_PENDING,
];

/// Maximum bytes the `extras_idx` value may occupy.
///
/// Eight extras of at most 13 name bytes plus seven separators is 111 bytes;
/// 256 leaves comfortable headroom and matches the ESP-IDF backend's per-key
/// read buffer size.
const EXTRAS_IDX_MAX: usize = 256;

/// Experimental: API may change before 1.0.
///
/// Typed key-value access to the provisioning namespace.
///
/// Contract:
/// - `Ok(None)` means no value of the requested type is stored under `key`
///   (a backend may report a key of another type as `None`); a backend
///   failure is `Err`;
/// - `remove` of an absent key is `Ok`;
/// - `set_*` of an existing key replaces its value atomically: an interrupted
///   or failed write leaves the old value or the new one, never an absent key
///   (ESP-IDF's `nvs_set_str` and `esp-nvs` both write the new entry before
///   erasing the old one; `EspNvs::set_str` erases first and must not be used);
/// - `get_str` returns the whole stored value; for a portal-validated config
///   the longest is the OTA URL (at most 128 bytes).
///
/// Reads take `&self`, writes `&mut self`; the owner serialises access.
pub trait ProvisioningKv {
    /// The backend's error, chained into the store's `anyhow` errors.
    type Error: core::error::Error + Send + Sync + 'static;

    /// Reads a `u8`.
    fn get_u8(&self, key: &str) -> Result<Option<u8>, Self::Error>;
    /// Writes a `u8`.
    fn set_u8(&mut self, key: &str, value: u8) -> Result<(), Self::Error>;
    /// Reads a string.
    fn get_str(&self, key: &str) -> Result<Option<String>, Self::Error>;
    /// Writes a string.
    fn set_str(&mut self, key: &str, value: &str) -> Result<(), Self::Error>;
    /// Removes a key; an absent key is `Ok`.
    fn remove(&mut self, key: &str) -> Result<(), Self::Error>;
}

/// Experimental: API may change before 1.0.
///
/// Store for committed provisioning configuration over a [`ProvisioningKv`]
/// backend.
///
/// Every method returns `anyhow::Result`; the backend's error is chained
/// under a context line naming the key. No error names a stored value or its
/// length.
pub struct KvProvisioningStore<K: ProvisioningKv> {
    kv: K,
}

impl<K: ProvisioningKv> KvProvisioningStore<K> {
    /// Experimental: API may change before 1.0.
    ///
    /// Wraps `kv`; performs no reads or writes.
    pub fn new(kv: K) -> Self {
        Self { kv }
    }

    /// The backend, for host-test inspection.
    #[cfg(test)]
    pub(crate) fn kv(&self) -> &K {
        &self.kv
    }

    /// The backend, for host tests that change its fault plan between calls.
    #[cfg(test)]
    pub(crate) fn kv_mut(&mut self) -> &mut K {
        &mut self.kv
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Reports whether a complete provisioning record is present.
    ///
    /// A record counts as provisioned only when both the `schema_ver` guard and
    /// the Wi-Fi SSID are present: `schema_ver` is written *last* on a commit,
    /// so a torn write that left the SSID but not the guard reads as
    /// unprovisioned, and the SSID is the one field a real device cannot boot
    /// without. The SSID lives in the Core group common to both profiles, so
    /// this test is profile-independent and unchanged from v1.
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend read error.
    pub fn is_provisioned(&self) -> anyhow::Result<bool> {
        let schema = self
            .kv
            .get_u8(KEY_SCHEMA_VER)
            .context("failed to read schema_ver")?;
        if schema.is_none() {
            return Ok(false);
        }
        // ESP-IDF erases a string key before rewriting it, so a failed write
        // of an unfinished Wi-Fi replacement can leave the primary SSID absent;
        // the backup then holds the committed one.
        let ssid_key = if self.wifi_replacement_pending()? {
            KEY_WIFI_SSID_OLD
        } else {
            KEY_WIFI_SSID
        };
        Ok(self.read_str(ssid_key)?.is_some())
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Loads the stored configuration, or `None` if the device is not
    /// provisioned.
    ///
    /// Secrets (`wifi_password`, `app_key_hex`, `mqtt_pass`) are read verbatim
    /// because the host boot path needs them to join networks and brokers. The
    /// portal must never emit them into HTML — that rule is enforced in the
    /// portal, not by crippling this loader.
    ///
    /// The `profile` discriminator is read first. An absent `profile` key
    /// (a v1 record, or one written by `schema_ver == 1` firmware) is read as
    /// [`SchemaProfile::LorawanFieldDevice`], the documented v1 → v2 migration
    /// that re-provisions no device. Only the active profile's group is read
    /// and returned (`lora()` or `mqtt()`); the other group is `None`. A stored
    /// `mqtt_port` that is absent, empty, or not a valid `u16` is surfaced as a
    /// load error rather than silently defaulting, since a `WifiMqttDevice`
    /// device cannot connect without it.
    ///
    /// # Key layout
    ///
    /// The key layout (ADR 014 §4) is unchanged from 0.6.x: the same keys
    /// are read in the same order, so a record written by 0.6.x firmware loads
    /// unchanged. An empty stored `ota_url` reads as
    /// [`ProvisioningConfig::ota_url`] `== None`. The portal-fallback counter
    /// keys are not read; see [`load_failure_counts`](Self::load_failure_counts).
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend read error, an unrecognised `profile`, an
    /// invalid `mqtt_port`, a stored value longer than its field cap (the
    /// error names the key, never the value), or more than
    /// [`EXTRA_FIELDS_MAX`] stored extras.
    pub fn load(&self) -> anyhow::Result<Option<ProvisioningConfig>> {
        if !self.is_provisioned()? {
            return Ok(None);
        }

        let profile = match self.read_str(KEY_PROFILE)? {
            Some(s) => SchemaProfile::from_nvs_str(&s)
                .with_context(|| format!("unrecognised stored profile '{s}'"))?,
            None => SchemaProfile::LorawanFieldDevice,
        };

        // An unfinished Wi-Fi replacement left the committed pair in the
        // backups; the primary keys may hold half of the new pair.
        let (ssid_key, pass_key) = if self.wifi_replacement_pending()? {
            (KEY_WIFI_SSID_OLD, KEY_WIFI_PASS_OLD)
        } else {
            (KEY_WIFI_SSID, KEY_WIFI_PASS)
        };
        let wifi_ssid = self.read_capped(ssid_key)?;
        let wifi_password = self.read_capped(pass_key)?;
        let ota_url = self.read_capped(KEY_OTA_URL)?;
        let device_name = self.read_capped(KEY_DEV_NAME)?;

        let mut lora = None;
        let mut mqtt = None;

        match profile {
            SchemaProfile::LorawanFieldDevice => {
                let dev_eui_hex = self.read_capped(KEY_DEV_EUI)?;
                let join_eui_hex = self.read_capped(KEY_JOIN_EUI)?;
                let app_key_hex = self.read_capped(KEY_APP_KEY)?;
                lora = Some(LoraFields::from_storage_parts(
                    dev_eui_hex,
                    join_eui_hex,
                    app_key_hex,
                ));
            }
            SchemaProfile::WifiMqttDevice => {
                let host = self.read_capped(KEY_MQTT_HOST)?;
                let port_str = self
                    .read_str(KEY_MQTT_PORT)?
                    .context("provisioned as wifi_mqtt but mqtt_port key is absent")?;
                let port = port_str
                    .parse::<u16>()
                    .with_context(|| format!("stored mqtt_port '{port_str}' is not a valid u16"))?;
                let username = self.read_capped_opt(KEY_MQTT_USER)?;
                let password = self.read_capped_opt(KEY_MQTT_PASS)?;
                let client_id = self.read_capped_opt(KEY_MQTT_CLIENT)?;
                mqtt = Some(MqttFields::from_storage_parts(
                    host, port, username, password, client_id,
                ));
            }
        }

        let mut extras = Vec::new();
        for name in self.extra_names()? {
            let key = extra_key(&name);
            if let Some(value) = self.read_str(&key)? {
                extras.push(ExtraField {
                    key: capped(KEY_EXTRAS_IDX, &name)?,
                    value: capped(&key, &value)?,
                });
            }
        }
        if extras.len() > EXTRA_FIELDS_MAX {
            anyhow::bail!(
                "{} stored extras exceed the cap of {}",
                extras.len(),
                EXTRA_FIELDS_MAX
            );
        }

        Ok(Some(ProvisioningConfig::from_storage_parts(
            wifi_ssid,
            wifi_password,
            ota_url,
            device_name,
            lora,
            mqtt,
            // `heapless::Vec`'s `FromIterator` panics past its capacity; the
            // `take` bounds the iterator to the cap, so no panic path remains
            // on the boot path even without the `bail!` above.
            extras.into_iter().take(EXTRA_FIELDS_MAX).collect(),
        )))
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Writes a validated configuration in one logical commit.
    ///
    /// Only the active profile's group keys are written; the other group's keys
    /// and any absent optional MQTT keys (`mqtt_user` / `mqtt_pass` /
    /// `mqtt_client`) are *removed*, so a later [`load`](Self::load) round-trips
    /// an absent optional as `None` and never reads a stale value left by a
    /// previous commit under a different profile or auth shape.
    ///
    /// The `profile` discriminator is written before the `schema_ver` guard,
    /// and the `schema_ver` guard is written **last** overall, so a power loss
    /// mid-commit never leaves the namespace looking provisioned with partial
    /// data or an unknown profile: until the guard lands,
    /// [`is_provisioned`](Self::is_provisioned) returns `false`. SSID length and
    /// the profile are logged for diagnostics; secret *values* are never logged.
    ///
    /// A commit clears the portal-fallback counters (best-effort, before the
    /// `profile` and `schema_ver` writes): the counts described the previous
    /// config.
    ///
    /// Every extra the save may write or leave behind is first recorded in an
    /// inventory key (`extras_gc`), removed when the save finishes, so an
    /// interrupted save leaves no extra [`erase_all`](Self::erase_all) cannot
    /// find. Removing a stale extra, a cleared optional MQTT key or the other
    /// profile's group is part of the commit: a failure fails the save, and a
    /// retry finishes it.
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend read, write or removal error, an extras index
    /// longer than 256 bytes, or a config whose active profile group is
    /// missing.
    pub fn save(&mut self, config: &ProvisioningConfig) -> anyhow::Result<()> {
        let profile = config.profile();
        log::info!(
            "Persisting provisioning config (profile={}, ssid len={}, extras={})",
            profile.as_str(),
            config.wifi_ssid().len(),
            config.extras().len(),
        );

        // Read the previous extras index *before* we overwrite anything, so we
        // can remove keys this commit no longer references. Without this,
        // shrinking the extras set would leak stale `x_*` values into NVS —
        // invisible to `load()` (which trusts the index) but still occupying
        // flash and retaining whatever value was last written. A read error
        // fails the save: guessing "no extras" would lose track of them.
        // The index and the inventory join names with commas, so a name with a
        // comma would split into two on erase and leave its own key behind.
        if config.extras().iter().any(|e| e.key.contains(',')) {
            anyhow::bail!("an extra field name contains a comma");
        }
        let previous_extras = self.extra_names()?;
        let new_extras: Vec<String> = config
            .extras()
            .iter()
            .map(|e| e.key.as_str().to_string())
            .collect();
        let index = new_extras.join(",");
        if index.len() > EXTRAS_IDX_MAX {
            anyhow::bail!(
                "extras index too large ({} bytes, max {})",
                index.len(),
                EXTRAS_IDX_MAX
            );
        }

        // Extras left by an earlier interrupted save and named by neither
        // index: remove them first, while the old inventory still lists them,
        // so the inventory written next stays within the per-key read limit.
        let stored_inventory = self.read_str(KEY_EXTRAS_GC)?.unwrap_or_default();
        for name in candidate_names(&stored_inventory) {
            if !previous_extras.contains(&name) && !new_extras.contains(&name) {
                self.remove_key(&extra_key(&name))?;
            }
        }

        // The durable inventory of every extra this save may write or leave
        // behind, written before the first extra: a power cut at any later
        // write leaves no `x_*` key that `erase_all` cannot find.
        let mut inventory = previous_extras.clone();
        for name in &new_extras {
            if !inventory.contains(name) {
                inventory.push(name.clone());
            }
        }
        if inventory.is_empty() {
            self.remove_key(KEY_EXTRAS_GC)?;
        } else {
            let joined = inventory.join(",");
            if joined.len() > EXTRAS_IDX_MAX {
                anyhow::bail!(
                    "extras inventory too large ({} bytes, max {})",
                    joined.len(),
                    EXTRAS_IDX_MAX
                );
            }
            // An unchanged inventory (a retry of the same save) is not
            // rewritten, so a retry never puts the only list of an
            // interrupted save's extras at risk.
            if joined != stored_inventory {
                self.set_str(KEY_EXTRAS_GC, &joined)?;
            }
        }

        self.set_str(KEY_WIFI_SSID, config.wifi_ssid())?;
        self.set_str(KEY_WIFI_PASS, config.wifi_password())?;
        self.set_str(KEY_OTA_URL, config.ota_url().unwrap_or(""))?;
        self.set_str(KEY_DEV_NAME, config.device_name())?;

        self.write_profile_group(config)?;

        for extra in config.extras() {
            self.set_str(&extra_key(extra.key.as_str()), extra.value.as_str())?;
        }

        // A stale extra can hold a credential (`ddi_token`), so a removal
        // failure fails the save; the inventory still lists it for a retry.
        // Every name the old index may stand for, so an extra a pre-0.10.0
        // firmware stored under a comma name is removed too.
        let previous_index = previous_extras.join(",");
        for name in candidate_names(&previous_index) {
            if !new_extras.contains(&name) {
                self.remove_key(&extra_key(&name))?;
            }
        }

        self.set_str(KEY_EXTRAS_IDX, &index)?;
        self.remove_key(KEY_EXTRAS_GC)?;

        // A full commit replaces the Wi-Fi pair too, so an unfinished Wi-Fi
        // replacement must not shadow it afterwards; the journal stays until
        // the new pair is written, so a failed commit never exposes the
        // half-written pair of the earlier replacement.
        self.kv
            .remove(KEY_WIFI_PENDING)
            .with_context(|| format!("failed to remove NVS key '{KEY_WIFI_PENDING}'"))?;

        // Best-effort like the stale-extras cleanup: the new record is valid
        // either way, and a leftover count is at worst one early fallback.
        if let Err(e) = self.clear_failure_counts() {
            log::warn!("failed to clear the portal-fallback counters: {e:#}");
        }
        self.remove_wifi_backup();

        // The `profile` discriminator is written before the `schema_ver` guard
        // so a torn write never reads as provisioned with an unknown profile
        // (ADR 014 §4); `schema_ver` remains the very last write overall.
        self.set_str(KEY_PROFILE, profile.as_str())?;

        self.kv
            .set_u8(KEY_SCHEMA_VER, SCHEMA_VERSION)
            .context("failed to write schema_ver")?;

        Ok(())
    }

    /// Writes the active profile's group keys and removes the inactive group's
    /// keys (and any absent optional MQTT keys), so [`load`](Self::load)
    /// round-trips an absent optional as `None` and never returns a stale value
    /// from a previous commit under a different profile or auth shape.
    fn write_profile_group(&mut self, config: &ProvisioningConfig) -> anyhow::Result<()> {
        match config.profile() {
            SchemaProfile::LorawanFieldDevice => {
                let lora = config
                    .lora()
                    .context("LorawanFieldDevice config missing its LoRaWAN group")?;
                self.set_str(KEY_DEV_EUI, lora.dev_eui_hex())?;
                self.set_str(KEY_JOIN_EUI, lora.join_eui_hex())?;
                self.set_str(KEY_APP_KEY, lora.app_key_hex())?;
                self.remove_mqtt_keys()?;
            }
            SchemaProfile::WifiMqttDevice => {
                let mqtt = config
                    .mqtt()
                    .context("WifiMqttDevice config missing its MQTT group")?;
                self.set_str(KEY_MQTT_HOST, mqtt.host())?;
                // `mqtt_port` is stored as a string (ADR 014 §4), reusing the
                // single `set_str` / `read_str` value path; it is parsed back to
                // a `u16` in `load`.
                self.set_str(KEY_MQTT_PORT, &mqtt.port().to_string())?;
                self.set_or_remove(KEY_MQTT_USER, mqtt.username())?;
                self.set_or_remove(KEY_MQTT_PASS, mqtt.password())?;
                self.set_or_remove(KEY_MQTT_CLIENT, mqtt.client_id())?;
                self.remove_lora_keys()?;
            }
        }
        Ok(())
    }

    /// Writes `value` when `Some`, or removes the key when `None`, so an absent
    /// optional field never leaves a stale value behind.
    fn set_or_remove(&mut self, key: &str, value: Option<&str>) -> anyhow::Result<()> {
        match value {
            Some(v) => self.set_str(key, v),
            None => self.remove_key(key),
        }
    }

    /// Removes the LoRaWAN group keys, used when committing a
    /// `WifiMqttDevice` record over a previous LoRaWAN one; a failure fails the
    /// save, since the group holds the AppKey.
    fn remove_lora_keys(&mut self) -> anyhow::Result<()> {
        for key in [KEY_DEV_EUI, KEY_JOIN_EUI, KEY_APP_KEY] {
            self.remove_key(key)?;
        }
        Ok(())
    }

    /// Removes the MQTT group keys, used when committing a
    /// `LorawanFieldDevice` record over a previous `WifiMqttDevice` one; a
    /// failure fails the save, since the group holds the MQTT password.
    fn remove_mqtt_keys(&mut self) -> anyhow::Result<()> {
        for key in [
            KEY_MQTT_HOST,
            KEY_MQTT_PORT,
            KEY_MQTT_USER,
            KEY_MQTT_PASS,
            KEY_MQTT_CLIENT,
        ] {
            self.remove_key(key)?;
        }
        Ok(())
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Removes every provisioning key, returning the namespace to an
    /// unprovisioned state.
    ///
    /// Removal order is the inverse of [`save`](Self::save): the `schema_ver`
    /// guard goes first so an interrupted erase also reads as unprovisioned.
    /// Indexed extras are removed via the `extras_idx` key, then the index
    /// itself, then the canonical keys — which include the `profile`
    /// discriminator and both profiles' group keys, so the reset is complete
    /// regardless of which profile the device was provisioned under.
    ///
    /// Extras named by the inventory of an interrupted save are removed too,
    /// and so is an extra that firmware before 0.10.0 stored under a name with
    /// a comma: every contiguous run of the listed names is tried.
    /// The index stays until every extra it names is removed, so a retry
    /// after a failure finds and removes the rest; removing an absent key
    /// succeeds, so a retry repeats the finished steps harmlessly.
    ///
    /// # Errors
    ///
    /// Returns `Err` on the first removal or read that fails; the erase is
    /// then incomplete and the caller retries it. When the error came from
    /// removing `schema_ver`, the record may still read as provisioned.
    pub fn erase_all(&mut self) -> anyhow::Result<()> {
        self.remove_key(KEY_SCHEMA_VER)?;

        // Every name the index and the inventory may stand for, so an extra
        // a pre-0.10.0 firmware stored under a comma name is removed too.
        let mut names = candidate_names(&self.read_str(KEY_EXTRAS_IDX)?.unwrap_or_default());
        for name in candidate_names(&self.read_str(KEY_EXTRAS_GC)?.unwrap_or_default()) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
        for name in &names {
            self.remove_key(&extra_key(name))?;
        }
        self.remove_key(KEY_EXTRAS_IDX)?;
        self.remove_key(KEY_EXTRAS_GC)?;

        for key in CANONICAL_KEYS {
            self.remove_key(key)?;
        }

        Ok(())
    }

    /// Removes `key`, naming the key (never a value) in the error.
    fn remove_key(&mut self, key: &str) -> anyhow::Result<()> {
        self.kv
            .remove(key)
            .with_context(|| format!("failed to remove NVS key '{key}'"))
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Replaces only the Wi-Fi SSID and password of the stored record, for the
    /// portal fallback; every other field stays as stored.
    ///
    /// The replacement is journaled: the committed pair is copied to backup
    /// keys, a single-key marker is set, the new pair is written, and removing
    /// the marker commits it.
    /// While the marker is set, [`load`](Self::load) returns the backed-up
    /// pair, so a failure at any step leaves the old record readable.
    /// A retry after a failure keeps the backups of the first attempt.
    /// On success the backups are removed and the failure counters cleared,
    /// both best-effort, as in [`save`](Self::save).
    ///
    /// # Errors
    ///
    /// Returns `Err` when no record is stored, or on a backend error; the
    /// stored record then still reads as before the call.
    pub fn save_wifi_credentials(&mut self, ssid: &str, password: &str) -> anyhow::Result<()> {
        if !self.is_provisioned()? {
            anyhow::bail!("no stored record to replace the Wi-Fi credentials of");
        }
        log::info!(
            "Replacing the stored Wi-Fi credentials (ssid len={})",
            ssid.len()
        );

        if !self.wifi_replacement_pending()? {
            let old_ssid = self.read_str(KEY_WIFI_SSID)?.unwrap_or_default();
            let old_pass = self.read_str(KEY_WIFI_PASS)?.unwrap_or_default();
            self.set_str(KEY_WIFI_SSID_OLD, &old_ssid)?;
            self.set_str(KEY_WIFI_PASS_OLD, &old_pass)?;
            self.kv
                .set_u8(KEY_WIFI_PENDING, 1)
                .with_context(|| format!("failed to write NVS key '{KEY_WIFI_PENDING}'"))?;
        }

        self.set_str(KEY_WIFI_SSID, ssid)?;
        self.set_str(KEY_WIFI_PASS, password)?;
        self.kv
            .remove(KEY_WIFI_PENDING)
            .with_context(|| format!("failed to remove NVS key '{KEY_WIFI_PENDING}'"))?;

        self.remove_wifi_backup();
        if let Err(e) = self.clear_failure_counts() {
            log::warn!("failed to clear the portal-fallback counters: {e:#}");
        }
        Ok(())
    }

    /// `true` while a Wi-Fi replacement is unfinished (its marker is set).
    fn wifi_replacement_pending(&self) -> anyhow::Result<bool> {
        Ok(self
            .kv
            .get_u8(KEY_WIFI_PENDING)
            .with_context(|| format!("failed to read NVS key '{KEY_WIFI_PENDING}'"))?
            .is_some())
    }

    /// Removes the Wi-Fi backup pair, best-effort: a leftover backup is
    /// ignored without the marker, and `erase_all` removes it.
    fn remove_wifi_backup(&mut self) {
        for key in [KEY_WIFI_SSID_OLD, KEY_WIFI_PASS_OLD] {
            if let Err(e) = self.kv.remove(key) {
                log::warn!("failed to remove NVS key '{key}': {e:?}");
            }
        }
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Reads the portal-fallback counters; an absent key reads as `0`, so a
    /// store without them (0.6.x, or freshly cleared) is
    /// [`FailureCounts::ZERO`].
    ///
    /// The counters live beside the record, not in it: they are readable on an
    /// unprovisioned store too.
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend read error.
    pub fn load_failure_counts(&self) -> anyhow::Result<FailureCounts> {
        let read = |key: &str| {
            self.kv
                .get_u8(key)
                .with_context(|| format!("failed to read NVS key '{key}'"))
                .map(Option::unwrap_or_default)
        };
        Ok(FailureCounts {
            credentials: read(KEY_FAIL_CRED)?,
            network_absent: read(KEY_FAIL_NOAP)?,
        })
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Persists the portal-fallback counters, so they survive a power cycle.
    ///
    /// A zero counter is stored by removing its key, so a cleared store holds
    /// the 0.6.x key set.
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend write or remove error.
    pub fn save_failure_counts(&mut self, counts: FailureCounts) -> anyhow::Result<()> {
        for (key, count) in [
            (KEY_FAIL_CRED, counts.credentials),
            (KEY_FAIL_NOAP, counts.network_absent),
        ] {
            if count == 0 {
                self.kv
                    .remove(key)
                    .with_context(|| format!("failed to remove NVS key '{key}'"))?;
            } else {
                self.kv
                    .set_u8(key, count)
                    .with_context(|| format!("failed to write NVS key '{key}'"))?;
            }
        }
        Ok(())
    }

    /// Experimental: API may change before 1.0.
    ///
    /// Clears the portal-fallback counters: on a successful join and when the
    /// fallback portal opens ([`save`](Self::save) clears them on a commit).
    ///
    /// # Errors
    ///
    /// Returns `Err` on a backend remove error.
    pub fn clear_failure_counts(&mut self) -> anyhow::Result<()> {
        self.save_failure_counts(FailureCounts::ZERO)
    }

    /// Reads one string key into an owned `String`, or `None` if absent.
    fn read_str(&self, key: &str) -> anyhow::Result<Option<String>> {
        self.kv
            .get_str(key)
            .with_context(|| format!("failed to read NVS key '{key}'"))
    }

    /// Reads one string key into a capped string type; an absent key reads as
    /// the empty string.
    ///
    /// A value longer than the target's capacity is an error naming `key`,
    /// never the value.
    fn read_capped<T>(&self, key: &str) -> anyhow::Result<T>
    where
        T: for<'a> TryFrom<&'a str>,
    {
        let value = self.read_str(key)?.unwrap_or_default();
        capped(key, &value)
    }

    /// Like [`read_capped`](Self::read_capped), but an absent key reads as
    /// `None`.
    fn read_capped_opt<T>(&self, key: &str) -> anyhow::Result<Option<T>>
    where
        T: for<'a> TryFrom<&'a str>,
    {
        self.read_str(key)?
            .map(|value| capped(key, &value))
            .transpose()
    }

    /// Writes one string key.
    fn set_str(&mut self, key: &str, value: &str) -> anyhow::Result<()> {
        self.kv
            .set_str(key, value)
            .with_context(|| format!("failed to write NVS key '{key}'"))
    }

    /// Reads the comma-joined extras index into owned names.
    fn extra_names(&self) -> anyhow::Result<Vec<String>> {
        self.names_in(KEY_EXTRAS_IDX)
    }

    /// Reads a comma-joined name list (the extras index or the inventory).
    fn names_in(&self, key: &str) -> anyhow::Result<Vec<String>> {
        Ok(split_names(&self.read_str(key)?.unwrap_or_default()))
    }
}

/// Converts a stored `value` into its capped string type (a
/// `heapless::String<N>` inferred from the caller).
///
/// A value longer than the cap is an error naming `key`, never the value, so
/// neither a secret nor its length reaches a log line through this path.
fn capped<T>(key: &str, value: &str) -> anyhow::Result<T>
where
    T: for<'a> TryFrom<&'a str>,
{
    T::try_from(value)
        .map_err(|_| anyhow::anyhow!("stored value for NVS key '{key}' exceeds its field cap"))
}

/// Builds the prefixed NVS key for an extra field name.
/// Every name a comma-joined list may stand for: each contiguous run of its
/// parts, joined again, that fits an extra name.
///
/// Firmware before 0.10.0 accepted an extra name with a comma (`room,floor`)
/// and stored it as `x_room,floor` under the index `room,floor`, which reads
/// back as two names. The original name is always a contiguous run of the
/// parts, so removing every candidate reaches it; removing an absent key
/// succeeds, so the extra candidates cost nothing.
fn candidate_names(list: &str) -> Vec<String> {
    let parts = split_names(list);
    let mut names: Vec<String> = Vec::new();
    for start in 0..parts.len() {
        for end in start + 1..=parts.len() {
            let name = parts[start..end].join(",");
            if name.len() > crate::provisioning::EXTRA_KEY_MAX_LEN {
                break;
            }
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    names
}

/// Splits a comma-joined name list; an empty list has no names.
fn split_names(list: &str) -> Vec<String> {
    if list.is_empty() {
        Vec::new()
    } else {
        list.split(',').map(|s| s.to_string()).collect()
    }
}

fn extra_key(name: &str) -> String {
    format!("x_{name}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_psk;
    use alloc::borrow::ToOwned;
    use alloc::collections::BTreeMap;

    /// A stored value: NVS keeps `u8` and string entries apart.
    #[derive(Clone, PartialEq, Eq)]
    enum Value {
        U8(u8),
        Str(String),
    }

    /// In-memory [`ProvisioningKv`]; a typed read of a key stored with the
    /// other type reads as absent, like an NVS typed lookup.
    #[derive(Default)]
    struct MemKv {
        map: BTreeMap<String, Value>,
        /// Every key written through the trait, in call order (for the
        /// write-order test).
        writes: Vec<String>,
    }

    impl MemKv {
        fn put_str(&mut self, key: &str, value: &str) {
            self.map
                .insert(key.to_owned(), Value::Str(value.to_owned()));
        }

        fn put_u8(&mut self, key: &str, value: u8) {
            self.map.insert(key.to_owned(), Value::U8(value));
        }
    }

    impl ProvisioningKv for MemKv {
        type Error = core::convert::Infallible;

        fn get_u8(&self, key: &str) -> Result<Option<u8>, Self::Error> {
            Ok(match self.map.get(key) {
                Some(Value::U8(v)) => Some(*v),
                _ => None,
            })
        }

        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), Self::Error> {
            self.writes.push(key.to_owned());
            self.put_u8(key, value);
            Ok(())
        }

        fn get_str(&self, key: &str) -> Result<Option<String>, Self::Error> {
            Ok(match self.map.get(key) {
                Some(Value::Str(v)) => Some(v.clone()),
                _ => None,
            })
        }

        fn set_str(&mut self, key: &str, value: &str) -> Result<(), Self::Error> {
            self.writes.push(key.to_owned());
            self.put_str(key, value);
            Ok(())
        }

        fn remove(&mut self, key: &str) -> Result<(), Self::Error> {
            self.map.remove(key);
            Ok(())
        }
    }

    /// A 32-hex-digit AppKey-shaped value generated at runtime.
    fn test_app_key() -> String {
        format!("{0}{0}", test_psk())
    }

    /// A record exactly as 0.6.x firmware wrote it for the `wifi_mqtt`
    /// profile, key by key (ADR 014 §4).
    fn record_0_6_wifi_mqtt() -> MemKv {
        let mut kv = MemKv::default();
        kv.put_str("wifi_ssid", "FieldNet");
        kv.put_str("wifi_pass", test_psk());
        kv.put_str("ota_url", "https://ota.example.com/fw.bin");
        kv.put_str("dev_name", "clock-07");
        kv.put_str("mqtt_host", "broker.local");
        kv.put_str("mqtt_port", "1883");
        kv.put_str("mqtt_user", "clock");
        kv.put_str("mqtt_pass", test_psk());
        kv.put_str("mqtt_client", "clock-07-client");
        kv.put_str("x_site", "lab");
        kv.put_str("x_room", "attic");
        kv.put_str("extras_idx", "site,room");
        kv.put_str("profile", "wifi_mqtt");
        kv.put_u8("schema_ver", 2);
        kv
    }

    /// A LoRaWAN record with `schema_ver` but no `profile` key (v1 layout).
    fn record_without_profile() -> MemKv {
        let mut kv = MemKv::default();
        kv.put_str("wifi_ssid", "FarmNet");
        kv.put_str("wifi_pass", test_psk());
        kv.put_str("ota_url", "https://ota.example.com/hive.bin");
        kv.put_str("dev_name", "hive-01");
        kv.put_str("lora_dev_eui", "70B3D57ED0000001");
        kv.put_str("lora_join_eui", "70B3D57ED0000002");
        kv.put_str("lora_app_key", &test_app_key());
        kv.put_u8("schema_ver", 1);
        kv
    }

    fn extra(key: &str, value: &str) -> ExtraField {
        ExtraField {
            key: key.try_into().unwrap(),
            value: value.try_into().unwrap(),
        }
    }

    fn mqtt_config(extras: &[(&str, &str)]) -> ProvisioningConfig {
        let mqtt = MqttFields::from_storage_parts(
            "broker.local".try_into().unwrap(),
            8883,
            None,
            Some(test_psk().try_into().unwrap()),
            None,
        );
        ProvisioningConfig::from_storage_parts(
            "RoundNet".try_into().unwrap(),
            test_psk().try_into().unwrap(),
            "".try_into().unwrap(),
            "round-01".try_into().unwrap(),
            None,
            Some(mqtt),
            extras.iter().map(|(k, v)| extra(k, v)).collect(),
        )
    }

    #[test]
    fn record_written_by_0_6_x_loads_into_provisioning_config() {
        let store = KvProvisioningStore::new(record_0_6_wifi_mqtt());
        assert!(store.is_provisioned().unwrap());

        let cfg = store.load().unwrap().expect("0.6.x record is provisioned");
        assert_eq!(cfg.profile(), SchemaProfile::WifiMqttDevice);
        assert_eq!(cfg.wifi_ssid(), "FieldNet");
        assert_eq!(cfg.wifi_password(), test_psk());
        assert_eq!(cfg.ota_url(), Some("https://ota.example.com/fw.bin"));
        assert_eq!(cfg.device_name(), "clock-07");
        assert!(cfg.lora().is_none());

        let mqtt = cfg.mqtt().expect("mqtt group");
        assert_eq!(mqtt.host(), "broker.local");
        assert_eq!(mqtt.port(), 1883);
        assert_eq!(mqtt.username(), Some("clock"));
        assert_eq!(mqtt.password(), Some(test_psk()));
        assert_eq!(mqtt.client_id(), Some("clock-07-client"));

        let extras: Vec<(&str, &str)> = cfg
            .extras()
            .iter()
            .map(|e| (e.key.as_str(), e.value.as_str()))
            .collect();
        assert_eq!(extras, [("site", "lab"), ("room", "attic")]);
    }

    #[test]
    fn record_without_profile_loads_as_lorawan() {
        let store = KvProvisioningStore::new(record_without_profile());
        let cfg = store.load().unwrap().expect("provisioned");
        assert_eq!(cfg.profile(), SchemaProfile::LorawanFieldDevice);
        assert_eq!(cfg.wifi_ssid(), "FarmNet");
        assert_eq!(cfg.device_name(), "hive-01");
        assert!(cfg.mqtt().is_none());
        let lora: &LoraFields = cfg.lora().expect("lora group");
        assert_eq!(lora.dev_eui_hex(), "70B3D57ED0000001");
        assert_eq!(lora.join_eui_hex(), "70B3D57ED0000002");
        assert_eq!(lora.app_key_hex(), test_app_key());
        assert!(cfg.extras().is_empty());
    }

    #[test]
    fn missing_schema_ver_or_ssid_reads_as_unprovisioned() {
        for key in ["schema_ver", "wifi_ssid"] {
            let mut kv = record_0_6_wifi_mqtt();
            kv.map.remove(key);
            let store = KvProvisioningStore::new(kv);
            assert!(!store.is_provisioned().unwrap(), "{key} absent");
            assert!(store.load().unwrap().is_none(), "{key} absent");
        }
    }

    #[test]
    fn over_cap_value_errors_naming_the_key_only() {
        let long_ssid = "s".repeat(crate::wifi::SSID_MAX_LEN + 1);
        let mut kv = record_0_6_wifi_mqtt();
        kv.put_str("wifi_ssid", &long_ssid);
        let err = KvProvisioningStore::new(kv).load().unwrap_err();
        let shown = format!("{err:#}");
        assert!(shown.contains("wifi_ssid"), "{shown}");
        assert!(!shown.contains(&long_ssid));
        assert!(!shown.contains("33"));
    }

    #[test]
    fn more_than_the_extras_cap_errors_naming_the_count() {
        let mut kv = record_0_6_wifi_mqtt();
        let names: Vec<String> = (0..=crate::provisioning::EXTRA_FIELDS_MAX)
            .map(|i| format!("e{i}"))
            .collect();
        for name in &names {
            kv.put_str(&format!("x_{name}"), "secret-ish-value");
        }
        kv.put_str("extras_idx", &names.join(","));
        let err = KvProvisioningStore::new(kv).load().unwrap_err();
        let shown = format!("{err:#}");
        assert!(shown.contains('9'), "{shown}");
        assert!(!shown.contains("secret-ish-value"));
    }

    #[test]
    fn save_then_load_round_trips_and_drops_stale_extras() {
        let mut store = KvProvisioningStore::new(MemKv::default());
        let first = mqtt_config(&[("site", "lab"), ("room", "attic")]);
        store.save(&first).unwrap();
        assert_eq!(store.load().unwrap().as_ref(), Some(&first));
        assert!(store.kv().map.contains_key("x_room"));

        let second = mqtt_config(&[("site", "lab")]);
        store.save(&second).unwrap();
        assert_eq!(store.load().unwrap().as_ref(), Some(&second));
        assert!(!store.kv().map.contains_key("x_room"));
        assert!(store.kv().map.contains_key("x_site"));
        assert!(store.kv().map.get("schema_ver") == Some(&Value::U8(2)));
    }

    /// The DDI target token is an ordinary extra on the wire and in NVS: the
    /// form key `ddi_token` lands under `x_ddi_token`, reads back through the
    /// re-validating accessor, and the value never reaches a log line.
    #[test]
    fn ddi_token_extra_is_stored_as_x_ddi_token_and_reads_back_validated() {
        let token = alloc::string::String::from(crate::test_support::test_token());

        let mut store = KvProvisioningStore::new(MemKv::default());
        let config = mqtt_config(&[(crate::provisioning::DDI_TOKEN_KEY, token.as_str())]);
        store.save(&config).unwrap();
        assert!(
            matches!(store.kv().map.get("x_ddi_token"), Some(Value::Str(v)) if *v == token),
            "the token is stored under x_ddi_token"
        );
        assert!(
            matches!(store.kv().map.get("extras_idx"), Some(Value::Str(v)) if v == "ddi_token"),
            "the extras index names ddi_token"
        );

        let loaded = store.load().unwrap().expect("record");
        assert_eq!(loaded.ddi_token(), Ok(Some(token.as_str())));
        assert!(!format!("{loaded:?}").contains(token.as_str()));
    }

    /// The torn-write guard (ADR 014 §4): every value, then `extras_idx`,
    /// then `profile`, and `schema_ver` strictly last, so a commit that loses
    /// power mid-way never reads as provisioned with partial data.
    #[test]
    fn save_writes_values_then_index_then_profile_then_schema_ver_last() {
        let mut store = KvProvisioningStore::new(MemKv::default());
        store
            .save(&mqtt_config(&[("site", "lab"), ("room", "attic")]))
            .unwrap();

        let writes = &store.kv().writes;
        let pos = |key: &str| {
            writes
                .iter()
                .position(|k| k == key)
                .unwrap_or_else(|| panic!("{key} was never written"))
        };
        assert_eq!(writes.last().map(String::as_str), Some("schema_ver"));
        assert_eq!(pos("profile") + 1, pos("schema_ver"));
        assert!(pos("extras_idx") < pos("profile"));
        assert!(pos("x_site") < pos("extras_idx"));
        assert!(pos("x_room") < pos("extras_idx"));
        for key in ["wifi_ssid", "wifi_pass", "mqtt_host", "mqtt_port"] {
            assert!(pos(key) < pos("extras_idx"), "{key} must precede the index");
        }
    }

    #[test]
    fn erase_all_removes_every_store_key() {
        let mut kv = record_0_6_wifi_mqtt();
        for key in ["lora_dev_eui", "lora_join_eui", "lora_app_key"] {
            kv.put_str(key, "70B3D57ED0000003");
        }
        kv.put_u8("wifi_fail_cred", 3);
        kv.put_u8("wifi_fail_noap", 7);
        kv.put_str("wifi_ssid_old", "OldNet");
        kv.put_str("wifi_pass_old", test_psk());
        kv.put_u8("wifi_pending", 1);
        let mut store = KvProvisioningStore::new(kv);
        store.erase_all().unwrap();
        assert!(!store.is_provisioned().unwrap());
        let left: Vec<&String> = store.kv().map.keys().collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// Every key fits the 15-byte NVS key limit.
    #[test]
    fn reserved_keys_fit_the_nvs_key_limit() {
        for key in CANONICAL_KEYS
            .iter()
            .chain(&[KEY_SCHEMA_VER, KEY_EXTRAS_IDX, KEY_EXTRAS_GC])
        {
            assert!(key.len() <= 15, "{key}");
        }
    }

    #[test]
    fn record_without_counters_reads_zero_counts() {
        let store = KvProvisioningStore::new(record_0_6_wifi_mqtt());
        assert_eq!(store.load_failure_counts().unwrap(), FailureCounts::ZERO);
        let empty = KvProvisioningStore::new(MemKv::default());
        assert_eq!(empty.load_failure_counts().unwrap(), FailureCounts::ZERO);
    }

    #[test]
    fn load_ignores_the_counter_keys() {
        let plain = KvProvisioningStore::new(record_0_6_wifi_mqtt())
            .load()
            .unwrap();
        let mut kv = record_0_6_wifi_mqtt();
        kv.put_u8("wifi_fail_cred", 4);
        kv.put_u8("wifi_fail_noap", 19);
        let store = KvProvisioningStore::new(kv);
        assert_eq!(store.load().unwrap(), plain);
        assert!(store.is_provisioned().unwrap());
    }

    /// The counts survive a power cycle: a new store over the same backend
    /// reads what the previous boot persisted.
    #[test]
    fn counts_round_trip_across_a_power_cycle() {
        let mut store = KvProvisioningStore::new(record_0_6_wifi_mqtt());
        let counts = FailureCounts {
            credentials: 3,
            network_absent: 17,
        };
        store.save_failure_counts(counts).unwrap();
        assert!(store.kv().map.get("wifi_fail_cred") == Some(&Value::U8(3)));

        let rebooted = KvProvisioningStore::new(store.kv);
        assert_eq!(rebooted.load_failure_counts().unwrap(), counts);
        assert!(rebooted.load().unwrap().is_some(), "record untouched");
    }

    #[test]
    fn zero_counts_remove_their_keys() {
        let mut store = KvProvisioningStore::new(record_0_6_wifi_mqtt());
        store
            .save_failure_counts(FailureCounts {
                credentials: 2,
                network_absent: 0,
            })
            .unwrap();
        assert!(store.kv().map.contains_key("wifi_fail_cred"));
        assert!(!store.kv().map.contains_key("wifi_fail_noap"));

        store.clear_failure_counts().unwrap();
        assert!(
            store.kv().map == record_0_6_wifi_mqtt().map,
            "0.6.x key set"
        );
        assert_eq!(store.load_failure_counts().unwrap(), FailureCounts::ZERO);
    }

    #[test]
    fn commit_clears_the_counts() {
        let mut store = KvProvisioningStore::new(record_0_6_wifi_mqtt());
        store
            .save_failure_counts(FailureCounts {
                credentials: 4,
                network_absent: 9,
            })
            .unwrap();
        store.save(&mqtt_config(&[])).unwrap();
        assert_eq!(store.load_failure_counts().unwrap(), FailureCounts::ZERO);
        assert_eq!(
            store.kv().writes.last().map(String::as_str),
            Some("schema_ver")
        );
    }

    /// Five boots with a mistyped password, each a fresh store over the same
    /// backend as after a power cycle: the fifth opens the fallback portal,
    /// which clears the counts and keeps the record.
    #[test]
    fn failed_boots_open_the_fallback_portal_and_keep_the_record() {
        use crate::provisioning::{FallbackDecision, FallbackPolicy, FallbackReason};
        use crate::wifi::{DisconnectReason, JoinAttempts};

        let policy = FallbackPolicy::new();
        let before = KvProvisioningStore::new(record_0_6_wifi_mqtt())
            .load()
            .unwrap();
        let mut kv = record_0_6_wifi_mqtt();
        let mut decisions = Vec::new();
        for _ in 0..5 {
            let mut store = KvProvisioningStore::new(kv);
            let mut boot = JoinAttempts::new();
            for code in [15, 15, 2] {
                boot.record(DisconnectReason::from_code(code));
            }
            let step =
                policy.record_failed_boot(store.load_failure_counts().unwrap(), boot.class());
            store.save_failure_counts(step.counts).unwrap();
            decisions.push(step.decision);
            kv = store.kv;
        }
        assert!(decisions[..4]
            .iter()
            .all(|d| *d == FallbackDecision::CarryOn));
        assert_eq!(
            decisions[4],
            FallbackDecision::FallbackPortal {
                reason: FallbackReason::Credentials,
                failures: 5
            }
        );
        let store = KvProvisioningStore::new(kv);
        assert_eq!(store.load_failure_counts().unwrap(), FailureCounts::ZERO);
        assert_eq!(store.load().unwrap(), before, "counting never erases");
    }

    /// A write fault injected by [`FlakyKv`].
    #[derive(Debug)]
    struct WriteFault;

    impl core::fmt::Display for WriteFault {
        fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
            f.write_str("injected write fault")
        }
    }

    impl core::error::Error for WriteFault {}

    /// A [`MemKv`] whose write number `fail_at` fails, counting `set_*` and
    /// `remove` calls from one; `0` never fails.
    /// A failing `set_str` erases the key first, as ESP-IDF's string writer
    /// does; a failing `set_u8` or `remove` changes nothing.
    struct FlakyKv {
        inner: MemKv,
        writes: usize,
        fail_at: usize,
    }

    impl FlakyKv {
        fn new(inner: MemKv, fail_at: usize) -> Self {
            Self {
                inner,
                writes: 0,
                fail_at,
            }
        }

        fn write(&mut self) -> Result<(), WriteFault> {
            self.writes += 1;
            if self.writes == self.fail_at {
                Err(WriteFault)
            } else {
                Ok(())
            }
        }
    }

    impl ProvisioningKv for FlakyKv {
        type Error = WriteFault;

        fn get_u8(&self, key: &str) -> Result<Option<u8>, Self::Error> {
            Ok(self.inner.get_u8(key).unwrap())
        }

        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), Self::Error> {
            self.write()?;
            self.inner.set_u8(key, value).unwrap();
            Ok(())
        }

        fn get_str(&self, key: &str) -> Result<Option<String>, Self::Error> {
            Ok(self.inner.get_str(key).unwrap())
        }

        fn set_str(&mut self, key: &str, value: &str) -> Result<(), Self::Error> {
            if let Err(fault) = self.write() {
                self.inner.remove(key).unwrap();
                return Err(fault);
            }
            self.inner.set_str(key, value).unwrap();
            Ok(())
        }

        fn remove(&mut self, key: &str) -> Result<(), Self::Error> {
            self.write()?;
            self.inner.remove(key).unwrap();
            Ok(())
        }
    }

    /// An erase that fails at any of its removals reports `Err`, and a retry
    /// with a healthy backend finishes it: the extras index stays until every
    /// extra it names is gone, so no indexed value is left behind.
    #[test]
    fn a_failed_erase_reports_err_and_a_retry_finishes_it() {
        let mut failing_steps = 0;
        for fail_at in 1..=CANONICAL_KEYS.len() + 8 {
            let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), fail_at));
            let first = store.erase_all();
            if first.is_ok() {
                continue;
            }
            failing_steps += 1;
            if fail_at == 1 {
                assert!(
                    store.is_provisioned().unwrap(),
                    "a failed schema_ver removal leaves the record provisioned"
                );
            }
            if !store.kv().inner.map.contains_key("extras_idx") {
                assert!(
                    !store.kv().inner.map.keys().any(|k| k.starts_with("x_")),
                    "write {fail_at}: an extra outlived its index"
                );
            }
            store.kv_mut().fail_at = 0;
            store.erase_all().unwrap();
            assert!(!store.is_provisioned().unwrap(), "write {fail_at}");
            let left: Vec<&String> = store.kv().inner.map.keys().collect();
            assert!(left.is_empty(), "write {fail_at}: left behind {left:?}");
        }
        assert!(
            failing_steps > CANONICAL_KEYS.len(),
            "every removal was exercised"
        );
    }

    /// A WifiMqttDevice config without MQTT credentials and with a DDI token
    /// extra, saved over the 0.6 record: it clears `mqtt_user`, `mqtt_pass`
    /// and `mqtt_client`, drops the `site` and `room` extras and adds the token.
    fn cleared_credentials_config() -> ProvisioningConfig {
        let mqtt = MqttFields::from_storage_parts(
            "broker.local".try_into().unwrap(),
            8883,
            None,
            None,
            None,
        );
        ProvisioningConfig::from_storage_parts(
            "RoundNet".try_into().unwrap(),
            test_psk().try_into().unwrap(),
            "".try_into().unwrap(),
            "round-01".try_into().unwrap(),
            None,
            Some(mqtt),
            [extra(
                crate::provisioning::DDI_TOKEN_KEY,
                crate::test_support::test_token(),
            )]
            .into_iter()
            .collect(),
        )
    }

    /// The keys the 0.6 record holds that [`cleared_credentials_config`]
    /// clears; none may survive a save that reports success.
    const CLEARED_KEYS: [&str; 5] = ["mqtt_user", "mqtt_pass", "mqtt_client", "x_site", "x_room"];

    /// A save that fails at any of its writes or removals reports `Err`, and
    /// a save that reports `Ok` holds exactly the new record: no cleared MQTT
    /// credential and no dropped extra survives it. After a failure, a retry
    /// with a healthy backend finishes the save.
    #[test]
    fn a_save_that_reports_ok_never_keeps_a_cleared_credential() {
        let config = cleared_credentials_config();
        let mut failing_steps = 0;
        for fail_at in 1..=40 {
            let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), fail_at));
            if store.save(&config).is_err() {
                failing_steps += 1;
                store.kv_mut().fail_at = 0;
                store.save(&config).unwrap();
            }
            assert_eq!(store.load().unwrap().unwrap(), config, "write {fail_at}");
            let map = &store.kv().inner.map;
            for key in CLEARED_KEYS {
                assert!(!map.contains_key(key), "write {fail_at}: {key} survived");
            }
            assert!(
                !map.contains_key("extras_gc"),
                "write {fail_at}: inventory left"
            );
        }
        assert!(
            failing_steps > CLEARED_KEYS.len(),
            "every removal was exercised"
        );
    }

    /// A save cut at any write, its last write applied or lost, followed by a
    /// reboot and a successful erase leaves no key behind: the inventory
    /// names every extra the save wrote before the index did, the DDI token
    /// included.
    #[test]
    fn an_interrupted_save_then_erase_leaves_no_token() {
        let config = cleared_credentials_config();
        let start = record_0_6_wifi_mqtt();
        let token_key = extra_key(crate::provisioning::DDI_TOKEN_KEY);
        let total = write_count(&start, &|s| {
            let _ = s.save(&config);
        });
        for cut_at in 1..=total {
            for applied in [true, false] {
                let mut store = KvProvisioningStore::new(CutKv::new(
                    MemKv {
                        map: start.map.clone(),
                        writes: Vec::new(),
                    },
                    cut_at,
                    applied,
                ));
                let _ = store.save(&config);
                let mut rebooted = KvProvisioningStore::new(MemKv {
                    map: store.kv.inner.map.clone(),
                    writes: Vec::new(),
                });
                rebooted.erase_all().unwrap();
                let ctx = format!("write {cut_at} applied={applied}");
                assert!(
                    !rebooted.kv().map.contains_key(&token_key),
                    "{ctx}: token survived"
                );
                let left: Vec<&String> = rebooted.kv().map.keys().collect();
                assert!(left.is_empty(), "{ctx}: left behind {left:?}");
            }
        }
    }

    /// A config whose extra name holds a comma is refused before any write,
    /// whatever built it: the comma-joined index would split the name in two.
    #[test]
    fn a_comma_in_an_extra_name_is_refused_before_any_write() {
        let start = record_0_6_wifi_mqtt();
        let mut store = KvProvisioningStore::new(MemKv {
            map: start.map.clone(),
            writes: Vec::new(),
        });
        assert!(store
            .save(&mqtt_config(&[("room,floor", "attic")]))
            .is_err());
        assert!(
            store.kv().writes.is_empty(),
            "wrote {:?}",
            store.kv().writes
        );
        assert!(store.kv().map == start.map, "the backend changed");
        assert!(!store.kv().map.contains_key("x_room,floor"));
    }

    /// A save cut at any write, then a retry of the same save cut at any
    /// write, then a successful erase leaves no key: the retry never rewrites
    /// an unchanged inventory, so the only list of the first save's extras is
    /// never at risk.
    #[test]
    fn an_interrupted_save_then_an_interrupted_retry_then_erase_leaves_no_token() {
        let config = cleared_credentials_config();
        let start = record_0_6_wifi_mqtt();
        let save = |s: &mut KvProvisioningStore<CutKv>| {
            let _ = s.save(&config);
        };
        let first_total = write_count(&start, &save);
        for first_cut in 1..=first_total {
            for first_applied in [true, false] {
                let mut first = KvProvisioningStore::new(CutKv::new(
                    MemKv {
                        map: start.map.clone(),
                        writes: Vec::new(),
                    },
                    first_cut,
                    first_applied,
                ));
                save(&mut first);
                let after_first = MemKv {
                    map: first.kv.inner.map.clone(),
                    writes: Vec::new(),
                };
                let retry_total = write_count(&after_first, &save);
                for retry_cut in 1..=retry_total {
                    for retry_applied in [true, false] {
                        let mut retry = KvProvisioningStore::new(CutKv::new(
                            MemKv {
                                map: after_first.map.clone(),
                                writes: Vec::new(),
                            },
                            retry_cut,
                            retry_applied,
                        ));
                        save(&mut retry);
                        let mut rebooted = KvProvisioningStore::new(MemKv {
                            map: retry.kv.inner.map.clone(),
                            writes: Vec::new(),
                        });
                        rebooted.erase_all().unwrap();
                        let left: Vec<&String> = rebooted.kv().map.keys().collect();
                        assert!(
                            left.is_empty(),
                            "first {first_cut}/{first_applied}, retry {retry_cut}/{retry_applied}: left {left:?}"
                        );
                    }
                }
            }
        }
    }

    /// The same double interruption with a retry whose failing string write
    /// erases the key first (the behaviour the trait now forbids, kept here as
    /// a pessimistic model): an unchanged inventory is not rewritten, so even
    /// such a backend loses no extra.
    #[test]
    fn a_retry_with_an_erase_first_failure_still_leaves_no_token() {
        let config = cleared_credentials_config();
        let start = record_0_6_wifi_mqtt();
        let save = |s: &mut KvProvisioningStore<CutKv>| {
            let _ = s.save(&config);
        };
        let first_total = write_count(&start, &save);
        for first_cut in 1..=first_total {
            for first_applied in [true, false] {
                let mut first = KvProvisioningStore::new(CutKv::new(
                    MemKv {
                        map: start.map.clone(),
                        writes: Vec::new(),
                    },
                    first_cut,
                    first_applied,
                ));
                save(&mut first);
                for fail_at in 1..=40 {
                    let mut retry = KvProvisioningStore::new(FlakyKv::new(
                        MemKv {
                            map: first.kv.inner.map.clone(),
                            writes: Vec::new(),
                        },
                        fail_at,
                    ));
                    let _ = retry.save(&config);
                    let mut rebooted = KvProvisioningStore::new(MemKv {
                        map: retry.kv().inner.map.clone(),
                        writes: Vec::new(),
                    });
                    rebooted.erase_all().unwrap();
                    let left: Vec<&String> = rebooted.kv().map.keys().collect();
                    assert!(
                        left.is_empty(),
                        "first {first_cut}/{first_applied}, retry fail {fail_at}: left {left:?}"
                    );
                }
            }
        }
    }

    /// A record written before 0.10.0 with a comma extra name: the value sits
    /// under `x_room,floor`, and the index `site,room,floor` reads back as
    /// three names.
    fn record_with_a_comma_extra() -> MemKv {
        let mut kv = record_0_6_wifi_mqtt();
        kv.map.remove("x_room");
        kv.put_str("x_room,floor", "attic");
        kv.put_str("extras_idx", "site,room,floor");
        kv
    }

    #[test]
    fn candidate_names_cover_every_contiguous_run_within_the_name_cap() {
        let names = candidate_names("site,room,floor");
        for name in ["site", "room", "floor", "site,room", "room,floor"] {
            assert!(names.contains(&name.to_string()), "{name}");
        }
        assert!(
            names
                .iter()
                .all(|n| n.len() <= crate::provisioning::EXTRA_KEY_MAX_LEN),
            "{names:?}"
        );
        assert!(candidate_names("").is_empty());
    }

    /// An erase on an upgraded device removes an extra a pre-0.10.0 firmware
    /// stored under a comma name, checked on the backend key itself.
    #[test]
    fn erase_removes_a_pre_0_10_comma_extra() {
        let mut store = KvProvisioningStore::new(record_with_a_comma_extra());
        store.erase_all().unwrap();
        assert!(!store.kv().map.contains_key("x_room,floor"));
        let left: Vec<&String> = store.kv().map.keys().collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// A save over such a record drops the comma extra too, so a later erase
    /// cannot miss it either.
    #[test]
    fn save_over_a_pre_0_10_comma_extra_removes_it() {
        let mut store = KvProvisioningStore::new(record_with_a_comma_extra());
        store.save(&mqtt_config(&[("site", "lab")])).unwrap();
        assert!(!store.kv().map.contains_key("x_room,floor"));
        assert!(store.kv().map.contains_key("x_site"));
        store.erase_all().unwrap();
        let left: Vec<&String> = store.kv().map.keys().collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// The journaled Wi-Fi replacement makes six writes that can fail it
    /// (two backups, the marker, the new pair, the marker removal); a fault
    /// at any of them leaves the old record readable, a fault in the
    /// best-effort cleanup after them does not fail the replacement.
    #[test]
    fn a_failed_wifi_replacement_keeps_the_old_record() {
        let before = KvProvisioningStore::new(record_0_6_wifi_mqtt())
            .load()
            .unwrap()
            .unwrap();
        let new_pass = format!("{}-new", test_psk());
        for fail_at in 1..=12 {
            let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), fail_at));
            let result = store.save_wifi_credentials("NewNet", &new_pass);
            let after = store.load().unwrap().unwrap();
            assert_eq!(result.is_err(), fail_at <= 6, "write {fail_at}");
            if result.is_err() {
                assert_eq!(after, before, "write {fail_at} changed the record");
            } else {
                assert_eq!(after.wifi_ssid(), "NewNet", "write {fail_at}");
                assert_eq!(after.wifi_password(), new_pass, "write {fail_at}");
                assert_eq!(after.mqtt(), before.mqtt(), "write {fail_at}");
                assert_eq!(after.device_name(), before.device_name(), "write {fail_at}");
            }
        }
    }

    /// A retry after a failed replacement keeps the first attempt's backups
    /// and, once it succeeds, leaves no journal key behind.
    #[test]
    fn a_wifi_replacement_retry_commits_and_cleans_up() {
        let before = KvProvisioningStore::new(record_0_6_wifi_mqtt())
            .load()
            .unwrap()
            .unwrap();
        let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), 5));
        let half = format!("{}-half", test_psk());
        assert!(store.save_wifi_credentials("HalfNet", &half).is_err());
        assert_eq!(store.load().unwrap().unwrap(), before);

        let new_pass = format!("{}-new", test_psk());
        store.save_wifi_credentials("NewNet", &new_pass).unwrap();
        let after = store.load().unwrap().unwrap();
        assert_eq!(after.wifi_ssid(), "NewNet");
        assert_eq!(after.wifi_password(), new_pass);
        for key in ["wifi_ssid_old", "wifi_pass_old", "wifi_pending"] {
            assert!(!store.kv.inner.map.contains_key(key), "{key} left behind");
        }
    }

    /// A full commit after a failed Wi-Fi replacement is not shadowed by the
    /// leftover journal.
    #[test]
    fn a_full_save_after_a_failed_wifi_replacement_wins() {
        let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), 5));
        let half = format!("{}-half", test_psk());
        assert!(store.save_wifi_credentials("HalfNet", &half).is_err());

        let config = mqtt_config(&[]);
        store.save(&config).unwrap();
        assert_eq!(store.load().unwrap().unwrap(), config);
        for key in ["wifi_ssid_old", "wifi_pass_old", "wifi_pending"] {
            assert!(!store.kv.inner.map.contains_key(key), "{key} left behind");
        }
    }

    /// A full commit that fails keeps the journal of an earlier failed
    /// replacement, so the half-written pair stays hidden behind the backups.
    /// Faults at the first four writes (the Wi-Fi pair, `ota_url`,
    /// `dev_name`) leave a loadable record.
    #[test]
    fn a_failed_full_save_keeps_the_wifi_journal() {
        let before = KvProvisioningStore::new(record_0_6_wifi_mqtt())
            .load()
            .unwrap()
            .unwrap();
        let mut store = KvProvisioningStore::new(FlakyKv::new(record_0_6_wifi_mqtt(), 5));
        let half = format!("{}-half", test_psk());
        assert!(store.save_wifi_credentials("HalfNet", &half).is_err());

        for fail_in_save in 1..=4 {
            let mut retry = KvProvisioningStore::new(FlakyKv::new(
                MemKv {
                    map: store.kv.inner.map.clone(),
                    writes: Vec::new(),
                },
                fail_in_save,
            ));
            assert!(
                retry.save(&mqtt_config(&[])).is_err(),
                "write {fail_in_save}"
            );
            let after = retry.load().unwrap().unwrap();
            assert_eq!(
                after.wifi_ssid(),
                before.wifi_ssid(),
                "write {fail_in_save}"
            );
            assert_eq!(
                after.wifi_password(),
                before.wifi_password(),
                "write {fail_in_save}"
            );
        }
    }

    /// A power cut inside write number `cut_at` of a [`MemKv`]: the write lands
    /// (`applied`, the `esp-nvs` roll-forward) or not (the ESP-IDF roll-back),
    /// and every later write and read fails, as on a dead device.
    struct CutKv {
        inner: MemKv,
        writes: usize,
        cut_at: usize,
        applied: bool,
        dead: core::cell::Cell<bool>,
    }

    impl CutKv {
        fn new(inner: MemKv, cut_at: usize, applied: bool) -> Self {
            Self {
                inner,
                writes: 0,
                cut_at,
                applied,
                dead: core::cell::Cell::new(false),
            }
        }

        /// `Ok(true)` to apply this write, `Ok(false)` to drop it (and die).
        fn write(&mut self) -> Result<bool, WriteFault> {
            if self.dead.get() {
                return Err(WriteFault);
            }
            self.writes += 1;
            if self.writes == self.cut_at {
                self.dead.set(true);
                return Ok(self.applied);
            }
            Ok(true)
        }

        fn alive(&self) -> Result<(), WriteFault> {
            if self.dead.get() {
                Err(WriteFault)
            } else {
                Ok(())
            }
        }
    }

    impl ProvisioningKv for CutKv {
        type Error = WriteFault;

        fn get_u8(&self, key: &str) -> Result<Option<u8>, Self::Error> {
            self.alive()?;
            Ok(self.inner.get_u8(key).unwrap())
        }

        fn set_u8(&mut self, key: &str, value: u8) -> Result<(), Self::Error> {
            if self.write()? {
                self.inner.set_u8(key, value).unwrap();
            }
            self.alive()
        }

        fn get_str(&self, key: &str) -> Result<Option<String>, Self::Error> {
            self.alive()?;
            Ok(self.inner.get_str(key).unwrap())
        }

        fn set_str(&mut self, key: &str, value: &str) -> Result<(), Self::Error> {
            if self.write()? {
                self.inner.set_str(key, value).unwrap();
            }
            self.alive()
        }

        fn remove(&mut self, key: &str) -> Result<(), Self::Error> {
            if self.write()? {
                self.inner.remove(key).unwrap();
            }
            self.alive()
        }
    }

    /// Writes `op` makes on a store holding `start`.
    fn write_count(start: &MemKv, op: &dyn Fn(&mut KvProvisioningStore<CutKv>)) -> usize {
        let mut store = KvProvisioningStore::new(CutKv::new(
            MemKv {
                map: start.map.clone(),
                writes: Vec::new(),
            },
            0,
            true,
        ));
        op(&mut store);
        store.kv.writes
    }

    /// Runs `op` on a store holding `start`, cut inside every write once applied and once lost; `check` sees the store a reboot opens.
    fn each_cut(
        start: &MemKv,
        op: &dyn Fn(&mut KvProvisioningStore<CutKv>),
        mut check: impl FnMut(&KvProvisioningStore<MemKv>, usize, bool),
    ) {
        let total = write_count(start, op);
        assert!(total > 0);
        for cut_at in 1..=total {
            for applied in [true, false] {
                let mut store = KvProvisioningStore::new(CutKv::new(
                    MemKv {
                        map: start.map.clone(),
                        writes: Vec::new(),
                    },
                    cut_at,
                    applied,
                ));
                op(&mut store);
                let rebooted = KvProvisioningStore::new(MemKv {
                    map: store.kv.inner.map.clone(),
                    writes: Vec::new(),
                });
                check(&rebooted, cut_at, applied);
            }
        }
    }

    /// The record is read by the other tier after a tier switch (ADR 029,
    /// decision 10): a first commit cut inside any write, its last write
    /// applied or lost, reads as unprovisioned or as the whole new record.
    #[test]
    fn a_first_commit_cut_inside_any_write_reads_as_nothing_or_the_new_record() {
        let token = alloc::string::String::from(crate::test_support::test_token());
        let config = mqtt_config(&[
            (crate::provisioning::DDI_TOKEN_KEY, token.as_str()),
            ("site", "lab"),
        ]);
        each_cut(
            &MemKv::default(),
            &|s| {
                let _ = s.save(&config);
            },
            |store, cut_at, applied| match store.load() {
                Ok(None) => assert!(!store.is_provisioned().unwrap()),
                Ok(Some(loaded)) => {
                    assert_eq!(loaded, config, "write {cut_at} applied={applied}")
                }
                Err(e) => panic!("write {cut_at} applied={applied}: {e:#}"),
            },
        );
    }

    /// A Wi-Fi replacement cut inside any write reads as the old or the new
    /// pair, never a mix, and the rest of the record is untouched.
    #[test]
    fn a_wifi_replacement_cut_inside_any_write_reads_as_old_or_new() {
        let start = record_0_6_wifi_mqtt();
        let before = KvProvisioningStore::new(MemKv {
            map: start.map.clone(),
            writes: Vec::new(),
        })
        .load()
        .unwrap()
        .unwrap();
        let new_pass = format!("{}-new", test_psk());
        each_cut(
            &start,
            &|s| {
                let _ = s.save_wifi_credentials("NewNet", &new_pass);
            },
            |store, cut_at, applied| {
                let after = store.load().unwrap().unwrap();
                let pair = (after.wifi_ssid(), after.wifi_password());
                let ctx = format!("write {cut_at} applied={applied}");
                assert!(
                    pair == (before.wifi_ssid(), before.wifi_password())
                        || pair == ("NewNet", new_pass.as_str()),
                    "{ctx}: mixed pair"
                );
                assert_eq!(after.mqtt(), before.mqtt(), "{ctx}");
                assert_eq!(after.device_name(), before.device_name(), "{ctx}");
            },
        );
    }

    /// A full commit over a stored record is not atomic (the guard stays set
    /// while fields are replaced one by one), but a cut inside any write never
    /// leaves an unreadable or unprovisioned record.
    #[test]
    fn a_full_recommit_cut_inside_any_write_stays_readable() {
        let start = record_0_6_wifi_mqtt();
        let config = mqtt_config(&[("site", "lab")]);
        each_cut(
            &start,
            &|s| {
                let _ = s.save(&config);
            },
            |store, cut_at, applied| {
                let loaded = store.load();
                assert!(
                    matches!(loaded, Ok(Some(_))),
                    "write {cut_at} applied={applied}: the record is no longer readable"
                );
            },
        );
    }

    /// Without a stored record there is nothing to keep, so the replacement
    /// is refused and writes nothing.
    #[test]
    fn a_wifi_replacement_needs_a_stored_record() {
        let mut store = KvProvisioningStore::new(MemKv::default());
        let pass = format!("{}-new", test_psk());
        assert!(store.save_wifi_credentials("NewNet", &pass).is_err());
        assert!(store.kv.writes.is_empty());
    }
}
