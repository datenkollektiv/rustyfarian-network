//! Stopgap for `esp-storage` 0.10.0 reading flash size 0 from a JEDEC ID missing from its table (feature `flash-size-fallback`).
//!
//! `FlashStorage::new` stores that 0 as the capacity, every bounds-checked read, write and erase then fails with `OutOfBounds`, and nothing can correct it afterwards: the field is private.
//! The ESP-IDF bootloader takes the size from its image header instead, which is why the same board runs under ESP-IDF.
//!
//! [`size_from_header`] decodes that header, [`set_usize_field`] repairs the private field after verifying which word of the struct it is.
//! Delete this module, its call in `SharedFlash::new` and the feature the moment `esp-storage` falls back to the header or the ROM size itself.

#![cfg_attr(
    not(feature = "flash-size-fallback"),
    allow(
        dead_code,
        reason = "compiled for the host tests only without the feature"
    )
)]

use core::mem::{size_of, MaybeUninit};

/// Flash offset of the 2nd-stage bootloader image header: the classic ESP32 starts its bootloader at 0x1000, every other chip of this crate at 0x0.
#[cfg(feature = "esp32")]
pub(crate) const HEADER_OFFSET: u32 = 0x1000;
#[cfg(not(feature = "esp32"))]
pub(crate) const HEADER_OFFSET: u32 = 0;

/// The flash size in bytes the bootloader image `header` (its first four bytes) records, `None` for anything that is not such a header.
///
/// Byte 0 is the magic `0xE9`; the high nibble of byte 3 is ESP-IDF's flash size code.
pub(crate) const fn size_from_header(header: [u8; 4]) -> Option<usize> {
    const MB: usize = 1024 * 1024;
    if header[0] != 0xE9 {
        return None;
    }
    match header[3] >> 4 {
        0 => Some(MB),
        1 => Some(2 * MB),
        2 => Some(4 * MB),
        3 => Some(8 * MB),
        4 => Some(16 * MB),
        5 => Some(32 * MB),
        6 => Some(64 * MB),
        7 => Some(128 * MB),
        _ => None,
    }
}

/// A value no real capacity takes, written to a candidate word to see whether `read` reports it.
const PROBE: usize = 0x5EC7_0B1E;

/// Sets the `usize` field of `target` that `read` reports to `value`, without knowing its offset; `false` (and `target` untouched) when no word of `target` is that field.
///
/// Each `usize`-aligned word of `target` in turn gets [`PROBE`], and `read` is asked for the field: the word that makes it answer [`PROBE`] is the field, and receives `value`; every other word is restored byte for byte.
/// The bytes are saved and restored as `MaybeUninit<u8>`, so padding is never read as an initialised value.
///
/// # Safety
///
/// - `T` must hold a `usize` field that `read` returns, aligned as `T`'s own alignment allows, and `read` must read nothing else of `T` while this runs: the other words, a `bool` or an enum among them, hold [`PROBE`] for the length of one `read` call.
/// - Nothing else may access `target` meanwhile.
pub(crate) unsafe fn set_usize_field<T>(
    target: &mut T,
    value: usize,
    read: impl Fn(&T) -> usize,
) -> bool {
    const WORD: usize = size_of::<usize>();
    if core::mem::align_of::<T>() < core::mem::align_of::<usize>() {
        return false;
    }
    let base = core::ptr::from_mut(target).cast::<u8>();
    let mut offset = 0;
    while offset + WORD <= size_of::<T>() {
        // SAFETY: `offset + WORD <= size_of::<T>()` keeps the word inside `target`, and `T` is at least `usize`-aligned.
        let word = unsafe { base.add(offset) };
        let mut saved = [MaybeUninit::<u8>::uninit(); WORD];
        // SAFETY: `word` is valid for `WORD` bytes; copying as `MaybeUninit<u8>` never reads padding as initialised.
        unsafe { core::ptr::copy_nonoverlapping(word.cast(), saved.as_mut_ptr(), WORD) };
        // SAFETY: as above; the word is aligned for `usize` because `base` is and `offset` is a multiple of `WORD`.
        unsafe { word.cast::<usize>().write(PROBE) };
        if read(target) == PROBE {
            // SAFETY: the same word, now known to be the field.
            unsafe { word.cast::<usize>().write(value) };
            return true;
        }
        // SAFETY: puts back exactly the bytes taken above.
        unsafe { core::ptr::copy_nonoverlapping(saved.as_ptr().cast(), word, WORD) };
        offset += WORD;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(size_code: u8) -> [u8; 4] {
        [0xE9, 0x03, 0x02, (size_code << 4) | 0x0F]
    }

    #[test]
    fn the_header_size_codes_map_to_their_sizes() {
        let mb = 1024 * 1024;
        let sizes = [
            (0, mb),
            (1, 2 * mb),
            (2, 4 * mb),
            (3, 8 * mb),
            (4, 16 * mb),
            (5, 32 * mb),
            (6, 64 * mb),
            (7, 128 * mb),
        ];
        for (code, size) in sizes {
            assert_eq!(size_from_header(header(code)), Some(size), "code {code}");
        }
    }

    #[test]
    fn a_header_without_the_magic_or_with_an_unknown_code_has_no_size() {
        assert_eq!(size_from_header([0xFF, 0xFF, 0xFF, 0xFF]), None);
        assert_eq!(size_from_header([0x00, 0x00, 0x00, 0x20]), None);
        assert_eq!(size_from_header(header(8)), None);
    }

    #[repr(C)]
    struct Fake {
        flag: bool,
        byte: u8,
        capacity: usize,
        tail: u16,
    }

    #[repr(C)]
    struct Packed {
        capacity: usize,
        flag: bool,
    }

    #[test]
    fn the_capacity_word_is_found_set_and_the_other_fields_stay() {
        let mut fake = Fake {
            flag: true,
            byte: 7,
            capacity: 0,
            tail: 0xBEEF,
        };
        // SAFETY: `read` reads only `capacity`, and nothing else touches `fake`.
        let found = unsafe { set_usize_field(&mut fake, 4 * 1024 * 1024, |f| f.capacity) };
        assert!(found);
        assert_eq!(fake.capacity, 4 * 1024 * 1024);
        assert!(fake.flag);
        assert_eq!(fake.byte, 7);
        assert_eq!(fake.tail, 0xBEEF);
    }

    #[test]
    fn the_capacity_word_at_the_start_of_a_struct_is_found() {
        let mut packed = Packed {
            capacity: 0,
            flag: true,
        };
        // SAFETY: `read` reads only `capacity`, and nothing else touches `packed`.
        assert!(unsafe { set_usize_field(&mut packed, 1024, |p| p.capacity) });
        assert_eq!(packed.capacity, 1024);
        assert!(packed.flag);
    }

    #[test]
    fn nothing_is_changed_when_no_word_is_the_field() {
        let mut fake = Fake {
            flag: true,
            byte: 7,
            capacity: 0,
            tail: 0xBEEF,
        };
        // SAFETY: `read` reads no field of `fake`, and nothing else touches it.
        let found = unsafe { set_usize_field(&mut fake, 1024, |_| 0) };
        assert!(!found);
        assert_eq!(fake.capacity, 0);
        assert!(fake.flag);
        assert_eq!(fake.byte, 7);
        assert_eq!(fake.tail, 0xBEEF);
    }
}
