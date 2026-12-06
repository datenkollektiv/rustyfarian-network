//! Recognition of the old `FlashKv` record log (removed in 0.10.0) with the test encoder, which was checked byte for byte against the real `FlashKv` before its removal.

use alloc::vec;
use alloc::vec::Vec;

use super::support::*;
use crate::nvs::legacy::encode::{sector, snapshot, Val};
use crate::nvs::legacy::is_flash_kv_sector;
use crate::nvs::mock::TestFlash;
use crate::nvs::{NvsClass, ProbeDecision, PAGE_SIZE};

fn recognised(page: &[u8]) -> bool {
    let mut flash = TestFlash::from_bytes(page.to_vec());
    let legacy = is_flash_kv_sector(&mut flash, 0).unwrap();
    assert_eq!(flash.counters().mutations(), 0);
    legacy
}

/// The sector of a log whose first snapshot holds `entries`.
fn one_snapshot_sector(entries: &[(&str, Val<'_>)]) -> Vec<u8> {
    sector(&[snapshot(entries, 1)])
}

#[test]
fn a_valid_first_snapshot_is_recognised_whatever_its_length() {
    // Unpadded lengths 12, 15, 18, 19, ...: most are not multiples of four.
    let cases: Vec<Vec<(&str, Val<'_>)>> = vec![
        vec![],
        vec![("rb", Val::U8(1))],
        vec![("rb", Val::U8(1)), ("x", Val::U8(0))],
        vec![("att_ctr", Val::U32(7))],
        vec![("att_ver", Val::Str("2.0.0"))],
        vec![
            ("att_ver", Val::Str("2.0.0")),
            ("att_slot", Val::Str("ota_1")),
            ("att_id", Val::U32(5)),
        ],
    ];
    let mut lengths = Vec::new();
    for entries in &cases {
        let s = snapshot(entries, 9);
        lengths.push(s.len());
        assert!(recognised(&sector(&[s])), "{} entries", entries.len());
    }
    assert!(lengths.iter().any(|l| l % 4 != 0), "{lengths:?}");
}

#[test]
fn a_chain_of_snapshots_is_recognised_by_its_first() {
    let s1 = snapshot(&[("rb", Val::U8(1))], 1);
    let s2 = snapshot(&[("rb", Val::U8(1)), ("rb_id", Val::U32(3))], 2);
    assert!(recognised(&sector(&[s1, s2])));
}

#[test]
fn a_damaged_first_snapshot_is_not_recognised() {
    let mut page = one_snapshot_sector(&[("att_ver", Val::Str("2.0.0"))]);
    page[10] ^= 0x01;
    assert!(!recognised(&page));
    let mut page = one_snapshot_sector(&[("att_ver", Val::Str("2.0.0"))]);
    page[2] = 0xFF;
    page[3] = 0x7F;
    assert!(!recognised(&page), "length out of range");
}

#[test]
fn a_sealed_but_unmarked_first_snapshot_is_recognised() {
    for entries in [
        vec![],
        vec![("rb", Val::U8(1))],
        vec![("att_ver", Val::Str("2.0.0")), ("att_id", Val::U32(5))],
    ] {
        let mut page = one_snapshot_sector(&entries);
        page[..4].fill(0xFF);
        assert!(recognised(&page), "{} entries", entries.len());
        // A torn body (the CRC no longer matches) is not.
        let last = snapshot(&entries, 1).len() - 5;
        page[last] ^= 0x10;
        assert!(!recognised(&page), "{} entries, torn body", entries.len());
    }
}

#[test]
fn blank_text_and_nvs_pages_are_never_recognised() {
    assert!(!recognised(&[0xFF; PAGE_SIZE]));
    assert!(!recognised(&text_page(0)));
    for rd in readings() {
        let image = written_by(rd, base_set);
        for page in image.chunks(PAGE_SIZE) {
            assert!(!recognised(page), "{rd:?}");
        }
    }
}

/// An NVS page whose header CRC is valid can never look like a log sector: its first word is a page state.
#[test]
fn a_crc_valid_nvs_page_header_starts_with_a_page_state() {
    let image = written_by(Rd::Plain, base_set);
    for page in image.chunks(PAGE_SIZE).filter(|p| p[..4] != [0xFF; 4]) {
        assert!(matches!(
            u32::from_le_bytes([page[0], page[1], page[2], page[3]]),
            0xFFFF_FFFE | 0xFFFF_FFFC | 0xFFFF_FFF8
        ));
        assert_ne!(page[0], 0x01);
    }
}

/// An image whose first pages are NVS and whose blank pages hold old-log sectors.
pub(super) fn nvs_with_legacy(rd: Rd) -> (Vec<u8>, usize) {
    let mut image = written_by(rd, base_set);
    let mut placed = 0;
    for page in 0..PAGES {
        let range = page * PAGE_SIZE..(page + 1) * PAGE_SIZE;
        if image[range.clone()].iter().all(|&b| b == 0xFF) {
            let entries = [("att_ctr", Val::U32(page as u32)), ("rb", Val::U8(0))];
            image[range].copy_from_slice(&sector(&[snapshot(&entries, page as u32)]));
            placed += 1;
        }
    }
    assert!(placed > 0);
    (image, placed)
}

#[test]
fn the_probe_counts_old_log_sectors_apart_from_foreign_pages() {
    for rd in readings() {
        let (image, placed) = nvs_with_legacy(rd);
        let report = probe_image(&image, rd);
        assert_eq!(report.legacy_pages, placed as u32, "{rd:?}: {report:?}");
        assert_eq!(report.foreign_pages, 0, "{rd:?}");
        assert_eq!(
            report.decision(),
            ProbeDecision::Accept,
            "{rd:?}: {report:?}"
        );
    }
}

#[test]
fn an_old_log_only_partition_opens_without_evidence() {
    let mut image = vec![0xFFu8; PAGES * PAGE_SIZE];
    for page in 0..3 {
        let s = snapshot(&[("att_ctr", Val::U32(page))], page);
        image[page as usize * PAGE_SIZE..][..PAGE_SIZE].copy_from_slice(&sector(&[s]));
    }
    for rd in readings() {
        let report = probe_image(&image, rd);
        assert_eq!(report.class, NvsClass::Empty, "{rd:?}");
        assert_eq!((report.legacy_pages, report.foreign_pages), (3, 0));
        assert_eq!(report.decision(), ProbeDecision::AcceptNoEvidence);
    }
}
