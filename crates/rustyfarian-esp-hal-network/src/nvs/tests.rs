//! Host tests of the NVS backends of this tier, plaintext mode, over `esp-nvs` 0.6.3 on juggler's test flash.
//!
//! The encrypted mode is host-tested in juggler (`nvs::tests`), which can build test keys; this tier adds no logic of its own between the layer and `esp-nvs`.

use alloc::collections::BTreeMap;
use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};
use esp_nvs::platform::{software_crc32, Crc};
use esp_nvs::Nvs;
use juggler::nvs::mock::{TestFlash, TestFlashError};
use juggler::nvs::{
    pre_mount, NvsClass, NvsOpenRefusal, PreMountError, ProbeDecision, ProbeMode, Sweep,
    Unreadable, PAGE_SIZE,
};
use juggler::ota::persist::{KvError, KvStr, OtaKv, OtaStore};
use juggler::ota::{SlotId, Version};

use super::kv::{ota, NvsKvError, PROVISIONING};

const PAGES: usize = 6;
const SIZE: usize = PAGES * PAGE_SIZE;

/// The test flash with the software CRC `esp-nvs` needs, as the tier's `PlainFlash` supplies it.
struct Flash(TestFlash);

impl ErrorType for Flash {
    type Error = TestFlashError;
}

impl ReadNorFlash for Flash {
    const READ_SIZE: usize = TestFlash::READ_SIZE;
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.0.read(offset, bytes)
    }
    fn capacity(&self) -> usize {
        self.0.capacity()
    }
}

impl NorFlash for Flash {
    const WRITE_SIZE: usize = TestFlash::WRITE_SIZE;
    const ERASE_SIZE: usize = TestFlash::ERASE_SIZE;
    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.0.erase(from, to)
    }
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.0.write(offset, bytes)
    }
}

impl Crc for Flash {
    fn crc32(init: u32, data: &[u8]) -> u32 {
        software_crc32(init, data)
    }
}

/// Mounts `image` (the whole image is the partition) in plaintext mode (purge off), as the tier does.
fn mount(image: Vec<u8>) -> (Nvs<Flash>, TestFlash) {
    let flash = TestFlash::from_bytes(image);
    let view = flash.handle();
    let size = flash.len();
    let nvs = Nvs::new(0, size, Flash(flash)).expect("mount");
    (nvs, view)
}

fn blank() -> Vec<u8> {
    vec![0xFF; SIZE]
}

/// A value of either namespace.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Val {
    U8(u8),
    U32(u32),
    Str(String),
}

/// The value of `key` in the namespace `ota`, whatever its type.
fn read_ota(nvs: &mut Nvs<Flash>, key: &str) -> Option<Val> {
    match ota::get_u8(&ota::NS, nvs, key) {
        Ok(v) => return v.map(Val::U8),
        Err(e) => assert_eq!(e.code, KvError::CODE_TYPE_MISMATCH, "{key}"),
    }
    match ota::get_u32(&ota::NS, nvs, key) {
        Ok(v) => return v.map(Val::U32),
        Err(e) => assert_eq!(e.code, KvError::CODE_TYPE_MISMATCH, "{key}"),
    }
    ota::get_str(&ota::NS, nvs, key)
        .expect("a string")
        .map(|s| Val::Str(s.to_string()))
}

fn write_ota(nvs: &mut Nvs<Flash>, key: &str, value: Option<&Val>) -> Result<(), KvError> {
    match value {
        None => ota::remove(&ota::NS, nvs, key),
        Some(Val::U8(v)) => ota::set_u8(&ota::NS, nvs, key, *v),
        Some(Val::U32(v)) => ota::set_u32(&ota::NS, nvs, key, *v),
        Some(Val::Str(v)) => ota::set_str(&ota::NS, nvs, key, v),
    }
}

