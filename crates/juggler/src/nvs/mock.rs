//! In-memory NOR flash for host tests: AND-on-write, operation counters, a power-cut fault injector and snapshot/restore of the raw bytes.
//!
//! It mirrors `esp-storage` without `bytewise-read`: reads and writes are 4-byte aligned, erases are 4096-byte aligned.
//! Needs `alloc`; part of the `mock` feature, so a tier's host tests can mount `esp-nvs` over it (behind a wrapper of their own that supplies the CRC).

use alloc::rc::Rc;
use alloc::vec;
use alloc::vec::Vec;
use core::cell::RefCell;

use super::PAGE_SIZE as SECTOR_SIZE;
use embedded_storage::nor_flash::{
    ErrorType, NorFlash, NorFlashError, NorFlashErrorKind, ReadNorFlash,
};

const WORD: usize = 4;

/// Operations a [`TestFlash`] carried out in full. An operation that failed (bounds, alignment,
/// power cut) is not counted.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct FlashCounters {
    /// Completed `read` calls.
    pub reads: u64,
    /// Completed `write` calls.
    pub writes: u64,
    /// Completed `erase` calls.
    pub erases: u64,
}

impl FlashCounters {
    /// `writes + erases`: the unit the power-cut injector counts in.
    pub fn mutations(&self) -> u64 {
        self.writes + self.erases
    }
}

/// Error of [`TestFlash`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TestFlashError {
    /// The access runs past the end of the flash.
    OutOfBounds,
    /// Offset or length is not aligned (4 bytes for read and write, 4096 for erase).
    NotAligned,
    /// The injected power cut has happened; every operation fails until [`TestFlash::power_on`].
    PowerCut,
}

impl NorFlashError for TestFlashError {
    fn kind(&self) -> NorFlashErrorKind {
        match self {
            Self::OutOfBounds => NorFlashErrorKind::OutOfBounds,
            Self::NotAligned => NorFlashErrorKind::NotAligned,
            Self::PowerCut => NorFlashErrorKind::Other,
        }
    }
}

struct Fault {
    /// Mutating operations that still complete.
    remaining: u64,
    /// When the cut hits a write: how many leading bytes of it are still programmed.
    torn_bytes: usize,
}

struct State {
    buf: Vec<u8>,
    counters: FlashCounters,
    fault: Option<Fault>,
    dead: bool,
}

/// In-memory NOR flash.
///
/// * Erased state is 0xFF, a write can only clear bits (`flash &= data`), an erase sets whole
///   4096-byte sectors back to 0xFF.
/// * [`TestFlash::handle`] returns a second handle to the **same** flash, so a test keeps
///   access to the raw bytes, the counters and the fault injector after the flash has been
///   moved into `EncryptedNvsFlash` and `Nvs` (and after `Nvs::new` failed and dropped it).
pub struct TestFlash {
    state: Rc<RefCell<State>>,
}

impl TestFlash {
    /// A blank flash of `pages` 4096-byte sectors.
    pub fn new(pages: usize) -> Self {
        Self::from_bytes(vec![0xFF; pages * SECTOR_SIZE])
    }

    /// A flash holding `image`.
    ///
    /// # Panics
    /// If the length is not a multiple of 4096.
    pub fn from_bytes(image: Vec<u8>) -> Self {
        assert!(
            image.len().is_multiple_of(SECTOR_SIZE),
            "image length {} is not a multiple of 4096",
            image.len()
        );
        Self {
            state: Rc::new(RefCell::new(State {
                buf: image,
                counters: FlashCounters::default(),
                fault: None,
                dead: false,
            })),
        }
    }

    /// A second handle to the same flash (shared bytes, counters and fault state).
    pub fn handle(&self) -> TestFlash {
        TestFlash {
            state: Rc::clone(&self.state),
        }
    }

    /// Size in bytes.
    pub fn len(&self) -> usize {
        self.state.borrow().buf.len()
    }

    /// Whether the flash has no bytes.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// A copy of the raw bytes. Works after a power cut too.
    pub fn snapshot(&self) -> Vec<u8> {
        self.state.borrow().buf.clone()
    }

    /// Replace the raw bytes. Counters and fault state are left alone.
    ///
    /// # Panics
    /// If `image` has a different length than the flash.
    pub fn restore(&self, image: &[u8]) {
        let mut s = self.state.borrow_mut();
        assert_eq!(
            image.len(),
            s.buf.len(),
            "restore needs an image of the same size"
        );
        s.buf.copy_from_slice(image);
    }

