//! The encrypting `NorFlash` layer that sits under an unpatched `esp_nvs::Nvs`.
//!
//! The five rules:
//!
//! 1. Classify by offset only: `rel = (offset - partition_offset) % 4096`; 0..32 (page header)
//!    and 32..64 (entry-state bitmap) pass through in plaintext, from 64 on every 32-byte block
//!    is one entry and one XTS data unit.
//! 2. `READ_SIZE = WRITE_SIZE = 1`, so `esp-nvs` hands over every write whole. The layer pads
//!    the last entry block with 0xFF and aligns to the inner flash itself.
//! 3. Tweak = partition-relative entry offset (see [`NvsCipher`]).
//! 4. Read: a raw block that is all 0xFF is returned as 0xFF (blank), anything else is
//!    decrypted.
//! 5. Write: the raw block is read first. Blank: encrypt and program. Programmed and the
//!    plaintext is 32 zero bytes: program raw zeros (purge). Anything else is refused, and a
//!    refused write changes nothing on flash.

use super::{
    NvsCipher, ENTRIES_PER_PAGE, ENTRY_SIZE, FIRST_ENTRY_OFFSET, PAGE_SIZE as SECTOR_SIZE,
};
use embedded_storage::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

const BLANK: [u8; ENTRY_SIZE] = [0xFF; ENTRY_SIZE];
const ZERO: [u8; ENTRY_SIZE] = [0; ENTRY_SIZE];

/// Access counters of an [`EncryptedNvsFlash`], for tests.
///
/// `reads`, `writes` and `erases` count calls from above (from `esp-nvs`), including refused
/// ones. Operations on the inner flash are counted by the inner flash
/// (for example `mock::TestFlash::counters`).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct LayerCounters {
    /// `read` calls.
    pub reads: u64,
    /// `write` calls, including refused ones.
    pub writes: u64,
    /// `erase` calls.
    pub erases: u64,
    /// `write` calls refused with [`EncryptedFlashError::Refused`]. Must stay 0 under `esp-nvs`.
    pub refused_writes: u64,
    /// Reads in the entry area that did not start on a 32-byte entry boundary (served anyway).
    pub unaligned_entry_reads: u64,
    /// Writes in the entry area that did not start on an entry boundary (always refused).
    pub unaligned_entry_writes: u64,
    /// Entry blocks that were blank on flash and returned as 0xFF without decryption.
    pub blank_blocks_read: u64,
    /// Entry blocks decrypted on read.
    pub blocks_decrypted: u64,
    /// Entry blocks encrypted and programmed.
    pub blocks_encrypted: u64,
    /// Entry blocks overwritten with raw zeros (purge).
    pub blocks_purged: u64,
}

impl LayerCounters {
    /// `unaligned_entry_reads + unaligned_entry_writes`. Must stay 0 under `esp-nvs` 0.6.3.
    pub fn unaligned_entry_accesses(&self) -> u64 {
        self.unaligned_entry_reads + self.unaligned_entry_writes
    }
}

/// Why a write was refused. A refused write has changed nothing on flash.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LayerRefusal {
    /// The write runs past the end of its 4096-byte page.
    CrossesSector,
    /// The write starts in the plaintext area (0..64) and runs into the entry area.
    StraddlesEntryArea,
    /// The write starts inside an entry instead of on a 32-byte entry boundary.
    UnalignedEntryWrite,
    /// A block that is already programmed would be rewritten with something other than 32 zero
    /// bytes.
    RewriteOfProgrammedEntry,
}

/// Error of [`EncryptedNvsFlash`]; `E` is the inner flash's error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EncryptedFlashError<E> {
    /// The inner flash failed.
    Inner(E),
    /// The write shape is not one of the known `esp-nvs` shapes; nothing was written.
    Refused(LayerRefusal),
    /// The access starts below the partition offset.
    Geometry,
}

impl<E: NorFlashError> NorFlashError for EncryptedFlashError<E> {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Self::Inner(e) => e.kind(),
            Self::Refused(_) => NorFlashErrorKind::Other,
            Self::Geometry => NorFlashErrorKind::OutOfBounds,
        }
    }
}

/// The partition offset handed to [`EncryptedNvsFlash::new`] is not a multiple of 4096.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidPartitionOffset;