/// Some records in both namespaces, so a cut can hit a defragmentation as well.
fn base(nvs: &mut Nvs<Flash>) {
    ota::set_u32(&ota::NS, nvs, "att_ctr", 41).unwrap();
    ota::set_str(&ota::NS, nvs, "rej_ver", "1.0.0").unwrap();
    PROVISIONING.set_str(nvs, "wifi_ssid", "iot").unwrap();
    PROVISIONING.set_u8(nvs, "schema_ver", 2).unwrap();
}

fn check_base(nvs: &mut Nvs<Flash>, ctx: &str) {
    assert_eq!(
        ota::get_u32(&ota::NS, nvs, "att_ctr").unwrap(),
        Some(41),
        "{ctx}"
    );
    check_provisioning(nvs, ctx);
}

/// The provisioning records of [`base`], which no OTA write may change.
fn check_provisioning(nvs: &mut Nvs<Flash>, ctx: &str) {
    assert_eq!(
        PROVISIONING.get_str(nvs, "wifi_ssid").unwrap().as_deref(),
        Some("iot"),
        "{ctx}"
    );
    assert_eq!(
        PROVISIONING.get_u8(nvs, "schema_ver").unwrap(),
        Some(2),
        "{ctx}"
    );
}

#[test]
fn typed_reads_absent_keys_and_type_mismatches() {
    let (mut nvs, _) = mount(blank());
    assert_eq!(
        ota::get_u8(&ota::NS, &mut nvs, "rb").unwrap(),
        None,
        "no namespace yet"
    );
    ota::set_u8(&ota::NS, &mut nvs, "rb", 1).unwrap();
    ota::set_u32(&ota::NS, &mut nvs, "att_id", 4_000_000_123).unwrap();
    ota::set_str(&ota::NS, &mut nvs, "att_ver", "1.2.3").unwrap();
    assert_eq!(ota::get_u8(&ota::NS, &mut nvs, "rb").unwrap(), Some(1));
    assert_eq!(
        ota::get_u32(&ota::NS, &mut nvs, "att_id").unwrap(),
        Some(4_000_000_123)
    );
    assert_eq!(
        ota::get_str(&ota::NS, &mut nvs, "att_ver")
            .unwrap()
            .as_deref(),
        Some("1.2.3")
    );
    assert_eq!(ota::get_u8(&ota::NS, &mut nvs, "nothing").unwrap(), None);
    assert_eq!(
        ota::get_u8(&ota::NS, &mut nvs, "att_id").unwrap_err().code,
        KvError::CODE_TYPE_MISMATCH
    );
    assert_eq!(
        ota::get_u8(&ota::NS, &mut nvs, "att_ver").unwrap_err().code,
        KvError::CODE_TYPE_MISMATCH
    );
    assert_eq!(
        ota::get_str(&ota::NS, &mut nvs, "rb").unwrap_err().code,
        KvError::CODE_TYPE_MISMATCH
    );
    assert_eq!(
        ota::get_u32(&ota::NS, &mut nvs, "rb").unwrap_err().code,
        KvError::CODE_TYPE_MISMATCH
    );
}

#[test]
fn removing_an_absent_key_or_namespace_is_ok() {
    let (mut nvs, view) = mount(blank());
    ota::remove(&ota::NS, &mut nvs, "rb").unwrap();
    PROVISIONING.remove(&mut nvs, "wifi_pass").unwrap();
    assert_eq!(view.counters().mutations(), 0, "nothing written");
    ota::set_u8(&ota::NS, &mut nvs, "rb", 1).unwrap();
    ota::remove(&ota::NS, &mut nvs, "rb").unwrap();
    ota::remove(&ota::NS, &mut nvs, "rb").unwrap();
    assert_eq!(ota::get_u8(&ota::NS, &mut nvs, "rb").unwrap(), None);
}

