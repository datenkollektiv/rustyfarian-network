//! The sequence both tiers run before a mount: probe, decision, old-log sweep.

use embedded_storage::nor_flash::NorFlash;

use super::{
    legacy, probe, NvsOpenRefusal, ProbeDecision, ProbeError, ProbeMode, ProbeReport, PAGE_SIZE,
};

/// What happened to the sectors of the old esp-hal record log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sweep {
    /// The partition holds no old-log sector.
    NotNeeded,
    /// This many old-log sectors were erased.
    Erased(u32),
    /// Old-log sectors are present beside a sector that is neither blank nor recognised (a torn old-log write, a torn erase of an earlier sweep, or a header-only page), and no valid NVS page: nothing was erased.
    ///
    /// The mount goes ahead; once the tier's NVS has written a page, the next open sweeps the old-log sectors beside it.
    /// A partition that stays deferred (a firmware that never writes, or no room for a page) is cleared by erasing the `nvs` partition once; nothing on it is kept across the tier change anyway (ADR 029).
    Deferred,
}

/// The outcome of an accepted [`pre_mount`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PreMount {
    /// The probe's report (taken before the sweep).
    pub report: ProbeReport,
    /// [`ProbeDecision::Accept`] or [`ProbeDecision::AcceptNoEvidence`].
    pub decision: ProbeDecision,
    /// The old-log sweep.
    pub sweep: Sweep,
}

/// Why [`pre_mount`] did not accept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PreMountError<E> {
    /// The probe refused the requested reading; nothing was written.
    Refused(ProbeReport),
    /// A flash read, write or erase failed.
    Flash(E),
    /// Offset or size is not a positive multiple of 4096, or the flash's read or erase unit does not fit the probe.
    Geometry,
}

impl<E> PreMountError<E> {
    /// The refusal a tier reports for [`PreMountError::Refused`].
    pub fn refusal(&self) -> Option<NvsOpenRefusal> {
        match self {
            Self::Refused(report) => Some(NvsOpenRefusal::Probe(report.class)),
            _ => None,
        }
    }
}

impl<E> From<ProbeError<E>> for PreMountError<E> {
    fn from(e: ProbeError<E>) -> Self {
        match e {
            ProbeError::Flash(e) => Self::Flash(e),
            ProbeError::Geometry => Self::Geometry,
        }
    }
}

/// Probes the NVS partition at `offset` (`size` bytes) for the reading `mode` requests, refuses without a write, and on acceptance erases the sectors of the old esp-hal record log.
///
/// The sweep runs only after the probe accepted, checks every sector again right before erasing it, and never touches a valid NVS page, a blank sector, a sector it does not recognise, or anything outside `offset..offset + size`.
/// It takes one of two paths:
///
/// - **Beside NVS pages.** When the partition holds a valid NVS page, every recognised old-log sector is erased.
///   A torn erase leaves a foreign sector beside a valid page, which the probe never refuses.
/// - **Old log only.** When there is no valid NVS page but every non-blank sector is a recognised old-log sector (at least two sectors in the partition), the sweep first writes an empty old-log snapshot (12 bytes) into a blank sector (or into the first old-log sector, erased for it), then erases the other old-log sectors, then that marker sector.
///   Until the last erase a recognised old-log sector is left, and the probe takes one torn sector beside old-log sectors for what it is ([`Unreadable::Foreign`](super::Unreadable::Foreign) docs), so no cut is refused on the next open.
///   The last erase hits a sector whose content fits its 32 header bytes; torn, it leaves a header-only page (class `Empty`), unless the flash programs erased cells while it erases.
///
/// Any other partition with old-log sectors is [`Sweep::Deferred`]: nothing is erased.
/// Mount right after a successful call; the tier's NVS is the next writer.
///
/// # Errors
///
/// [`PreMountError::Refused`] with the probe's report; [`PreMountError::Flash`] when a read, write or erase fails (the steps before it are done, every later open still accepts); [`PreMountError::Geometry`] for an unusable geometry, before any read.
pub fn pre_mount<F: NorFlash>(
    flash: &mut F,
    offset: u32,
    size: u32,
    mode: ProbeMode<'_>,
) -> Result<PreMount, PreMountError<F::Error>> {
    if F::ERASE_SIZE == 0 || !PAGE_SIZE.is_multiple_of(F::ERASE_SIZE) {
        return Err(PreMountError::Geometry);
    }
    let report = probe(flash, offset, size, mode)?;
    let decision = report.decision();
    if decision == ProbeDecision::Refuse {
        return Err(PreMountError::Refused(report));
    }
    let sweep = if report.legacy_pages == 0 {
        Sweep::NotNeeded
    } else if report.valid_pages > 0 {
        Sweep::Erased(sweep_beside_nvs(flash, offset, report.pages)?)
    } else if old_log_only(&report) && legacy::MARKER_LEN.is_multiple_of(F::WRITE_SIZE.max(1)) {
        match sweep_old_log_only(flash, offset, report.pages)? {
            Some(erased) => Sweep::Erased(erased),
            None => Sweep::Deferred,
        }
    } else {
        Sweep::Deferred
    };
    Ok(PreMount {
        report,
        decision,
        sweep,
    })
}

