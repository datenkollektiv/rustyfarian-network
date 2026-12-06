//! The ESP-IDF glue of the cross-tier NVS store check (`examples-shared/nvs_store_app.rs`), shared by the `idf_*_nvs_store` and `idf_*_nvs_store_enc` examples.
//!
//! One boot is one job: wait [`SETTLE_SECS`](crate::nvs_store_app::SETTLE_SECS), open the NVS partition through `NvsPartition::open`, open the stores, run the step the board is at, and repeat the verdict line every 5 s.
//! No Wi-Fi is brought up.
//!
//! Build-time switches, all bench only (`bench/<board>/nvs-store*.toml`):
//!
//! - `NVS_STORE_EXPECT` selects a read-only job instead of a step ([`Expect`](crate::nvs_store_app::Expect)): `clean`, or one of the refusal jobs, which open through `NvsPartition::open` and expect one exact refusal (`refused-plaintext` instead probes `nvs_enc` directly and never mounts, because `NvsProtection::Plaintext` opens the partition labelled `nvs`);
//! - `NVS_STORE_ERASE_TEST_PARTITION=1`: before the open, erase the test partition at `0x12000`, because an image on another partition table overwrites it between checks: `nvs_enc` in a bench-key image, or `nvs` on the swapped bench table (`partitions.nvs-store-swap.csv`, where the default `nvs` region is labelled `nvs_keep`); any other image refuses the switch.
//!
//! The partitions are hashed raw (FNV-1a) at the start and the end of every read-only job; values are logged only as short hashes, no key byte ever.

use std::ffi::CStr;

use embedded_storage::nor_flash::{ErrorType, NorFlashError, NorFlashErrorKind, ReadNorFlash};
use esp_idf_svc::sys;
use juggler::nvs::{probe, ProbeDecision, ProbeMode, BENCH_PARTITION_LABEL};
use rustyfarian_esp_idf_network::nvs::{NvsHardware, NvsOpenError, NvsPartition, NvsProtection};
use rustyfarian_esp_idf_network::ota::{open_store, open_store_in};
use rustyfarian_esp_idf_network::provisioning::{
    FailureCounts, ProvisioningConfig, ProvisioningStore,
};

use crate::nvs_store_app::{self, Expect, ProvStore, Verdict, BOOK_NAMESPACE, SETTLE_SECS};

impl ProvStore for ProvisioningStore {
    fn load(&self) -> anyhow::Result<Option<ProvisioningConfig>> {
        ProvisioningStore::load(self)
    }

    fn load_failure_counts(&self) -> anyhow::Result<FailureCounts> {
        ProvisioningStore::load_failure_counts(self)
    }

    fn save_failure_counts(&mut self, counts: FailureCounts) -> anyhow::Result<()> {
        ProvisioningStore::save_failure_counts(self, counts)
    }
}

fn random() -> u32 {
    // SAFETY: `esp_random` has no preconditions.
    unsafe { sys::esp_random() }
}

fn erase_test_partition_first() -> bool {
    option_env!("NVS_STORE_ERASE_TEST_PARTITION") == Some("1")
}

/// One NVS partition, read raw.
struct Raw {
    part: *const sys::esp_partition_t,
}

#[derive(Debug)]
struct RawError;

impl NorFlashError for RawError {
    fn kind(&self) -> NorFlashErrorKind {
        NorFlashErrorKind::Other
    }
}

impl ErrorType for Raw {
    type Error = RawError;
}

impl ReadNorFlash for Raw {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), RawError> {
        // SAFETY: `bytes` holds `bytes.len()` bytes; ESP-IDF checks the range.
        sys::esp!(unsafe {
            sys::esp_partition_read_raw(
                self.part,
                offset as usize,
                bytes.as_mut_ptr().cast(),
                bytes.len(),
            )
        })
        .map_err(|_| RawError)
    }

    fn capacity(&self) -> usize {
        self.size() as usize
    }
}

impl Raw {
    /// The partition labelled `label` with subtype `nvs`, if the table has one.
    fn find(label: &CStr) -> Option<Self> {
        // SAFETY: the label is NUL-terminated; the returned pointer stays valid for the program.
        let part = unsafe {
            sys::esp_partition_find_first(
                sys::esp_partition_type_t_ESP_PARTITION_TYPE_DATA,
                sys::esp_partition_subtype_t_ESP_PARTITION_SUBTYPE_DATA_NVS,
                label.as_ptr(),
            )
        };
        (!part.is_null()).then_some(Self { part })
    }

    fn size(&self) -> u32 {
        // SAFETY: non-null, from `esp_partition_find_first`.
        unsafe { (*self.part).size }
    }

    fn address(&self) -> u32 {
        // SAFETY: non-null, from `esp_partition_find_first`.
        unsafe { (*self.part).address }
    }