/// The `OtaKv` contract: a `set_*` of a key that exists with another type replaces it (the repair of a mistyped `rb` relies on it).
#[test]
fn a_set_over_another_type_replaces_it() {
    let (mut nvs, view) = mount(blank());
    ota::set_u32(&ota::NS, &mut nvs, "rb", 7).unwrap();
    ota::set_u8(&ota::NS, &mut nvs, "rb", 1).unwrap();
    assert_eq!(ota::get_u8(&ota::NS, &mut nvs, "rb").unwrap(), Some(1));
    ota::set_str(&ota::NS, &mut nvs, "rb", "x").unwrap();
    assert_eq!(read_ota(&mut nvs, "rb"), Some(Val::Str("x".into())));
    drop(nvs);
    let (mut nvs, _) = mount(view.snapshot());
    assert_eq!(read_ota(&mut nvs, "rb"), Some(Val::Str("x".into())));
}

#[test]
fn invalid_keys_and_values_are_refused_without_a_write() {
    let (mut nvs, view) = mount(blank());
    for key in ["", "sixteen_bytes_ab", "nul\0key"] {
        assert_eq!(
            ota::set_u8(&ota::NS, &mut nvs, key, 1).unwrap_err().code,
            KvError::CODE_INVALID_VALUE,
            "{key:?}"
        );
    }
    let long = "x".repeat(33);
    for value in [long.as_str(), "nicht-ascii-ü", "nul\0"] {
        assert_eq!(
            ota::set_str(&ota::NS, &mut nvs, "att_ver", value)
                .unwrap_err()
                .code,
            KvError::CODE_INVALID_VALUE
        );
    }
    assert_eq!(view.counters().mutations(), 0);
    // The provisioning namespace takes longer strings (the OTA URL), but no NUL.
    let url = "https://".to_string() + &"a".repeat(100);
    PROVISIONING.set_str(&mut nvs, "ota_url", &url).unwrap();
    assert_eq!(
        PROVISIONING.set_str(&mut nvs, "ota_url", "a\0b"),
        Err(NvsKvError::InvalidValue)
    );
}

#[test]
fn the_error_mapping_keeps_the_kv_codes() {
    assert_eq!(
        KvError::from(NvsKvError::Busy).code,
        KvError::CODE_BUSY,
        "retryable"
    );
    assert_eq!(
        KvError::from(NvsKvError::Full).code,
        KvError::CODE_STORE_FULL
    );
    assert_eq!(KvError::from(NvsKvError::Flash).code, KvError::CODE_FLASH);
    assert_eq!(
        NvsKvError::from(esp_nvs::error::Error::FlashFull),
        NvsKvError::Full
    );
    assert_eq!(
        NvsKvError::from(esp_nvs::error::Error::FlashError),
        NvsKvError::Flash
    );
}

/// A store full of other records reports `CODE_STORE_FULL`, never a panic or a lost record.
#[test]
fn a_full_partition_reports_store_full() {
    let (mut nvs, _) = mount(vec![0xFF; 2 * PAGE_SIZE]);
    let mut last = Ok(());
    for i in 0..400u32 {
        last = ota::set_str(
            &ota::NS,
            &mut nvs,
            &format!("k{i}"),
            "0123456789abcdef0123456789abcdef",
        );
        if last.is_err() {
            break;
        }
    }
    assert_eq!(last.unwrap_err().code, KvError::CODE_STORE_FULL);
    assert!(ota::get_str(&ota::NS, &mut nvs, "k0").unwrap().is_some());
}

