//! Shared fixtures: `esp-nvs` over the test flash, plaintext or through the encrypting layer.

use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use esp_nvs::platform::Platform;
use esp_nvs::{Key, Nvs};

use crate::nvs::mock::TestFlash;
use crate::nvs::{probe, ProbeMode, ProbeReport, PAGE_SIZE};

/// Pages of the default test partition.
pub const PAGES: usize = 6;

/// A reading: plaintext or a key from `test_nvs_keys(seed)`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Rd {
    Plain,
    #[cfg(feature = "nvs-encryption")]
    Key(u8),
}

/// The readings a test iterates over: plaintext and, with encryption, two keys.
pub fn readings() -> Vec<Rd> {
    #[cfg(feature = "nvs-encryption")]
    {
        alloc::vec![Rd::Plain, Rd::Key(1), Rd::Key(2)]
    }
    #[cfg(not(feature = "nvs-encryption"))]
    {
        alloc::vec![Rd::Plain]
    }
}

pub fn k(s: &str) -> Key {
    Key::from_str(s)
}

fn e<T, E: core::fmt::Debug>(r: Result<T, E>) -> Result<T, String> {
    r.map_err(|e| format!("{e:?}"))
}

/// The operations the tests need, over either `Nvs` type.
pub trait Ops {
    fn set_u8(&mut self, ns: &str, key: &str, v: u8) -> Result<(), String>;
    fn set_u32(&mut self, ns: &str, key: &str, v: u32) -> Result<(), String>;
    fn set_str(&mut self, ns: &str, key: &str, v: &str) -> Result<(), String>;
    fn set_blob(&mut self, ns: &str, key: &str, v: &[u8]) -> Result<(), String>;
    fn get_u8(&mut self, ns: &str, key: &str) -> Result<u8, String>;
    fn get_u32(&mut self, ns: &str, key: &str) -> Result<u32, String>;
    fn get_str(&mut self, ns: &str, key: &str) -> Result<String, String>;
    fn get_blob(&mut self, ns: &str, key: &str) -> Result<Vec<u8>, String>;
    fn del(&mut self, ns: &str, key: &str) -> Result<(), String>;
}

impl<T: Platform> Ops for Nvs<T> {
    fn set_u8(&mut self, ns: &str, key: &str, v: u8) -> Result<(), String> {
        e(self.set(&k(ns), &k(key), v))
    }
    fn set_u32(&mut self, ns: &str, key: &str, v: u32) -> Result<(), String> {
        e(self.set(&k(ns), &k(key), v))
    }
    fn set_str(&mut self, ns: &str, key: &str, v: &str) -> Result<(), String> {
        e(self.set(&k(ns), &k(key), v))
    }
    fn set_blob(&mut self, ns: &str, key: &str, v: &[u8]) -> Result<(), String> {
        e(self.set(&k(ns), &k(key), v))
    }
    fn get_u8(&mut self, ns: &str, key: &str) -> Result<u8, String> {
        e(self.get::<u8>(&k(ns), &k(key)))
    }
    fn get_u32(&mut self, ns: &str, key: &str) -> Result<u32, String> {
        e(self.get::<u32>(&k(ns), &k(key)))
    }
    fn get_str(&mut self, ns: &str, key: &str) -> Result<String, String> {
        e(self.get::<String>(&k(ns), &k(key)))
    }
    fn get_blob(&mut self, ns: &str, key: &str) -> Result<Vec<u8>, String> {
        e(self.get::<Vec<u8>>(&k(ns), &k(key)))
    }
    fn del(&mut self, ns: &str, key: &str) -> Result<(), String> {
        e(self.delete(&k(ns), &k(key)))
    }
}

/// Mounts `esp-nvs` 0.6.3 on the partition at `offset` (`pages` pages), with NO probe in front.
/// Purge mode is on when encrypted and off in plaintext, as the tiers mount (ADR 029, E7).
pub fn mount_at(
    flash: TestFlash,
    offset: u32,
    pages: usize,
    rd: Rd,
) -> Result<Box<dyn Ops>, String> {
    let size = pages * PAGE_SIZE;
    match rd {
        Rd::Plain => Ok(Box::new(e(Nvs::new(offset as usize, size, flash))?)),
        #[cfg(feature = "nvs-encryption")]
        Rd::Key(seed) => {
            let cipher = crate::nvs::NvsCipher::new(&crate::test_support::test_nvs_keys(seed));
            let layer = crate::nvs::EncryptedNvsFlash::new(flash, offset, cipher)
                .map_err(|_| String::from("offset"))?;
            let mut nvs = e(Nvs::new(offset as usize, size, layer))?;
            nvs.set_purge_mode(true);
            Ok(Box::new(nvs))
        }
    }
}