/// ESP-IDF v6.1 NVS encryption as a `NorFlash` layer.
///
/// Addresses stay absolute, exactly as the inner flash has them: use the same
/// `partition_offset` for [`EncryptedNvsFlash::new`] and for `esp_nvs::Nvs::new`.
///
/// `esp-nvs` needs a CRC on its flash type (`esp_nvs::platform::Crc`); the tier wraps the layer in a type of its own for that.
/// The layer refuses every write shape it does not know (fail closed); under `esp-nvs` 0.6.3 none is refused.
pub struct EncryptedNvsFlash<F> {
    inner: F,
    cipher: NvsCipher,
    partition_offset: u32,
    counters: LayerCounters,
}

impl<F: NorFlash> EncryptedNvsFlash<F> {
    /// Wrap `inner`. `partition_offset` is the absolute offset of the NVS partition in `inner`
    /// and must be a multiple of 4096; the XTS tweak is relative to it.
    ///
    /// Fails to compile for an inner flash whose `READ_SIZE` or `WRITE_SIZE` does not divide 32
    /// or whose `ERASE_SIZE` does not divide 4096.
    pub fn new(
        inner: F,
        partition_offset: u32,
        cipher: NvsCipher,
    ) -> Result<Self, InvalidPartitionOffset> {
        const {
            assert!(
                ENTRY_SIZE.is_multiple_of(F::READ_SIZE),
                "inner READ_SIZE must divide 32"
            );
            assert!(
                ENTRY_SIZE.is_multiple_of(F::WRITE_SIZE),
                "inner WRITE_SIZE must divide 32"
            );
            assert!(
                SECTOR_SIZE.is_multiple_of(F::ERASE_SIZE),
                "inner ERASE_SIZE must divide 4096"
            );
        }
        if !(partition_offset as usize).is_multiple_of(SECTOR_SIZE) {
            return Err(InvalidPartitionOffset);
        }
        Ok(Self {
            inner,
            cipher,
            partition_offset,
            counters: LayerCounters::default(),
        })
    }

    /// The partition offset given to [`Self::new`].
    pub fn partition_offset(&self) -> u32 {
        self.partition_offset
    }

    /// A copy of the access counters.
    pub fn counters(&self) -> LayerCounters {
        self.counters
    }

    /// Set all access counters to zero.
    pub fn reset_counters(&mut self) {
        self.counters = LayerCounters::default();
    }

    /// The inner flash (raw, ciphertext view).
    pub fn inner(&self) -> &F {
        &self.inner
    }

    /// Give the inner flash back.
    pub fn into_inner(self) -> F {
        self.inner
    }

    fn rel(&self, offset: u32) -> Result<u32, EncryptedFlashError<F::Error>> {
        offset
            .checked_sub(self.partition_offset)
            .ok_or(EncryptedFlashError::Geometry)
    }

    fn refuse(&mut self, why: LayerRefusal) -> Result<(), EncryptedFlashError<F::Error>> {
        self.counters.refused_writes += 1;
        Err(EncryptedFlashError::Refused(why))
    }

    fn raw_block(
        &mut self,
        offset: u32,
    ) -> Result<[u8; ENTRY_SIZE], EncryptedFlashError<F::Error>> {
        let mut raw = [0u8; ENTRY_SIZE];
        self.inner
            .read(offset, &mut raw)
            .map_err(EncryptedFlashError::Inner)?;
        Ok(raw)
    }

    /// Rule 4, applied to one raw block at partition-relative offset `rel` (a multiple of 32).
    fn reveal(&mut self, rel: u32, block: &mut [u8; ENTRY_SIZE]) {
        if (rel as usize % SECTOR_SIZE) < FIRST_ENTRY_OFFSET {
            return;
        }
        if *block == BLANK {
            self.counters.blank_blocks_read += 1;
        } else {
            self.cipher.decrypt_entry(rel, block);
            self.counters.blocks_decrypted += 1;
        }
    }
}

/// Block `index` of a write that starts on an entry boundary, padded with 0xFF.
fn padded_block(bytes: &[u8], index: usize) -> [u8; ENTRY_SIZE] {
    let chunk = &bytes[index * ENTRY_SIZE..bytes.len().min((index + 1) * ENTRY_SIZE)];
    let mut block = BLANK;
    block[..chunk.len()].copy_from_slice(chunk);
    block
}