/// A cut at every flash write and erase of one operation, the write cut whole or torn: after a reopen the key reads its old or its new value, a second reopen reads the same, and nothing else changed.
#[test]
fn a_cut_at_any_step_of_one_operation_keeps_the_old_or_the_new_value() {
    let cases: Vec<(&str, Option<Val>, Option<Val>)> = vec![
        ("set_u8", Some(Val::U8(1)), Some(Val::U8(2))),
        ("set_u32", Some(Val::U32(1000)), Some(Val::U32(2000))),
        (
            "set_str",
            Some(Val::Str("1.0.0".into())),
            Some(Val::Str("10.20.30-rc.1".into())),
        ),
        ("remove", Some(Val::U8(1)), None),
        ("set_u8 over u32", Some(Val::U32(7)), Some(Val::U8(1))),
        ("first set", None, Some(Val::U32(9))),
    ];
    for (name, old, new) in cases {
        let (mut nvs, view) = mount(blank());
        base(&mut nvs);
        // Fill the active page so the operation also hits a page change on some runs.
        for i in 0..40u32 {
            ota::set_u32(&ota::NS, &mut nvs, "filler", i).unwrap();
        }
        write_ota(&mut nvs, "key", old.as_ref()).unwrap();
        drop(nvs);
        let image = view.snapshot();
        let mut cut = 0u64;
        loop {
            let mut finished = false;
            for torn in [0usize, 4, 16] {
                let ctx = format!("{name} cut {cut} torn {torn}");
                let (mut nvs, view) = mount(image.clone());
                view.reset_counters();
                view.cut_power_torn_after(cut, torn);
                let result = write_ota(&mut nvs, "key", new.as_ref());
                if !view.power_is_cut() {
                    result.unwrap_or_else(|e| panic!("{ctx}: {e}"));
                    finished = true;
                    break;
                }
                drop(nvs);
                view.power_on();
                let (mut first, first_view) = mount(view.snapshot());
                let seen = read_ota(&mut first, "key");
                assert!(seen == old || seen == new, "{ctx}: {seen:?}");
                check_base(&mut first, &ctx);
                drop(first);
                let (mut second, _) = mount(first_view.snapshot());
                assert_eq!(read_ota(&mut second, "key"), seen, "{ctx}: second reopen");
                check_base(&mut second, &ctx);
            }
            if finished {
                break;
            }
            cut += 1;
            assert!(cut < 64, "{name}: the operation never finished");
        }
    }
}

/// Writes in one namespace never change the other, even for the same key name.
#[test]
fn the_namespaces_are_isolated() {
    let (mut nvs, _) = mount(blank());
    PROVISIONING.set_str(&mut nvs, "wifi_ssid", "iot").unwrap();
    PROVISIONING.set_u8(&mut nvs, "rb", 3).unwrap();
    ota::set_u8(&ota::NS, &mut nvs, "rb", 1).unwrap();
    ota::set_str(&ota::NS, &mut nvs, "wifi_ssid", "other").unwrap();
    ota::remove(&ota::NS, &mut nvs, "rb").unwrap();
    assert_eq!(PROVISIONING.get_u8(&mut nvs, "rb").unwrap(), Some(3));
    assert_eq!(
        PROVISIONING
            .get_str(&mut nvs, "wifi_ssid")
            .unwrap()
            .as_deref(),
        Some("iot")
    );
    PROVISIONING.remove(&mut nvs, "wifi_ssid").unwrap();
    assert_eq!(
        ota::get_str(&ota::NS, &mut nvs, "wifi_ssid")
            .unwrap()
            .as_deref(),
        Some("other")
    );
    assert_eq!(ota::get_u8(&ota::NS, &mut nvs, "rb").unwrap(), None);
}

/// The `OtaKv` of the tier's backend over a test mount (the same method bodies as `NvsOtaKv`).
struct TestOtaKv {
    nvs: RefCell<Nvs<Flash>>,
    /// The model: every key the store wrote, with the value of its last successful write (`None`: removed).
    model: BTreeMap<String, Option<Val>>,
    /// The write that failed: its key and the value it would have left.
    pending: Option<(String, Option<Val>)>,
}

impl TestOtaKv {
    fn write(&mut self, key: &str, value: Option<Val>) -> Result<(), KvError> {
        self.pending = Some((key.to_string(), value.clone()));
        write_ota(self.nvs.get_mut(), key, value.as_ref())?;
        self.pending = None;
        self.model.insert(key.to_string(), value);
        Ok(())
    }
}

