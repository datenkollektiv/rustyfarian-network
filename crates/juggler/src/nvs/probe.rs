//! The read-only pre-mount probe (host spike step 2, "64 bits of verified redundancy, misses never veto"), with the count of old-log sectors and the page check for mixed pages.

use embedded_storage::nor_flash::ReadNorFlash;

#[cfg(feature = "nvs-encryption")]
use super::NvsCipher;
use super::{crc32, le32, legacy, ACCEPT_BITS, ENTRIES_PER_PAGE, ENTRY_SIZE, PAGE_SIZE};

/// Bytes per flash read of the probe.
const CHUNK: usize = 256;
const SECTOR: u32 = PAGE_SIZE as u32;
const STATE_ACTIVE: u32 = 0xFFFF_FFFE;
const STATE_FULL: u32 = 0xFFFF_FFFC;
const STATE_FREEING: u32 = 0xFFFF_FFF8;

/// The reading a caller is about to mount with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RequestedReading {
    /// No encryption.
    Plaintext,
    /// ESP-IDF NVS encryption with a key.
    Keyed,
}

/// The reading the probe tries besides the plaintext one.
#[non_exhaustive]
#[derive(Clone, Copy)]
pub enum ProbeMode<'a> {
    /// Plaintext requested; only the plaintext reading is tried.
    Plaintext,
    /// The keyed reading is requested; both readings are tried in one pass.
    #[cfg(feature = "nvs-encryption")]
    Keyed(&'a NvsCipher),
    #[cfg(not(feature = "nvs-encryption"))]
    #[doc(hidden)]
    _Unused(core::marker::PhantomData<&'a ()>, core::convert::Infallible),
}

impl ProbeMode<'_> {
    /// The reading this mode requests.
    pub fn requested(&self) -> RequestedReading {
        match self {
            Self::Plaintext => RequestedReading::Plaintext,
            #[cfg(feature = "nvs-encryption")]
            Self::Keyed(_) => RequestedReading::Keyed,
            #[cfg(not(feature = "nvs-encryption"))]
            Self::_Unused(_, never) => match *never {},
        }
    }
}

/// Why no reading was verified.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unreadable {
    /// Pages with content that is neither NVS nor the old record log, and no valid NVS page: not an NVS partition.
    ///
    /// One such page beside sectors of the old record log is not foreign but a torn write of that log or a torn erase of the old-log sweep ([`pre_mount`](super::pre_mount)); that partition is [`NvsClass::Empty`].
    Foreign,
    /// Valid NVS pages with WRITTEN entries, and no item header verifies in any reading tried.
    Mismatch,
    /// Some header verifies, but the evidence stays below [`ACCEPT_BITS`].
    Weak,
    /// Both the plaintext reading and the keyed reading are verified.
    Ambiguous,
    /// The requested reading is verified, but a valid page beside the evidence holds WRITTEN entries with no hit in it, and one of them is not orphan payload of an erased item: a page of the other reading ([`ProbeReport::mixed_pages`]).
    Mixed,
}

/// What the partition is, seen from the requested reading.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NvsClass {
    /// Every byte is 0xFF. Says nothing about the key.
    Blank,
    /// No WRITTEN entry: valid NVS pages without items, pages with only a header, or sectors of the old record log (with at most one torn sector among them). Says nothing about the key.
    Empty,
    /// The plaintext reading is verified.
    Plaintext,
    /// The keyed reading is verified.
    Encrypted,
    /// No usable reading; see [`Unreadable`].
    Unreadable(Unreadable),
}

/// What the caller may do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeDecision {
    /// The partition holds data of the requested reading: mount.
    Accept,
    /// Blank or empty: mounting destroys nothing, but nothing confirmed the key or the mode.
    AcceptNoEvidence,
    /// Do not mount.
    Refuse,
}

/// Evidence for one reading.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Evidence {
    /// Verified item headers.
    pub hits: u32,
    /// Hits found in entries still marked EMPTY (included in `hits`).
    pub pending_hits: u32,
    /// Hits whose data CRC was verified too.
    pub data_verified: u32,
    /// Hits that are narrow scalars in the canonical 0xFF fill.
    pub canonical: u32,
    /// WRITTEN entries walked as an item header that did not verify.
    pub misses: u32,
    /// Sum of the verified redundancy.
    pub bits: u32,
}

