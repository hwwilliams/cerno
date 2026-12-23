//! Finds a RAF whose TIFF entries claim more bytes than the file holds, before rawler reads it.
//!
//! rawler 0.8.0 makes a buffer as long as an entry's count says, then reads into it (#188). A
//! damaged count can ask for up to 34 GB in one allocation, which ends the app when the system
//! refuses it. So Cerno walks the same TIFF structures rawler walks in a RAF, and refuses the file
//! when one entry claims more than the whole file. rawler couldn't read such an entry anyway.
//!
//! The walk follows rawler's: the TIFF in the preview's EXIF with its SubIFDs and EXIF IFD, the
//! Fujifilm IFD at the raw's offset, and the maker notes. It finds each IFD where rawler does,
//! which means its sums of offsets wrap at 32 bits as rawler's do. Where rawler would give up, the
//! walk goes on, so it checks at least every entry that rawler reads.

/// Where the RAF header keeps the preview's offset, and the raw's.
const PREVIEW_AT: usize = 84;
const RAW_AT: usize = 100;
/// The EXIF TIFF starts this far into the preview, past its JPEG and APP1 markers.
const EXIF_IN_PREVIEW: u32 = 12;

const SUB_IFDS: u16 = 0x014a;
const EXIF_IFD: u16 = 0x8769;
const FUJI_IFD: u16 = 0xf000;
const MAKER_NOTE: u16 = 0x927c;

/// How many IFDs rawler reads after the first one in a chain, and how many entries in one IFD.
const MOST_CHAINED: usize = 11;
const MOST_ENTRIES: usize = 4096;
/// rawler gives up on an IFD after this many entries in a row that it can't read.
const MOST_FAILURES: usize = 5;

/// The size of one value of each TIFF type, as a shift. An unknown type counts as bytes.
const SHIFTS: [u8; 13] = [0, 0, 0, 1, 2, 3, 0, 0, 1, 2, 3, 2, 3];

const TYPE_LONG: u16 = 4;
const TYPE_UNDEFINED: u16 = 7;

/// An error when an entry in one of the RAF's TIFF structures claims more bytes than the file.
pub(crate) fn check(raf: &[u8]) -> Result<(), String> {
    let mut walk = Walk {
        file: raf,
        seen: Vec::new(),
    };
    // The RAF header stores its numbers big-endian.
    let (preview, raw) = (walk.u32(PREVIEW_AT, true), walk.u32(RAW_AT, true));
    if let Some(preview) = preview {
        walk.root(preview.wrapping_add(EXIF_IN_PREVIEW), &[SUB_IFDS, EXIF_IFD])?;
    }
    if let Some(raw) = raw {
        walk.root(raw, &[FUJI_IFD])?;
    }
    Ok(())
}

struct Walk<'a> {
    file: &'a [u8],
    /// The sub-IFDs already checked in the current TIFF, as one bit for each place in the file.
    seen: Vec<u64>,
}

/// Where an IFD's values are counted from, and how its numbers are stored.
#[derive(Clone, Copy)]
struct Frame {
    base: u32,
    corr: i32,
    big: bool,
}