impl OtaKv for TestOtaKv {
    fn get_u8(&self, key: &str) -> Result<Option<u8>, KvError> {
        ota::get_u8(&ota::NS, &mut self.nvs.borrow_mut(), key)
    }
    fn get_u32(&self, key: &str) -> Result<Option<u32>, KvError> {
        ota::get_u32(&ota::NS, &mut self.nvs.borrow_mut(), key)
    }
    fn get_str(&self, key: &str) -> Result<Option<KvStr>, KvError> {
        ota::get_str(&ota::NS, &mut self.nvs.borrow_mut(), key)
    }
    fn set_u8(&mut self, key: &str, value: u8) -> Result<(), KvError> {
        self.write(key, Some(Val::U8(value)))
    }
    fn set_u32(&mut self, key: &str, value: u32) -> Result<(), KvError> {
        self.write(key, Some(Val::U32(value)))
    }
    fn set_str(&mut self, key: &str, value: &str) -> Result<(), KvError> {
        self.write(key, Some(Val::Str(value.to_string())))
    }
    fn remove(&mut self, key: &str) -> Result<(), KvError> {
        self.write(key, None)
    }
}

fn entropy() -> u32 {
    7
}

/// The backend over `nvs`, its model seeded with the OTA records of [`base`].
fn traced(nvs: Nvs<Flash>) -> TestOtaKv {
    let mut model = BTreeMap::new();
    model.insert("att_ctr".to_string(), Some(Val::U32(41)));
    model.insert("rej_ver".to_string(), Some(Val::Str("1.0.0".into())));
    TestOtaKv {
        nvs: RefCell::new(nvs),
        model,
        pending: None,
    }
}

/// An attempt from start to rollback report, then a refusal and a fresh attempt that completes.
fn ota_sequence(store: &mut OtaStore<TestOtaKv>) -> Result<(), juggler::ota::persist::StoreError> {
    let v2 = Version::new(2, 0, 0);
    let id = store.begin_attempt(v2, SlotId(1), false)?;
    store.mark_boot_selected()?;
    store.report_rollback(id, Some(v2), false)?;
    store.mark_report_delivered(id)?;
    store.refuse_version(Version::new(2, 0, 1))?;
    let v3 = Version::new(3, 0, 0);
    store.begin_attempt(v3, SlotId(0), true)?;
    store.mark_boot_selected()?;
    store.mark_activated()?;
    store.complete_attempt(v3)?;
    Ok(())
}

/// The model check: the OTA store's write sequences over the tier's backend, cut at every flash write and erase. After the reopen every key reads its last committed value, except the key of the interrupted write, which reads its old or its new value; a key never written before reads absent or new.
#[test]
fn every_ota_store_sequence_cut_anywhere_leaves_each_key_old_or_new() {
    let fresh = || {
        let (mut nvs, view) = mount(blank());
        base(&mut nvs);
        drop(nvs);
        view.snapshot()
    };
    let image = fresh();
    let mutations = {
        let (nvs, view) = mount(image.clone());
        view.reset_counters();
        let mut store = OtaStore::open(traced(nvs), entropy);
        ota_sequence(&mut store).unwrap();
        view.counters().mutations()
    };
    assert!(mutations > 20, "{mutations}");
    for cut in 0..mutations {
        for torn in [0usize, 8] {
            let ctx = format!("cut {cut} torn {torn}");
            let (nvs, view) = mount(image.clone());
            view.reset_counters();
            view.cut_power_torn_after(cut, torn);
            let mut store = OtaStore::open(traced(nvs), entropy);
            assert!(ota_sequence(&mut store).is_err(), "{ctx}");
            let kv = store.into_kv();
            view.power_on();
            let (mut nvs, _) = mount(view.snapshot());
            for (key, value) in &kv.model {
                let seen = read_ota(&mut nvs, key);
                let pending_new = kv
                    .pending
                    .as_ref()
                    .filter(|(k, _)| k == key)
                    .map(|(_, v)| v.clone());
                assert!(
                    seen == *value || pending_new.as_ref() == Some(&seen),
                    "{ctx}: {key} reads {seen:?}, last committed {value:?}, pending {pending_new:?}"
                );
            }
            if let Some((key, new)) = &kv.pending {
                if !kv.model.contains_key(key) {
                    let seen = read_ota(&mut nvs, key);
                    assert!(seen.is_none() || seen == *new, "{ctx}: {key} {seen:?}");
                }
            }
            check_provisioning(&mut nvs, &ctx);
        }
    }
}