impl Evidence {
    /// Whether this reading reaches [`ACCEPT_BITS`].
    pub fn verified(&self) -> bool {
        self.bits >= ACCEPT_BITS
    }
}

/// Result of [`probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProbeReport {
    /// The classification, seen from the requested reading.
    pub class: NvsClass,
    /// The reading the probe was asked about.
    pub requested: RequestedReading,
    /// Pages in the partition.
    pub pages: u32,
    /// Pages that are 0xFF throughout.
    pub blank_pages: u32,
    /// Pages with a valid NVS header.
    pub valid_pages: u32,
    /// Pages without a valid NVS header whose bitmap and entry area are not blank, and that are not old-log sectors.
    pub foreign_pages: u32,
    /// Pages without a valid NVS header where only the 32 header bytes are not blank, and that are not old-log sectors.
    pub header_only_pages: u32,
    /// Sectors of the old esp-hal record log ([`legacy::is_flash_kv_sector`]).
    pub legacy_pages: u32,
    /// Valid pages with WRITTEN entries none of which verifies in the requested reading, where at least one such entry is not orphan payload of an erased item (see the module docs).
    ///
    /// Beside a verified requested reading this makes the class [`Unreadable::Mixed`].
    pub mixed_pages: u32,
    /// WRITTEN entries on valid pages.
    pub written_entries: u32,
    /// Non-blank entries still marked EMPTY on valid pages.
    pub pending_entries: u32,
    /// Evidence for the plaintext reading.
    pub plain: Evidence,
    /// Evidence for the keyed reading, when a key was given.
    pub keyed: Option<Evidence>,
    /// Flash `read` calls made.
    pub reads: u32,
    /// Entries decrypted.
    pub decrypts: u32,
}

impl ProbeReport {
    /// The decision for the requested reading.
    pub fn decision(&self) -> ProbeDecision {
        match (self.class, self.requested) {
            (NvsClass::Blank | NvsClass::Empty, _) => ProbeDecision::AcceptNoEvidence,
            (NvsClass::Plaintext, RequestedReading::Plaintext)
            | (NvsClass::Encrypted, RequestedReading::Keyed) => ProbeDecision::Accept,
            _ => ProbeDecision::Refuse,
        }
    }
}

impl core::fmt::Display for NvsClass {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Blank => f.write_str("blank"),
            Self::Empty => f.write_str("empty"),
            Self::Plaintext => f.write_str("plaintext"),
            Self::Encrypted => f.write_str("encrypted"),
            Self::Unreadable(Unreadable::Foreign) => f.write_str("unreadable (foreign)"),
            Self::Unreadable(Unreadable::Mismatch) => f.write_str("unreadable (mismatch)"),
            Self::Unreadable(Unreadable::Weak) => f.write_str("unreadable (weak)"),
            Self::Unreadable(Unreadable::Ambiguous) => f.write_str("unreadable (ambiguous)"),
            Self::Unreadable(Unreadable::Mixed) => f.write_str("unreadable (mixed)"),
        }
    }
}

/// One log line's worth of counters; no key material, no value.
impl core::fmt::Display for ProbeReport {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        let k = self.keyed.unwrap_or_default();
        write!(
            f,
            "class={} pages={} valid={} blank={} foreign={} header_only={} legacy={} mixed={} \
             written={} pending={} plain(bits={} hits={} misses={}) keyed(bits={} hits={} misses={}) \
             reads={} decrypts={}",
            self.class,
            self.pages,
            self.valid_pages,
            self.blank_pages,
            self.foreign_pages,
            self.header_only_pages,
            self.legacy_pages,
            self.mixed_pages,
            self.written_entries,
            self.pending_entries,
            self.plain.bits,
            self.plain.hits,
            self.plain.misses,
            k.bits,
            k.hits,
            k.misses,
            self.reads,
            self.decrypts,
        )
    }
}

/// Error of [`probe`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProbeError<E> {
    /// The flash read failed.
    Flash(E),
    /// Offset or size is not a positive multiple of 4096, or the flash reads in units that do not divide 256 bytes.
    Geometry,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EntryState {
    Empty,
    Written,
    Dead,
}

fn entry_state(bitmap: &[u8; 32], index: usize) -> EntryState {
    match (bitmap[index / 4] >> ((index % 4) * 2)) & 3 {
        3 => EntryState::Empty,
        2 => EntryState::Written,
        _ => EntryState::Dead,
    }
}

