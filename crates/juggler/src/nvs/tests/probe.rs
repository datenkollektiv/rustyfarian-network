//! The probe over images written at test time by `esp-nvs` (plaintext and through the encrypting layer): the decision matrix, the power-cut sweep, mixed partitions, page kinds and counter widths.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use super::support::*;
use crate::nvs::mock::TestFlash;
use crate::nvs::{
    probe, NvsClass, ProbeDecision, ProbeMode, ProbeReport, RequestedReading, Unreadable,
    ACCEPT_BITS, PAGE_SIZE,
};

/// One scalar write cut in the middle of its entry: `torn` bytes of it reach the flash.
fn torn_scalar(rd: Rd, torn: usize) -> Vec<u8> {
    let flash = TestFlash::new(PAGES);
    let view = flash.handle();
    let mut nvs = mount(flash, rd).unwrap();
    base_set(nvs.as_mut());
    view.cut_power_torn_after(0, torn);
    assert!(nvs.set_u32("ota", "ctr", 0x1234_5678).is_err());
    drop(nvs);
    view.power_on();
    view.snapshot()
}

/// One WRITTEN entry in the whole partition: the namespace entry left when the only value is deleted.
fn single_entry(rd: Rd) -> Vec<u8> {
    let image = written_by(rd, |n| {
        n.set_u8("ota", "only", 9).unwrap();
        n.del("ota", "only").unwrap();
    });
    assert_eq!(written_entries(&image).len(), 1);
    image
}

/// Every page header gets a wrong CRC; the entries are untouched.
fn with_bad_header_crcs(mut image: Vec<u8>) -> Vec<u8> {
    for page in 0..image.len() / PAGE_SIZE {
        if image[page * PAGE_SIZE..][..32] != [0xFF; 32] {
            image[page * PAGE_SIZE + 28] ^= 0x01;
        }
    }
    image
}

/// Blank pages of an image replaced by text pages.
fn with_text_in_blank_pages(mut image: Vec<u8>) -> Vec<u8> {
    for page in 0..image.len() / PAGE_SIZE {
        let range = page * PAGE_SIZE..(page + 1) * PAGE_SIZE;
        if image[range.clone()].iter().all(|&b| b == 0xFF) {
            image[range].copy_from_slice(&text_page(page));
        }
    }
    image
}

struct Row {
    name: String,
    image: Vec<u8>,
    /// The reading the image was written in; `None` for blank and foreign images.
    origin: Option<Rd>,
    blank: bool,
    base: bool,
}

fn rows() -> Vec<Row> {
    let mut v = vec![Row {
        name: "blank".into(),
        image: vec![0xFF; PAGES * PAGE_SIZE],
        origin: None,
        blank: true,
        base: false,
    }];
    let foreign = |name: &str, image: Vec<u8>| Row {
        name: name.into(),
        image,
        origin: None,
        blank: false,
        base: false,
    };
    v.push(foreign(
        "text, all pages",
        (0..PAGES).flat_map(text_page).collect(),
    ));
    for rd in readings() {
        let row = |name: &str, image, base| Row {
            name: format!("{name} ({rd:?})"),
            image,
            origin: Some(rd),
            blank: false,
            base,
        };
        v.push(row("esp-nvs", written_by(rd, base_set), true));
        v.push(row("torn scalar 16 of 32", torn_scalar(rd, 16), true));
        v.push(row("torn scalar 4 of 32", torn_scalar(rd, 4), true));
        v.push(row(
            "esp-nvs pages + text pages",
            with_text_in_blank_pages(written_by(rd, base_set)),
            true,
        ));
        v.push(row("single entry", single_entry(rd), false));
        v.push(foreign(
            &format!("every header CRC bad ({rd:?})"),
            with_bad_header_crcs(written_by(rd, base_set)),
        ));
    }
    v
}

