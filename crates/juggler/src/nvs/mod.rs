//! The pure half of the tier-neutral NVS store (ADR 029).
//!
//! Both tiers keep the OTA records (namespace `ota`) and the provisioning record (namespace `rf_prov`) in the standard `nvs` partition, in ESP-IDF's NVS format.
//! The ESP-IDF tier mounts it with ESP-IDF's own NVS, the esp-hal tier with `esp-nvs`.
//! Before every mount, on both tiers, [`pre_mount`] runs the read-only [`probe`]: it classifies the partition, refuses a reading that does not match the data (wrong key, wrong mode, foreign data), writes nothing when it refuses, and only after an acceptance erases the sectors of the old esp-hal record log.
//!
//! What lives here:
//!
//! - the shared values of both tiers' `NvsPartition::open(hardware, protection)`: [`NvsProtection`], [`HmacKeyId`] and the refusal types ([`NvsOpenRefusal`]);
//! - [`guard_decision`]: the configuration step of the open, which refuses a protection the image or chip cannot provide;
//! - the [`probe`] and its classes ([`NvsClass`], [`Unreadable`], [`ProbeDecision`]);
//! - [`legacy`]: the positive recognition of a sector of the removed `FlashKv` record log;
//! - [`pre_mount`]: probe, decision and old-log sweep in one call, generic over `NorFlash`, so both tiers run the same sequence;
//! - with `nvs-encryption`: the XTS-AES-256 entry cipher ([`NvsCipher`]), the key derivation from an HMAC eFuse key ([`NvsKeys::derive`] over a tier's [`HmacUpstream`]), and the encrypting `NorFlash` layer ([`EncryptedNvsFlash`]) that sits under an unpatched `esp-nvs`.
//!
//! # Encryption
//!
//! The on-flash format is ESP-IDF v6.1 NVS encryption: every 32-byte entry is one XTS-AES-256 data unit, the tweak is its partition-relative offset, and the page header and entry-state bitmap stay in plaintext.
//! The key is `eky` then `tky`, each an HMAC-SHA256 of a fixed 32-byte message under the HMAC eFuse key ([`HMAC_MESSAGE_EKY`], [`HMAC_MESSAGE_TKY`]), as ESP-IDF's `nvs_sec_provider` derives it.
//! Neither tier generates or burns a key: a key slot whose purpose is not HMAC_UP, or that software can read, is refused ([`check_key_slot`]).
//! Experimental: [`NvsProtection::HmacKey`] has never run on hardware on either tier (no eFuse key has been burned); format, layer and probe passed bench checks on the ESP32-C3, C6 and S3 with a throwaway key on a test partition (ADR 029).
//!
//! # The probe rule
//!
//! "64 bits of verified redundancy, misses never veto" (host spike step 2): a verified item header is worth 32 bits, a string or blob whose data CRC verifies another 32, a narrow scalar in the canonical 0xFF fill another 32.
//! A reading is verified at [`ACCEPT_BITS`].
//!
//! The page check for the plaintext blind spot: a verified reading is refused as [`Unreadable::Mixed`] when a valid page holds WRITTEN entries with no hit in it and at least one of them is a stray miss ([`ProbeReport::mixed_pages`]).
//! A miss is not stray when it continues a run of orphan payload: the entries right after an erased entry, as many as the span of that entry when it verifies as an item header, up to the next blank or verified entry when it does not (a purged header is zeros).
//! That is what a torn delete leaves; without this exception the check refused the right reading on the torn-blob orphan image of step 2 and on power-cut images of the step 2 and verifier F2 sweeps (rerun 2026-12-06).
//! With it those corpora give no refusal of the right reading, and a plaintext request on verifier case E (plaintext pages beside encrypted ones) is refused.
//! Residual risk: a page of the other reading whose every WRITTEN run follows an erased entry (its first item rewritten or deleted) looks like orphan payload and is still accepted (ADR 029).

mod guard;
pub mod legacy;
mod premount;
mod probe;

#[cfg(feature = "nvs-encryption")]
mod cipher;
#[cfg(feature = "nvs-encryption")]
mod keys;
#[cfg(feature = "nvs-encryption")]
mod layer;

#[cfg(any(test, feature = "mock"))]
pub mod mock;

#[cfg(test)]
mod tests;

pub use guard::{guard_decision, IdfNvsConfig, ImageFacts};
pub use premount::{pre_mount, PreMount, PreMountError, Sweep};
pub use probe::{
    probe, Evidence, NvsClass, ProbeDecision, ProbeError, ProbeMode, ProbeReport, RequestedReading,
    Unreadable,
};

