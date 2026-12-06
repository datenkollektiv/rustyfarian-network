//! Positive recognition of a sector of the old esp-hal record log (`FlashKv`, removed in 0.10.0, ADR 029).
//!
//! Until 0.10.0 the esp-hal tier kept its OTA records as a log of whole-store snapshots in the first `data, nvs` partition.
//! Each sector of that log starts with a snapshot at offset 0:
//!
//! | Bytes | Field |
//! |:------|:------|
//! | 0 | format byte, `0x01` |
//! | 1 | number of entries (at most 24) |
//! | 2..4 | length `len` of the snapshot including the CRC, `u16` little endian, NOT padded (12 to 1216) |
//! | 4..8 | sequence number |
//! | 8..len-4 | entries: key length (1 to 15), key, type tag (1 `u8`, 2 `u32`, 3 string), value |
//! | len-4..len | CRC-32 (IEEE) of bytes `0..len-4` |
//!
//! A commit wrote its snapshot's first flash word last, so a commit cut between the body and that word leaves a snapshot whose first four bytes are still `0xFF` and whose body and CRC are complete (a "sealed but unmarked" snapshot).
//!
//! [`is_flash_kv_sector`] accepts a sector only on positive evidence: a CRC-valid snapshot at offset 0, or a sealed but unmarked one there whose CRC matches the header its entries imply.
//! A valid NVS page never matches (its first word is a page state, never ending in `0x01` and never `0xFFFF_FFFF`), and neither does a blank sector.
//! The rest of the sector is not inspected: the first snapshot alone carries a 32-bit CRC.

use embedded_storage::nor_flash::ReadNorFlash;

use super::{crc32, le32, PAGE_SIZE};

/// Format byte of a version-1 snapshot.
const FORMAT_V1: u8 = 0x01;
/// Bytes of the snapshot header: format, count, length, sequence number.
const HEADER_LEN: usize = 8;
/// Bytes of the trailing CRC.
const CRC_LEN: usize = 4;
/// Shortest snapshot: a header and the CRC, no entry.
const MIN_LEN: usize = HEADER_LEN + CRC_LEN;
/// Longest snapshot, padded (`FlashKv::MAX_SNAPSHOT_BYTES`).
const MAX_LEN: usize = 1216;
/// Most entries one snapshot holds (`FlashKv::MAX_ENTRIES`).
const MAX_ENTRIES: usize = 24;
/// Longest key, in bytes.
const MAX_KEY_LEN: usize = 15;
/// Longest string value, in bytes.
const MAX_STR_LEN: usize = 32;
/// Bytes per flash read.
const WINDOW: usize = 64;

/// Whether the 4096-byte sector at `sector_offset` is a sector of the old `FlashKv` record log.
///
/// Reads only; see the [module docs](self) for what counts as positive evidence.
/// A flash whose `READ_SIZE` does not divide 64 bytes never matches.
///
/// # Errors
///
/// The flash's read error.
pub fn is_flash_kv_sector<F: ReadNorFlash>(
    flash: &mut F,
    sector_offset: u32,
) -> Result<bool, F::Error> {
    scan_sector(flash, sector_offset).map(|(legacy, _)| legacy)
}

/// Bytes of [`sweep_marker`].
pub(crate) const MARKER_LEN: usize = MIN_LEN;

/// An empty snapshot (no entry, sequence number 0) that the old-log-only sweep of [`pre_mount`](super::pre_mount) writes into one sector, so a recognised old-log sector stays until its last erase.
///
/// It fits the 32 header bytes of a page, so a torn write of it, or a torn erase that only clears programmed bits, leaves a header-only page, never a foreign one.
pub(crate) fn sweep_marker() -> [u8; MARKER_LEN] {
    let mut m = [0u8; MARKER_LEN];
    m[0] = FORMAT_V1;
    m[2..4].copy_from_slice(&(MARKER_LEN as u16).to_le_bytes());
    let crc = crc32(0, &m[..HEADER_LEN]);
    m[HEADER_LEN..].copy_from_slice(&crc.to_le_bytes());
    m
}

/// [`is_flash_kv_sector`], and the number of flash reads it made.
pub(crate) fn scan_sector<F: ReadNorFlash>(
    flash: &mut F,
    sector_offset: u32,
) -> Result<(bool, u32), F::Error> {
    if F::READ_SIZE == 0 || !WINDOW.is_multiple_of(F::READ_SIZE) {
        return Ok((false, 0));
    }
    let mut reader = Reader {
        flash,
        base: sector_offset,
        window: [0; WINDOW],
        at: None,
        reads: 0,
    };
    let legacy = match reader.byte(0)? {
        FORMAT_V1 => marked_snapshot(&mut reader)?,
        0xFF => unmarked_snapshot(&mut reader)?,
        _ => false,
    };
    Ok((legacy, reader.reads))
}

/// A snapshot at offset 0 with its header: length in range, CRC valid.
fn marked_snapshot<F: ReadNorFlash>(r: &mut Reader<'_, F>) -> Result<bool, F::Error> {
    let count = usize::from(r.byte(1)?);
    let len = usize::from(u16::from_le_bytes([r.byte(2)?, r.byte(3)?]));
    if count > MAX_ENTRIES || !(MIN_LEN..=MAX_LEN).contains(&len) {
        return Ok(false);
    }
    let crc = r.crc(0, 0, len - CRC_LEN)?;
    Ok(crc == r.u32_at(len - CRC_LEN)?)
}

