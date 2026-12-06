//! Known-answer check against the ESP-IDF v6.1 NVS partition generator; run by `just nvs-kat` (`scripts/nvs-kat.sh`), never by `cargo test` alone.
//!
//! The script calls [`kat_write_inputs`] (the CSVs), runs the generator with random keys it draws itself, then [`kat_against_the_idf_generator`], then ESP-IDF's `nvs_tool.py` on the images this test leaves in `out/`.
//! No key and no image is a fixture in the repository.

extern crate std;

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use std::path::PathBuf;

use esp_nvs::Nvs;

use super::keys::SoftHmac;
use super::support::*;
use crate::nvs::mock::TestFlash;
use crate::nvs::{
    EncryptedNvsFlash, HmacKeyId, NvsCipher, NvsClass, NvsKeys, ProbeDecision, ProbeMode,
    ENTRIES_PER_PAGE, ENTRY_SIZE, FIRST_ENTRY_OFFSET, PAGE_SIZE,
};

/// Size of every generated image.
const KAT_PAGES: usize = 6;

/// A value of the generator CSV.
enum V {
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I64(i64),
    Str(&'static str),
    Blob(Vec<u8>),
}

/// The items of the multipage image: our namespaces and ESP-IDF-like Wi-Fi and PHY ones.
fn items() -> Vec<(&'static str, &'static str, V)> {
    alloc::vec![
        ("ota", "att_ver", V::Str("1.2.3")),
        ("ota", "att_id", V::U32(4_000_000_123)),
        ("ota", "rb", V::U8(1)),
        ("rf_prov", "wifi_ssid", V::Str("iot")),
        ("rf_prov", "profile", V::Str("wifi_mqtt")),
        ("rf_prov", "empty", V::Str("")),
        ("nvs.net80211", "sta.ssid", V::Blob(blob(36, 1))),
        ("nvs.net80211", "sta.chan", V::U8(6)),
        ("nvs.net80211", "opmode", V::U16(1)),
        ("phy", "cal_data", V::Blob(blob(1904, 2))),
        ("phy", "cal_version", V::U32(5)),
        ("misc", "log", V::Blob(blob(5000, 3))),
        ("misc", "boot_ms", V::I64(-5_000_000_000_123)),
        ("misc", "uptime", V::U64(0x0123_4567_89AB_CDEF)),
    ]
}

/// The items of the version-1 (legacy blob) image.
fn items_v1() -> Vec<(&'static str, &'static str, V)> {
    alloc::vec![
        ("phy", "cal_data", V::Blob(blob(1500, 7))),
        ("misc", "flag", V::U8(3)),
        ("ota", "att_ver", V::Str("9.9.9")),
    ]
}

fn csv(items: &[(&'static str, &'static str, V)]) -> String {
    let mut out = String::from("key,type,encoding,value\n");
    let mut current = "";
    for (ns, key, v) in items {
        if *ns != current {
            out.push_str(&format!("{ns},namespace,,\n"));
            current = ns;
        }
        let (enc, value) = match v {
            V::U8(x) => ("u8", format!("{x}")),
            V::U16(x) => ("u16", format!("{x}")),
            V::U32(x) => ("u32", format!("{x}")),
            V::U64(x) => ("u64", format!("{x}")),
            V::I64(x) => ("i64", format!("{x}")),
            V::Str(s) => ("string", String::from(*s)),
            V::Blob(b) => ("hex2bin", b.iter().map(|x| format!("{x:02x}")).collect()),
        };
        out.push_str(&format!("{key},data,{enc},{value}\n"));
    }
    out
}

fn kat_dir() -> PathBuf {
    PathBuf::from(std::env::var("NVS_KAT_DIR").expect("NVS_KAT_DIR (run `just nvs-kat`)"))
}

fn read(name: &str) -> Vec<u8> {
    let path = kat_dir().join(name);
    std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}; run `just nvs-kat`", path.display()))
}