/// A verified item header.
struct Head {
    span: u8,
    canonical: bool,
    /// `(size, data crc)` of a string or blob.
    data: Option<(u16, u32)>,
}

fn parse_head(e: &[u8; ENTRY_SIZE], index: usize) -> Option<Head> {
    let span = e[2];
    if span == 0 || index + usize::from(span) > ENTRIES_PER_PAGE {
        return None;
    }
    let (width, variable) = match e[1] {
        0x01 | 0x11 => (1, false),
        0x02 | 0x12 => (2, false),
        0x04 | 0x14 => (4, false),
        0x08 | 0x18 | 0x48 => (8, false),
        0x21 | 0x41 | 0x42 => (0, true),
        _ => return None,
    };
    let data = if variable {
        let size = u16::from_le_bytes([e[24], e[25]]);
        if u16::from(span) != 1 + size.div_ceil(ENTRY_SIZE as u16) {
            return None;
        }
        Some((size, le32(&e[28..32])))
    } else {
        if span != 1 {
            return None;
        }
        None
    };
    if crc32(crc32(u32::MAX, &e[0..4]), &e[8..32]) != le32(&e[4..8]) {
        return None;
    }
    let canonical =
        !variable && width <= 4 && e[3] == 0xFF && e[24 + width..].iter().all(|&b| b == 0xFF);
    Some(Head {
        span,
        canonical,
        data,
    })
}

/// A running data CRC over the payload entries of one string or blob.
#[derive(Clone, Copy)]
struct DataCheck {
    crc: u32,
    left: u16,
    want: u32,
    head_state: EntryState,
    states_ok: bool,
}

/// The entry walk of one reading.
#[derive(Clone, Copy)]
struct Walk {
    skip: u8,
    data: Option<DataCheck>,
    ev: Evidence,
    /// `ev.hits` when the current page started.
    page_start_hits: u32,
    /// Entries after an erased entry that may still be orphan payload of its item; `None` outside such a run.
    orphan_left: Option<u8>,
    /// Whether `orphan_left` is the span of an erased header that verifies in this reading, not an unknown length.
    orphan_bounded: bool,
    /// WRITTEN misses on the current page that are not orphan payload.
    page_stray: u32,
    /// Valid pages with WRITTEN entries, no hit and a stray miss in this reading.
    mixed_pages: u32,
}

impl Walk {
    const NEW: Self = Self {
        skip: 0,
        data: None,
        ev: Evidence {
            hits: 0,
            pending_hits: 0,
            data_verified: 0,
            canonical: 0,
            misses: 0,
            bits: 0,
        },
        page_start_hits: 0,
        orphan_left: None,
        orphan_bounded: false,
        page_stray: 0,
        mixed_pages: 0,
    };

    fn new_page(&mut self) {
        self.skip = 0;
        self.data = None;
        self.page_start_hits = self.ev.hits;
        self.orphan_left = None;
        self.page_stray = 0;
    }

    fn end_valid_page(&mut self, page_written: u32) {
        if page_written > 0 && self.ev.hits == self.page_start_hits && self.page_stray > 0 {
            self.mixed_pages += 1;
        }
    }

    /// An erased entry: inside the span of an erased header it is that item's; otherwise it starts a run of possible orphan payload, as long as its span when it verifies as a header, of unknown length when not (purged to zeros, or ciphertext in the other reading).
    fn erased(&mut self, index: usize, e: &[u8; ENTRY_SIZE]) {
        match self.orphan_left {
            Some(left) if self.orphan_bounded && left > 0 => self.orphan_left = Some(left - 1),
            _ => match parse_head(e, index) {
                Some(head) => {
                    self.orphan_left = Some(head.span - 1);
                    self.orphan_bounded = true;
                }
                None => {
                    self.orphan_left = Some(ENTRIES_PER_PAGE as u8);
                    self.orphan_bounded = false;
                }
            },
        }
    }

    /// Whether a WRITTEN miss continues a run of orphan payload.
    fn orphan(&mut self) -> bool {
        match self.orphan_left {
            Some(left) if left > 0 => {
                self.orphan_left = Some(left - 1);
                true
            }
            _ => {
                self.orphan_left = None;
                false
            }
        }
    }

