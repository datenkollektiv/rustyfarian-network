//! The NVS partition of this tier (ADR 029): one [`NvsPartition`] handle per boot, opened as `NvsPartition::open(hardware, protection)` like on the ESP-IDF tier (ADR 022; only the hardware argument differs).
//!
//! Both tiers keep the OTA records (namespace `ota`) and the provisioning record (namespace `rf_prov`) in the standard `nvs` partition, in ESP-IDF's NVS format.
//! This tier mounts it with `esp-nvs` (pinned `=0.6.3`, no chip features) over the [`SharedFlash`]; the ESP-IDF tier mounts it with ESP-IDF's own NVS.
//!
//! [`NvsPartition::open`] runs, in order, and writes nothing before step 4:
//!
//! 1. the protection check: [`NvsProtection::Plaintext`] needs nothing; [`NvsProtection::HmacKey`] needs the `nvs-encryption` feature, an ESP32-C3, C6 or S3, the HMAC peripherals ([`NvsHardware::with_hmac`]), an HMAC_UP key slot that software cannot read, and derives the keys from it;
//! 2. the partition lookup: the partition labelled `nvs` with subtype `nvs` in the partition table, as ESP-IDF's `nvs_flash_init` finds it;
//! 3. the read-only probe ([`juggler::nvs::pre_mount`]): a reading that does not match the data (wrong key, wrong mode, foreign data) is refused with [`NvsOpenRefusal::Probe`];
//! 4. on acceptance, the sweep of the old esp-hal record log (`FlashKv`, removed in 0.10.0): its sectors are recognised positively and erased, nothing else is (see [`Sweep`]);
//! 5. the mount: `esp-nvs`, purge off in plaintext mode (see Tier gaps), on in encrypted mode through juggler's encrypting layer.
//!
//! The stores take the handle: `ota::open_records(&nvs)` (with `ota-ddi`), [`NvsOtaKv::open`] (with `ota`) and `provisioning::ProvisioningStore::open(&nvs)` (with `provisioning`).
//! They share the one mounted `esp-nvs` behind a lock that never masks interrupts while a store call runs; a call that finds it taken (a second executor or core) fails with [`NvsKvError::Busy`] and changes nothing.
//!
//! # The old record log
//!
//! A board that ran an esp-hal image before 0.10.0 holds the old record log in `nvs`; its records are not migrated, the device is re-provisioned (ADR 029).
//! The first open erases those sectors when the partition holds a valid NVS page beside them, or nothing else.
//! Beside a sector that is neither blank nor recognised (a torn old-log write, a header-only page) it waits ([`Sweep::Deferred`]): the mount goes ahead and the next open after the first NVS write sweeps.
//! A partition that stays deferred, or a refused one whose only content is the old log and more than one damaged sector, is cleared by erasing the `nvs` row once: `espflash erase-parts` with the image's partition table and the label `nvs`, or `just erase-flash` (everything).
//!
//! # Encryption
//!
//! `nvs-encryption` adds [`NvsProtection::HmacKey`] (ESP-IDF v6.1 NVS encryption, keys derived from an HMAC_UP eFuse key by the HMAC peripheral).
//! The HMAC path of this tier is **unverified on hardware** (no board here carries an HMAC_UP key; the proof is a roadmap item).
//! Nothing here generates or burns a key, and the default `nvs` partition is never encrypted by the bench.
//!
//! # Tier gaps (ADR 022)
//!
//! The classic ESP32 has no HMAC peripheral: `HmacKey` is refused there with [`Unsupported::NoHmacPeripheral`] on both tiers.
//! On the ESP32-C3, C6 and S3 an `HmacKey` open without [`NvsHardware::with_hmac`] is refused with [`Unsupported::HmacPeripheralNotProvided`]; the ESP-IDF tier needs no peripheral argument.
//! After an `esp-nvs` flash error every later write of this boot is refused ([`NvsKvError::Flash`]); the ESP-IDF tier has no such state.
//! In plaintext mode `esp-nvs` runs with purge off (ADR 029, decision 11), so an overwritten or erased value, a credential included, stays readable on flash until its page is reclaimed; ESP-IDF v6.1 zeroes erased entries.
//! A full wipe needs the `nvs` row erased.

pub use juggler::nvs::{
    HmacKeyId, KeySlotRefusal, NvsClass, NvsOpenRefusal, NvsProtection, ProbeReport, Sweep,
    Unreadable, Unsupported,
};

// The backends use the namespace accessors; an `nvs` build without `ota` and `provisioning` has no store.
#[cfg_attr(
    not(any(feature = "ota", feature = "provisioning", test)),
    allow(dead_code, reason = "no store in this build")
)]
mod kv;
pub use kv::NvsKvError;

#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
#[cfg_attr(
    not(any(feature = "ota", feature = "provisioning")),
    allow(dead_code, reason = "no store in this build")
)]
mod flash;
#[cfg(all(
    feature = "nvs-encryption",
    any(feature = "esp32c3", feature = "esp32c6", feature = "esp32s3")
))]
mod hmac;
#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
#[cfg_attr(
    not(any(feature = "ota", feature = "provisioning")),
    allow(dead_code, reason = "no store in this build")
)]
mod partition;

#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
pub use crate::flash::{SharedFlash, SharedFlashTaken};
#[cfg(all(
    feature = "ota",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub use partition::NvsOtaKv;
#[cfg(all(
    feature = "provisioning",
    any(
        feature = "esp32c3",
        feature = "esp32c6",
        feature = "esp32",
        feature = "esp32s3"
    )
))]
pub use partition::NvsProvisioningKv;
#[cfg(any(
    feature = "esp32c3",
    feature = "esp32c6",
    feature = "esp32",
    feature = "esp32s3"
))]
pub use partition::{NvsHardware, NvsOpenError, NvsPartition};

// The open-once slot; host-tested on its own, since `partition` needs a chip.
#[cfg_attr(
    not(any(
        test,
        all(
            any(feature = "ota", feature = "provisioning"),
            any(
                feature = "esp32c3",
                feature = "esp32c6",
                feature = "esp32",
                feature = "esp32s3"
            )
        )
    )),
    allow(dead_code, reason = "used by `partition` only")
)]
mod slot;

#[cfg(test)]
mod tests;