/// A sealed but unmarked snapshot at offset 0: the first word erased, entries from byte 8 on, and a CRC that matches the header those entries imply.
fn unmarked_snapshot<F: ReadNorFlash>(r: &mut Reader<'_, F>) -> Result<bool, F::Error> {
    if [r.byte(1)?, r.byte(2)?, r.byte(3)?] != [0xFF; 3] {
        return Ok(false);
    }
    let mut end = HEADER_LEN;
    let mut count = 0usize;
    loop {
        let len = end + CRC_LEN;
        if len > MAX_LEN {
            return Ok(false);
        }
        // `count <= MAX_ENTRIES` and `len <= MAX_LEN` fit their header fields.
        let len_bytes = (len as u16).to_le_bytes();
        let header = [FORMAT_V1, count as u8, len_bytes[0], len_bytes[1]];
        let crc = r.crc(crc32(0, &header), 4, end)?;
        if crc == r.u32_at(end)? {
            return Ok(true);
        }
        if count == MAX_ENTRIES {
            return Ok(false);
        }
        let Some(next) = entry_end(r, end)? else {
            return Ok(false);
        };
        end = next;
        count += 1;
    }
}

/// The end of the entry that starts at `at`, or `None` when the bytes there are no entry.
fn entry_end<F: ReadNorFlash>(r: &mut Reader<'_, F>, at: usize) -> Result<Option<usize>, F::Error> {
    let key_len = usize::from(r.byte(at)?);
    if !(1..=MAX_KEY_LEN).contains(&key_len) {
        return Ok(None);
    }
    for i in 0..key_len {
        if !r.byte(at + 1 + i)?.is_ascii() {
            return Ok(None);
        }
    }
    let tag_at = at + 1 + key_len;
    let end = match r.byte(tag_at)? {
        1 => tag_at + 2,
        2 => tag_at + 5,
        3 => {
            let n = usize::from(r.byte(tag_at + 1)?);
            if n > MAX_STR_LEN {
                return Ok(None);
            }
            tag_at + 2 + n
        }
        _ => return Ok(None),
    };
    Ok((end + CRC_LEN <= MAX_LEN).then_some(end))
}

/// Byte access to one sector through an aligned 64-byte window.
struct Reader<'f, F> {
    flash: &'f mut F,
    base: u32,
    window: [u8; WINDOW],
    /// Sector-relative start of the window's content, once loaded.
    at: Option<usize>,
    reads: u32,
}

impl<F: ReadNorFlash> Reader<'_, F> {
    fn byte(&mut self, pos: usize) -> Result<u8, F::Error> {
        debug_assert!(pos < PAGE_SIZE);
        let start = pos - pos % WINDOW;
        if self.at != Some(start) {
            self.flash
                .read(self.base + start as u32, &mut self.window)?;
            self.reads += 1;
            self.at = Some(start);
        }
        Ok(self.window[pos - start])
    }

    fn u32_at(&mut self, pos: usize) -> Result<u32, F::Error> {
        let b = [
            self.byte(pos)?,
            self.byte(pos + 1)?,
            self.byte(pos + 2)?,
            self.byte(pos + 3)?,
        ];
        Ok(le32(&b))
    }

    /// The CRC (ESP ROM convention, see [`crc32`]) of bytes `from..to`, continuing from `init`.
    fn crc(&mut self, init: u32, from: usize, to: usize) -> Result<u32, F::Error> {
        let mut crc = init;
        for pos in from..to {
            crc = crc32(crc, &[self.byte(pos)?]);
        }
        Ok(crc)
    }
}

/// A test-only encoder of the documented snapshot format, checked byte for byte against the real `FlashKv` before its removal in 0.10.0.
#[cfg(test)]
pub(crate) mod encode {
    use alloc::vec::Vec;

    /// A value of the log.
    pub(crate) enum Val<'a> {
        U8(u8),
        U32(u32),
        Str(&'a str),
    }

    /// The snapshot of `entries` with sequence number `seq`, unpadded.
    pub(crate) fn snapshot(entries: &[(&str, Val<'_>)], seq: u32) -> Vec<u8> {
        let mut out = alloc::vec![super::FORMAT_V1, entries.len() as u8, 0, 0];
        out.extend_from_slice(&seq.to_le_bytes());
        for (key, value) in entries {
            out.push(key.len() as u8);
            out.extend_from_slice(key.as_bytes());
            match value {
                Val::U8(v) => out.extend_from_slice(&[1, *v]),
                Val::U32(v) => {
                    out.push(2);
                    out.extend_from_slice(&v.to_le_bytes());
                }
                Val::Str(s) => {
                    out.extend_from_slice(&[3, s.len() as u8]);
                    out.extend_from_slice(s.as_bytes());
                }
            }
        }
        let len = (out.len() + super::CRC_LEN) as u16;
        out[2..4].copy_from_slice(&len.to_le_bytes());
        let crc = super::crc32(0, &out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// A 4096-byte sector holding `snapshots` from offset 0, each padded to 4 bytes with 0xFF.
    pub(crate) fn sector(snapshots: &[Vec<u8>]) -> Vec<u8> {
        let mut out = Vec::new();
        for s in snapshots {
            out.extend_from_slice(s);
            while out.len() % 4 != 0 {
                out.push(0xFF);
            }
        }
        out.resize(super::PAGE_SIZE, 0xFF);
        out
    }
}
