//! Key derivation over a software HMAC-SHA256 and the key-slot rule.

use sha2::{Digest, Sha256};

use crate::nvs::{
    check_key_slot, HmacKeyId, HmacUpstream, KeySlotRefusal, NvsKeys, HMAC_MESSAGE_EKY,
    HMAC_MESSAGE_TKY, KEY_PURPOSE_HMAC_UP,
};
use crate::test_support::test_entropy_bytes;

/// HMAC-SHA256 (RFC 2104) with a 32-byte key.
pub(super) fn hmac_sha256(hmac_key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5Cu8; 64];
    for (i, b) in hmac_key.iter().enumerate() {
        ipad[i] ^= b;
        opad[i] ^= b;
    }
    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner);
    let mut out = [0u8; 32];
    out.copy_from_slice(&outer.finalize());
    out
}

/// The software stand-in of a tier's HMAC peripheral: one key per block, only block `slot` holds one.
pub(super) struct SoftHmac {
    pub slot: HmacKeyId,
    pub hmac_key: [u8; 32],
}

impl HmacUpstream for SoftHmac {
    type Error = &'static str;

    fn hmac_sha256(
        &mut self,
        key_id: HmacKeyId,
        message: &[u8; 32],
        out: &mut [u8; 32],
    ) -> Result<(), Self::Error> {
        if key_id != self.slot {
            return Err("no key in this block");
        }
        *out = hmac_sha256(&self.hmac_key, message);
        Ok(())
    }
}

fn soft(seed: u8, block: u8) -> SoftHmac {
    let mut hmac_key = [0u8; 32];
    hmac_key.copy_from_slice(&test_entropy_bytes(seed)[..32]);
    SoftHmac {
        slot: HmacKeyId::new(block).unwrap(),
        hmac_key,
    }
}

#[test]
fn derive_puts_the_two_hmacs_in_eky_then_tky_order() {
    let mut upstream = soft(40, 3);
    let keys = NvsKeys::derive(&mut upstream, HmacKeyId::new(3).unwrap()).unwrap();
    let bytes = keys.test_bytes();
    assert_eq!(
        bytes[..32],
        hmac_sha256(&upstream.hmac_key, &HMAC_MESSAGE_EKY)
    );
    assert_eq!(
        bytes[32..],
        hmac_sha256(&upstream.hmac_key, &HMAC_MESSAGE_TKY)
    );
    assert!(NvsKeys::derive(&mut upstream, HmacKeyId::new(2).unwrap()).is_err());
}

#[test]
fn the_software_hmac_matches_rfc_4231_structure() {
    // Different keys and messages give different tags; the same input gives the same tag.
    let a = soft(41, 0);
    let b = soft(42, 0);
    let ta = hmac_sha256(&a.hmac_key, &HMAC_MESSAGE_EKY);
    assert_eq!(ta, hmac_sha256(&a.hmac_key, &HMAC_MESSAGE_EKY));
    assert_ne!(ta, hmac_sha256(&b.hmac_key, &HMAC_MESSAGE_EKY));
    assert_ne!(ta, hmac_sha256(&a.hmac_key, &HMAC_MESSAGE_TKY));
}

#[test]
fn key_ids_cover_the_six_key_blocks() {
    assert_eq!(HmacKeyId::new(0).map(HmacKeyId::index), Some(0));
    assert_eq!(HmacKeyId::new(5).map(HmacKeyId::index), Some(5));
    assert_eq!(HmacKeyId::new(6), None);
}

#[test]
fn a_key_slot_must_be_hmac_up_and_read_protected() {
    assert_eq!(check_key_slot(KEY_PURPOSE_HMAC_UP, true), Ok(()));
    assert_eq!(
        check_key_slot(KEY_PURPOSE_HMAC_UP, false),
        Err(KeySlotRefusal::SoftwareReadable)
    );
    for purpose in [0u8, 1, 4, 5, 6, 7, 9, 12, 15] {
        for read_disabled in [false, true] {
            assert_eq!(
                check_key_slot(purpose, read_disabled),
                Err(KeySlotRefusal::WrongPurpose { found: purpose }),
                "purpose {purpose}"
            );
        }
    }
}
