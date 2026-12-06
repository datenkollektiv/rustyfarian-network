//! The decision table of [`guard_decision`], the configuration step of both tiers' `NvsPartition::open`.

use crate::nvs::{guard_decision, HmacKeyId, IdfNvsConfig, ImageFacts, NvsProtection, Unsupported};

fn block(index: u8) -> HmacKeyId {
    HmacKeyId::new(index).expect("a key block")
}

fn hmac(index: u8) -> NvsProtection {
    NvsProtection::HmacKey(block(index))
}

const IDF_PLAIN: IdfNvsConfig = IdfNvsConfig {
    encryption: false,
    hmac_scheme: false,
    hmac_key_id: None,
};

const fn idf_hmac(key_id: u8) -> IdfNvsConfig {
    IdfNvsConfig {
        encryption: true,
        hmac_scheme: true,
        hmac_key_id: Some(key_id),
    }
}

const fn idf(encryption_built: bool, hmac_peripheral: bool, config: IdfNvsConfig) -> ImageFacts {
    ImageFacts {
        encryption_built,
        hmac_peripheral,
        idf: Some(config),
    }
}

const fn hal(encryption_built: bool, hmac_peripheral: bool) -> ImageFacts {
    ImageFacts {
        encryption_built,
        hmac_peripheral,
        idf: None,
    }
}

#[test]
fn plaintext_opens_on_every_chip_and_tier() {
    for facts in [
        hal(false, false),
        hal(true, true),
        idf(false, false, IDF_PLAIN),
        idf(true, true, IDF_PLAIN),
    ] {
        assert_eq!(guard_decision(NvsProtection::Plaintext, &facts), Ok(()));
    }
}

#[test]
fn plaintext_is_refused_by_an_image_that_encrypts_nvs() {
    let facts = idf(true, true, idf_hmac(3));
    assert_eq!(
        guard_decision(NvsProtection::Plaintext, &facts),
        Err(Unsupported::ImageConfig)
    );
}

#[test]
fn plaintext_is_refused_by_an_image_with_flash_encryption_based_nvs_keys() {
    let config = IdfNvsConfig {
        encryption: true,
        hmac_scheme: false,
        hmac_key_id: None,
    };
    assert_eq!(
        guard_decision(NvsProtection::Plaintext, &idf(false, true, config)),
        Err(Unsupported::ImageConfig)
    );
}

#[test]
fn hmac_key_without_the_feature_is_not_built() {
    for facts in [
        hal(false, true),
        hal(false, false),
        idf(false, true, idf_hmac(2)),
    ] {
        assert_eq!(
            guard_decision(hmac(2), &facts),
            Err(Unsupported::EncryptionNotBuilt)
        );
    }
}

#[test]
fn hmac_key_on_a_chip_without_hmac_is_unsupported() {
    assert_eq!(
        guard_decision(hmac(0), &hal(true, false)),
        Err(Unsupported::NoHmacPeripheral)
    );
    assert_eq!(
        guard_decision(hmac(0), &idf(true, false, IDF_PLAIN)),
        Err(Unsupported::NoHmacPeripheral)
    );
}

#[test]
fn hmac_key_on_bare_metal_needs_only_feature_and_peripheral() {
    for index in 0..=HmacKeyId::MAX {
        assert_eq!(guard_decision(hmac(index), &hal(true, true)), Ok(()));
    }
}

#[test]
fn hmac_key_on_esp_idf_needs_the_encryption_and_the_hmac_scheme() {
    assert_eq!(
        guard_decision(hmac(1), &idf(true, true, IDF_PLAIN)),
        Err(Unsupported::ImageConfig)
    );
    let flash_enc_scheme = IdfNvsConfig {
        encryption: true,
        hmac_scheme: false,
        hmac_key_id: None,
    };
    assert_eq!(
        guard_decision(hmac(1), &idf(true, true, flash_enc_scheme)),
        Err(Unsupported::ImageConfig)
    );
    let no_id = IdfNvsConfig {
        hmac_key_id: None,
        ..idf_hmac(1)
    };
    assert_eq!(
        guard_decision(hmac(1), &idf(true, true, no_id)),
        Err(Unsupported::ImageConfig)
    );
}

#[test]
fn hmac_key_on_esp_idf_must_name_the_configured_block() {
    assert_eq!(
        guard_decision(hmac(4), &idf(true, true, idf_hmac(4))),
        Ok(())
    );
    assert_eq!(
        guard_decision(hmac(5), &idf(true, true, idf_hmac(4))),
        Err(Unsupported::KeyIdMismatch { configured: 4 })
    );
}

#[cfg(feature = "nvs-encryption-bench-key")]
#[test]
fn the_bench_key_never_opens_in_an_image_that_encrypts_nvs() {
    assert_eq!(
        guard_decision(NvsProtection::BenchKey, &hal(true, false)),
        Ok(())
    );
    assert_eq!(
        guard_decision(NvsProtection::BenchKey, &idf(true, false, IDF_PLAIN)),
        Ok(())
    );
    assert_eq!(
        guard_decision(NvsProtection::BenchKey, &idf(true, true, idf_hmac(0))),
        Err(Unsupported::ImageConfig)
    );
}
