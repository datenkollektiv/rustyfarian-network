//! XTS-AES-256 for NVS entries, as ESP-IDF v6.1 `nvs_encrypted_partition.cpp` does it.

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockDecrypt, BlockEncrypt, KeyInit};
use aes::{Aes256, Block};
use zeroize::Zeroize;

use super::{NvsKeys, ENTRY_SIZE};

/// XTS-AES-256 with a fixed 32-byte data unit: one NVS entry is two AES blocks, no ciphertext stealing.
///
/// The tweak is the byte offset of the entry relative to the partition start (`page * 4096 + 64 + index * 32`) as a little-endian `u32` in a zeroed 16-byte block.
/// The AES key schedules are zeroed on drop (`aes` feature `zeroize`); `Debug` prints no key material.
pub struct NvsCipher {
    data: Aes256,
    tweak: Aes256,
}

impl NvsCipher {
    /// Expands both AES-256 key schedules: `eky` for the data, `tky` for the tweak.
    pub fn new(keys: &NvsKeys) -> Self {
        let (eky, tky) = keys.halves();
        Self {
            data: Aes256::new(GenericArray::from_slice(eky)),
            tweak: Aes256::new(GenericArray::from_slice(tky)),
        }
    }

    /// Encrypts one entry in place; `entry_offset` is partition-relative.
    pub fn encrypt_entry(&self, entry_offset: u32, entry: &mut [u8; ENTRY_SIZE]) {
        self.crypt(entry_offset, entry, true);
    }

    /// Decrypts one entry in place; `entry_offset` is partition-relative.
    pub fn decrypt_entry(&self, entry_offset: u32, entry: &mut [u8; ENTRY_SIZE]) {
        self.crypt(entry_offset, entry, false);
    }

    fn crypt(&self, entry_offset: u32, entry: &mut [u8; ENTRY_SIZE], encrypt: bool) {
        let mut t = [0u8; 16];
        t[..4].copy_from_slice(&entry_offset.to_le_bytes());
        self.tweak.encrypt_block(Block::from_mut_slice(&mut t));
        for half in entry.as_chunks_mut::<16>().0 {
            xor(half, &t);
            if encrypt {
                self.data.encrypt_block(Block::from_mut_slice(half));
            } else {
                self.data.decrypt_block(Block::from_mut_slice(half));
            }
            xor(half, &t);
            gf_double(&mut t);
        }
        t.zeroize();
    }
}

impl core::fmt::Debug for NvsCipher {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("NvsCipher(<redacted>)")
    }
}

fn xor(block: &mut [u8], t: &[u8; 16]) {
    for (b, x) in block.iter_mut().zip(t) {
        *b ^= x;
    }
}

/// Multiplies the tweak by alpha in GF(2^128), little-endian convention (IEEE 1619).
fn gf_double(t: &mut [u8; 16]) {
    let mut carry = 0u8;
    for b in t.iter_mut() {
        let next = *b >> 7;
        *b = (*b << 1) | carry;
        carry = next;
    }
    if carry != 0 {
        t[0] ^= 0x87;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::test_nvs_keys;

    #[test]
    fn decrypt_inverts_encrypt_and_changes_the_entry() {
        let c = NvsCipher::new(&test_nvs_keys(1));
        let plain: [u8; ENTRY_SIZE] = core::array::from_fn(|i| i as u8);
        let mut e = plain;
        c.encrypt_entry(64, &mut e);
        assert_ne!(e, plain);
        c.decrypt_entry(64, &mut e);
        assert_eq!(e, plain);
    }

    #[test]
    fn offset_and_key_both_change_the_ciphertext() {
        let plain = [0xA5u8; ENTRY_SIZE];
        let enc = |seed, off| {
            let mut e = plain;
            NvsCipher::new(&test_nvs_keys(seed)).encrypt_entry(off, &mut e);
            e
        };
        assert_ne!(enc(1, 64), enc(1, 96));
        assert_ne!(enc(1, 64), enc(2, 64));
        let e = enc(1, 64);
        assert_ne!(
            e[..16],
            e[16..],
            "identical halves never give identical ciphertext"
        );
    }

    #[test]
    fn gf_double_carries_into_the_reduction_polynomial() {
        let mut t = [0u8; 16];
        t[15] = 0x80;
        gf_double(&mut t);
        let mut want = [0u8; 16];
        want[0] = 0x87;
        assert_eq!(t, want);
        let mut t = [0u8; 16];
        t[0] = 0x80;
        gf_double(&mut t);
        assert_eq!((t[0], t[1]), (0, 1));
    }

    #[test]
    fn debug_shows_no_key_material() {
        let c = NvsCipher::new(&test_nvs_keys(1));
        assert_eq!(alloc::format!("{c:?}"), "NvsCipher(<redacted>)");
        assert_eq!(
            alloc::format!("{:?}", test_nvs_keys(1)),
            "NvsKeys(<redacted>)"
        );
    }
}