#[test]
fn the_matrix_accepts_the_right_reading_and_refuses_every_other() {
    let all = readings();
    for row in rows() {
        for &requested in &all {
            let expected = if row.blank {
                ProbeDecision::AcceptNoEvidence
            } else if row.origin == Some(requested) {
                ProbeDecision::Accept
            } else {
                ProbeDecision::Refuse
            };
            let tag = format!("{} / {requested:?}", row.name);
            let report = probe_image(&row.image, requested);
            assert_eq!(report.decision(), expected, "{tag}: {report:?}");
            if expected == ProbeDecision::Refuse {
                continue;
            }
            assert_eq!(report.mixed_pages, 0, "{tag}: {report:?}");
            let flash = TestFlash::from_bytes(row.image.clone());
            let view = flash.handle();
            let mut nvs = mount(flash, requested).unwrap_or_else(|e| panic!("{tag}: {e}"));
            if row.base {
                check_base(nvs.as_mut()).unwrap_or_else(|e| panic!("{tag}: {e}"));
            }
            nvs.set_u32("ota", "after", 5).unwrap();
            drop(nvs);
            let after = probe_image(&view.snapshot(), requested);
            assert_eq!(after.decision(), ProbeDecision::Accept, "{tag}: {after:?}");
        }
    }
}

#[test]
fn foreign_and_header_only_pages_are_classified() {
    let text: Vec<u8> = (0..PAGES).flat_map(text_page).collect();
    let r = probe_image(&text, Rd::Plain);
    assert_eq!(r.class, NvsClass::Unreadable(Unreadable::Foreign));
    assert_eq!((r.foreign_pages, r.legacy_pages), (PAGES as u32, 0));

    let mut header_only = vec![0xFFu8; PAGES * PAGE_SIZE];
    header_only[PAGE_SIZE..PAGE_SIZE + 32].copy_from_slice(&text_page(0)[..32]);
    let r = probe_image(&header_only, Rd::Plain);
    assert_eq!(r.class, NvsClass::Empty);
    assert_eq!((r.header_only_pages, r.blank_pages), (1, PAGES as u32 - 1));
    assert_eq!(r.decision(), ProbeDecision::AcceptNoEvidence);
}

#[test]
fn a_blank_partition_reads_sixteen_chunks_per_page_and_says_nothing() {
    let image = vec![0xFFu8; PAGES * PAGE_SIZE];
    let r = probe_image(&image, Rd::Plain);
    assert_eq!(r.class, NvsClass::Blank);
    assert_eq!(r.reads, PAGES as u32 * 16);
    assert_eq!(r.requested, RequestedReading::Plaintext);
}

#[test]
fn a_bad_geometry_is_refused_before_a_read() {
    let mut flash = TestFlash::new(2);
    for (offset, size) in [(100, 0x2000), (0, 0), (0, 0x2100)] {
        assert!(probe(&mut flash, offset, size, ProbeMode::Plaintext).is_err());
    }
    assert_eq!(flash.counters().reads, 0);
}

/// A write, overwrite, delete sequence through a 6000-byte blob.
fn sequence(n: &mut dyn Ops) -> Result<(), String> {
    n.set_u8("rf_prov", "profile", 2)?;
    n.set_u32("ota", "att_id", 1)?;
    n.set_str("ota", "att_ver", "1.2.3")?;
    n.set_blob("ota", "big", &blob(6000, 4))?;
    n.set_u32("ota", "att_id", 2)?;
    n.del("ota", "big")?;
    n.set_str("ota", "att_ver", "1.2.4")?;
    n.del("rf_prov", "profile")?;
    Ok(())
}

/// A power cut at every write and erase of the sequence, untorn and torn: the right reading is never refused, a wrong one never accepted.
#[test]
fn a_power_cut_at_any_point_keeps_the_right_reading_and_refuses_the_wrong_ones() {
    let all = readings();
    for &origin in &all {
        let total = {
            let flash = TestFlash::new(PAGES);
            let view = flash.handle();
            let mut nvs = mount(flash, origin).unwrap();
            sequence(nvs.as_mut()).unwrap();
            view.counters().mutations()
        };
        let mut accepted = 0;
        for cut in 0..total {
            for torn in [0usize, 16] {
                let flash = TestFlash::new(PAGES);
                let view = flash.handle();
                view.cut_power_torn_after(cut, torn);
                if let Ok(mut nvs) = mount(flash, origin) {
                    assert!(sequence(nvs.as_mut()).is_err(), "the cut must hit");
                }
                view.power_on();
                let image = view.snapshot();
                let ctx = format!("{origin:?} cut {cut} torn {torn}");
                let report = probe_image(&image, origin);
                match report.decision() {
                    ProbeDecision::Accept => {
                        accepted += 1;
                        let ev = match origin {
                            Rd::Plain => report.plain,
                            #[cfg(feature = "nvs-encryption")]
                            Rd::Key(_) => report.keyed.unwrap(),
                        };
                        assert!(ev.bits >= ACCEPT_BITS, "{ctx}");
                    }
                    ProbeDecision::AcceptNoEvidence => {
                        assert_eq!(report.written_entries, 0, "{ctx}: {report:?}");
                    }
                    ProbeDecision::Refuse => panic!("{ctx}: right reading refused: {report:?}"),
                }
                for &other in all.iter().filter(|r| **r != origin) {
                    let wrong = probe_image(&image, other);
                    assert_ne!(
                        wrong.decision(),
                        ProbeDecision::Accept,
                        "{ctx} as {other:?}"
                    );
                    if report.written_entries > 0 {
                        assert_eq!(
                            wrong.decision(),
                            ProbeDecision::Refuse,
                            "{ctx} as {other:?}"
                        );
                    }
                }
            }
        }
        assert!(accepted > 0);
    }
}

