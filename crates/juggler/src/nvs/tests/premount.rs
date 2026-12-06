//! `pre_mount`: a refusal writes nothing (no sweep either), the sweep erases exactly the old-log sectors (beside a valid NVS page, or when the partition holds nothing else), and a power cut during the sweep never makes the partition unopenable.

use alloc::format;
use alloc::vec;
use alloc::vec::Vec;

use embedded_storage::nor_flash::{ErrorType, NorFlash, ReadNorFlash};

use super::legacy::nvs_with_legacy;
use super::support::*;
use crate::nvs::legacy::encode::{sector, snapshot, Val};
use crate::nvs::legacy::{self, is_flash_kv_sector};
use crate::nvs::mock::{TestFlash, TestFlashError};
use crate::nvs::{
    pre_mount, NvsClass, NvsOpenRefusal, PreMount, PreMountError, ProbeDecision, Sweep, Unreadable,
    PAGE_SIZE,
};

const SIZE: u32 = (PAGES * PAGE_SIZE) as u32;

fn run(
    flash: &mut TestFlash,
    rd: Rd,
) -> Result<PreMount, PreMountError<crate::nvs::mock::TestFlashError>> {
    with_mode(rd, |mode| pre_mount(flash, 0, SIZE, mode))
}

fn legacy_sectors(image: &[u8]) -> usize {
    image
        .chunks(PAGE_SIZE)
        .filter(|p| is_flash_kv_sector(&mut TestFlash::from_bytes(p.to_vec()), 0).unwrap())
        .count()
}

#[test]
fn a_refusal_writes_and_erases_nothing_not_even_the_old_log() {
    let all = readings();
    for &origin in &all {
        let (image, _) = nvs_with_legacy(origin);
        for &other in all.iter().filter(|r| **r != origin) {
            let mut flash = TestFlash::from_bytes(image.clone());
            let err = run(&mut flash, other).unwrap_err();
            assert!(
                matches!(err, PreMountError::Refused(_)),
                "{origin:?} as {other:?}"
            );
            assert!(err.refusal().is_some());
            assert_eq!(flash.counters().mutations(), 0, "{origin:?} as {other:?}");
            assert_eq!(flash.snapshot(), image);
        }
    }
}

#[test]
fn the_sweep_erases_exactly_the_old_log_sectors_beside_nvs_pages() {
    for rd in readings() {
        let (image, placed) = nvs_with_legacy(rd);
        let mut flash = TestFlash::from_bytes(image.clone());
        let view = flash.handle();
        let out = run(&mut flash, rd).unwrap();
        assert_eq!(out.decision, ProbeDecision::Accept);
        assert_eq!(out.sweep, Sweep::Erased(placed as u32), "{rd:?}");
        assert_eq!(view.counters().erases, placed as u64);
        assert_eq!(view.counters().writes, 0);
        let after = view.snapshot();
        for (page, (before, now)) in image
            .chunks(PAGE_SIZE)
            .zip(after.chunks(PAGE_SIZE))
            .enumerate()
        {
            if before[0] == 0x01 {
                assert!(now.iter().all(|&b| b == 0xFF), "{rd:?} page {page} erased");
            } else {
                assert_eq!(before, now, "{rd:?} page {page} untouched");
            }
        }
        let mut nvs = mount(TestFlash::from_bytes(after.clone()), rd).unwrap();
        check_base(nvs.as_mut()).unwrap();
        let again = run(&mut TestFlash::from_bytes(after), rd).unwrap();
        assert_eq!(again.sweep, Sweep::NotNeeded);
    }
}

/// An old-log sector of a few entries, the first snapshot sealed but unmarked when `unmarked`.
fn old_log_sector(page: usize, unmarked: bool) -> Vec<u8> {
    let entries = [("att_ctr", Val::U32(page as u32)), ("rb", Val::U8(0))];
    let first = snapshot(&entries, page as u32);
    let second = snapshot(&[("att_ctr", Val::U32(page as u32 + 1))], page as u32 + 1);
    let mut s = sector(&[first, second]);
    if unmarked {
        s[..4].fill(0xFF);
    }
    s
}

/// Partitions with no valid NVS page whose every non-blank sector is old log: three sectors beside blank ones (one sealed but unmarked), and every sector.
fn old_log_only_images() -> Vec<(&'static str, Vec<u8>, usize)> {
    let mut beside_blank = vec![0xFFu8; PAGES * PAGE_SIZE];
    for page in 0..3 {
        beside_blank[page * PAGE_SIZE..][..PAGE_SIZE]
            .copy_from_slice(&old_log_sector(page, page == 1));
    }
    let full: Vec<u8> = (0..PAGES).flat_map(|p| old_log_sector(p, false)).collect();
    vec![("beside blank", beside_blank, 3), ("full", full, PAGES)]
}