impl<F: NorFlash> ErrorType for EncryptedNvsFlash<F> {
    type Error = EncryptedFlashError<F::Error>;
}

impl<F: NorFlash> ReadNorFlash for EncryptedNvsFlash<F> {
    const READ_SIZE: usize = 1;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        self.counters.reads += 1;
        let rel = self.rel(offset)?;
        if bytes.is_empty() {
            return Ok(());
        }
        let in_page = rel as usize % SECTOR_SIZE;
        if in_page >= FIRST_ENTRY_OFFSET && !in_page.is_multiple_of(ENTRY_SIZE) {
            self.counters.unaligned_entry_reads += 1;
        }
        let len = bytes.len();
        let head = rel as usize % ENTRY_SIZE;
        let mut done = 0usize;
        if head != 0 {
            // Unaligned start: serve the first partial block from a whole-block read.
            let block_rel = rel - head as u32;
            let mut block = self.raw_block(offset - head as u32)?;
            self.reveal(block_rel, &mut block);
            let n = len.min(ENTRY_SIZE - head);
            bytes[..n].copy_from_slice(&block[head..head + n]);
            done = n;
        }
        // Whole blocks: one inner read straight into the caller's buffer, decrypt in place.
        let bulk = (len - done) / ENTRY_SIZE * ENTRY_SIZE;
        if bulk > 0 {
            let at = done as u32;
            self.inner
                .read(offset + at, &mut bytes[done..done + bulk])
                .map_err(EncryptedFlashError::Inner)?;
            for (i, block) in bytes[done..done + bulk]
                .as_chunks_mut::<ENTRY_SIZE>()
                .0
                .iter_mut()
                .enumerate()
            {
                let mut entry = [0u8; ENTRY_SIZE];
                entry.copy_from_slice(block);
                self.reveal(rel + at + (i * ENTRY_SIZE) as u32, &mut entry);
                block.copy_from_slice(&entry);
            }
            done += bulk;
        }
        if done < len {
            // Partial tail block (string and blob data reads).
            let mut block = self.raw_block(offset + done as u32)?;
            self.reveal(rel + done as u32, &mut block);
            bytes[done..].copy_from_slice(&block[..len - done]);
        }
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.inner.capacity()
    }
}

impl<F: NorFlash> NorFlash for EncryptedNvsFlash<F> {
    const WRITE_SIZE: usize = 1;
    const ERASE_SIZE: usize = SECTOR_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        self.counters.erases += 1;
        self.rel(from)?;
        self.inner
            .erase(from, to)
            .map_err(EncryptedFlashError::Inner)
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        self.counters.writes += 1;
        let rel = self.rel(offset)?;
        if bytes.is_empty() {
            return Ok(());
        }
        let len = bytes.len();
        let in_page = rel as usize % SECTOR_SIZE;
        if in_page + len > SECTOR_SIZE {
            return self.refuse(LayerRefusal::CrossesSector);
        }

        if in_page < FIRST_ENTRY_OFFSET {
            // Page header and entry-state bitmap: plaintext, aligned to the inner write size
            // with 0xFF, which changes nothing on NOR flash.
            if in_page + len > FIRST_ENTRY_OFFSET {
                return self.refuse(LayerRefusal::StraddlesEntryArea);
            }
            let w = F::WRITE_SIZE;
            let lead = in_page % w;
            let total = (lead + len).div_ceil(w) * w;
            let mut buf = [0xFFu8; FIRST_ENTRY_OFFSET];
            buf[lead..lead + len].copy_from_slice(bytes);
            return self
                .inner
                .write(offset - lead as u32, &buf[..total])
                .map_err(EncryptedFlashError::Inner);
        }

        if !in_page.is_multiple_of(ENTRY_SIZE) {
            self.counters.unaligned_entry_writes += 1;
            return self.refuse(LayerRefusal::UnalignedEntryWrite);
        }
        let blocks = len.div_ceil(ENTRY_SIZE);
        debug_assert!(blocks <= ENTRIES_PER_PAGE);

