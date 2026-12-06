//! The NVS XTS keys and their derivation from an HMAC eFuse key.

use zeroize::{Zeroize, Zeroizing};

use super::HmacKeyId;

/// Size of the XTS key: `eky` (data key) followed by `tky` (tweak key).
pub const KEY_SIZE: usize = 64;

const fn repeat_word(word: [u8; 4]) -> [u8; 32] {
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = word[i % 4];
        i += 1;
    }
    out
}

/// The message whose HMAC under the eFuse key is `eky`: ESP-IDF's `EKEY_SEED` `0xAEBE5A5A`, eight times, little endian.
pub const HMAC_MESSAGE_EKY: [u8; 32] = repeat_word(0xAEBE_5A5Au32.to_le_bytes());
/// The message whose HMAC under the eFuse key is `tky`: ESP-IDF's `TKEY_SEED` `0xCEDEA5A5`, eight times, little endian.
pub const HMAC_MESSAGE_TKY: [u8; 32] = repeat_word(0xCEDE_A5A5u32.to_le_bytes());

/// HMAC-SHA256 under an eFuse key block, as a tier's hardware computes it (HMAC upstream mode).
///
/// The ESP-IDF tier calls `esp_hmac_calculate`; the esp-hal tier drives the HMAC peripheral with a bounded wait.
/// The key never leaves the eFuse block.
pub trait HmacUpstream {
    /// The tier's error.
    type Error;

    /// Writes HMAC-SHA256(key in block `key_id`, `message`) to `out`.
    ///
    /// # Errors
    ///
    /// The tier's error when the peripheral fails or does not finish in time; `out` is then unspecified.
    fn hmac_sha256(
        &mut self,
        key_id: HmacKeyId,
        message: &[u8; 32],
        out: &mut [u8; 32],
    ) -> Result<(), Self::Error>;
}

/// Why [`NvsKeys::derive`] failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeriveError<E> {
    /// The HMAC upstream failed.
    Upstream(E),
    /// The two derived halves are equal or all zero: the upstream returned no HMAC (ESP-IDF asserts the same).
    Degenerate,
}

/// The 64-byte NVS XTS key: `eky` (bytes 0..32, data key) then `tky` (bytes 32..64, tweak key).
///
/// Zeroed on drop; `Debug` prints no key material; there is no accessor and no raw-key constructor.
pub struct NvsKeys([u8; KEY_SIZE]);

impl NvsKeys {
    /// Derives the keys as ESP-IDF's `nvs_sec_provider` does: `eky` = HMAC-SHA256(key, [`HMAC_MESSAGE_EKY`]), `tky` = HMAC-SHA256(key, [`HMAC_MESSAGE_TKY`]).
    ///
    /// # Errors
    ///
    /// [`DeriveError::Upstream`] when the HMAC fails, [`DeriveError::Degenerate`] when the halves are equal or zero.
    pub fn derive<H: HmacUpstream>(
        upstream: &mut H,
        key_id: HmacKeyId,
    ) -> Result<Self, DeriveError<H::Error>> {
        let mut keys = Self([0u8; KEY_SIZE]);
        let (eky, tky) = keys.0.split_at_mut(32);
        // Scrubbed on drop, on the error paths too.
        let mut half = Zeroizing::new([0u8; 32]);
        upstream
            .hmac_sha256(key_id, &HMAC_MESSAGE_EKY, &mut half)
            .map_err(DeriveError::Upstream)?;
        eky.copy_from_slice(&*half);
        upstream
            .hmac_sha256(key_id, &HMAC_MESSAGE_TKY, &mut half)
            .map_err(DeriveError::Upstream)?;
        tky.copy_from_slice(&*half);
        if eky == tky || eky.iter().all(|&b| b == 0) {
            return Err(DeriveError::Degenerate);
        }
        Ok(keys)
    }

    /// `eky` and `tky`, for the cipher.
    pub(super) fn halves(&self) -> (&[u8], &[u8]) {
        self.0.split_at(32)
    }