    /// The operation counters.
    pub fn counters(&self) -> FlashCounters {
        self.state.borrow().counters
    }

    /// Set the operation counters to zero.
    pub fn reset_counters(&self) {
        self.state.borrow_mut().counters = FlashCounters::default();
    }

    /// Arm the fault injector: the next `operations` writes and erases complete, the one after
    /// that changes nothing and fails with [`TestFlashError::PowerCut`], and so does every later
    /// operation, reads included, until [`Self::power_on`].
    ///
    /// `cut_power_after(0)` makes the very next write or erase fail.
    pub fn cut_power_after(&self, operations: u64) {
        self.cut_power_torn_after(operations, 0);
    }

    /// Like [`Self::cut_power_after`], but if the failing operation is a write, its first
    /// `torn_bytes` bytes are still programmed (a torn write). A failing erase changes nothing.
    pub fn cut_power_torn_after(&self, operations: u64, torn_bytes: usize) {
        let mut s = self.state.borrow_mut();
        s.fault = Some(Fault {
            remaining: operations,
            torn_bytes,
        });
        s.dead = false;
    }

    /// Whether the injected power cut has happened.
    pub fn power_is_cut(&self) -> bool {
        self.state.borrow().dead
    }

    /// Disarm the fault injector and make the flash usable again; the bytes stay as they are.
    pub fn power_on(&self) {
        let mut s = self.state.borrow_mut();
        s.fault = None;
        s.dead = false;
    }
}

impl State {
    fn range(
        &self,
        offset: u32,
        len: usize,
        align: usize,
    ) -> Result<core::ops::Range<usize>, TestFlashError> {
        if self.dead {
            return Err(TestFlashError::PowerCut);
        }
        let start = offset as usize;
        let end = start.checked_add(len).ok_or(TestFlashError::OutOfBounds)?;
        if end > self.buf.len() {
            return Err(TestFlashError::OutOfBounds);
        }
        if !start.is_multiple_of(align) || !len.is_multiple_of(align) {
            return Err(TestFlashError::NotAligned);
        }
        Ok(start..end)
    }

    /// Account for one mutating operation; `Err(torn_bytes)` if the power cut hits it.
    fn mutate(&mut self) -> Result<(), usize> {
        if let Some(fault) = &mut self.fault {
            if fault.remaining == 0 {
                self.dead = true;
                return Err(fault.torn_bytes);
            }
            fault.remaining -= 1;
        }
        Ok(())
    }
}

impl ErrorType for TestFlash {
    type Error = TestFlashError;
}

impl ReadNorFlash for TestFlash {
    const READ_SIZE: usize = WORD;

    fn read(&mut self, offset: u32, bytes: &mut [u8]) -> Result<(), Self::Error> {
        let mut s = self.state.borrow_mut();
        let range = s.range(offset, bytes.len(), WORD)?;
        bytes.copy_from_slice(&s.buf[range]);
        s.counters.reads += 1;
        Ok(())
    }

    fn capacity(&self) -> usize {
        self.len()
    }
}

impl NorFlash for TestFlash {
    const WRITE_SIZE: usize = WORD;
    const ERASE_SIZE: usize = SECTOR_SIZE;

    fn erase(&mut self, from: u32, to: u32) -> Result<(), Self::Error> {
        let mut s = self.state.borrow_mut();
        let len = (to as usize)
            .checked_sub(from as usize)
            .ok_or(TestFlashError::OutOfBounds)?;
        let range = s.range(from, len, SECTOR_SIZE)?;
        if s.mutate().is_err() {
            return Err(TestFlashError::PowerCut);
        }
        s.buf[range].fill(0xFF);
        s.counters.erases += 1;
        Ok(())
    }

    fn write(&mut self, offset: u32, bytes: &[u8]) -> Result<(), Self::Error> {
        let mut s = self.state.borrow_mut();
        let range = s.range(offset, bytes.len(), WORD)?;
        let (count, cut) = match s.mutate() {
            Ok(()) => (bytes.len(), false),
            Err(torn) => (torn.min(bytes.len()), true),
        };
        for (target, value) in s.buf[range].iter_mut().zip(bytes).take(count) {
            *target &= value;
        }
        if cut {
            return Err(TestFlashError::PowerCut);
        }
        s.counters.writes += 1;
        Ok(())
    }
}