/// [`mount_at`] offset 0, [`PAGES`] pages.
pub fn mount(flash: TestFlash, rd: Rd) -> Result<Box<dyn Ops>, String> {
    mount_at(flash, 0, PAGES, rd)
}

/// The image a fresh partition of [`PAGES`] pages holds after `f` ran on it in reading `rd`.
pub fn written_by(rd: Rd, f: impl FnOnce(&mut dyn Ops)) -> Vec<u8> {
    let flash = TestFlash::new(PAGES);
    let view = flash.handle();
    let mut nvs = mount(flash, rd).expect("mount a blank partition");
    f(nvs.as_mut());
    drop(nvs);
    view.snapshot()
}

/// Deterministic blob bytes; test data, not key material.
pub fn blob(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

/// A small consistent set: two namespaces, scalars, strings, a 6000-byte blob.
pub fn base_set(n: &mut dyn Ops) {
    n.set_u8("rf_prov", "profile", 2).unwrap();
    n.set_u32("ota", "att_id", 4_000_000_123).unwrap();
    n.set_str("ota", "att_ver", "1.2.3").unwrap();
    n.set_str("rf_prov", "wifi_ssid", "iot").unwrap();
    n.set_blob("ota", "big", &blob(6000, 4)).unwrap();
    n.set_u32("ota", "gone", 7).unwrap();
    n.del("ota", "gone").unwrap();
}

/// Reads back what [`base_set`] wrote.
pub fn check_base(n: &mut dyn Ops) -> Result<(), String> {
    if n.get_u32("ota", "att_id")? != 4_000_000_123 {
        return Err("att_id".into());
    }
    if n.get_str("rf_prov", "wifi_ssid")? != "iot" {
        return Err("wifi_ssid".into());
    }
    if n.get_blob("ota", "big")? != blob(6000, 4) {
        return Err("big".into());
    }
    Ok(())
}

/// The probe of `image` (offset 0, whole image) in reading `rd`; asserts it read only.
pub fn probe_image(image: &[u8], rd: Rd) -> ProbeReport {
    let mut flash = TestFlash::from_bytes(image.to_vec());
    let report = with_mode(rd, |mode| {
        probe(&mut flash, 0, image.len() as u32, mode).expect("probe reads")
    });
    assert_eq!(flash.snapshot(), image, "the probe changed the image");
    assert_eq!(flash.counters().mutations(), 0, "the probe wrote");
    assert_eq!(u64::from(report.reads), flash.counters().reads);
    report
}

/// Runs `f` with the probe mode of `rd`.
pub fn with_mode<T>(rd: Rd, f: impl FnOnce(ProbeMode<'_>) -> T) -> T {
    match rd {
        Rd::Plain => f(ProbeMode::Plaintext),
        #[cfg(feature = "nvs-encryption")]
        Rd::Key(seed) => {
            let cipher = crate::nvs::NvsCipher::new(&crate::test_support::test_nvs_keys(seed));
            f(ProbeMode::Keyed(&cipher))
        }
    }
}

/// Entry state of `index` on `page` (2 bits: 3 empty, 2 written, else erased).
pub fn state(image: &[u8], page: usize, index: usize) -> u8 {
    (image[page * PAGE_SIZE + 32 + index / 4] >> ((index % 4) * 2)) & 3
}

/// WRITTEN entries of a whole image, as `(page, index)`.
pub fn written_entries(image: &[u8]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    for page in 0..image.len() / PAGE_SIZE {
        let header = &image[page * PAGE_SIZE..page * PAGE_SIZE + 4];
        if header == [0xFF; 4] {
            continue;
        }
        for index in 0..126 {
            if state(image, page, index) == 2 {
                out.push((page, index));
            }
        }
    }
    out
}

/// A page full of text, as an unrelated log would leave it.
pub fn text_page(page: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(PAGE_SIZE);
    let mut n = 0;
    while out.len() < PAGE_SIZE {
        out.extend_from_slice(
            format!("[{n:08}] page {page} sensor tick, heap free 20123 B\n").as_bytes(),
        );
        n += 1;
    }
    out.truncate(PAGE_SIZE);
    out
}