/// An old-log sector (format 1, one `u8` entry), built from the documented layout.
fn old_log_sector() -> Vec<u8> {
    let mut s = vec![0x01, 1, 0, 0, 5, 0, 0, 0];
    s.push(2);
    s.extend_from_slice(b"rb");
    s.extend_from_slice(&[1, 0]);
    let len = (s.len() + 4) as u16;
    s[2..4].copy_from_slice(&len.to_le_bytes());
    let crc = software_crc32(0, &s);
    s.extend_from_slice(&crc.to_le_bytes());
    s.resize(PAGE_SIZE, 0xFF);
    s
}

/// The old-log sweep before the mount, beside pages `esp-nvs` wrote: exactly the old-log sectors are erased, every record survives.
#[test]
fn the_old_log_sweep_erases_exactly_the_old_log_sectors_beside_nvs_pages() {
    let (mut nvs, view) = mount(blank());
    base(&mut nvs);
    drop(nvs);
    let mut image = view.snapshot();
    let mut placed = Vec::new();
    for page in 0..PAGES {
        let range = page * PAGE_SIZE..(page + 1) * PAGE_SIZE;
        if image[range.clone()].iter().all(|&b| b == 0xFF) && placed.len() < 2 {
            image[range].copy_from_slice(&old_log_sector());
            placed.push(page);
        }
    }
    assert_eq!(placed.len(), 2);
    let mut flash = TestFlash::from_bytes(image.clone());
    let pre = pre_mount(&mut flash, 0, SIZE as u32, ProbeMode::Plaintext).unwrap();
    assert_eq!(pre.decision, ProbeDecision::Accept);
    assert_eq!(pre.sweep, Sweep::Erased(2));
    let after = flash.snapshot();
    for page in 0..PAGES {
        let range = page * PAGE_SIZE..(page + 1) * PAGE_SIZE;
        if placed.contains(&page) {
            assert!(after[range].iter().all(|&b| b == 0xFF), "page {page}");
        } else {
            assert_eq!(after[range.clone()], image[range], "page {page}");
        }
    }
    let (mut nvs, _) = mount(after);
    check_base(&mut nvs, "after the sweep");
}

/// A sector of the pre-0.10.0 provisioning TLV record (`juggler` `flash-store`, v0.9.0), built from its documented layout.
///
/// `[magic:u32 LE = 0x5246_5052][layout_ver = 1][seq:u32 LE][record_len:u16 LE][profile_len:u8][profile][TLV: tag, len, value ...][crc32 LE]`, padded with `0xFF`.
/// The store kept two such sectors (A/B) at a firmware-chosen offset, never inside `nvs` in a shipped example.
fn old_tlv_sector(seq: u32) -> Vec<u8> {
    let mut s = Vec::new();
    s.extend_from_slice(&0x5246_5052u32.to_le_bytes());
    s.push(1);
    s.extend_from_slice(&seq.to_le_bytes());
    s.extend_from_slice(&[0, 0]);
    let profile = b"wifi_mqtt";
    s.push(profile.len() as u8);
    s.extend_from_slice(profile);
    for (tag, value) in [(0x01u8, &b"iot"[..]), (0x02, b"wifi-credential-sentinel")] {
        s.push(tag);
        s.push(value.len() as u8);
        s.extend_from_slice(value);
    }
    let len = (s.len() + 4) as u16;
    s[9..11].copy_from_slice(&len.to_le_bytes());
    let crc = software_crc32(0, &s);
    s.extend_from_slice(&crc.to_le_bytes());
    s.resize(PAGE_SIZE, 0xFF);
    s
}

fn put(image: &mut [u8], page: usize, sector: &[u8]) {
    image[page * PAGE_SIZE..(page + 1) * PAGE_SIZE].copy_from_slice(sector);
}