impl Walk<'_> {
    /// Walks the TIFF that starts at `base`: its chain of IFDs, and one level of the sub-IFDs that
    /// `subs` name.
    fn root(&mut self, base: u32, subs: &[u16]) -> Result<(), String> {
        let Some(at) = self.place(base, 0) else {
            return Ok(());
        };
        let big = match self.file.get(at..at.saturating_add(2)) {
            Some(b"II") => false,
            Some(b"MM") => true,
            _ => return Ok(()),
        };
        let frame = Frame { base, corr: 0, big };
        self.seen.fill(0);
        if self.u16(at + 2, big) != Some(42) {
            return Ok(());
        }
        let mut next = self.u32(at + 4, big).unwrap_or(0);
        for _ in 0..=MOST_CHAINED {
            if next == 0 {
                break;
            }
            next = self.ifd(frame, next, subs, true)?;
        }
        Ok(())
    }

    /// Checks the IFD at `offset`, then the sub-IFDs that `subs` name. `notes` says whether to
    /// check maker notes it points at too, which rawler does for every IFD but those in the notes.
    /// Gives the offset of the next IFD in the chain, or 0.
    fn ifd(&mut self, frame: Frame, offset: u32, subs: &[u16], notes: bool) -> Result<u32, String> {
        let Some(start) = self.place(frame.base, offset) else {
            return Ok(0);
        };
        let Some(count) = self.u16(start, frame.big) else {
            return Ok(0);
        };
        let count = usize::from(count).min(MOST_ENTRIES);
        let mut next_at = start + 2 + 12 * count;
        let mut failures = 0;
        let mut note_place = None;
        for n in 0..count {
            let at = start + 2 + 12 * n;
            let (Some(tag), Some(kind), Some(values)) = (
                self.u16(at, frame.big),
                self.u16(at + 2, frame.big),
                self.u32(at + 4, frame.big),
            ) else {
                break;
            };
            let shift = SHIFTS.get(usize::from(kind)).copied().unwrap_or(0);
            let size = u64::from(values) << shift;
            if size > self.file.len() as u64 {
                return Err(format!(
                    "TIFF entry {tag:#06x} claims {size} bytes, more than the file holds"
                ));
            }
            // A value of 4 bytes or fewer is kept in the entry itself.
            let value_at = if size <= 4 {
                (at as u32).wrapping_add(8).wrapping_sub(frame.base)
            } else {
                match self.u32(at + 8, frame.big) {
                    Some(offset) => corrected(offset, frame.corr),
                    None => break,
                }
            };
            // rawler drops an entry whose values it can't place or read. After the fifth such
            // entry in a row, it reads the next IFD's offset from just past that entry.
            let readable = value_at != u32::MAX
                && frame
                    .base
                    .checked_add(value_at)
                    .is_some_and(|place| u64::from(place) + size <= self.file.len() as u64);
            failures = if readable { 0 } else { failures + 1 };
            if failures == MOST_FAILURES {
                next_at = at + 12;
                break;
            }
            if subs.contains(&tag) {
                self.sub_ifds(frame, kind, values, value_at)?;
            }
            if notes && tag == MAKER_NOTE && kind == TYPE_UNDEFINED {
                note_place = Some((value_at, values));
            }
        }
        let next = self.u32(next_at, frame.big).unwrap_or(0);
        if let Some((offset, length)) = note_place {
            self.maker_notes(frame, offset, length)?;
        }
        Ok(next)
    }

    /// Checks the sub-IFDs that an entry points at, found as rawler finds them: a list of longs,
    /// the place of undefined bytes, or the first byte of an unknown type. Each sub-IFD is checked
    /// once, however many entries point at it, which keeps a damaged file from repeating the work.
    fn sub_ifds(
        &mut self,
        frame: Frame,
        kind: u16,
        values: u32,
        value_at: u32,
    ) -> Result<(), String> {
        let Some(at) = self.place(frame.base, value_at) else {
            return Ok(());
        };
        let count = match kind {
            TYPE_LONG => values as usize,
            TYPE_UNDEFINED | 0 | 13.. => 1,
            _ => 0,
        };
        for n in 0..count {
            let offset = match kind {
                TYPE_LONG => match self.u32(at + 4 * n, frame.big) {
                    Some(offset) => offset,
                    None => break,
                },
                TYPE_UNDEFINED => value_at,
                _ => self.file[at].into(),
            };
            let offset = corrected(offset, frame.corr);
            let Some(place) = self.place(frame.base, offset) else {
                continue;
            };
            if self.first_visit(place) {
                self.ifd(frame, offset, &[], true)?;
            }
        }
        Ok(())
    }

    /// Whether this is the first time the walk of the current TIFF reaches a sub-IFD at `place`.
    fn first_visit(&mut self, place: usize) -> bool {
        if self.seen.is_empty() {
            self.seen = vec![0; self.file.len().div_ceil(64)];
        }
        let (word, bit) = (place / 64, 1 << (place % 64));
        let first = self.seen[word] & bit == 0;
        self.seen[word] |= bit;
        first
    }

    /// Checks the IFD in maker notes that are `length` bytes at `offset`. rawler skips a header
    /// that names the camera's maker, and some makers count from the notes' own start.
    fn maker_notes(&mut self, frame: Frame, offset: u32, length: u32) -> Result<(), String> {
        let Some(at) = self.place(frame.base, offset) else {
            return Ok(());
        };
        let end = at.saturating_add(length as usize).min(self.file.len());
        let data = &self.file[at..end];
        let starts = |prefix: &[u8]| data.starts_with(prefix);
        let mut skip = 0;
        if starts(b"OLYMP") {
            skip += if starts(b"OLYMPUS") { 12 } else { 8 };
        }
        if starts(b"EPSON") {
            skip += 8;
        }
        if starts(b"FUJIFILM") || starts(b"SONY DSC ") {
            skip += 12;
        }
        if starts(b"AOC\0") {
            skip += 4;
        }
        let order = |at: usize| match data.get(at..at + 2) {
            Some(b"II") => Some(false),
            Some(b"MM") => Some(true),
            _ => None,
        };
        if starts(b"PENTAX") {
            let big = order(skip + 8).unwrap_or(true);
            let corr = offset as i32;
            self.ifd(
                Frame { corr, big, ..frame },
                offset.wrapping_add(10),
                &[],
                false,
            )?;
            return Ok(());
        }
        if starts(b"Nikon\0\x02") {
            let big = order(skip + 10).unwrap_or(true);
            let notes = Frame {
                base: frame.base.wrapping_add(offset).wrapping_add(10),
                corr: 0,
                big,
            };
            self.ifd(notes, 8, &[], false)?;
            return Ok(());
        }
        // rawler looks for II, then for MM after it.
        let mut big = frame.big;
        if order(skip) == Some(false) {
            big = false;
            skip += 2;
        }
        if order(skip) == Some(true) {
            big = true;
            skip += 2;
        }
        self.ifd(
            Frame { big, ..frame },
            offset.wrapping_add(skip as u32),
            &[],
            false,
        )?;
        Ok(())
    }

    /// The place in the file `offset` bytes past `base`, if the file reaches it. The sum wraps at
    /// 32 bits, as rawler's does.
    fn place(&self, base: u32, offset: u32) -> Option<usize> {
        usize::try_from(base.wrapping_add(offset))
            .ok()
            .filter(|&at| at < self.file.len())
    }

    fn u16(&self, at: usize, big: bool) -> Option<u16> {
        let bytes = self.file.get(at..at.checked_add(2)?)?.try_into().ok()?;
        Some(if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        })
    }

    fn u32(&self, at: usize, big: bool) -> Option<u32> {
        let bytes = self.file.get(at..at.checked_add(4)?)?.try_into().ok()?;
        Some(if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        })
    }
}