/// The plaintext blind spot (verifier case E): plaintext pages and keyed pages in one partition.
/// The page check refuses the plaintext reading, which would otherwise mount and mark the keyed entries erased.
#[cfg(feature = "nvs-encryption")]
#[test]
fn a_partition_with_plaintext_and_keyed_pages_is_refused_as_mixed() {
    let plain = written_by(Rd::Plain, base_set);
    let keyed = written_by(Rd::Key(1), base_set);
    let mut image = plain.clone();
    image[PAGE_SIZE..2 * PAGE_SIZE].copy_from_slice(&keyed[PAGE_SIZE..2 * PAGE_SIZE]);
    image[..PAGE_SIZE].copy_from_slice(&plain[..PAGE_SIZE]);
    let as_plain = probe_image(&image, Rd::Plain);
    assert_eq!(
        as_plain.class,
        NvsClass::Unreadable(Unreadable::Mixed),
        "{as_plain:?}"
    );
    assert_eq!(as_plain.mixed_pages, 1, "{as_plain:?}");
    assert_eq!(as_plain.decision(), ProbeDecision::Refuse);
    assert!(as_plain.plain.verified(), "{as_plain:?}");
    let as_key = probe_image(&image, Rd::Key(1));
    assert_eq!(as_key.decision(), ProbeDecision::Refuse, "{as_key:?}");
}

/// Entry state `value` (2 bits) for `index` on `page`.
fn set_state(image: &mut [u8], page: usize, index: usize, value: u8) {
    let byte = &mut image[page * PAGE_SIZE + 32 + index / 4];
    let shift = (index % 4) * 2;
    *byte = (*byte & !(3 << shift)) | ((value & 3) << shift);
}

/// The entry at `index` of `page`, decrypted in reading `rd`.
fn decoded(image: &[u8], rd: Rd, page: usize, index: usize) -> [u8; 32] {
    let offset = page * PAGE_SIZE + 64 + index * 32;
    let mut entry = [0u8; 32];
    entry.copy_from_slice(&image[offset..offset + 32]);
    match rd {
        Rd::Plain => {}
        #[cfg(feature = "nvs-encryption")]
        Rd::Key(seed) => crate::nvs::NvsCipher::new(&crate::test_support::test_nvs_keys(seed))
            .decrypt_entry(offset as u32, &mut entry),
    }
    entry
}

/// A 6000-byte blob as the only value, then every blob header (both data chunks and the index) lost the way a torn delete with purge loses it: zeroed and marked erased, its payload entries still WRITTEN (the orphan image of host spike step 2).
fn torn_blob_orphans(rd: Rd) -> Vec<u8> {
    let mut image = written_by(rd, |n| n.set_blob("ota", "big", &blob(6000, 4)).unwrap());
    let mut lost = 0;
    for page in 0..PAGES {
        let mut index = 0;
        while index < 126 {
            let entry = decoded(&image, rd, page, index);
            let header_ok =
                crate::nvs::crc32(crate::nvs::crc32(u32::MAX, &entry[0..4]), &entry[8..32])
                    == crate::nvs::le32(&entry[4..8]);
            if state(&image, page, index) == 2 && header_ok && entry[2] > 0 {
                if matches!(entry[1], 0x42 | 0x48) {
                    let offset = page * PAGE_SIZE + 64 + index * 32;
                    image[offset..offset + 32].fill(0);
                    set_state(&mut image, page, index, 0);
                    lost += 1;
                }
                index += usize::from(entry[2]);
            } else {
                index += 1;
            }
        }
    }
    assert_eq!(lost, 3, "two data chunks and the blob index");
    image
}