fn refusal_of(image: &[u8]) -> Option<NvsOpenRefusal> {
    let mut flash = TestFlash::from_bytes(image.to_vec());
    let out = pre_mount(&mut flash, 0, SIZE as u32, ProbeMode::Plaintext);
    assert_eq!(
        flash.snapshot(),
        image,
        "a refusal or acceptance here must not write"
    );
    match out {
        Err(e @ PreMountError::Refused(_)) => e.refusal(),
        other => panic!("expected a refusal, got {other:?}"),
    }
}

/// Characterisation (0.10.0): an old TLV record in an otherwise blank `nvs` range is refused as foreign, one sector or both, and nothing is written.
///
/// A shipped layout never put it there (the examples used `0x300000`), so this only fixes what a hand-made layout would see: the one-time erase of `nvs`.
#[test]
fn today_an_old_tlv_record_in_a_blank_nvs_range_is_refused_as_foreign() {
    let foreign = Some(NvsOpenRefusal::Probe(NvsClass::Unreadable(
        Unreadable::Foreign,
    )));
    let mut one = blank();
    put(&mut one, 0, &old_tlv_sector(1));
    assert_eq!(refusal_of(&one), foreign);
    let mut both = one.clone();
    put(&mut both, 1, &old_tlv_sector(2));
    assert_eq!(refusal_of(&both), foreign);
}

/// Characterisation (0.10.0): the layout of a real 0.9.0 consumer, the provisioning store at the `nvs` offset with the whole 6-sector `nvs` partition as its region.
///
/// After one save only sector A holds a record, after two saves both do (A/B), and a cut third save can leave B torn.
/// Each reads as foreign and is refused, nothing is written, and the credentials stay on flash until `nvs` is erased once, which clears them.
#[test]
fn today_a_0_9_0_store_at_the_nvs_offset_is_refused_and_an_nvs_erase_clears_it() {
    let foreign = Some(NvsOpenRefusal::Probe(NvsClass::Unreadable(
        Unreadable::Foreign,
    )));
    let mut after_one_save = blank();
    put(&mut after_one_save, 0, &old_tlv_sector(1));
    let mut after_two_saves = after_one_save.clone();
    put(&mut after_two_saves, 1, &old_tlv_sector(2));
    let mut torn_third = after_two_saves.clone();
    let mut cut = old_tlv_sector(3);
    cut[40..].fill(0xFF);
    put(&mut torn_third, 0, &cut);
    for (name, image) in [
        ("one save", after_one_save),
        ("two saves", after_two_saves),
        ("torn third save", torn_third),
    ] {
        assert_eq!(refusal_of(&image), foreign, "{name}");
        let mut flash = TestFlash::from_bytes(image);
        flash.erase(0, SIZE as u32).unwrap();
        let pre = pre_mount(&mut flash, 0, SIZE as u32, ProbeMode::Plaintext).unwrap();
        assert_eq!(pre.decision, ProbeDecision::AcceptNoEvidence, "{name}");
        assert!(
            !flash.snapshot().windows(8).any(|w| w == b"wifi-cre"),
            "{name}"
        );
    }
}

/// Characterisation (0.10.0): one old TLV sector beside old-log sectors reads as a torn old-log write, so the open is accepted, the sweep is deferred and nothing is erased; two of them are refused.
#[test]
fn today_an_old_tlv_record_beside_old_log_sectors_defers_the_sweep_and_two_are_refused() {
    let mut image = blank();
    put(&mut image, 0, &old_tlv_sector(1));
    put(&mut image, 2, &old_log_sector());
    put(&mut image, 3, &old_log_sector());
    let mut flash = TestFlash::from_bytes(image.clone());
    let pre = pre_mount(&mut flash, 0, SIZE as u32, ProbeMode::Plaintext).unwrap();
    assert_eq!(pre.decision, ProbeDecision::AcceptNoEvidence);
    assert_eq!(pre.sweep, Sweep::Deferred);
    assert_eq!(pre.report.foreign_pages, 1);
    assert_eq!(pre.report.legacy_pages, 2);
    assert_eq!(flash.snapshot(), image, "the deferred sweep erases nothing");

    put(&mut image, 1, &old_tlv_sector(2));
    assert_eq!(
        refusal_of(&image),
        Some(NvsOpenRefusal::Probe(NvsClass::Unreadable(
            Unreadable::Foreign
        )))
    );
}