    /// Keys from 64 bytes of test entropy (`test_support::test_nvs_keys`).
    #[cfg(test)]
    pub(crate) fn from_test_entropy(bytes: [u8; KEY_SIZE]) -> Self {
        Self(bytes)
    }

    /// The raw bytes, for comparing two derivations in a test.
    #[cfg(test)]
    pub(crate) fn test_bytes(&self) -> &[u8; KEY_SIZE] {
        &self.0
    }

    /// The keys of an ESP-IDF `nvs_keys` partition image (`eky[32] tky[32]`, then the CRC-32 of those 64 bytes in the NVS convention); the known-answer test reads the generator's key file with it.
    #[cfg(test)]
    pub(crate) fn from_key_partition(image: &[u8]) -> Option<Self> {
        if image.len() < KEY_SIZE + 4 {
            return None;
        }
        let stored = super::le32(&image[KEY_SIZE..KEY_SIZE + 4]);
        if super::crc32(u32::MAX, &image[..KEY_SIZE]) != stored {
            return None;
        }
        let mut keys = Self([0u8; KEY_SIZE]);
        keys.0.copy_from_slice(&image[..KEY_SIZE]);
        Some(keys)
    }
}

impl Drop for NvsKeys {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl core::fmt::Debug for NvsKeys {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("NvsKeys(<redacted>)")
    }
}

/// Why the bench key could not be read; names no key byte.
#[cfg(feature = "nvs-encryption-bench-key")]
#[doc(hidden)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BenchKeyError {
    /// `NVS_BENCH_KEY` was empty or unset at build time.
    Missing,
    /// Not 128 hex digits long.
    Length(usize),
    /// A character is not a hex digit.
    NotHex,
}

#[cfg(feature = "nvs-encryption-bench-key")]
fn nibble(c: u8) -> Result<u8, BenchKeyError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(BenchKeyError::NotHex),
    }
}

#[cfg(feature = "nvs-encryption-bench-key")]
impl NvsKeys {
    /// Bench only: the throwaway key of `NVS_BENCH_KEY` as set when this crate was built (128 hex digits, `eky` then `tky`).
    ///
    /// This and [`NvsKeys::bench_key_into`] are the only public bench entry points; neither takes a key from the caller.
    ///
    /// # Errors
    ///
    /// [`BenchKeyError::Missing`] for an unset or empty variable, [`BenchKeyError::Length`] or [`BenchKeyError::NotHex`] for a malformed one.
    #[doc(hidden)]
    pub fn from_bench_env() -> Result<Self, BenchKeyError> {
        Self::from_bench_hex(bench_key_hex())
    }

    /// Keys from 128 hex digits (`eky` then `tky`); private, so no crate can build keys from a runtime string.
    ///
    /// # Errors
    ///
    /// [`BenchKeyError::Missing`] for an empty string, [`BenchKeyError::Length`] or [`BenchKeyError::NotHex`] for a malformed one.
    fn from_bench_hex(hex: &str) -> Result<Self, BenchKeyError> {
        let hex = hex.as_bytes();
        if hex.is_empty() {
            return Err(BenchKeyError::Missing);
        }
        if hex.len() != 2 * KEY_SIZE {
            return Err(BenchKeyError::Length(hex.len()));
        }
        let mut keys = Self([0u8; KEY_SIZE]);
        for (byte, pair) in keys.0.iter_mut().zip(hex.as_chunks::<2>().0) {
            *byte = (nibble(pair[0])? << 4) | nibble(pair[1])?;
        }
        Ok(keys)
    }

    /// Bench only: copies the throwaway key of `NVS_BENCH_KEY` into `eky` and `tky`, the two halves of ESP-IDF's `nvs_sec_cfg_t`, for the ESP-IDF tier's mount of the bench partition.
    ///
    /// This is the sole key-export path, and it exists only with the bench-only feature `nvs-encryption-bench-key`: only the build-time bench key leaves this way, a key derived from eFuse has no accessor.
    /// The caller scrubs both buffers once ESP-IDF has copied them.
    ///
    /// # Errors
    ///
    /// As [`NvsKeys::from_bench_env`]; the buffers are left untouched then.
    #[doc(hidden)]
    pub fn bench_key_into(eky: &mut [u8; 32], tky: &mut [u8; 32]) -> Result<(), BenchKeyError> {
        let keys = Self::from_bench_env()?;
        let (e, t) = keys.halves();
        eky.copy_from_slice(e);
        tky.copy_from_slice(t);
        Ok(())
    }
}

