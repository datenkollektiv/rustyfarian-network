//! The encrypting layer under an unpatched `esp-nvs` 0.6.3: values of every type, deletes, thousands of rewrites through page reclamation, reopen, and the counters that must stay zero.

use alloc::format;
use alloc::string::String;

use esp_nvs::Nvs;

use super::support::*;
use crate::nvs::mock::TestFlash;
use crate::nvs::{EncryptedNvsFlash, NvsCipher, PAGE_SIZE};
use crate::test_support::test_nvs_keys;

fn open(flash: TestFlash, seed: u8) -> Nvs<EncryptedNvsFlash<TestFlash>> {
    let layer = EncryptedNvsFlash::new(flash, 0, NvsCipher::new(&test_nvs_keys(seed))).unwrap();
    let mut nvs = Nvs::new(0, PAGES * PAGE_SIZE, layer).unwrap();
    nvs.set_purge_mode(true);
    nvs
}

#[test]
fn values_of_every_type_round_trip_and_survive_a_reopen() {
    let flash = TestFlash::new(PAGES);
    let view = flash.handle();
    let mut nvs = open(flash, 3);
    let long: String = (0..200)
        .map(|i| char::from(b'a' + (i % 26) as u8))
        .collect();
    nvs.set_u8("ota", "rb", 1).unwrap();
    nvs.set_u32("ota", "att_id", 4_000_000_123).unwrap();
    nvs.set_str("ota", "att_ver", "1.2.3").unwrap();
    nvs.set_str("rf_prov", "long", &long).unwrap();
    nvs.set_str("rf_prov", "empty", "").unwrap();
    nvs.set_blob("ota", "big", &blob(5000, 9)).unwrap();
    nvs.set_u8("ota", "gone", 4).unwrap();
    nvs.del("ota", "gone").unwrap();
    let counters = nvs.into_inner().counters();
    assert_eq!(counters.refused_writes, 0);
    assert_eq!(counters.unaligned_entry_accesses(), 0);
    assert!(counters.blocks_encrypted > 0);

    let mut nvs = open(TestFlash::from_bytes(view.snapshot()), 3);
    assert_eq!(nvs.get_u8("ota", "rb").unwrap(), 1);
    assert_eq!(nvs.get_u32("ota", "att_id").unwrap(), 4_000_000_123);
    assert_eq!(nvs.get_str("ota", "att_ver").unwrap(), "1.2.3");
    assert_eq!(nvs.get_str("rf_prov", "long").unwrap(), long);
    assert_eq!(nvs.get_str("rf_prov", "empty").unwrap(), "");
    assert_eq!(nvs.get_blob("ota", "big").unwrap(), blob(5000, 9));
    assert!(nvs.get_u8("ota", "gone").is_err());
}

#[test]
fn five_thousand_rewrites_on_six_pages_go_through_reclamation() {
    let flash = TestFlash::new(PAGES);
    let view = flash.handle();
    let mut nvs = open(flash, 4);
    nvs.set_str("rf_prov", "wifi_ssid", "iot").unwrap();
    for i in 0..5000u32 {
        nvs.set_u32("ota", "att_ctr", i).unwrap();
        if i % 7 == 0 {
            nvs.set_str("ota", "att_ver", &format!("1.{}.{}", i % 100, i))
                .unwrap();
        }
    }
    assert!(view.counters().erases > 0, "pages were reclaimed");
    assert_eq!(nvs.get_u32("ota", "att_ctr").unwrap(), 4999);
    assert_eq!(nvs.get_str("rf_prov", "wifi_ssid").unwrap(), "iot");
    let c = nvs.into_inner().counters();
    assert_eq!((c.refused_writes, c.unaligned_entry_accesses()), (0, 0));
    assert!(c.blocks_purged > 0, "purge mode zeroes erased entries");
    let mut again = open(TestFlash::from_bytes(view.snapshot()), 4);
    assert_eq!(again.get_u32("ota", "att_ctr").unwrap(), 4999);
}

#[test]
fn the_raw_flash_never_holds_a_plaintext_value() {
    let flash = TestFlash::new(PAGES);
    let view = flash.handle();
    let mut nvs = open(flash, 5);
    nvs.set_str("rf_prov", "wifi_ssid", "a-distinct-network-name")
        .unwrap();
    drop(nvs);
    let raw = view.snapshot();
    let needle = b"a-distinct-network-name";
    assert!(!raw.windows(needle.len()).any(|w| w == needle));
    assert!(!raw.windows(7).any(|w| w == b"rf_prov"));
}