/// Characterisation (0.10.0): an old TLV record beside valid NVS pages is accepted and counted as a foreign page, never as entries.
///
/// The sweep does not touch it and no namespace sees its bytes.
/// `esp-nvs` 0.6.3 keeps it through light use, so its credentials stay on flash, and erases it as a corrupt page only when a heavily used store compacts into it.
#[test]
fn today_an_old_tlv_record_beside_valid_nvs_pages_is_left_alone_under_light_use_and_erased_by_esp_nvs_under_heavy_use(
) {
    let (mut nvs, view) = mount(blank());
    base(&mut nvs);
    drop(nvs);
    let clean = view.snapshot();
    let mut clean_flash = TestFlash::from_bytes(clean.clone());
    let clean_pre = pre_mount(&mut clean_flash, 0, SIZE as u32, ProbeMode::Plaintext).unwrap();

    let blanks: Vec<usize> = (0..PAGES)
        .filter(|p| {
            clean[p * PAGE_SIZE..(p + 1) * PAGE_SIZE]
                .iter()
                .all(|&b| b == 0xFF)
        })
        .collect();
    assert!(blanks.len() >= 3, "{blanks:?}");
    let tlv_page = blanks[0];
    let mut image = clean.clone();
    put(&mut image, tlv_page, &old_tlv_sector(7));

    let mut flash = TestFlash::from_bytes(image.clone());
    let pre = pre_mount(&mut flash, 0, SIZE as u32, ProbeMode::Plaintext).unwrap();
    assert_eq!(pre.decision, ProbeDecision::Accept);
    assert_eq!(pre.sweep, Sweep::NotNeeded);
    assert_eq!(pre.report.foreign_pages, 1);
    assert_eq!(pre.report.legacy_pages, 0);
    assert_eq!(pre.report.valid_pages, clean_pre.report.valid_pages);
    assert_eq!(pre.report.written_entries, clean_pre.report.written_entries);
    assert_eq!(flash.snapshot(), image);

    let tlv = image[tlv_page * PAGE_SIZE..(tlv_page + 1) * PAGE_SIZE].to_vec();
    let churn = |keys: u32| {
        let (mut nvs, view) = mount(image.clone());
        check_base(&mut nvs, "mounted");
        for i in 0..keys {
            ota::set_u32(&ota::NS, &mut nvs, &format!("k{i}"), i).unwrap();
        }
        for round in 0..3u32 {
            for i in 0..keys {
                ota::remove(&ota::NS, &mut nvs, &format!("k{i}")).unwrap();
            }
            for i in 0..keys {
                ota::set_u32(&ota::NS, &mut nvs, &format!("k{i}"), i + round).unwrap();
            }
        }
        check_base(&mut nvs, &format!("{keys} keys, after the churn"));
        drop(nvs);
        let after = view.snapshot();
        after[tlv_page * PAGE_SIZE..(tlv_page + 1) * PAGE_SIZE] == tlv[..]
    };
    // A few hundred records (the OTA store holds about 24) never reach the foreign page.
    assert!(churn(250), "esp-nvs kept the foreign page under light use");
    // A store filled beyond three pages makes `esp-nvs` compact into it: erased, with the records intact.
    assert!(
        !churn(500),
        "esp-nvs erased the foreign page under heavy use"
    );
}

/// A key name of 15 bytes is the longest NVS takes.
#[test]
fn the_longest_key_is_fifteen_bytes() {
    let (mut nvs, _) = mount(blank());
    ota::set_u8(&ota::NS, &mut nvs, "fifteen_bytes_a", 1).unwrap();
    assert_eq!(
        ota::get_u8(&ota::NS, &mut nvs, "fifteen_bytes_a").unwrap(),
        Some(1)
    );
    assert!(!format!("{}", NvsKvError::Busy).is_empty());
}