/// `NVS_BENCH_KEY` at build time; empty when unset. Never a literal key.
#[cfg(feature = "nvs-encryption-bench-key")]
fn bench_key_hex() -> &'static str {
    option_env!("NVS_BENCH_KEY").unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Failing;

    impl HmacUpstream for Failing {
        type Error = &'static str;

        fn hmac_sha256(
            &mut self,
            _key_id: HmacKeyId,
            _message: &[u8; 32],
            _out: &mut [u8; 32],
        ) -> Result<(), Self::Error> {
            Err("peripheral busy")
        }
    }

    /// An upstream that ignores the message: both halves come out equal (bytes from test entropy, never a literal).
    struct Constant;

    impl HmacUpstream for Constant {
        type Error = ();

        fn hmac_sha256(
            &mut self,
            _key_id: HmacKeyId,
            _message: &[u8; 32],
            out: &mut [u8; 32],
        ) -> Result<(), Self::Error> {
            out.copy_from_slice(&crate::test_support::test_entropy_bytes(30)[..32]);
            Ok(())
        }
    }

    #[test]
    fn the_messages_are_esp_idfs_seeds_in_little_endian() {
        assert_eq!(HMAC_MESSAGE_EKY[..4], [0x5A, 0x5A, 0xBE, 0xAE]);
        assert_eq!(HMAC_MESSAGE_TKY[..4], [0xA5, 0xA5, 0xDE, 0xCE]);
        assert!(HMAC_MESSAGE_EKY
            .chunks(4)
            .all(|w| w == &HMAC_MESSAGE_EKY[..4]));
        assert!(HMAC_MESSAGE_TKY
            .chunks(4)
            .all(|w| w == &HMAC_MESSAGE_TKY[..4]));
    }

    #[test]
    fn upstream_errors_and_degenerate_halves_are_refused() {
        let id = HmacKeyId::new(0).unwrap();
        assert_eq!(
            NvsKeys::derive(&mut Failing, id).unwrap_err(),
            DeriveError::Upstream("peripheral busy")
        );
        assert_eq!(
            NvsKeys::derive(&mut Constant, id).unwrap_err(),
            DeriveError::Degenerate
        );
    }

    #[cfg(feature = "nvs-encryption-bench-key")]
    #[test]
    fn bench_hex_is_checked_and_names_no_byte() {
        // Malformed inputs are built at run time from test entropy, never written as literals.
        let empty = alloc::string::String::new();
        assert_eq!(
            NvsKeys::from_bench_hex(&empty).unwrap_err(),
            BenchKeyError::Missing
        );
        let short: alloc::string::String = crate::test_support::test_entropy_bytes(31)[..2]
            .iter()
            .map(|b| alloc::format!("{b:02x}"))
            .collect::<alloc::string::String>()
            .chars()
            .take(3)
            .collect();
        assert_eq!(
            NvsKeys::from_bench_hex(&short).unwrap_err(),
            BenchKeyError::Length(3)
        );
        let bad: alloc::string::String = core::iter::repeat_n('g', 128).collect();
        assert_eq!(
            NvsKeys::from_bench_hex(&bad).unwrap_err(),
            BenchKeyError::NotHex
        );
        let keys = crate::test_support::test_nvs_keys(7);
        let hex: alloc::string::String = keys
            .test_bytes()
            .iter()
            .map(|b| alloc::format!("{b:02X}"))
            .collect();
        let parsed = NvsKeys::from_bench_hex(&hex).unwrap();
        assert_eq!(parsed.test_bytes(), keys.test_bytes());
    }
}