/// An offset moved by a correction, as rawler moves it, wrapping at 32 bits.
fn corrected(offset: u32, corr: i32) -> u32 {
    offset.wrapping_add_signed(corr)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// The smallest RAF that showed #188: a header whose preview offset points at a TIFF with
    /// one entry, a double whose count asks for 34 GB.
    pub(crate) fn huge_count_raf() -> Vec<u8> {
        // Make, as 0xffffffff doubles at offset 0.
        raf_with(&[(0x010f, 12, u32::MAX, 0)], &[])
    }

    /// A RAF whose preview offset points at a TIFF with one IFD of `entries`, then `tail`.
    fn raf_with(entries: &[(u16, u16, u32, u32)], tail: &[u8]) -> Vec<u8> {
        let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        raf.resize(108, 0);
        raf[PREVIEW_AT..PREVIEW_AT + 4].copy_from_slice(&108u32.to_be_bytes());
        raf.resize(120, 0);
        raf.extend_from_slice(b"II*\0");
        raf.extend_from_slice(&8u32.to_le_bytes());
        raf.extend_from_slice(&ifd(entries));
        raf.extend_from_slice(tail);
        raf
    }

    /// One IFD of `entries`, little-endian, with no next IFD.
    fn ifd(entries: &[(u16, u16, u32, u32)]) -> Vec<u8> {
        let mut out = (entries.len() as u16).to_le_bytes().to_vec();
        for &(tag, kind, count, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&count.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out
    }

    #[test]
    fn an_entry_that_claims_more_than_the_file_is_refused() {
        let err = check(&huge_count_raf()).unwrap_err();
        assert!(err.contains("34359738360 bytes"), "{err}");
    }

    #[test]
    fn entries_that_fit_pass() {
        // A string of 6 bytes at offset 26, inside the file.
        let raf = raf_with(&[(0x010f, 2, 6, 26)], b"X-T5\0\0");
        assert_eq!(check(&raf), Ok(()));
        assert_eq!(check(b"FUJIFILM"), Ok(()));
        assert_eq!(check(&[]), Ok(()));
    }

    #[test]
    fn the_exif_ifd_is_checked() {
        // The EXIF IFD sits after the first IFD, 26 bytes from the TIFF's start.
        let raf = raf_with(
            &[(EXIF_IFD, TYPE_LONG, 1, 26)],
            &ifd(&[(0x829a, 5, u32::MAX, 0)]),
        );
        assert!(check(&raf).is_err());
    }

    #[test]
    fn fujifilm_maker_notes_are_checked() {
        let mut notes = b"FUJIFILM".to_vec();
        notes.extend_from_slice(&12u32.to_le_bytes());
        notes.extend_from_slice(&ifd(&[(0x1003, 3, u32::MAX, 0)]));
        let exif = ifd(&[(MAKER_NOTE, TYPE_UNDEFINED, notes.len() as u32, 26 + 18)]);
        let raf = raf_with(&[(EXIF_IFD, TYPE_LONG, 1, 26)], &[exif, notes].concat());
        let err = check(&raf).unwrap_err();
        assert!(err.contains("0x1003"), "{err}");
    }

    /// Needs the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn every_sample_raf_passes() {
        let folder = crate::details::tests::sample_folder();
        let mut rafs = 0;
        for entry in std::fs::read_dir(folder).unwrap() {
            let path = entry.unwrap().path();
            if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("raf"))
            {
                assert_eq!(check(&std::fs::read(&path).unwrap()), Ok(()), "{path:?}");
                rafs += 1;
            }
        }
        assert!(rafs > 0);
    }

    #[test]
    fn maker_notes_that_point_at_themselves_end() {
        // The notes' IFD holds a maker note entry that points back at the notes.
        let mut notes = b"FUJIFILM".to_vec();
        notes.extend_from_slice(&12u32.to_le_bytes());
        let at = 26 + 18;
        notes.extend_from_slice(&ifd(&[(MAKER_NOTE, TYPE_UNDEFINED, 30, at)]));
        let exif = ifd(&[(MAKER_NOTE, TYPE_UNDEFINED, notes.len() as u32, at)]);
        let raf = raf_with(&[(EXIF_IFD, TYPE_LONG, 1, 26)], &[exif, notes].concat());
        assert_eq!(check(&raf), Ok(()));
    }

    #[test]
    fn an_ifd_offset_that_wraps_past_32_bits_is_followed() {
        // The first IFD's offset wraps to 80 bytes before the TIFF, as rawler's sum does.
        let mut raf = raf_with(&[(0x010f, 2, 4, 0)], &[]);
        raf[124..128].copy_from_slice(&(-80i32 as u32).to_le_bytes());
        let bad = ifd(&[(0x010f, 7, u32::MAX, 0)]);
        raf[40..40 + bad.len()].copy_from_slice(&bad);
        let err = check(&raf).unwrap_err();
        assert!(err.contains("4294967295 bytes"), "{err}");
    }

    #[test]
    fn the_next_ifd_after_five_unreadable_entries_is_checked() {
        // rawler gives up after five entries whose values sit at u32::MAX. It then reads the next
        // IFD's offset from the sixth entry's first 4 bytes, which point past this IFD.
        let mut entries: Vec<_> = (0..5).map(|n| (0x0100 + n, 5, 1, u32::MAX)).collect();
        entries.push((8 + 2 + 7 * 12 + 4, 0, 0, 0));
        entries.push((0x0200, 2, 4, 0));
        let raf = raf_with(&entries, &ifd(&[(0x829a, 5, u32::MAX, 0)]));
        assert!(check(&raf).is_err());
    }

    #[test]
    fn the_fujifilm_ifd_at_the_raw_is_checked() {
        let mut raf = raf_with(&[(0x010f, 2, 4, 0)], &[]);
        let raw = raf.len() as u32;
        raf[RAW_AT..RAW_AT + 4].copy_from_slice(&raw.to_be_bytes());
        raf.extend_from_slice(b"MM\0*");
        raf.extend_from_slice(&8u32.to_be_bytes());
        raf.extend_from_slice(&1u16.to_be_bytes());
        raf.extend_from_slice(&0x0100u16.to_be_bytes());
        raf.extend_from_slice(&4u16.to_be_bytes());
        raf.extend_from_slice(&u32::MAX.to_be_bytes());
        raf.extend_from_slice(&0u32.to_be_bytes());
        raf.extend_from_slice(&0u32.to_be_bytes());
        assert!(check(&raf).is_err());
    }
}