/// A page of orphan payload has WRITTEN entries and no hit, but every miss follows the erased header: the right reading is not refused as mixed.
#[test]
fn orphan_payload_of_a_torn_blob_is_not_mixed() {
    let all = readings();
    for &origin in &all {
        let image = torn_blob_orphans(origin);
        let report = probe_image(&image, origin);
        assert_eq!(
            report.decision(),
            ProbeDecision::Accept,
            "{origin:?}: {report:?}"
        );
        assert_eq!(report.mixed_pages, 0, "{origin:?}: {report:?}");
        assert!(report.written_entries > 100, "{origin:?}: {report:?}");
        for &other in all.iter().filter(|r| **r != origin) {
            let wrong = probe_image(&image, other);
            assert_eq!(
                wrong.decision(),
                ProbeDecision::Refuse,
                "{origin:?} as {other:?}"
            );
        }
    }
}

/// A mode change through an empty partition: one tier writes onto a page with only a valid header, then the other reading is refused, writing nothing.
#[cfg(feature = "nvs-encryption")]
#[test]
fn a_mode_change_after_writes_onto_an_empty_partition_is_refused_without_a_write() {
    let header_only = {
        let written = written_by(Rd::Key(1), base_set);
        let mut image = vec![0xFFu8; PAGES * PAGE_SIZE];
        image[..32].copy_from_slice(&written[..32]);
        image
    };
    let empty = probe_image(&header_only, Rd::Plain);
    assert_eq!(empty.class, NvsClass::Empty);
    assert_eq!(empty.valid_pages, 1);
    for (writer, reader) in [(Rd::Plain, Rd::Key(1)), (Rd::Key(1), Rd::Plain)] {
        let flash = TestFlash::from_bytes(header_only.clone());
        let view = flash.handle();
        assert_eq!(
            probe_image(&header_only, writer).decision(),
            ProbeDecision::AcceptNoEvidence
        );
        let mut nvs = mount(flash, writer).unwrap();
        base_set(nvs.as_mut());
        drop(nvs);
        let image = view.snapshot();
        let report = probe_image(&image, reader);
        assert_eq!(
            report.decision(),
            ProbeDecision::Refuse,
            "{writer:?} then {reader:?}: {report:?}"
        );
        assert!(
            matches!(
                report.class,
                NvsClass::Plaintext | NvsClass::Encrypted | NvsClass::Unreadable(_)
            ),
            "{report:?}"
        );
    }
}

/// A partition of 600 pages, every entry WRITTEN: the counters are wider than 16 bits.
#[test]
fn counters_stay_exact_past_five_hundred_twenty_pages() {
    let full_page = {
        let image = written_by(Rd::Plain, |n| {
            for i in 0..200u32 {
                if n.set_u8("ota", &format!("k{i}"), i as u8).is_err() {
                    break;
                }
            }
        });
        let page = (0..PAGES)
            .find(|&p| (0..126).all(|i| state(&image, p, i) == 2))
            .expect("a page of WRITTEN entries");
        image[page * PAGE_SIZE..(page + 1) * PAGE_SIZE].to_vec()
    };
    let pages = 600usize;
    let image: Vec<u8> = (0..pages).flat_map(|_| full_page.clone()).collect();
    let r = probe_image(&image, Rd::Plain);
    assert_eq!(r.valid_pages, pages as u32);
    assert_eq!(r.written_entries, (pages * 126) as u32);
    assert!(r.written_entries > u32::from(u16::MAX));
    assert!(r.plain.hits > u32::from(u16::MAX), "{r:?}");
    assert_eq!(r.class, NvsClass::Plaintext);
}

/// The log line carries counters only.
#[test]
fn the_report_displays_counters_and_the_class() {
    let r: ProbeReport = probe_image(&written_by(Rd::Plain, base_set), Rd::Plain);
    let line = format!("{r}");
    assert!(line.starts_with("class=plaintext pages=6"), "{line}");
    assert!(line.contains("legacy=0 mixed=0"), "{line}");
}