    /// FNV-1a over the whole partition.
    fn hash(&mut self) -> Result<u32, &'static str> {
        let mut h: u32 = 0x811C_9DC5;
        let mut buf = [0u8; 256];
        for at in (0..self.size()).step_by(buf.len()) {
            ReadNorFlash::read(self, at, &mut buf).map_err(|_| "flash read")?;
            for &b in &buf {
                h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
            }
        }
        Ok(h)
    }

    fn erase_all(&mut self) -> Result<(), &'static str> {
        // SAFETY: the whole partition; only ever the bench test partition at `TEST_PARTITION_OFFSET` (checked by the caller).
        sys::esp!(unsafe { sys::esp_partition_erase_range(self.part, 0, self.size() as usize) })
            .map_err(|_| "erase the test partition")
    }
}

/// Where both bench tables (`partitions.nvs-enc-bench.csv`, `partitions.nvs-store-swap.csv`) put the test partition.
const TEST_PARTITION_OFFSET: u32 = 0x12000;

/// Every NVS row a bench table can have: the default `nvs`, the test partition `nvs_enc`, and `nvs_keep`, the default region on the swapped table.
const LABELS: [&CStr; 3] = [c"nvs", c"nvs_enc", c"nvs_keep"];

/// The raw hashes of the rows of [`LABELS`] (0 for an absent row).
fn hash_rows() -> Result<[u32; 3], &'static str> {
    let mut out = [0u32; 3];
    for (i, label) in LABELS.iter().enumerate() {
        if let Some(mut raw) = Raw::find(label) {
            out[i] = raw.hash()?;
        }
    }
    Ok(out)
}

/// Logs the hashes of every row before and after a read-only job; `true` when none changed.
fn rows_unchanged(before: &[u32; 3], after: &[u32; 3]) -> bool {
    for (i, label) in LABELS.iter().enumerate() {
        if Raw::find(label).is_none() {
            continue;
        }
        log::info!(
            "NVSSTORE idf partition {}: #{:08x} before, #{:08x} after",
            label.to_str().unwrap_or("?"),
            before[i],
            after[i]
        );
    }
    before == after
}

/// The partition the erase switch may erase: the test partition at [`TEST_PARTITION_OFFSET`], `nvs_enc` in a bench-key image or `nvs` on the swapped bench table.
fn erasable_test_partition(bench_key: bool) -> Result<Raw, &'static str> {
    let raw = if bench_key {
        Raw::find(c"nvs_enc").ok_or("no nvs_enc partition")?
    } else {
        if Raw::find(c"nvs_keep").is_none() {
            return Err("NVS_STORE_ERASE_TEST_PARTITION needs a bench-key image or the swapped bench table (nvs_keep)");
        }
        Raw::find(c"nvs").ok_or("no nvs partition")?
    };
    if raw.address() != TEST_PARTITION_OFFSET {
        return Err("the partition to erase is not the bench test partition");
    }
    Ok(raw)
}

/// A refusal job: the open (or the plaintext probe of `nvs_enc`) must refuse exactly as expected, and no partition may change.
fn refusal_job(expect: Expect, protection: NvsProtection) -> Result<&'static str, &'static str> {
    let before = hash_rows()?;
    match expect {
        Expect::RefusedPlaintext => {
            let mut raw = Raw::find(c"nvs_enc").ok_or("no nvs_enc partition")?;
            let size = raw.size();
            let report =
                probe(&mut raw, 0, size, ProbeMode::Plaintext).map_err(|_| "probe of nvs_enc")?;
            match report.decision() {
                ProbeDecision::Refuse => log::info!(
                    "NVSSTORE idf plaintext reading of nvs_enc refused as expected ({})",
                    report.class
                ),
                ProbeDecision::AcceptNoEvidence => {
                    log::error!(
                        "NVSSTORE idf: nvs_enc holds nothing to refuse (run the check's first job)"
                    );
                    return Err("nothing to refuse");
                }
                ProbeDecision::Accept => {
                    log::error!("NVSSTORE idf: the plaintext reading of nvs_enc was accepted");
                    return Err("accepted");
                }
            }
        }
        _ => match NvsPartition::open(NvsHardware::new(), protection) {
            Ok(_) => {
                log::error!("NVSSTORE idf: the open was accepted, a refusal was expected");
                return Err("accepted");
            }
            Err(NvsOpenError::Refused(why)) if expect.matches(&why) => {
                log::info!("NVSSTORE idf open refused as expected: {why}")
            }
            Err(NvsOpenError::Refused(why)) => {
                log::error!("NVSSTORE idf: the open was refused for another reason: {why}");
                return Err("refused for another reason");
            }
            Err(e) => {
                log::error!("NVSSTORE idf: the open failed without a refusal: {e}");
                return Err("open failed");
            }
        },
    }
    let after = hash_rows()?;
    if !rows_unchanged(&before, &after) {
        log::error!("NVSSTORE idf: a partition changed although the open refused");
        return Err("partition changed");
    }
    Ok("PASS REFUSED")
}

