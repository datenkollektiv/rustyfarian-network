//! The configuration step of both tiers' `NvsPartition::open`: does this image and chip support the requested protection at all?

use super::{HmacKeyId, NvsProtection, Unsupported};

/// The ESP-IDF image configuration of NVS encryption, as the ESP-IDF tier reads it from its sdkconfig.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdfNvsConfig {
    /// `CONFIG_NVS_ENCRYPTION`: ESP-IDF's `nvs_flash_init` encrypts the default `nvs` partition.
    pub encryption: bool,
    /// `CONFIG_NVS_SEC_KEY_PROTECT_USING_HMAC`: the keys are derived from an HMAC eFuse key.
    pub hmac_scheme: bool,
    /// `CONFIG_NVS_SEC_HMAC_EFUSE_KEY_ID`, when the HMAC scheme is configured and the value is a key block (0 to 5).
    pub hmac_key_id: Option<u8>,
}

/// What an image and its chip offer for NVS encryption; the input of [`guard_decision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImageFacts {
    /// The tier crate was built with its `nvs-encryption` feature.
    pub encryption_built: bool,
    /// The chip has an HMAC peripheral (ESP32-C3, C6 and S3; not the classic ESP32).
    pub hmac_peripheral: bool,
    /// The ESP-IDF image configuration; `None` on the esp-hal tier, which has none.
    pub idf: Option<IdfNvsConfig>,
}

/// Decides whether `protection` can be opened by this image, before anything is read: the first step of `NvsPartition::open` on both tiers.
///
/// - [`NvsProtection::Plaintext`] needs nothing, except that an ESP-IDF image must not be built with `CONFIG_NVS_ENCRYPTION` (its `nvs_flash_init` would then run the key scheme, and could burn a key).
/// - [`NvsProtection::HmacKey`] needs the `nvs-encryption` feature, an HMAC peripheral and, on ESP-IDF, an image configured for NVS encryption with the HMAC scheme and this key block.
/// - The bench key needs, on ESP-IDF, an image without `CONFIG_NVS_ENCRYPTION`: a bench image never encrypts `nvs`.
///
/// # Errors
///
/// The [`Unsupported`] reason of the first check that fails, in the order above.
pub fn guard_decision(protection: NvsProtection, facts: &ImageFacts) -> Result<(), Unsupported> {
    let idf_encrypts_nvs = facts.idf.is_some_and(|c| c.encryption);
    match protection {
        NvsProtection::Plaintext => {
            if idf_encrypts_nvs {
                return Err(Unsupported::ImageConfig);
            }
            Ok(())
        }
        NvsProtection::HmacKey(key_id) => hmac_key(key_id, facts),
        #[cfg(feature = "nvs-encryption-bench-key")]
        NvsProtection::BenchKey => {
            if idf_encrypts_nvs {
                return Err(Unsupported::ImageConfig);
            }
            Ok(())
        }
    }
}

fn hmac_key(key_id: HmacKeyId, facts: &ImageFacts) -> Result<(), Unsupported> {
    if !facts.encryption_built {
        return Err(Unsupported::EncryptionNotBuilt);
    }
    if !facts.hmac_peripheral {
        return Err(Unsupported::NoHmacPeripheral);
    }
    let Some(idf) = facts.idf else {
        return Ok(());
    };
    if !(idf.encryption && idf.hmac_scheme) {
        return Err(Unsupported::ImageConfig);
    }
    match idf.hmac_key_id {
        Some(configured) if configured == key_id.index() => Ok(()),
        Some(configured) => Err(Unsupported::KeyIdMismatch { configured }),
        None => Err(Unsupported::ImageConfig),
    }
}