        // Pass 1: read every raw block and decide; a refusal must leave the flash untouched.
        let mut blank: u128 = 0;
        for i in 0..blocks {
            let raw = self.raw_block(offset + (i * ENTRY_SIZE) as u32)?;
            if raw == BLANK {
                blank |= 1 << i;
            } else if padded_block(bytes, i) != ZERO {
                return self.refuse(LayerRefusal::RewriteOfProgrammedEntry);
            }
        }
        // Pass 2: program, one inner write per entry block.
        for i in 0..blocks {
            let at = (i * ENTRY_SIZE) as u32;
            let mut block = padded_block(bytes, i);
            if blank & (1 << i) != 0 {
                self.cipher.encrypt_entry(rel + at, &mut block);
                self.counters.blocks_encrypted += 1;
            } else {
                // `block` is 32 zero bytes: purge, physical zeros as ESP-IDF's `write_raw`.
                self.counters.blocks_purged += 1;
            }
            self.inner
                .write(offset + at, &block)
                .map_err(EncryptedFlashError::Inner)?;
        }
        Ok(())
    }
}

#[cfg(test)]
impl<F> esp_nvs::platform::Crc for EncryptedNvsFlash<F> {
    fn crc32(init: u32, data: &[u8]) -> u32 {
        esp_nvs::platform::software_crc32(init, data)
    }
}

#[cfg(test)]
mod tests {
    use alloc::vec;
    use alloc::vec::Vec;

    use super::*;
    use crate::nvs::mock::{TestFlash, TestFlashError};
    use crate::test_support::test_nvs_keys;

    const PART: u32 = 0x3000;
    const PAGE1: u32 = PART + SECTOR_SIZE as u32;
    const SEED: u8 = 11;

    fn cipher() -> NvsCipher {
        NvsCipher::new(&test_nvs_keys(SEED))
    }

    fn setup() -> (EncryptedNvsFlash<TestFlash>, TestFlash) {
        let raw = TestFlash::new(8);
        let view = raw.handle();
        (EncryptedNvsFlash::new(raw, PART, cipher()).unwrap(), view)
    }

    fn entry(seed: u8) -> [u8; ENTRY_SIZE] {
        core::array::from_fn(|i| (i as u8).wrapping_mul(3).wrapping_add(seed))
    }

    fn raw_at(view: &TestFlash, offset: u32, len: usize) -> Vec<u8> {
        view.snapshot()[offset as usize..offset as usize + len].to_vec()
    }

    #[test]
    fn declares_byte_granularity_and_sector_erase() {
        assert_eq!(<EncryptedNvsFlash<TestFlash> as ReadNorFlash>::READ_SIZE, 1);
        assert_eq!(<EncryptedNvsFlash<TestFlash> as NorFlash>::WRITE_SIZE, 1);
        assert_eq!(<EncryptedNvsFlash<TestFlash> as NorFlash>::ERASE_SIZE, 4096);
    }

    #[test]
    fn partition_offset_must_be_sector_aligned() {
        assert_eq!(
            EncryptedNvsFlash::new(TestFlash::new(1), 0x800, cipher()).err(),
            Some(InvalidPartitionOffset)
        );
    }

    #[test]
    fn header_and_bitmap_pass_through_in_plaintext() {
        let (mut f, view) = setup();
        let header = entry(1);
        f.write(PAGE1, &header).unwrap();
        // State word rewrite (4 bytes) and a single bitmap byte: unaligned for the inner
        // 4-byte flash, padded by the layer.
        f.write(PAGE1, &[0x00, 0x00, 0x00, 0x00]).unwrap();
        f.write(PAGE1 + 32 + 5, &[0xFA]).unwrap();
        f.write(PAGE1 + 32 + 6, &[0xAA, 0xAA, 0xAA]).unwrap();
        let mut want = header.to_vec();
        want[..4].fill(0);
        assert_eq!(raw_at(&view, PAGE1, 32), want);
        let mut bitmap = vec![0xFFu8; 32];
        bitmap[5] = 0xFA;
        bitmap[6..9].fill(0xAA);
        assert_eq!(raw_at(&view, PAGE1 + 32, 32), bitmap);
        let mut back = [0u8; 64];
        f.read(PAGE1, &mut back).unwrap();
        assert_eq!(&back[..32], &want[..]);
        assert_eq!(&back[32..], &bitmap[..]);
        let c = f.counters();
        assert_eq!(
            (c.blocks_encrypted, c.blocks_decrypted, c.refused_writes),
            (0, 0, 0)
        );
    }

