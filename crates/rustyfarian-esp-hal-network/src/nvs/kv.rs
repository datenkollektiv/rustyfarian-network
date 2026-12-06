//! Typed key access to one namespace of a mounted `esp-nvs`, with the error mapping both backends ([`NvsOtaKv`](super::NvsOtaKv), [`NvsProvisioningKv`](super::NvsProvisioningKv)) share.
//!
//! Generic over the `esp-nvs` platform, so the host tests run it over a test flash.
//! Reads go by key only; nothing here enumerates keys (`esp-nvs` power-cut gaps, ADR 029).

use alloc::string::String;

use esp_nvs::error::Error as EspNvsError;
use esp_nvs::platform::Platform;
use esp_nvs::{Key, Nvs, MAX_KEY_LENGTH};
#[cfg(any(feature = "ota", test))]
use juggler::ota::persist::KvError;

/// A failure of the NVS backends of this tier; never names a key's value.
///
/// Wraps the `esp-nvs` error, which stays out of the public API (`esp-nvs` is pinned and may change).
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvsKvError {
    /// The partition is in use by another task (a second executor or core); retry.
    Busy,
    /// The key exists with another type.
    TypeMismatch,
    /// The key or the value is too long, empty, or not allowed (a NUL in a key).
    InvalidValue,
    /// The partition has no room for the value, or all namespaces are in use.
    Full,
    /// A flash operation failed; `esp-nvs` refuses every write until the next boot.
    Flash,
    /// The stored item is damaged.
    Corrupt,
    /// Any other `esp-nvs` error.
    Other,
}

impl core::fmt::Display for NvsKvError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Busy => "the NVS partition is in use by another task",
            Self::TypeMismatch => "the NVS key has another type",
            Self::InvalidValue => "the NVS key or value is not allowed",
            Self::Full => "the NVS partition is full",
            Self::Flash => {
                "an NVS flash operation failed (writes stay refused until the next boot)"
            }
            Self::Corrupt => "the NVS item is damaged",
            Self::Other => "NVS error",
        })
    }
}

impl core::error::Error for NvsKvError {}

impl From<EspNvsError> for NvsKvError {
    fn from(e: EspNvsError) -> Self {
        match e {
            EspNvsError::ItemTypeMismatch(_) => Self::TypeMismatch,
            EspNvsError::FlashFull | EspNvsError::TooManyNamespaces => Self::Full,
            EspNvsError::FlashError => Self::Flash,
            EspNvsError::CorruptedData => Self::Corrupt,
            EspNvsError::KeyTooLong
            | EspNvsError::KeyMalformed
            | EspNvsError::NamespaceTooLong
            | EspNvsError::NamespaceMalformed
            | EspNvsError::ValueTooLong => Self::InvalidValue,
            _ => Self::Other,
        }
    }
}

#[cfg(any(feature = "ota", test))]
impl From<NvsKvError> for KvError {
    fn from(e: NvsKvError) -> Self {
        KvError::new(match e {
            NvsKvError::Busy => KvError::CODE_BUSY,
            NvsKvError::TypeMismatch => KvError::CODE_TYPE_MISMATCH,
            NvsKvError::InvalidValue => KvError::CODE_INVALID_VALUE,
            NvsKvError::Full => KvError::CODE_STORE_FULL,
            NvsKvError::Flash | NvsKvError::Corrupt | NvsKvError::Other => KvError::CODE_FLASH,
        })
    }
}

/// The `esp-nvs` key of `name`; [`NvsKvError::InvalidValue`] for an empty name, one over 15 bytes or one with a NUL.
pub(crate) fn key(name: &str) -> Result<Key, NvsKvError> {
    if name.is_empty() || name.len() > MAX_KEY_LENGTH || name.as_bytes().contains(&0) {
        return Err(NvsKvError::InvalidValue);
    }
    Ok(Key::from_str(name))
}

