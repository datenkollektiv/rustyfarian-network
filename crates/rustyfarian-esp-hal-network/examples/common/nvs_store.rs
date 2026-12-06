//! The esp-hal glue of the cross-tier NVS store check (`examples-shared/nvs_store_app.rs`), shared by the `hal_*_nvs_store` and `hal_*_nvs_store_enc` examples.
//!
//! One boot is one job: wait [`SETTLE_SECS`](crate::nvs_store_app::SETTLE_SECS), open the NVS partition, open the stores, run the step the board is at, and repeat the verdict line every 5 s.
//! No Wi-Fi is brought up.
//!
//! With `NVS_STORE_EXPECT` at build time the image runs one read-only job instead of a step ([`Expect`](crate::nvs_store_app::Expect)): `clean` after step 3, or a refusal job, in which `NvsPartition::open` must refuse exactly as expected and neither the region at `0x9000` nor the one at `0x12000` may change (FNV-1a over both before and after the open).
//! `refused-plaintext` is ESP-IDF only: on this tier `NvsProtection::Plaintext` opens the partition labelled `nvs`, so the plaintext open of encrypted data runs on the swapped bench table (`partitions.nvs-store-swap.csv`) as a `refused` job.

use embassy_time::{Duration, Timer};
use embedded_storage::nor_flash::ReadNorFlash;
use rustyfarian_esp_hal_network::nvs::{
    NvsHardware, NvsOpenError, NvsPartition, NvsProtection, SharedFlash,
};
use rustyfarian_esp_hal_network::ota::{NvsOtaKv, OtaStore};
use rustyfarian_esp_hal_network::provisioning::{FailureCounts, ProvisioningStore};

use crate::nvs_store_app::{self, Expect, ProvStore, Verdict, BOOK_NAMESPACE, SETTLE_SECS};

impl ProvStore for ProvisioningStore {
    fn load(&self) -> anyhow::Result<Option<juggler::provisioning::ProvisioningConfig>> {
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
    esp_hal::rng::Rng::new().random()
}

/// Offset and size of the two regions a job hashes (absent ones are `None`).
type Rows = [Option<(u32, u32)>; 2];

/// The regions of both bench tables: `partitions.nvs-enc-bench.csv` (`nvs`, `nvs_enc`), which `scripts/flash.sh` gives every `*_nvs_store_enc` image,
/// and `partitions.nvs-store-swap.csv` (`nvs_keep`, `nvs`), the swapped table of the plaintext refusal job; both have the same two regions.
///
/// Not read from the partition table, which needs a `FlashStorage` of its own: with a second `FlashStorage::new` in the boot
/// the open failed to read the table (`StorageError`, C6, 2026-12-06); esp-storage 0.10 sizes the flash with an RDID read
/// of SPI1 in `new`, the likely cause.
const ENC_IMAGE_ROWS: Rows = [Some((0x9000, 0x6000)), Some((0x12000, 0x8000))];

/// The default `nvs` region of every bench table, alone: the clean check.
const NVS_ROW: Rows = [Some((0x9000, 0x6000)), None];

/// Logs the hashes of the regions before and after a read-only job; `true` when none changed.
fn rows_unchanged(rows: &Rows, before: &[u32; 2], after: &[u32; 2]) -> bool {
    for (i, row) in rows.iter().enumerate() {
        if let Some((offset, _)) = row {
            log::info!(
                "NVSSTORE hal region {offset:#x}: #{:08x} before, #{:08x} after",
                before[i],
                after[i]
            );
        }
    }
    before == after
}

/// FNV-1a over the bytes of each row; 0 for an absent row.
fn hash_rows(
    mut read: impl FnMut(u32, &mut [u8]) -> Result<(), &'static str>,
    rows: &Rows,
) -> Result<[u32; 2], &'static str> {
    let mut out = [0u32; 2];
    let mut buf = [0u8; 256];
    for (i, row) in rows.iter().enumerate() {
        let Some((offset, size)) = *row else {
            continue;
        };
        let mut h: u32 = 0x811C_9DC5;
        for at in (0..size).step_by(buf.len()) {
            read(offset + at, &mut buf)?;
            for &b in &buf {
                h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
            }
        }
        out[i] = h;
    }
    Ok(out)
}