fn write_out(name: &str, image: &[u8]) {
    let dir = kat_dir().join("out");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join(name), image).unwrap();
}

/// Step 1 of the script: the generator inputs.
#[test]
#[ignore = "run by `just nvs-kat`"]
fn kat_write_inputs() {
    let dir = kat_dir();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("in.csv"), csv(&items())).unwrap();
    std::fs::write(dir.join("in-v1.csv"), csv(&items_v1())).unwrap();
}

/// Reads every item of `items` through `nvs`.
fn check_items(nvs: &mut dyn ItemOps, items: &[(&'static str, &'static str, V)], ctx: &str) {
    for (ns, key, v) in items {
        let ok = match v {
            V::U8(x) => nvs.u8(ns, key) == Ok(*x),
            V::U16(x) => nvs.u16(ns, key) == Ok(*x),
            V::U32(x) => nvs.u32(ns, key) == Ok(*x),
            V::U64(x) => nvs.u64(ns, key) == Ok(*x),
            V::I64(x) => nvs.i64(ns, key) == Ok(*x),
            V::Str(s) => nvs.string(ns, key).as_deref() == Ok(*s),
            V::Blob(b) => nvs.blob(ns, key).as_ref() == Ok(b),
        };
        assert!(ok, "{ctx}: {ns}/{key}");
    }
}

/// Typed reads the item check needs, over either `Nvs` type.
trait ItemOps {
    fn u8(&mut self, ns: &str, key: &str) -> Result<u8, String>;
    fn u16(&mut self, ns: &str, key: &str) -> Result<u16, String>;
    fn u32(&mut self, ns: &str, key: &str) -> Result<u32, String>;
    fn u64(&mut self, ns: &str, key: &str) -> Result<u64, String>;
    fn i64(&mut self, ns: &str, key: &str) -> Result<i64, String>;
    fn string(&mut self, ns: &str, key: &str) -> Result<String, String>;
    fn blob(&mut self, ns: &str, key: &str) -> Result<Vec<u8>, String>;
    fn put_u32(&mut self, ns: &str, key: &str, v: u32) -> Result<(), String>;
}