#[cfg(feature = "nvs-encryption")]
pub use cipher::NvsCipher;
#[cfg(feature = "nvs-encryption-bench-key")]
pub use keys::BenchKeyError;
#[cfg(feature = "nvs-encryption")]
pub use keys::{DeriveError, HmacUpstream, NvsKeys, HMAC_MESSAGE_EKY, HMAC_MESSAGE_TKY, KEY_SIZE};
#[cfg(feature = "nvs-encryption")]
pub use layer::{
    EncryptedFlashError, EncryptedNvsFlash, InvalidPartitionOffset, LayerCounters, LayerRefusal,
};

/// Flash sector size and NVS page size.
pub const PAGE_SIZE: usize = 4096;
/// Size of one NVS entry, which is also the XTS data unit.
pub const ENTRY_SIZE: usize = 32;
/// Page-relative offset of the first entry; 0..32 is the page header, 32..64 the entry-state bitmap.
pub const FIRST_ENTRY_OFFSET: usize = 64;
/// Entries per page.
pub const ENTRIES_PER_PAGE: usize = 126;
/// Label of the default NVS partition, the one both tiers open (as ESP-IDF's `nvs_flash_init` does).
pub const DEFAULT_PARTITION_LABEL: &str = "nvs";
/// Label of the bench-only test partition that [`NvsProtection::BenchKey`] opens instead of `nvs`.
pub const BENCH_PARTITION_LABEL: &str = "nvs_enc";
/// eFuse key purpose HMAC_UP (`ESP_EFUSE_KEY_PURPOSE_HMAC_UP` on the ESP32-C3, C6 and S3).
pub const KEY_PURPOSE_HMAC_UP: u8 = 8;
/// Verified redundancy, in bits, a reading needs before the probe accepts it.
pub const ACCEPT_BITS: u32 = 64;

/// The eFuse key block of an HMAC key: `BLOCK_KEY0` to `BLOCK_KEY5`, ESP-IDF's `hmac_key_id_t` 0 to 5.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct HmacKeyId(u8);

impl HmacKeyId {
    /// Highest key block index (`BLOCK_KEY5`).
    pub const MAX: u8 = 5;

    /// The key block `block` (0 to 5); `None` for any other value.
    pub const fn new(block: u8) -> Option<Self> {
        if block <= Self::MAX {
            Some(Self(block))
        } else {
            None
        }
    }

    /// The key block index, 0 to 5.
    pub const fn index(self) -> u8 {
        self.0
    }
}

/// How a firmware opens the NVS partition; the value both tiers' `NvsPartition::open` take.
///
/// The default is [`NvsProtection::Plaintext`].
/// A mode change on a provisioned device (plaintext to encrypted or back) is refused by the probe and never migrated.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NvsProtection {
    /// No encryption.
    #[default]
    Plaintext,
    /// ESP-IDF NVS encryption, keys derived from the HMAC_UP eFuse key in this block (ESP32-C3, C6 and S3).
    /// Experimental: unverified on hardware on both tiers until the eFuse key proof (ADR 029).
    HmacKey(HmacKeyId),
    /// Bench only: NVS encryption with the throwaway key of `NVS_BENCH_KEY`, on the test partition [`BENCH_PARTITION_LABEL`], never on `nvs`.
    #[cfg(feature = "nvs-encryption-bench-key")]
    #[doc(hidden)]
    BenchKey,
}

impl NvsProtection {
    /// The reading the probe must find for this protection.
    pub const fn requested_reading(self) -> RequestedReading {
        match self {
            Self::Plaintext => RequestedReading::Plaintext,
            _ => RequestedReading::Keyed,
        }
    }

    /// The label of the partition this protection opens: [`DEFAULT_PARTITION_LABEL`], or [`BENCH_PARTITION_LABEL`] for the bench key.
    pub const fn partition_label(self) -> &'static str {
        match self {
            #[cfg(feature = "nvs-encryption-bench-key")]
            Self::BenchKey => BENCH_PARTITION_LABEL,
            _ => DEFAULT_PARTITION_LABEL,
        }
    }
}