/// Maintainer answer 2 (2026-12-06): an old-log-only partition is swept at the first open and then opens as blank.
#[test]
fn an_old_log_only_partition_is_swept_and_then_opens_as_blank() {
    for (name, image, legacy) in old_log_only_images() {
        assert_eq!(legacy_sectors(&image), legacy, "{name}");
        for rd in readings() {
            let ctx = format!("{name} {rd:?}");
            let mut flash = TestFlash::from_bytes(image.clone());
            let view = flash.handle();
            let out = run(&mut flash, rd).unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
            assert_eq!(out.decision, ProbeDecision::AcceptNoEvidence, "{ctx}");
            assert_eq!(out.sweep, Sweep::Erased(legacy as u32), "{ctx}");
            // One marker write, every old-log sector and the marker sector erased.
            assert_eq!(view.counters().writes, 1, "{ctx}");
            assert_eq!(view.counters().erases, legacy as u64 + 1, "{ctx}");
            let after = view.snapshot();
            assert_eq!(probe_image(&after, rd).class, NvsClass::Blank, "{ctx}");
            let mut nvs = mount(flash, rd).unwrap();
            nvs.set_u8("ota", "rb", 1).unwrap();
            assert_eq!(nvs.get_u8("ota", "rb").unwrap(), 1);
        }
    }
}

/// Maintainer answer 2: one sector that is neither blank nor recognised (foreign text, a torn first snapshot, a header-only page) keeps the sweep deferred and nothing is erased; the open is not refused.
#[test]
fn one_unrecognised_sector_among_old_log_sectors_defers_and_erases_nothing() {
    let mut torn_body = old_log_sector(2, false);
    torn_body[20] ^= 0x10;
    let mut header_only = vec![0xFFu8; PAGE_SIZE];
    header_only[..32].copy_from_slice(&text_page(0)[..32]);
    for (name, image, _) in old_log_only_images() {
        for (odd_name, odd) in [
            ("text", text_page(2)),
            ("torn first snapshot", torn_body.clone()),
            ("header only", header_only.clone()),
        ] {
            let mut image = image.clone();
            image[2 * PAGE_SIZE..3 * PAGE_SIZE].copy_from_slice(&odd);
            for rd in readings() {
                let ctx = format!("{name} + {odd_name} {rd:?}");
                let mut flash = TestFlash::from_bytes(image.clone());
                let out = run(&mut flash, rd).unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                assert_eq!(out.decision, ProbeDecision::AcceptNoEvidence, "{ctx}");
                assert_eq!(out.sweep, Sweep::Deferred, "{ctx}");
                assert_eq!(flash.counters().mutations(), 0, "{ctx}");
                assert_eq!(flash.snapshot(), image, "{ctx}");
            }
        }
    }
}

/// Two foreign sectors beside the old log are more than one torn write or erase: refused, nothing written.
#[test]
fn two_foreign_sectors_beside_the_old_log_are_refused() {
    let (_, mut image, _) = old_log_only_images().remove(1);
    image[PAGE_SIZE..2 * PAGE_SIZE].copy_from_slice(&text_page(1));
    image[3 * PAGE_SIZE..4 * PAGE_SIZE].copy_from_slice(&text_page(3));
    for rd in readings() {
        let mut flash = TestFlash::from_bytes(image.clone());
        let err = run(&mut flash, rd).unwrap_err();
        assert_eq!(
            err.refusal(),
            Some(NvsOpenRefusal::Probe(NvsClass::Unreadable(
                Unreadable::Foreign
            )))
        );
        assert_eq!(flash.counters().mutations(), 0);
    }
    // One foreign sector without any old-log sector stays foreign.
    let mut lone = vec![0xFFu8; PAGES * PAGE_SIZE];
    lone[..PAGE_SIZE].copy_from_slice(&text_page(0));
    assert_eq!(
        probe_image(&lone, Rd::Plain).class,
        NvsClass::Unreadable(Unreadable::Foreign)
    );
}

/// A flash mutation the sweep made, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Erase(u32),
    Write(u32),
}

/// A [`TestFlash`] that records its mutations.
struct Recorder {
    inner: TestFlash,
    ops: Vec<Op>,
}

impl ErrorType for Recorder {
    type Error = TestFlashError;
}