impl<T: esp_nvs::platform::Platform> ItemOps for Nvs<T> {
    fn u8(&mut self, ns: &str, key: &str) -> Result<u8, String> {
        self.get::<u8>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn u16(&mut self, ns: &str, key: &str) -> Result<u16, String> {
        self.get::<u16>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn u32(&mut self, ns: &str, key: &str) -> Result<u32, String> {
        self.get::<u32>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn u64(&mut self, ns: &str, key: &str) -> Result<u64, String> {
        self.get::<u64>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn i64(&mut self, ns: &str, key: &str) -> Result<i64, String> {
        self.get::<i64>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn string(&mut self, ns: &str, key: &str) -> Result<String, String> {
        self.get::<String>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn blob(&mut self, ns: &str, key: &str) -> Result<Vec<u8>, String> {
        self.get::<Vec<u8>>(&k(ns), &k(key))
            .map_err(|e| format!("{e:?}"))
    }
    fn put_u32(&mut self, ns: &str, key: &str, v: u32) -> Result<(), String> {
        self.set(&k(ns), &k(key), v).map_err(|e| format!("{e:?}"))
    }
}

fn entry_state(page: &[u8], index: usize) -> u8 {
    (page[32 + index / 4] >> ((index % 4) * 2)) & 3
}

/// The derived keys of the generator's HMAC input key, block 0.
fn derived_keys() -> NvsKeys {
    let mut hmac_key = [0u8; 32];
    hmac_key.copy_from_slice(&read("hmac.bin")[..32]);
    let slot = HmacKeyId::new(0).unwrap();
    NvsKeys::derive(&mut SoftHmac { slot, hmac_key }, slot).expect("derive")
}

fn open_plain(image: Vec<u8>) -> (Nvs<TestFlash>, TestFlash) {
    let flash = TestFlash::from_bytes(image);
    let view = flash.handle();
    (Nvs::new(0, KAT_PAGES * PAGE_SIZE, flash).unwrap(), view)
}

fn open_enc(image: Vec<u8>, keys: &NvsKeys) -> (Nvs<EncryptedNvsFlash<TestFlash>>, TestFlash) {
    let flash = TestFlash::from_bytes(image);
    let view = flash.handle();
    let layer = EncryptedNvsFlash::new(flash, 0, NvsCipher::new(keys)).unwrap();
    let mut nvs = Nvs::new(0, KAT_PAGES * PAGE_SIZE, layer).unwrap();
    nvs.set_purge_mode(true);
    (nvs, view)
}

/// Writes `ota/churn` until pages were reclaimed at least `erases` times.
fn churn(nvs: &mut dyn ItemOps, view: &TestFlash, erases: u64) {
    let mut i = 0u32;
    while view.counters().erases < erases {
        nvs.put_u32("ota", "churn", i).unwrap();
        i += 1;
        assert!(i < 20_000, "no reclamation after {i} writes");
    }
}

/// The plaintext image of an encrypted one, as `nvs_tool.py` needs it: blank and purged blocks raw, everything else in the entry area decrypted.
fn decrypt_image(image: &[u8], keys: &NvsKeys) -> Vec<u8> {
    let cipher = NvsCipher::new(keys);
    let mut out = image.to_vec();
    for (p, page) in out.chunks_mut(PAGE_SIZE).enumerate() {
        for i in 0..ENTRIES_PER_PAGE {
            let at = FIRST_ENTRY_OFFSET + i * ENTRY_SIZE;
            let mut e: [u8; ENTRY_SIZE] = page[at..at + ENTRY_SIZE].try_into().unwrap();
            if e == [0xFF; ENTRY_SIZE] || e == [0; ENTRY_SIZE] {
                continue;
            }
            cipher.decrypt_entry((p * PAGE_SIZE + at) as u32, &mut e);
            page[at..at + ENTRY_SIZE].copy_from_slice(&e);
        }
    }
    out
}

/// Step 2 of the script: everything against the generator's output.
#[test]
#[ignore = "run by `just nvs-kat`"]
fn kat_against_the_idf_generator() {
    let keys = derived_keys();
    let generator_keys = NvsKeys::from_key_partition(&read("keys/keys-hmac.bin"))
        .expect("the generator's key file (CRC checked)");
    assert_eq!(
        keys.test_bytes(),
        generator_keys.test_bytes(),
        "NvsKeys::derive reproduces the generator's HMAC-derived keys"
    );
    let other = NvsKeys::from_key_partition(&read("keys/keys-other.bin")).expect("second key");
    let plain = read("plain.bin");
    let enc = read("enc.bin");
    assert_eq!(
        (plain.len(), enc.len()),
        (KAT_PAGES * PAGE_SIZE, KAT_PAGES * PAGE_SIZE)
    );

    // XTS per entry, both directions; header and bitmap stay plaintext.
    let cipher = NvsCipher::new(&keys);
    let mut written = 0;
    for (p, (pp, ep)) in plain
        .chunks(PAGE_SIZE)
        .zip(enc.chunks(PAGE_SIZE))
        .enumerate()
    {
        assert_eq!(
            pp[..FIRST_ENTRY_OFFSET],
            ep[..FIRST_ENTRY_OFFSET],
            "page {p}"
        );
        for i in 0..ENTRIES_PER_PAGE {
            let at = FIRST_ENTRY_OFFSET + i * ENTRY_SIZE;
            let offset = (p * PAGE_SIZE + at) as u32;
            let pe: [u8; ENTRY_SIZE] = pp[at..at + ENTRY_SIZE].try_into().unwrap();
            let ce: [u8; ENTRY_SIZE] = ep[at..at + ENTRY_SIZE].try_into().unwrap();
            match entry_state(pp, i) {
                3 => assert_eq!(ce, [0xFF; ENTRY_SIZE], "page {p} entry {i} blank"),
                2 => {
                    written += 1;
                    let mut d = ce;
                    cipher.decrypt_entry(offset, &mut d);
                    assert_eq!(d, pe, "decrypt page {p} entry {i}");
                    let mut e = pe;
                    cipher.encrypt_entry(offset, &mut e);
                    assert_eq!(e, ce, "encrypt page {p} entry {i}");
                }
                s => panic!("generator entry state {s:#b}"),
            }
        }
    }
    assert!(written > 100, "{written}");

    // The probe on the generator's images.
    let decide = |image: &[u8], mode: ProbeMode<'_>| {
        crate::nvs::probe(
            &mut TestFlash::from_bytes(image.to_vec()),
            0,
            image.len() as u32,
            mode,
        )
        .unwrap()
    };
    let other_cipher = NvsCipher::new(&other);
    assert_eq!(
        decide(&plain, ProbeMode::Plaintext).class,
        NvsClass::Plaintext
    );
    assert_eq!(
        decide(&enc, ProbeMode::Keyed(&cipher)).class,
        NvsClass::Encrypted
    );
    for (image, mode) in [
        (&enc, ProbeMode::Plaintext),
        (&enc, ProbeMode::Keyed(&other_cipher)),
        (&plain, ProbeMode::Keyed(&cipher)),
    ] {
        assert_eq!(decide(image, mode).decision(), ProbeDecision::Refuse);
    }

    // Every item reads, plaintext and through the layer; reclamation keeps every foreign-namespace item.
    let all = items();
    let (mut nvs, view) = open_plain(plain.clone());
    check_items(&mut nvs, &all, "generator plaintext");
    churn(&mut nvs, &view, 3);
    check_items(&mut nvs, &all, "plaintext after reclamation");
    drop(nvs);
    let esp_nvs_plain = view.snapshot();
    // The page version byte esp-nvs writes is the generator's (ESP-IDF v6.1 accepts it).
    for page in esp_nvs_plain
        .chunks(PAGE_SIZE)
        .filter(|p| p[..4] != [0xFF; 4])
    {
        assert_eq!(page[8], plain[8], "page header version byte");
    }
    write_out("esp-nvs-plain-after-reclamation.bin", &esp_nvs_plain);

    let (mut nvs, view) = open_enc(enc.clone(), &keys);
    check_items(&mut nvs, &all, "generator encrypted");
    churn(&mut nvs, &view, 3);
    check_items(&mut nvs, &all, "encrypted after reclamation");
    let counters = nvs.into_inner().counters();
    assert_eq!(
        (counters.refused_writes, counters.unaligned_entry_accesses()),
        (0, 0)
    );
    let esp_nvs_enc = view.snapshot();
    write_out(
        "esp-nvs-enc-decrypted.bin",
        &decrypt_image(&esp_nvs_enc, &keys),
    );

    // Legacy (version 1) blobs survive reclamation too.
    let v1 = read("plain-v1.bin");
    let (mut nvs, view) = open_plain(v1);
    check_items(&mut nvs, &items_v1(), "generator v1");
    churn(&mut nvs, &view, 2);
    check_items(&mut nvs, &items_v1(), "v1 after reclamation");
    drop(nvs);
    write_out("esp-nvs-v1-after-reclamation.bin", &view.snapshot());

    // Torn writes, then a reopen and one more write: what esp-nvs leaves must pass nvs_tool.py.
    for (n, torn) in [(0u64, 16usize), (1, 4), (2, 0)] {
        let (mut nvs, view) = open_plain(esp_nvs_plain.clone());
        view.cut_power_torn_after(n, torn);
        let _ = nvs.put_u32("ota", "torn", 7);
        drop(nvs);
        view.power_on();
        let (mut nvs, view) = open_plain(view.snapshot());
        nvs.put_u32("ota", "after", 1).unwrap();
        check_items(&mut nvs, &all, "after a torn write");
        drop(nvs);
        write_out(&format!("esp-nvs-torn-{n}-{torn}.bin"), &view.snapshot());
    }
}