    fn finish_data(&mut self) {
        if let Some(d) = self.data.take() {
            if d.states_ok && d.left == 0 && d.crc == d.want {
                self.ev.data_verified += 1;
                self.ev.bits += 32;
            }
        }
    }

    fn step(&mut self, index: usize, state: EntryState, blank: bool, e: &[u8; ENTRY_SIZE]) {
        if self.skip > 0 {
            self.skip -= 1;
            if let Some(d) = &mut self.data {
                d.states_ok &= state == d.head_state;
                let n = d.left.min(ENTRY_SIZE as u16);
                d.crc = crc32(d.crc, &e[..usize::from(n)]);
                d.left -= n;
            }
            if self.skip == 0 {
                self.finish_data();
            }
            return;
        }
        if state == EntryState::Dead {
            self.erased(index, e);
            return;
        }
        if state == EntryState::Empty && blank {
            self.orphan_left = None;
            return;
        }
        let Some(head) = parse_head(e, index) else {
            if state == EntryState::Written {
                self.ev.misses += 1;
                if !self.orphan() {
                    self.page_stray += 1;
                }
            }
            return;
        };
        self.orphan_left = None;
        self.ev.hits += 1;
        self.ev.bits += 32;
        if state == EntryState::Empty {
            self.ev.pending_hits += 1;
        }
        if head.canonical {
            self.ev.canonical += 1;
            self.ev.bits += 32;
        }
        self.skip = head.span - 1;
        if let Some((size, want)) = head.data {
            self.data = Some(DataCheck {
                crc: u32::MAX,
                left: size,
                want,
                head_state: state,
                states_ok: true,
            });
            if self.skip == 0 {
                self.finish_data();
            }
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PageKind {
    /// Header is 0xFF; blank unless a later byte says otherwise.
    Unwritten,
    Valid,
    Other,
}

/// Classifies the NVS partition at `offset` (`size` bytes) without changing it.
///
/// `offset` is where `flash` has the partition (absolute on esp-hal, 0 for a partition-relative reader on ESP-IDF); the XTS tweak is always partition-relative.
/// Take offset and size from the partition table only: a wrong geometry is invisible to the plaintext reading.
/// The plaintext reading is always tried; with [`ProbeMode::Keyed`] the keyed reading is tried in the same pass.
/// [`ProbeReport::decision`] gives the verdict for the requested reading.
///
/// Cost: `size / 4096 * 16` reads of 256 bytes, plus a few reads per page that is neither blank nor a valid NVS page (the old-log check), at most one decryption per entry, no heap.
///
/// # Errors
///
/// [`ProbeError::Geometry`] for an offset or size that is not a positive multiple of 4096 or a flash whose `READ_SIZE` does not divide 256; [`ProbeError::Flash`] when a read fails.
pub fn probe<F: ReadNorFlash>(
    flash: &mut F,
    offset: u32,
    size: u32,
    mode: ProbeMode<'_>,
) -> Result<ProbeReport, ProbeError<F::Error>> {
    if size == 0
        || !offset.is_multiple_of(SECTOR)
        || !size.is_multiple_of(SECTOR)
        || F::READ_SIZE == 0
        || !CHUNK.is_multiple_of(F::READ_SIZE)
    {
        return Err(ProbeError::Geometry);
    }
    let requested = mode.requested();
    #[cfg(feature = "nvs-encryption")]
    let cipher = match mode {
        ProbeMode::Keyed(cipher) => Some(cipher),
        ProbeMode::Plaintext => None,
    };
    let pages = size / SECTOR;
    let mut buf = [0u8; CHUNK];
    let mut bitmap = [0xFFu8; 32];
    let mut plain = Walk::NEW;
    #[cfg(feature = "nvs-encryption")]
    let mut keyed = Walk::NEW;
    let mut r = ProbeReport {
        class: NvsClass::Blank,
        requested,
        pages,
        blank_pages: 0,
        valid_pages: 0,
        foreign_pages: 0,
        header_only_pages: 0,
        legacy_pages: 0,
        mixed_pages: 0,
        written_entries: 0,
        pending_entries: 0,
        plain: Evidence::default(),
        keyed: None,
        reads: 0,
        decrypts: 0,
    };

    for page in 0..pages {
        let mut kind = PageKind::Unwritten;
        let mut all_ff = true;
        let mut body_ff = true;
        let mut page_written = 0u32;
        plain.new_page();
        #[cfg(feature = "nvs-encryption")]
        keyed.new_page();
        for chunk in 0..(PAGE_SIZE / CHUNK) {
            let page_rel = page * SECTOR + (chunk * CHUNK) as u32;
            flash
                .read(offset + page_rel, &mut buf)
                .map_err(ProbeError::Flash)?;
            r.reads += 1;
            all_ff &= buf.iter().all(|&b| b == 0xFF);
            let body = if chunk == 0 { &buf[32..] } else { &buf[..] };
            body_ff &= body.iter().all(|&b| b == 0xFF);
            let mut first_slot = 0;
            if chunk == 0 {
                first_slot = 2;
                let header = &buf[..32];
                let state = le32(&header[0..4]);
                kind = if header.iter().all(|&b| b == 0xFF) {
                    PageKind::Unwritten
                } else if matches!(state, STATE_ACTIVE | STATE_FULL | STATE_FREEING)
                    && crc32(u32::MAX, &header[4..28]) == le32(&header[28..32])
                {
                    PageKind::Valid
                } else {
                    PageKind::Other
                };
                bitmap.copy_from_slice(&buf[32..64]);
            }
            if kind != PageKind::Valid {
                continue;
            }
            for slot in first_slot..CHUNK / ENTRY_SIZE {
                let index = chunk * (CHUNK / ENTRY_SIZE) + slot - 2;
                let state = entry_state(&bitmap, index);
                let mut e = [0u8; ENTRY_SIZE];
                e.copy_from_slice(&buf[slot * ENTRY_SIZE..(slot + 1) * ENTRY_SIZE]);
                let blank = e == [0xFF; ENTRY_SIZE];
                match state {
                    EntryState::Written => {
                        r.written_entries += 1;
                        page_written += 1;
                    }
                    EntryState::Empty if !blank => r.pending_entries += 1,
                    _ => {}
                }
                plain.step(index, state, blank, &e);
                #[cfg(feature = "nvs-encryption")]
                if let Some(cipher) = cipher {
                    // Like the encrypting flash layer: a raw blank block reads as blank.
                    if state != EntryState::Dead && !blank {
                        let entry_offset = page_rel + (slot * ENTRY_SIZE) as u32;
                        cipher.decrypt_entry(entry_offset, &mut e);
                        r.decrypts += 1;
                    }
                    keyed.step(index, state, blank, &e);
                }
            }
        }
        if kind == PageKind::Valid {
            r.valid_pages += 1;
            plain.end_valid_page(page_written);
            #[cfg(feature = "nvs-encryption")]
            keyed.end_valid_page(page_written);
        } else if all_ff {
            r.blank_pages += 1;
        } else {
            let (is_legacy, reads) =
                legacy::scan_sector(flash, offset + page * SECTOR).map_err(ProbeError::Flash)?;
            r.reads += reads;
            if is_legacy {
                r.legacy_pages += 1;
            } else if body_ff {
                r.header_only_pages += 1;
            } else {
                r.foreign_pages += 1;
            }
        }
    }

    r.plain = plain.ev;
    #[cfg(feature = "nvs-encryption")]
    {
        r.keyed = cipher.map(|_| keyed.ev);
    }
    let keyed_ev = r.keyed.unwrap_or_default();
    r.class = match (r.plain.verified(), keyed_ev.verified()) {
        (true, true) => NvsClass::Unreadable(Unreadable::Ambiguous),
        (true, false) => NvsClass::Plaintext,
        (false, true) => NvsClass::Encrypted,
        (false, false) => {
            if r.written_entries > 0 {
                if r.plain.bits > 0 || keyed_ev.bits > 0 {
                    NvsClass::Unreadable(Unreadable::Weak)
                } else {
                    NvsClass::Unreadable(Unreadable::Mismatch)
                }
            } else if r.plain.bits > 0 || keyed_ev.bits > 0 {
                NvsClass::Unreadable(Unreadable::Weak)
            } else if r.valid_pages > 0 {
                NvsClass::Empty
            } else if r.foreign_pages > 1 || (r.foreign_pages == 1 && r.legacy_pages == 0) {
                NvsClass::Unreadable(Unreadable::Foreign)
            } else if r.header_only_pages > 0 || r.legacy_pages > 0 {
                NvsClass::Empty
            } else {
                NvsClass::Blank
            }
        }
    };
    // The page check: a valid page with WRITTEN entries, no hit and a stray miss in the requested reading, beside the evidence that verified it.
    r.mixed_pages = match requested {
        RequestedReading::Plaintext => plain.mixed_pages,
        #[cfg(feature = "nvs-encryption")]
        RequestedReading::Keyed => keyed.mixed_pages,
        #[cfg(not(feature = "nvs-encryption"))]
        RequestedReading::Keyed => 0,
    };
    if r.mixed_pages > 0
        && matches!(
            (r.class, requested),
            (NvsClass::Plaintext, RequestedReading::Plaintext)
                | (NvsClass::Encrypted, RequestedReading::Keyed)
        )
    {
        r.class = NvsClass::Unreadable(Unreadable::Mixed);
    }
    Ok(r)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An item header that verifies: namespace 1, `kind`, `span`, a CRC over the rest; `size` for a string.
    fn header(kind: u8, span: u8, size: u16) -> [u8; ENTRY_SIZE] {
        let mut e = [0xFFu8; ENTRY_SIZE];
        e[0] = 1;
        e[1] = kind;
        e[2] = span;
        e[8..12].copy_from_slice(b"key\0");
        e[12..24].fill(0);
        if kind == 0x21 {
            e[24..26].copy_from_slice(&size.to_le_bytes());
            e[26..28].fill(0);
            e[28..32].fill(0);
        } else {
            e[24] = 7;
        }
        let crc = crc32(crc32(u32::MAX, &e[0..4]), &e[8..32]);
        e[4..8].copy_from_slice(&crc.to_le_bytes());
        e
    }

    /// Walks one valid page of `(state, entry)` and returns the walk.
    fn walk(entries: &[(EntryState, [u8; ENTRY_SIZE])]) -> Walk {
        let mut w = Walk::NEW;
        w.new_page();
        let mut written = 0;
        for (index, (state, e)) in entries.iter().enumerate() {
            if *state == EntryState::Written {
                written += 1;
            }
            w.step(index, *state, *e == [0xFF; ENTRY_SIZE], e);
        }
        w.end_valid_page(written);
        w
    }

    const PAYLOAD: [u8; ENTRY_SIZE] = [0x5A; ENTRY_SIZE];

    #[test]
    fn an_erased_header_that_verifies_explains_only_its_own_span() {
        let string = header(0x21, 3, 40);
        assert!(parse_head(&string, 0).is_some());
        let orphans = walk(&[
            (EntryState::Dead, string),
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, PAYLOAD),
        ]);
        assert_eq!((orphans.page_stray, orphans.mixed_pages), (0, 0));
        let stray = walk(&[
            (EntryState::Dead, string),
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, PAYLOAD),
        ]);
        assert_eq!((stray.page_stray, stray.mixed_pages), (1, 1));
        let after_scalar = walk(&[
            (EntryState::Dead, header(0x01, 1, 0)),
            (EntryState::Written, PAYLOAD),
        ]);
        assert_eq!(after_scalar.mixed_pages, 1);
    }

    #[test]
    fn an_erased_entry_of_unknown_length_explains_the_run_after_it() {
        let purged = walk(&[
            (EntryState::Dead, [0u8; ENTRY_SIZE]),
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, PAYLOAD),
            (EntryState::Empty, [0xFF; ENTRY_SIZE]),
        ]);
        assert_eq!(purged.mixed_pages, 0);
        let run_ended_by_a_blank = walk(&[
            (EntryState::Dead, [0u8; ENTRY_SIZE]),
            (EntryState::Empty, [0xFF; ENTRY_SIZE]),
            (EntryState::Written, PAYLOAD),
        ]);
        assert_eq!(run_ended_by_a_blank.mixed_pages, 1);
    }

    #[test]
    fn a_miss_that_follows_no_erased_entry_is_stray_and_a_hit_clears_the_page() {
        let first = walk(&[(EntryState::Written, PAYLOAD)]);
        assert_eq!(first.mixed_pages, 1);
        let with_hit = walk(&[
            (EntryState::Written, PAYLOAD),
            (EntryState::Written, header(0x01, 1, 0)),
        ]);
        assert_eq!((with_hit.page_stray, with_hit.mixed_pages), (1, 0));
    }
}