/// The clean check after step 3: open, read, write nothing through the stores.
fn clean_job(protection: NvsProtection) -> Result<&'static str, &'static str> {
    let before = hash_rows()?;
    let nvs = NvsPartition::open(NvsHardware::new(), protection).map_err(|e| {
        log::error!("NVSSTORE idf: the NVS partition did not open: {e}");
        "open"
    })?;
    log::info!(
        "NVSSTORE idf open: {} pages, class {}",
        nvs.probe_report().pages,
        nvs.probe_report().class
    );
    let ota = open_store(&nvs).map_err(|_| "OTA store")?;
    let book = open_store_in(&nvs, BOOK_NAMESPACE)
        .map_err(|_| "bookkeeping namespace")?
        .into_kv();
    let prov = ProvisioningStore::open(&nvs).map_err(|_| "provisioning store")?;
    let verdict = nvs_store_app::check_clean("idf", &ota, &book, &prov)?;
    let after = hash_rows()?;
    if rows_unchanged(&before, &after) {
        log::info!("NVSSTORE idf clean check left every partition unchanged");
    } else {
        log::warn!(
            "NVSSTORE idf: the open or a namespace open wrote to flash during the clean check"
        );
    }
    Ok(verdict.word())
}

/// One job of the check.
fn job(protection: NvsProtection) -> Result<&'static str, &'static str> {
    let expect = Expect::of_build()?;
    if matches!(protection, NvsProtection::HmacKey(_)) && expect != Expect::RefusedUnsupported {
        return Err("an HmacKey image runs only the refused-unsupported job: no eFuse key is ever used on the bench");
    }
    let bench_key = protection.partition_label() == BENCH_PARTITION_LABEL;
    if bench_key {
        let start = Raw::find(c"nvs_enc")
            .ok_or("no nvs_enc partition")?
            .hash()?;
        log::info!("NVSSTORE idf nvs_enc start #{start:08x}");
    }
    match expect {
        Expect::Open => {}
        Expect::Clean => return clean_job(protection),
        _ => return refusal_job(expect, protection),
    }
    if erase_test_partition_first() {
        let mut raw = erasable_test_partition(bench_key)?;
        raw.erase_all()?;
        log::warn!(
            "NVSSTORE idf erased the test partition at {TEST_PARTITION_OFFSET:#x}; the check starts here"
        );
    }
    let nvs = NvsPartition::open(NvsHardware::new(), protection).map_err(|e| {
        log::error!("NVSSTORE idf: the NVS partition did not open: {e}");
        "open"
    })?;
    log::info!(
        "NVSSTORE idf open: {} pages, class {}",
        nvs.probe_report().pages,
        nvs.probe_report().class
    );
    let mut ota = open_store(&nvs).map_err(|_| "OTA store")?;
    let mut book = open_store_in(&nvs, BOOK_NAMESPACE)
        .map_err(|_| "bookkeeping namespace")?
        .into_kv();
    let mut prov = ProvisioningStore::open(&nvs).map_err(|_| "provisioning store")?;
    let verdict =
        nvs_store_app::run("idf", random, &mut ota, &mut book, &mut prov).map(Verdict::word)?;
    if bench_key {
        let end = Raw::find(c"nvs_enc")
            .ok_or("no nvs_enc partition")?
            .hash()?;
        log::info!("NVSSTORE idf nvs_enc end #{end:08x}");
    }
    Ok(verdict)
}

fn free_heap() -> u32 {
    // SAFETY: plain query.
    unsafe { sys::esp_get_free_heap_size() }
}

/// The job, then the verdict line every 5 s.
pub fn run(protection: NvsProtection) -> ! {
    log::info!(
        "NVSSTORE settle: waiting {SETTLE_SECS} s before touching flash (a boot caused by the bench's board detection is cut off by the flash)"
    );
    std::thread::sleep(std::time::Duration::from_secs(u64::from(SETTLE_SECS)));
    let free_before = free_heap();
    let verdict = match job(protection) {
        Ok(word) => word,
        Err(why) => {
            log::error!("NVSSTORE idf error: {why}");
            "FAIL"
        }
    };
    log::info!(
        "NVSSTORE idf heap: {} B free, {} B used by the stores",
        free_heap(),
        free_before.saturating_sub(free_heap())
    );
    loop {
        log::info!("NVSSTORE idf verdict: {verdict}");
        // Flush the USB Serial/JTAG FIFO, so the line is not held back until the next boot.
        // SAFETY: fd 1 is the console.
        unsafe { sys::fsync(1) };
        std::thread::sleep(std::time::Duration::from_secs(5));
    }
}