    #[test]
    fn entry_write_is_encrypted_with_the_partition_relative_tweak() {
        let (mut f, view) = setup();
        let at = PAGE1 + 64 + 3 * 32;
        f.write(at, &entry(7)).unwrap();
        let mut want = entry(7);
        cipher().encrypt_entry(at - PART, &mut want);
        assert_eq!(raw_at(&view, at, 32), want);
        let mut back = [0u8; 32];
        f.read(at, &mut back).unwrap();
        assert_eq!(back, entry(7));
        assert_eq!(f.counters().blocks_encrypted, 1);
        assert_eq!(f.counters().blocks_decrypted, 1);
    }

    #[test]
    fn blank_blocks_read_as_ff_and_are_not_decrypted() {
        let (mut f, _) = setup();
        let mut page = vec![0u8; SECTOR_SIZE];
        f.read(PAGE1, &mut page).unwrap();
        assert!(page.iter().all(|b| *b == 0xFF));
        let c = f.counters();
        assert_eq!((c.blank_blocks_read, c.blocks_decrypted), (126, 0));
    }

    #[test]
    fn whole_sector_read_decrypts_only_programmed_entries() {
        let (mut f, _) = setup();
        f.write(PAGE1, &entry(1)).unwrap();
        f.write(PAGE1 + 64, &entry(2)).unwrap();
        f.write(PAGE1 + 64 + 125 * 32, &entry(3)).unwrap();
        f.reset_counters();
        let mut page = vec![0u8; SECTOR_SIZE];
        f.read(PAGE1, &mut page).unwrap();
        assert_eq!(page[..32], entry(1));
        assert_eq!(page[64..96], entry(2));
        assert_eq!(page[4064..], entry(3));
        assert!(page[96..4064].iter().all(|b| *b == 0xFF));
        let c = f.counters();
        assert_eq!(
            (c.reads, c.blocks_decrypted, c.blank_blocks_read),
            (1, 2, 124)
        );
    }

    #[test]
    fn partial_tail_is_padded_with_ff_and_encrypted_as_a_whole_entry() {
        let (mut f, view) = setup();
        let at = PAGE1 + 64 + 32;
        let data: Vec<u8> = (0..37u8).collect();
        f.write(at, &data).unwrap();
        let cipher = cipher();
        let mut tail: [u8; 32] = raw_at(&view, at + 32, 32).try_into().unwrap();
        cipher.decrypt_entry(at + 32 - PART, &mut tail);
        assert_eq!(&tail[..5], &data[32..]);
        assert!(tail[5..].iter().all(|b| *b == 0xFF));
        // The data read esp-nvs does: entry-aligned start, exact data length.
        let mut back = vec![0u8; 37];
        f.read(at, &mut back).unwrap();
        assert_eq!(back, data);
        assert_eq!(f.counters().unaligned_entry_accesses(), 0);
    }

    #[test]
    fn all_ff_and_all_zero_plaintext_on_blank_blocks_is_encrypted() {
        let (mut f, view) = setup();
        let at = PAGE1 + 64;
        f.write(at, &[0xFF; 32]).unwrap();
        f.write(at + 32, &[0x00; 32]).unwrap();
        assert_ne!(raw_at(&view, at, 32), vec![0xFF; 32]);
        assert_ne!(raw_at(&view, at + 32, 32), vec![0x00; 32]);
        let mut back = [0u8; 64];
        f.read(at, &mut back).unwrap();
        assert_eq!(back[..32], [0xFF; 32]);
        assert_eq!(back[32..], [0x00; 32]);
        assert_eq!(f.counters().blocks_purged, 0);
    }

    #[test]
    fn zeros_over_a_programmed_block_are_written_raw() {
        let (mut f, view) = setup();
        let at = PAGE1 + 64 + 2 * 32;
        f.write(at, &[entry(1), entry(2)].concat()).unwrap();
        f.write(at, &[0u8; 64]).unwrap();
        assert_eq!(raw_at(&view, at, 64), vec![0u8; 64]);
        let c = f.counters();
        assert_eq!((c.blocks_purged, c.refused_writes), (2, 0));
        // Purging twice is harmless.
        f.write(at, &[0u8; 32]).unwrap();
        assert_eq!(f.counters().refused_writes, 0);
    }