/// A refusal job: the open must refuse exactly as expected and leave both regions as they were.
fn refusal_job(
    flash: esp_hal::peripherals::FLASH<'static>,
    expect: Expect,
    protection: NvsProtection,
) -> Result<&'static str, &'static str> {
    if expect == Expect::RefusedPlaintext {
        return Err("refused-plaintext is an ESP-IDF job; on esp-hal use refused on the swapped bench table");
    }
    let shared = SharedFlash::new(flash).map_err(|_| "shared flash taken")?;
    let rows = ENC_IMAGE_ROWS;
    let mut nor = shared;
    let before = hash_rows(
        |at, buf| ReadNorFlash::read(&mut nor, at, buf).map_err(|_| "flash read"),
        &rows,
    )?;
    match NvsPartition::open(NvsHardware::new(shared), protection) {
        Ok(_) => {
            log::error!("NVSSTORE hal: the open was accepted, a refusal was expected");
            return Err("accepted");
        }
        Err(NvsOpenError::Refused(why)) if expect.matches(&why) => {
            log::info!("NVSSTORE hal open refused as expected: {why}")
        }
        Err(NvsOpenError::Refused(why)) => {
            log::error!("NVSSTORE hal: the open was refused for another reason: {why}");
            return Err("refused for another reason");
        }
        Err(e) => {
            log::error!("NVSSTORE hal: the open failed without a refusal: {e}");
            return Err("open failed");
        }
    }
    let after = hash_rows(
        |at, buf| ReadNorFlash::read(&mut nor, at, buf).map_err(|_| "flash read"),
        &rows,
    )?;
    if !rows_unchanged(&rows, &before, &after) {
        log::error!("NVSSTORE hal: a partition changed although the open refused");
        return Err("partition changed");
    }
    Ok("PASS REFUSED")
}

/// The clean check after step 3: open, read, write nothing through the stores.
fn clean_job(
    flash: esp_hal::peripherals::FLASH<'static>,
    protection: NvsProtection,
) -> Result<&'static str, &'static str> {
    let shared = SharedFlash::new(flash).map_err(|_| "shared flash taken")?;
    let mut nor = shared;
    let before = hash_rows(
        |at, buf| ReadNorFlash::read(&mut nor, at, buf).map_err(|_| "flash read"),
        &NVS_ROW,
    )?;
    let nvs = NvsPartition::open(NvsHardware::new(shared), protection).map_err(|e| {
        log::error!("NVSSTORE hal: the NVS partition did not open: {e}");
        "open"
    })?;
    log::info!(
        "NVSSTORE hal open: {} pages, class {}",
        nvs.probe_report().pages,
        nvs.probe_report().class
    );
    let ota = OtaStore::open(NvsOtaKv::open(&nvs), random);
    let book = NvsOtaKv::open_in(&nvs, BOOK_NAMESPACE).map_err(|_| "bookkeeping namespace")?;
    let prov = ProvisioningStore::open(&nvs).map_err(|_| "provisioning store")?;
    let verdict = nvs_store_app::check_clean("hal", &ota, &book, &prov)?;
    let after = hash_rows(
        |at, buf| ReadNorFlash::read(&mut nor, at, buf).map_err(|_| "flash read"),
        &NVS_ROW,
    )?;
    if rows_unchanged(&NVS_ROW, &before, &after) {
        log::info!("NVSSTORE hal clean check left nvs unchanged");
    } else {
        log::warn!("NVSSTORE hal: the open wrote to nvs during the clean check");
    }
    Ok(verdict.word())
}

/// One job of the check.
fn job(
    flash: esp_hal::peripherals::FLASH<'static>,
    protection: NvsProtection,
) -> Result<&'static str, &'static str> {
    let expect = Expect::of_build()?;
    if matches!(protection, NvsProtection::HmacKey(_)) && expect != Expect::RefusedUnsupported {
        return Err("an HmacKey image runs only the refused-unsupported job: no eFuse key is ever used on the bench");
    }
    match expect {
        Expect::Open => {}
        Expect::Clean => return clean_job(flash, protection),
        _ => return refusal_job(flash, expect, protection),
    }
    let shared = SharedFlash::new(flash).map_err(|_| "shared flash taken")?;
    let nvs = NvsPartition::open(NvsHardware::new(shared), protection).map_err(|e| {
        log::error!("NVSSTORE hal: the NVS partition did not open: {e}");
        "open"
    })?;
    log::info!(
        "NVSSTORE hal open: {} pages, class {}",
        nvs.probe_report().pages,
        nvs.probe_report().class
    );
    let mut ota = OtaStore::open(NvsOtaKv::open(&nvs), random);
    let mut book = NvsOtaKv::open_in(&nvs, BOOK_NAMESPACE).map_err(|_| "bookkeeping namespace")?;
    let mut prov = ProvisioningStore::open(&nvs).map_err(|_| "provisioning store")?;
    nvs_store_app::run("hal", random, &mut ota, &mut book, &mut prov).map(Verdict::word)
}

/// The job, then the verdict line every 5 s.
pub async fn run(flash: esp_hal::peripherals::FLASH<'static>, protection: NvsProtection) -> ! {
    log::info!(
        "NVSSTORE settle: waiting {SETTLE_SECS} s before touching flash (a boot caused by the bench's board detection is cut off by the flash)"
    );
    Timer::after(Duration::from_secs(u64::from(SETTLE_SECS))).await;
    let free_before = esp_alloc::HEAP.free();
    let verdict = match job(flash, protection) {
        Ok(word) => word,
        Err(why) => {
            log::error!("NVSSTORE hal error: {why}");
            "FAIL"
        }
    };
    log::info!(
        "NVSSTORE hal heap: {} B free, {} B used by the stores",
        esp_alloc::HEAP.free(),
        free_before.saturating_sub(esp_alloc::HEAP.free())
    );
    loop {
        log::info!("NVSSTORE hal verdict: {verdict}");
        Timer::after(Duration::from_secs(5)).await;
    }
}