#[cfg(test)]
impl esp_nvs::platform::Crc for TestFlash {
    fn crc32(init: u32, data: &[u8]) -> u32 {
        esp_nvs::platform::software_crc32(init, data)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_only_clear_bits_and_erase_restores_ff() {
        let mut f = TestFlash::new(2);
        f.write(8, &[0xF0, 0x0F, 0xFF, 0x00]).unwrap();
        f.write(8, &[0x3C, 0xFF, 0x55, 0xFF]).unwrap();
        assert_eq!(f.snapshot()[8..12], [0x30, 0x0F, 0x55, 0x00]);
        f.erase(0, 4096).unwrap();
        assert!(f.snapshot().iter().all(|b| *b == 0xFF));
    }

    #[test]
    fn bounds_and_alignment_are_errors() {
        let mut f = TestFlash::new(1);
        let mut b = [0u8; 4];
        assert_eq!(f.read(4094, &mut b), Err(TestFlashError::OutOfBounds));
        assert_eq!(f.read(2, &mut b), Err(TestFlashError::NotAligned));
        assert_eq!(f.write(0, &b[..3]), Err(TestFlashError::NotAligned));
        assert_eq!(f.erase(0, 2048), Err(TestFlashError::NotAligned));
        assert_eq!(f.erase(4096, 0), Err(TestFlashError::OutOfBounds));
        assert_eq!(f.counters(), FlashCounters::default());
    }

    #[test]
    fn counters_count_completed_operations() {
        let mut f = TestFlash::new(1);
        let mut b = [0u8; 4];
        f.write(0, &b).unwrap();
        f.write(4, &b).unwrap();
        f.read(0, &mut b).unwrap();
        f.erase(0, 4096).unwrap();
        let c = f.counters();
        assert_eq!((c.reads, c.writes, c.erases, c.mutations()), (1, 2, 1, 3));
        f.reset_counters();
        assert_eq!(f.counters().mutations(), 0);
    }

    #[test]
    fn handle_shares_the_same_flash() {
        let mut f = TestFlash::new(1);
        let view = f.handle();
        f.write(0, &[1, 2, 3, 4]).unwrap();
        assert_eq!(view.snapshot()[..4], [1, 2, 3, 4]);
        assert_eq!(view.counters().writes, 1);
    }

    #[test]
    fn power_cut_after_n_operations() {
        let mut f = TestFlash::new(1);
        f.cut_power_after(2);
        f.write(0, &[0; 4]).unwrap();
        f.erase(0, 4096).unwrap();
        assert!(!f.power_is_cut());
        assert_eq!(f.write(0, &[0; 4]), Err(TestFlashError::PowerCut));
        assert!(f.power_is_cut());
        let mut b = [0u8; 4];
        assert_eq!(f.read(0, &mut b), Err(TestFlashError::PowerCut));
        assert_eq!(f.erase(0, 4096), Err(TestFlashError::PowerCut));
        assert!(
            f.snapshot().iter().all(|b| *b == 0xFF),
            "the failing write changed nothing"
        );
        assert_eq!(f.counters().mutations(), 2);
        f.power_on();
        f.write(0, &[0; 4]).unwrap();
        f.read(0, &mut b).unwrap();
        assert_eq!(b, [0; 4]);
    }

    #[test]
    fn reads_before_the_cut_do_not_use_up_the_budget() {
        let mut f = TestFlash::new(1);
        f.cut_power_after(1);
        let mut b = [0u8; 4];
        for _ in 0..5 {
            f.read(0, &mut b).unwrap();
        }
        f.write(0, &[0; 4]).unwrap();
        assert_eq!(f.write(4, &[0; 4]), Err(TestFlashError::PowerCut));
    }

    #[test]
    fn torn_write_programs_a_prefix() {
        let mut f = TestFlash::new(1);
        f.cut_power_torn_after(0, 5);
        assert_eq!(f.write(0, &[0x11; 8]), Err(TestFlashError::PowerCut));
        assert_eq!(
            f.snapshot()[..8],
            [0x11, 0x11, 0x11, 0x11, 0x11, 0xFF, 0xFF, 0xFF]
        );
        assert_eq!(f.counters().writes, 0);
    }

    #[test]
    fn snapshot_and_restore() {
        let mut f = TestFlash::new(1);
        f.write(0, &[9; 4]).unwrap();
        let snap = f.snapshot();
        f.erase(0, 4096).unwrap();
        f.restore(&snap);
        assert_eq!(f.snapshot(), snap);
        let again = TestFlash::from_bytes(snap.clone());
        assert_eq!(again.snapshot(), snap);
    }
}