    #[test]
    fn any_other_rewrite_is_refused_and_changes_nothing() {
        let (mut f, view) = setup();
        let at = PAGE1 + 64 + 4 * 32;
        // Block 1 of a later three-block write is already programmed.
        f.write(at + 32, &entry(1)).unwrap();
        let before = view.snapshot();
        let writes_before = view.counters().writes;
        let three = [entry(2), entry(3), entry(4)].concat();
        assert_eq!(
            f.write(at, &three),
            Err(EncryptedFlashError::Refused(
                LayerRefusal::RewriteOfProgrammedEntry
            ))
        );
        // Same bytes again, a partial zero run, and zeros with a non-zero tail: all refused.
        assert!(f.write(at + 32, &entry(1)).is_err());
        assert!(f.write(at + 32, &[0u8; 10]).is_err());
        let mut almost = [0u8; 32];
        almost[31] = 1;
        assert!(f.write(at + 32, &almost).is_err());
        assert_eq!(view.snapshot(), before);
        assert_eq!(view.counters().writes, writes_before);
        assert_eq!(f.counters().refused_writes, 4);
    }

    #[test]
    fn unaligned_entry_write_is_refused_and_counted() {
        let (mut f, view) = setup();
        let before = view.snapshot();
        assert_eq!(
            f.write(PAGE1 + 64 + 4, &[1, 2, 3, 4]),
            Err(EncryptedFlashError::Refused(
                LayerRefusal::UnalignedEntryWrite
            ))
        );
        let c = f.counters();
        assert_eq!(
            (
                c.unaligned_entry_writes,
                c.refused_writes,
                c.unaligned_entry_accesses()
            ),
            (1, 1, 1)
        );
        assert_eq!(view.snapshot(), before);
    }

    #[test]
    fn writes_across_region_or_sector_borders_are_refused() {
        let (mut f, view) = setup();
        let before = view.snapshot();
        assert_eq!(
            f.write(PAGE1 + 32, &[0u8; 64]),
            Err(EncryptedFlashError::Refused(
                LayerRefusal::StraddlesEntryArea
            ))
        );
        assert_eq!(
            f.write(PAGE1 + 64 + 125 * 32, &[0u8; 64]),
            Err(EncryptedFlashError::Refused(LayerRefusal::CrossesSector))
        );
        assert_eq!(view.snapshot(), before);
        assert_eq!(f.counters().refused_writes, 2);
        // Header plus bitmap in one write stays inside the plaintext area and is accepted.
        f.write(PAGE1, &[0xF0; 64]).unwrap();
    }

    #[test]
    fn unaligned_entry_read_is_served_and_counted() {
        let (mut f, _) = setup();
        let at = PAGE1 + 64;
        f.write(at, &[entry(1), entry(2), entry(3)].concat())
            .unwrap();
        let mut back = [0u8; 50];
        f.read(at + 7, &mut back).unwrap();
        let all = [entry(1), entry(2), entry(3)].concat();
        assert_eq!(back[..], all[7..57]);
        assert_eq!(f.counters().unaligned_entry_reads, 1);
    }

    #[test]
    fn accesses_below_the_partition_are_errors() {
        let (mut f, _) = setup();
        let mut b = [0u8; 4];
        assert_eq!(f.read(PART - 4, &mut b), Err(EncryptedFlashError::Geometry));
        assert_eq!(f.write(0, &b), Err(EncryptedFlashError::Geometry));
        assert_eq!(f.erase(0, 4096), Err(EncryptedFlashError::Geometry));
        assert_eq!(
            EncryptedFlashError::<TestFlashError>::Geometry.kind(),
            NorFlashErrorKind::OutOfBounds
        );
    }

    #[test]
    fn erase_passes_through() {
        let (mut f, view) = setup();
        f.write(PAGE1 + 64, &entry(1)).unwrap();
        f.erase(PAGE1, PAGE1 + 4096).unwrap();
        assert!(view.snapshot().iter().all(|b| *b == 0xFF));
        assert_eq!((f.counters().erases, view.counters().erases), (1, 1));
    }

    #[test]
    fn inner_flash_errors_are_reported_as_flash() {
        let (mut f, view) = setup();
        view.cut_power_after(0);
        assert_eq!(
            f.write(PAGE1 + 64, &entry(1)),
            Err(EncryptedFlashError::Inner(TestFlashError::PowerCut))
        );
        assert_eq!(f.counters().refused_writes, 0);
    }
}