impl ReadNorFlash for Recorder {
    const READ_SIZE: usize = TestFlash::READ_SIZE;
    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.inner.read(offset, bytes)
    }
    fn capacity(&self) -> usize {
        self.inner.capacity()
    }
}

impl NorFlash for Recorder {
    const WRITE_SIZE: usize = TestFlash::WRITE_SIZE;
    const ERASE_SIZE: usize = TestFlash::ERASE_SIZE;
    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.ops.push(Op::Erase(from));
        self.inner.erase(from, to)
    }
    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.ops.push(Op::Write(offset));
        self.inner.write(offset, bytes)
    }
}

/// Deterministic pseudo-random bytes (test data, not key material).
fn noise(seed: u32, len: usize) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761).wrapping_add(1);
    (0..len)
        .map(|_| {
            x = x.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (x >> 24) as u8
        })
        .collect()
}

/// How a cut operation is left on flash.
#[derive(Debug, Clone, Copy)]
enum Tear {
    /// Not done at all.
    NotDone,
    /// An erase: the first half of the sector erased, the rest as it was.
    HalfErased,
    /// An erase: arbitrary bytes over the whole sector (never for the last erase, see `pre_mount`).
    Garbage,
    /// An erase: only programmed bits came back, at random.
    BitsUp,
    /// A write: this many leading bytes programmed.
    Torn(usize),
}

/// Maintainer answer 2: a cut at every write and erase of the old-log-only sweep, in every tear the cut can leave, never leads to a refused reopen; later opens mount, write, and finish the sweep.
#[test]
fn a_cut_during_the_old_log_only_sweep_never_makes_the_partition_unopenable() {
    for (name, image, _) in old_log_only_images() {
        for rd in readings() {
            let mut rec = Recorder {
                inner: TestFlash::from_bytes(image.clone()),
                ops: Vec::new(),
            };
            with_mode(rd, |mode| pre_mount(&mut rec, 0, SIZE, mode)).unwrap();
            let trace = rec.ops;
            assert_eq!(
                trace.iter().filter(|o| matches!(o, Op::Write(_))).count(),
                1
            );
            for (cut, op) in trace.iter().enumerate() {
                let last = cut + 1 == trace.len();
                let tears: Vec<Tear> = match op {
                    Op::Write(_) => (0..=legacy::MARKER_LEN)
                        .step_by(4)
                        .map(Tear::Torn)
                        .collect(),
                    Op::Erase(_) if last => vec![Tear::NotDone, Tear::HalfErased, Tear::BitsUp],
                    Op::Erase(_) => {
                        vec![Tear::NotDone, Tear::HalfErased, Tear::BitsUp, Tear::Garbage]
                    }
                };
                for tear in tears {
                    let ctx = format!("{name} {rd:?} cut {cut} ({op:?}) {tear:?}");
                    let mut flash = TestFlash::from_bytes(image.clone());
                    let view = flash.handle();
                    match tear {
                        Tear::Torn(bytes) => view.cut_power_torn_after(cut as u64, bytes),
                        _ => view.cut_power_after(cut as u64),
                    }
                    let failed = with_mode(rd, |mode| pre_mount(&mut flash, 0, SIZE, mode));
                    assert!(matches!(failed, Err(PreMountError::Flash(_))), "{ctx}");
                    view.power_on();
                    let mut after = view.snapshot();
                    if let Op::Erase(at) = *op {
                        let s = &mut after[at as usize..at as usize + PAGE_SIZE];
                        match tear {
                            Tear::HalfErased => s[..PAGE_SIZE / 2].fill(0xFF),
                            Tear::Garbage => s.copy_from_slice(&noise(cut as u32, PAGE_SIZE)),
                            Tear::BitsUp => {
                                for (b, n) in s.iter_mut().zip(noise(cut as u32 + 7, PAGE_SIZE)) {
                                    *b |= n;
                                }
                            }
                            Tear::NotDone | Tear::Torn(_) => {}
                        }
                    }
                    reopen_until_swept(after, rd, &ctx);
                }
            }
        }
    }
}