/// Why an open is unsupported in this image or on this chip.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unsupported {
    /// The chip has no HMAC peripheral (the classic ESP32): only plaintext is supported.
    NoHmacPeripheral,
    /// `HmacKey` was requested but the image was built without the `nvs-encryption` feature.
    EncryptionNotBuilt,
    /// The image configuration does not match the protection (ESP-IDF: `CONFIG_NVS_ENCRYPTION` and the HMAC key protection).
    ImageConfig,
    /// The key block differs from the one the image is configured with (ESP-IDF: `CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID`).
    KeyIdMismatch {
        /// The key block the image is configured with.
        configured: u8,
    },
    /// The bench key was empty or malformed at build time.
    BenchKeyMissing,
    /// `HmacKey` was requested on a chip with an HMAC peripheral, but the open was not given it (esp-hal: `NvsHardware::with_hmac`; the ESP-IDF tier never returns this).
    HmacPeripheralNotProvided,
}

/// Why the eFuse key slot cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeySlotRefusal {
    /// The block's key purpose is not HMAC_UP ([`KEY_PURPOSE_HMAC_UP`]); a blank slot is refused here too, nothing is ever burnt.
    WrongPurpose {
        /// The purpose found in eFuse.
        found: u8,
    },
    /// The key block is readable by software (`RD_DIS` not set).
    SoftwareReadable,
    /// The HMAC peripheral did not finish within the bounded wait.
    DerivationTimeout,
    /// The HMAC peripheral reported an error, or the derived keys are degenerate.
    DerivationFailed,
}

/// Why `NvsPartition::open` refused; nothing was written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvsOpenRefusal {
    /// The probe refused the requested reading; the class is the one it found.
    ///
    /// A mode change reads differently in the two directions, because only a keyed open tries both readings:
    /// a keyed open of a plaintext partition finds [`NvsClass::Plaintext`], while a plaintext open of an encrypted partition finds [`Unreadable::Mismatch`], the same class a wrong key gives.
    Probe(NvsClass),
    /// The protection is not supported by this image or chip.
    Unsupported(Unsupported),
    /// The eFuse key slot cannot be used.
    KeySlot(KeySlotRefusal),
}

/// Checks the eFuse facts of an HMAC key slot: its purpose must be HMAC_UP and software must not be able to read it.
///
/// # Errors
///
/// [`KeySlotRefusal::WrongPurpose`] for any other purpose (a blank slot included), [`KeySlotRefusal::SoftwareReadable`] when `RD_DIS` is not set.
pub fn check_key_slot(purpose: u8, read_disabled: bool) -> Result<(), KeySlotRefusal> {
    if purpose != KEY_PURPOSE_HMAC_UP {
        return Err(KeySlotRefusal::WrongPurpose { found: purpose });
    }
    if !read_disabled {
        return Err(KeySlotRefusal::SoftwareReadable);
    }
    Ok(())
}

impl core::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::NoHmacPeripheral => f.write_str("this chip has no HMAC peripheral"),
            Self::EncryptionNotBuilt => {
                f.write_str("the image was built without the nvs-encryption feature")
            }
            Self::ImageConfig => {
                f.write_str("the image configuration does not match the protection")
            }
            Self::KeyIdMismatch { configured } => {
                write!(f, "the image is configured for key block {configured}")
            }
            Self::BenchKeyMissing => f.write_str("the bench key was not set at build time"),
            Self::HmacPeripheralNotProvided => {
                f.write_str("HmacKey needs the HMAC and SHA peripherals (NvsHardware::with_hmac)")
            }
        }
    }
}

impl core::fmt::Display for KeySlotRefusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::WrongPurpose { found } => {
                write!(f, "key slot purpose is {found}, not HMAC_UP")
            }
            Self::SoftwareReadable => f.write_str("key slot is readable by software"),
            Self::DerivationTimeout => f.write_str("HMAC derivation timed out"),
            Self::DerivationFailed => f.write_str("HMAC derivation failed"),
        }
    }
}

impl core::fmt::Display for NvsOpenRefusal {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Probe(class) => write!(f, "NVS open refused, the partition reads as {class}"),
            Self::Unsupported(why) => write!(f, "NVS open unsupported: {why}"),
            Self::KeySlot(why) => write!(f, "NVS open refused: {why}"),
        }
    }
}

impl core::error::Error for NvsOpenRefusal {}

/// CRC-32 in the ESP ROM `crc32_le` convention: `init` is the previous result.
///
/// NVS starts from `0xFFFF_FFFF`; `crc32(0, data)` is the standard CRC-32 (IEEE), the checksum of the old `FlashKv` log.
/// Chunked calls compose: `crc32(crc32(i, a), b) == crc32(i, a ++ b)`.
pub(crate) fn crc32(init: u32, data: &[u8]) -> u32 {
    let mut crc = !init;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

/// A little-endian `u32` from the first four bytes of `b`.
pub(crate) fn le32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}