/// Every non-blank sector is a recognised old-log sector, and there is room for the marker beside them.
fn old_log_only(r: &ProbeReport) -> bool {
    r.pages >= 2
        && r.valid_pages == 0
        && r.foreign_pages == 0
        && r.header_only_pages == 0
        && r.blank_pages + r.legacy_pages == r.pages
}

fn sector_at(offset: u32, page: u32) -> u32 {
    offset + page * PAGE_SIZE as u32
}

fn erase_sector<F: NorFlash>(flash: &mut F, at: u32) -> Result<(), PreMountError<F::Error>> {
    flash
        .erase(at, at + PAGE_SIZE as u32)
        .map_err(PreMountError::Flash)
}

fn sweep_beside_nvs<F: NorFlash>(
    flash: &mut F,
    offset: u32,
    pages: u32,
) -> Result<u32, PreMountError<F::Error>> {
    let mut erased = 0;
    for page in 0..pages {
        let at = sector_at(offset, page);
        if legacy::is_flash_kv_sector(flash, at).map_err(PreMountError::Flash)? {
            erase_sector(flash, at)?;
            erased += 1;
        }
    }
    Ok(erased)
}

/// The old-log-only path of [`pre_mount`]; `None` when a re-check found the partition no longer old log only (nothing erased then).
fn sweep_old_log_only<F: NorFlash>(
    flash: &mut F,
    offset: u32,
    pages: u32,
) -> Result<Option<u32>, PreMountError<F::Error>> {
    let mut first_legacy = None;
    let mut first_blank = None;
    for page in 0..pages {
        let at = sector_at(offset, page);
        if legacy::is_flash_kv_sector(flash, at).map_err(PreMountError::Flash)? {
            first_legacy.get_or_insert(page);
        } else if is_blank(flash, at)? {
            first_blank.get_or_insert(page);
        } else {
            return Ok(None);
        }
    }
    let Some(first_legacy) = first_legacy else {
        return Ok(None);
    };
    let mut erased = 0;
    let marker_page = match first_blank {
        Some(page) => page,
        None => {
            erase_sector(flash, sector_at(offset, first_legacy))?;
            erased += 1;
            first_legacy
        }
    };
    let marker_at = sector_at(offset, marker_page);
    flash
        .write(marker_at, &legacy::sweep_marker())
        .map_err(PreMountError::Flash)?;
    for page in (0..pages).filter(|&p| p != marker_page) {
        let at = sector_at(offset, page);
        if legacy::is_flash_kv_sector(flash, at).map_err(PreMountError::Flash)? {
            erase_sector(flash, at)?;
            erased += 1;
        }
    }
    if legacy::is_flash_kv_sector(flash, marker_at).map_err(PreMountError::Flash)? {
        erase_sector(flash, marker_at)?;
    }
    Ok(Some(erased))
}

/// Whether the sector at `at` reads 0xFF throughout.
fn is_blank<F: NorFlash>(flash: &mut F, at: u32) -> Result<bool, PreMountError<F::Error>> {
    // The probe accepted this flash, so its READ_SIZE divides 256.
    let mut buf = [0u8; 256];
    for chunk in 0..(PAGE_SIZE / buf.len()) as u32 {
        flash
            .read(at + chunk * buf.len() as u32, &mut buf)
            .map_err(PreMountError::Flash)?;
        if buf.iter().any(|&b| b != 0xFF) {
            return Ok(false);
        }
    }
    Ok(true)
}