/// "Not there" is `Ok(None)`; every other error stays one.
fn absent_is_none<T>(r: Result<T, EspNvsError>) -> Result<Option<T>, NvsKvError> {
    match r {
        Ok(v) => Ok(Some(v)),
        Err(EspNvsError::KeyNotFound | EspNvsError::NamespaceNotFound) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

/// One namespace of a mounted `esp-nvs`.
#[derive(Clone, Copy)]
pub(crate) struct Namespace(Key);

impl Namespace {
    /// The namespace `name`; a name over 15 bytes fails at compile time in a `const`.
    pub(crate) const fn from_static(name: &'static str) -> Self {
        Self(Key::from_str(name))
    }

    /// The namespace `name` (1 to 15 bytes, no NUL); [`NvsKvError::InvalidValue`] otherwise.
    #[cfg_attr(
        not(feature = "ota"),
        allow(dead_code, reason = "used by NvsOtaKv::open_in")
    )]
    pub(crate) fn new(name: &str) -> Result<Self, NvsKvError> {
        key(name).map(Self)
    }

    pub(crate) fn get_u8<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
    ) -> Result<Option<u8>, NvsKvError> {
        absent_is_none(nvs.get::<u8>(&self.0, &key(name)?))
    }

    #[cfg_attr(
        not(any(feature = "ota", test)),
        allow(dead_code, reason = "the OTA backend only")
    )]
    pub(crate) fn get_u32<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
    ) -> Result<Option<u32>, NvsKvError> {
        absent_is_none(nvs.get::<u32>(&self.0, &key(name)?))
    }

    pub(crate) fn get_str<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
    ) -> Result<Option<String>, NvsKvError> {
        absent_is_none(nvs.get::<String>(&self.0, &key(name)?))
    }

    pub(crate) fn set_u8<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
        value: u8,
    ) -> Result<(), NvsKvError> {
        Ok(nvs.set(&self.0, &key(name)?, value)?)
    }

    #[cfg_attr(
        not(any(feature = "ota", test)),
        allow(dead_code, reason = "the OTA backend only")
    )]
    pub(crate) fn set_u32<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
        value: u32,
    ) -> Result<(), NvsKvError> {
        Ok(nvs.set(&self.0, &key(name)?, value)?)
    }

    /// One replace: `esp-nvs` writes the new entry before it erases the old one, so a cut keeps one of the two.
    pub(crate) fn set_str<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
        value: &str,
    ) -> Result<(), NvsKvError> {
        if value.as_bytes().contains(&0) {
            return Err(NvsKvError::InvalidValue);
        }
        Ok(nvs.set(&self.0, &key(name)?, value)?)
    }

    /// An absent key (or namespace) is `Ok`.
    pub(crate) fn remove<P: Platform>(
        &self,
        nvs: &mut Nvs<P>,
        name: &str,
    ) -> Result<(), NvsKvError> {
        match nvs.delete(&self.0, &key(name)?) {
            Ok(()) | Err(EspNvsError::KeyNotFound | EspNvsError::NamespaceNotFound) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

/// The namespace `rf_prov` of the provisioning record.
#[cfg(any(feature = "provisioning", test))]
pub(crate) const PROVISIONING: Namespace =
    Namespace::from_static(juggler::provisioning::kv_store::NVS_NAMESPACE);

/// The `OtaKv` contract over the namespace `ota`: the method bodies of [`NvsOtaKv`](super::NvsOtaKv), generic so the host tests run them.
#[cfg(any(feature = "ota", test))]
pub(crate) mod ota {
    use alloc::string::String;

    use esp_nvs::platform::Platform;
    use esp_nvs::Nvs;
    use juggler::ota::persist::{KvError, KvStr, NVS_NAMESPACE};

    use super::{Namespace, NvsKvError};

    /// The namespace `ota`.
    pub(crate) const NS: Namespace = Namespace::from_static(NVS_NAMESPACE);

    /// Longest string of the namespace (`KvStr`), as the ESP-IDF tier's backend.
    const STR_MAX: usize = 32;

    fn kv_str(text: String) -> Result<KvStr, KvError> {
        if !text.is_ascii() {
            return Err(KvError::new(KvError::CODE_INVALID_VALUE));
        }
        KvStr::try_from(text.as_str()).map_err(|_| KvError::new(KvError::CODE_INVALID_VALUE))
    }

    pub(crate) fn get_u8<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
    ) -> Result<Option<u8>, KvError> {
        Ok(ns.get_u8(nvs, key)?)
    }

    pub(crate) fn get_u32<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
    ) -> Result<Option<u32>, KvError> {
        Ok(ns.get_u32(nvs, key)?)
    }

    /// A stored string that is not ASCII or longer than 32 bytes is `CODE_INVALID_VALUE`, never truncated.
    pub(crate) fn get_str<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
    ) -> Result<Option<KvStr>, KvError> {
        ns.get_str(nvs, key)?.map(kv_str).transpose()
    }

    pub(crate) fn set_u8<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
        value: u8,
    ) -> Result<(), KvError> {
        Ok(ns.set_u8(nvs, key, value)?)
    }

    pub(crate) fn set_u32<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
        value: u32,
    ) -> Result<(), KvError> {
        Ok(ns.set_u32(nvs, key, value)?)
    }

    pub(crate) fn set_str<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
        value: &str,
    ) -> Result<(), KvError> {
        if !value.is_ascii() || value.len() > STR_MAX {
            return Err(NvsKvError::InvalidValue.into());
        }
        Ok(ns.set_str(nvs, key, value)?)
    }

    pub(crate) fn remove<P: Platform>(
        ns: &Namespace,
        nvs: &mut Nvs<P>,
        key: &str,
    ) -> Result<(), KvError> {
        Ok(ns.remove(nvs, key)?)
    }
}