/// Opens, mounts and writes up to three times; no open may be refused, and the old log is gone at the end.
fn reopen_until_swept(mut image: Vec<u8>, rd: Rd, ctx: &str) {
    for round in 0..3u8 {
        let mut flash = TestFlash::from_bytes(image);
        let view = flash.handle();
        run(&mut flash, rd).unwrap_or_else(|e| panic!("{ctx} round {round}: {e:?}"));
        let mut nvs = mount(flash, rd).unwrap_or_else(|e| panic!("{ctx} round {round}: {e}"));
        nvs.set_u8("ota", "rb", round)
            .unwrap_or_else(|e| panic!("{ctx} round {round}: {e}"));
        drop(nvs);
        image = view.snapshot();
    }
    let report = probe_image(&image, rd);
    assert_eq!(report.legacy_pages, 0, "{ctx}: {report:?}");
    assert_eq!(
        report.decision(),
        ProbeDecision::Accept,
        "{ctx}: {report:?}"
    );
    let mut nvs = mount(TestFlash::from_bytes(image), rd).unwrap();
    assert_eq!(nvs.get_u8("ota", "rb").unwrap(), 2, "{ctx}");
}

/// A power cut at every erase of the sweep, the erase not done or done halfway (garbage in the sector): the next open is never refused and finishes the sweep.
#[test]
fn a_cut_during_the_sweep_never_makes_the_partition_unopenable() {
    for rd in readings() {
        let (image, placed) = nvs_with_legacy(rd);
        for cut in 0..placed as u64 {
            for half_erased in [false, true] {
                let mut flash = TestFlash::from_bytes(image.clone());
                let view = flash.handle();
                view.cut_power_after(cut);
                assert!(matches!(run(&mut flash, rd), Err(PreMountError::Flash(_))));
                view.power_on();
                let mut after = view.snapshot();
                if half_erased {
                    // The sector the cut hit: first half erased, the rest left as it was.
                    let hit = after
                        .chunks(PAGE_SIZE)
                        .position(|p| p[0] == 0x01)
                        .expect("an old-log sector left");
                    after[hit * PAGE_SIZE..hit * PAGE_SIZE + PAGE_SIZE / 2].fill(0xFF);
                }
                let ctx = format!("{rd:?} cut {cut} half {half_erased}");
                let mut flash = TestFlash::from_bytes(after);
                let out = run(&mut flash, rd).unwrap_or_else(|e| panic!("{ctx}: {e:?}"));
                assert_eq!(out.decision, ProbeDecision::Accept, "{ctx}");
                let mut nvs = mount(flash, rd).unwrap();
                check_base(nvs.as_mut()).unwrap_or_else(|e| panic!("{ctx}: {e}"));
            }
        }
    }
}

/// A sealed but unmarked first snapshot is swept like any other old-log sector.
#[test]
fn a_torn_first_snapshot_is_swept() {
    let (mut image, _) = nvs_with_legacy(Rd::Plain);
    let page = image.chunks(PAGE_SIZE).position(|p| p[0] == 0x01).unwrap();
    image[page * PAGE_SIZE..page * PAGE_SIZE + 4].fill(0xFF);
    let before = legacy_sectors(&image);
    let mut flash = TestFlash::from_bytes(image);
    let view = flash.handle();
    let out = run(&mut flash, Rd::Plain).unwrap();
    assert_eq!(out.sweep, Sweep::Erased(before as u32));
    assert_eq!(legacy_sectors(&view.snapshot()), 0);
}

#[test]
fn unusable_geometry_is_refused_before_any_access() {
    let mut flash = TestFlash::new(PAGES);
    assert_eq!(
        run_at(&mut flash, 100, SIZE).unwrap_err(),
        PreMountError::Geometry
    );
    assert_eq!(flash.counters(), Default::default());
}

fn run_at(
    flash: &mut TestFlash,
    offset: u32,
    size: u32,
) -> Result<PreMount, PreMountError<crate::nvs::mock::TestFlashError>> {
    pre_mount(flash, offset, size, crate::nvs::ProbeMode::Plaintext)
}

/// The partition may sit at any sector-aligned offset; the sweep stays inside it.
#[test]
fn the_sweep_stays_inside_the_partition() {
    let (part, placed) = nvs_with_legacy(Rd::Plain);
    let outside = sector(&[snapshot(&[("rb", Val::U8(1))], 1)]);
    let mut whole: Vec<u8> = outside.clone();
    whole.extend_from_slice(&part);
    whole.extend_from_slice(&outside);
    let mut flash = TestFlash::from_bytes(whole.clone());
    let view = flash.handle();
    let out = pre_mount(
        &mut flash,
        PAGE_SIZE as u32,
        SIZE,
        crate::nvs::ProbeMode::Plaintext,
    )
    .unwrap();
    assert_eq!(out.sweep, Sweep::Erased(placed as u32));
    let after = view.snapshot();
    assert_eq!(after[..PAGE_SIZE], whole[..PAGE_SIZE]);
    assert_eq!(
        after[after.len() - PAGE_SIZE..],
        whole[whole.len() - PAGE_SIZE..]
    );
}
