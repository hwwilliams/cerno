//! Finds a RAF whose TIFF entries claim more bytes than the file holds, before rawler reads it.
//!
//! rawler 0.8.0 makes a buffer as long as an entry's count says, then reads into it (#188). A
//! damaged count can ask for up to 34 GB in one allocation, which ends the app when the system
//! refuses it. So Cerno walks the same TIFF structures rawler walks in a RAF, and refuses the file
//! when one entry claims more than the whole file. rawler couldn't read such an entry anyway. It
//! also refuses a file whose entries would make rawler keep more bytes in all than the file holds,
//! plus 1 MiB. That takes many large entries, or one sub-IFD named many times.
//!
//! The walk follows rawler's: the TIFF in the preview's EXIF with its SubIFDs and EXIF IFD, the
//! Fujifilm IFD at the raw's offset, and the maker notes. It finds each IFD where rawler does,
//! which means its sums of offsets wrap at 32 bits as rawler's do, and it reads the next IFD's
//! offset from where rawler's reader stops. rawler gives up on a whole TIFF when one of its IFDs
//! fails, but the walk goes on to the IFDs after it, which is safe because it checks more.
//!
//! rawler also makes a buffer for as many pixels as the raw's width and height claim, and some of
//! its decoders do that before they check the data (#249). So Cerno refuses a raw that claims more
//! pixels than it develops. rawler takes the size from the first IFD that holds the raw's strip
//! offsets, or else from the RAF header's directory. So the walk checks the size in every IFD it
//! walks, and in the directory.

use std::collections::HashMap;

use crate::develop::MOST_PIXELS;

/// Where the RAF header keeps the preview's offset, the offset of its own directory, and the raw's.
const PREVIEW_AT: usize = 84;
const DIRECTORY_AT: usize = 92;
const RAW_AT: usize = 100;
/// The EXIF TIFF starts this far into the preview, past its JPEG and APP1 markers.
const EXIF_IN_PREVIEW: u32 = 12;

const SUB_IFDS: u16 = 0x014a;
const EXIF_IFD: u16 = 0x8769;
const FUJI_IFD: u16 = 0xf000;
const MAKER_NOTE: u16 = 0x927c;
/// The Fujifilm IFD's tags for the raw's width and height.
const RAW_WIDTH: u16 = 0xf001;
const RAW_HEIGHT: u16 = 0xf002;

/// The directory's tag for the raw's height, then its width.
const RAW_FULL_SIZE: u16 = 0x0100;
/// rawler ignores a directory that claims more entries than this.
const MOST_DIRECTORY_ENTRIES: u32 = 4000;

/// How many IFDs rawler reads after the first one in a chain, and how many entries in one IFD.
const MOST_CHAINED: usize = 11;
const MOST_ENTRIES: usize = 4096;
/// rawler gives up on an IFD after this many entries in a row that it can't read.
const MOST_FAILURES: usize = 5;

/// rawler keeps each entry it reads in a map, which takes about this many bytes besides the values.
const ENTRY_BYTES: u64 = 64;
/// How many bytes of entries rawler may keep beyond the length of the file. Each sample RAF makes
/// it keep about 14 KB.
const MOST_KEPT_BEYOND_FILE: u64 = 1 << 20;

/// The size of one value of each TIFF type, as a shift. An unknown type counts as bytes.
const SHIFTS: [u8; 13] = [0, 0, 0, 1, 2, 3, 0, 0, 1, 2, 3, 2, 3];

const TYPE_BYTE: u16 = 1;
const TYPE_SHORT: u16 = 3;
const TYPE_LONG: u16 = 4;
const TYPE_RATIONAL: u16 = 5;
const TYPE_SBYTE: u16 = 6;
const TYPE_UNDEFINED: u16 = 7;
const TYPE_SSHORT: u16 = 8;
const TYPE_SLONG: u16 = 9;
const TYPE_SRATIONAL: u16 = 10;
const TYPE_FLOAT: u16 = 11;
const TYPE_DOUBLE: u16 = 12;

/// An error when an entry in one of the RAF's TIFF structures claims more bytes than the file, or
/// the raw claims more pixels than Cerno develops.
pub(crate) fn check(raf: &[u8]) -> Result<(), String> {
    // rawler reads a file that starts any other way with another decoder, which this walk doesn't
    // follow.
    if !raf.starts_with(b"FUJIFILM") {
        return Err("the file doesn't start the way a RAF does".into());
    }
    let mut walk = Walk {
        file: raf,
        costs: HashMap::new(),
        kept: 0,
    };
    // The RAF header stores its numbers big-endian.
    let (preview, raw) = (walk.u32(PREVIEW_AT, true), walk.u32(RAW_AT, true));
    if let Some(preview) = preview {
        walk.root(preview.wrapping_add(EXIF_IN_PREVIEW), &[SUB_IFDS, EXIF_IFD])?;
    }
    if let Some(raw) = raw {
        walk.root(raw, &[FUJI_IFD])?;
    }
    if let Some(directory) = walk.u32(DIRECTORY_AT, true) {
        walk.directory(directory)?;
    }
    Ok(())
}

/// An error when a raw `width` × `height` pixels is more than Cerno develops. rawler turns the raw
/// of some older cameras by 45°, into a square as wide as the raw's width plus half its height.
/// Such a square from a narrow raw can hold far more pixels than the raw, even when one side is 0.
/// The walk can't tell which cameras rawler turns, so the square may hold four times the limit.
/// A raw from the GFX 50, turned that way, would take about 129 million. Cerno still refuses a
/// turned raw over the limit once rawler has made it.
fn pixels(width: u64, height: u64) -> Result<(), String> {
    let turned = |a: u64, b: u64| a.saturating_add(b / 2).saturating_pow(2);
    let most = MOST_PIXELS as u64;
    if width.saturating_mul(height) > most
        || turned(width, height).max(turned(height, width)) > 4 * most
    {
        return Err(format!(
            "the raw is {width} × {height} pixels, more than Cerno develops"
        ));
    }
    Ok(())
}

struct Walk<'a> {
    file: &'a [u8],
    /// The bytes that each sub-IFD already checked in the current TIFF makes rawler keep, by its
    /// place in the file.
    costs: HashMap<usize, u64>,
    /// The bytes of entries rawler would keep from the file so far.
    kept: u64,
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
        self.costs.clear();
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
        // rawler reads the next IFD's offset from where its reader stops after the last entry.
        let mut next_at = start + 2;
        let mut failures = 0;
        let mut note_place = None;
        // The largest width and height the IFD claims. rawler takes the last of each.
        let (mut width, mut height) = (0, 0);
        for n in 0..count {
            let at = start + 2 + 12 * n;
            let (Some(tag), Some(kind), Some(values)) = (
                self.u16(at, frame.big),
                self.u16(at + 2, frame.big),
                self.u32(at + 4, frame.big),
            ) else {
                // rawler's reader runs to the end of the file, so it finds no next IFD.
                next_at = usize::MAX;
                break;
            };
            let shift = SHIFTS.get(usize::from(kind)).copied().unwrap_or(0);
            let size = u64::from(values) << shift;
            // A value of 4 bytes or fewer is kept in the entry itself, so rawler doesn't read the
            // entry's last 4 bytes.
            let inline = size <= 4;
            let value_at = if inline {
                (at as u32).wrapping_add(8).wrapping_sub(frame.base)
            } else {
                match self.u32(at + 8, frame.big) {
                    Some(offset) => corrected(offset, frame.corr),
                    None => {
                        next_at = usize::MAX;
                        break;
                    }
                }
            };
            // rawler drops an entry whose values it can't place before it makes the buffer.
            let placed = value_at != u32::MAX && frame.base.checked_add(value_at).is_some();
            if placed && size > self.file.len() as u64 {
                return Err(format!(
                    "TIFF entry {tag:#06x} claims {size} bytes, more than the file holds"
                ));
            }
            let readable = placed
                && u64::from(frame.base.wrapping_add(value_at)) + size <= self.file.len() as u64;
            next_at = if !placed && inline { at + 8 } else { at + 12 };
            if readable {
                self.keep(ENTRY_BYTES + size)?;
                match tag {
                    RAW_WIDTH => width = self.side(frame, kind, value_at).max(width),
                    RAW_HEIGHT => height = self.side(frame, kind, value_at).max(height),
                    _ => {}
                }
            }
            // rawler drops an entry whose values it can't read too, and gives up on the IFD after
            // the fifth such entry in a row.
            failures = if readable { 0 } else { failures + 1 };
            if failures == MOST_FAILURES {
                break;
            }
            if subs.contains(&tag) {
                self.sub_ifds(frame, kind, values, value_at)?;
            }
            if notes && tag == MAKER_NOTE && kind == TYPE_UNDEFINED {
                note_place = Some((value_at, values));
            }
        }
        pixels(width, height)?;
        let next = self.u32(next_at, frame.big).unwrap_or(0);
        if let Some((offset, length)) = note_place {
            self.maker_notes(frame, offset, length)?;
        }
        Ok(next)
    }

    /// Checks the sub-IFDs that an entry points at, found as rawler finds them: a list of longs,
    /// the place of undefined bytes, or the first byte of an unknown type. rawler reads a sub-IFD
    /// again each time a list names it, and keeps each copy. So the walk checks each sub-IFD once,
    /// then counts what it keeps for each later time it's named.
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
            match self.costs.get(&place) {
                Some(&cost) => self.keep(cost)?,
                None => {
                    let before = self.kept;
                    self.ifd(frame, offset, &[], true)?;
                    self.costs.insert(place, self.kept - before);
                }
            }
        }
        Ok(())
    }

    /// The first value of an entry, as rawler takes the raw's width or height from it, or more. A
    /// negative number counts as a large one, where rawler takes it as 0.
    fn side(&self, frame: Frame, kind: u16, value_at: u32) -> u64 {
        let Some(at) = self.place(frame.base, value_at) else {
            return 0;
        };
        match kind {
            TYPE_BYTE | TYPE_SBYTE => self.file[at].into(),
            TYPE_SHORT | TYPE_SSHORT => self.u16(at, frame.big).map_or(0, u64::from),
            TYPE_LONG | TYPE_SLONG => self.u32(at, frame.big).map_or(0, u64::from),
            // rawler turns fractions and floating point into sizes in ways the walk doesn't follow,
            // so they count as any size.
            TYPE_RATIONAL | TYPE_SRATIONAL | TYPE_FLOAT | TYPE_DOUBLE => u64::MAX,
            // rawler takes no size from text or untyped bytes.
            _ => 0,
        }
    }

    /// Checks the raw's size in the RAF header's directory at `offset`, which rawler reads when
    /// the Fujifilm IFD doesn't give it. The directory is a count, then for each entry a tag, a
    /// length and the data, all big-endian.
    fn directory(&self, offset: u32) -> Result<(), String> {
        let Some(mut at) = self.place(offset, 0) else {
            return Ok(());
        };
        let Some(count) = self.u32(at, true).filter(|&n| n <= MOST_DIRECTORY_ENTRIES) else {
            return Ok(());
        };
        at += 4;
        for _ in 0..count {
            let (Some(tag), Some(length)) = (self.u16(at, true), self.u16(at + 2, true)) else {
                break;
            };
            let length = usize::from(length);
            at += 4;
            if tag == RAW_FULL_SIZE {
                let side = |n: usize| {
                    let value = self.u16(at + 2 * n, true).filter(|_| length >= 2 * (n + 1));
                    value.map_or(0, u64::from)
                };
                pixels(side(1), side(0))?;
            }
            // rawler reads some tags as 16-bit numbers and one as 32-bit numbers. It reads only
            // whole numbers, which can leave a byte of the tag's data unread. It skips the rest.
            at += match tag {
                RAW_FULL_SIZE | 0x0110 | 0x0111 | 0x0115 | 0x2ff0 => length / 2 * 2,
                0xc000 => length / 4 * 4,
                _ => length,
            };
        }
        Ok(())
    }

    /// Adds `bytes` to what rawler would keep, and gives an error when that's more than the file
    /// allows.
    fn keep(&mut self, bytes: u64) -> Result<(), String> {
        self.kept += bytes;
        let most = self.file.len() as u64 + MOST_KEPT_BEYOND_FILE;
        if self.kept > most {
            return Err(format!(
                "the TIFF entries would take more than {most} bytes of memory"
            ));
        }
        Ok(())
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

    /// The smallest RAF that showed #249. It names the DBP for GX680, whose decoder in rawler
    /// makes a buffer for the raw's pixels without checking the data, and its Fujifilm IFD claims
    /// 65,535 × 65,535 pixels. That asks for 8.6 GB.
    pub(crate) fn huge_dbp_raf() -> Vec<u8> {
        // rawler takes the camera from the Make and Model, and needs maker notes.
        let (make, model) = (b"FUJIFILM\0", b"DBP for GX680\0");
        let exif_at = 8 + 2 + 3 * 12 + 4 + 9 + 14;
        let mut notes = b"FUJIFILM".to_vec();
        notes.extend_from_slice(&12u32.to_le_bytes());
        notes.extend_from_slice(&ifd(&[(
            0x0000,
            TYPE_UNDEFINED,
            4,
            u32::from_le_bytes(*b"0130"),
        )]));
        let exif = ifd(&[(MAKER_NOTE, TYPE_UNDEFINED, notes.len() as u32, exif_at + 18)]);
        let entries = [
            (0x010f, 2, 9, 8 + 42),
            (0x0110, 2, 14, 8 + 42 + 9),
            (EXIF_IFD, TYPE_LONG, 1, exif_at),
        ];
        let tail = [make.as_slice(), model, &exif, &notes].concat();
        with_fuji_ifd(
            raf_with(&entries, &tail),
            &[
                (RAW_WIDTH, TYPE_LONG, 1, 65535),
                (RAW_HEIGHT, TYPE_LONG, 1, 65535),
                // The strip's offset and length.
                (0xf007, TYPE_LONG, 1, 0),
                (0xf008, TYPE_LONG, 1, 16),
            ],
        )
    }

    /// `raf` with a TIFF at the raw's offset, whose one IFD holds `entries`.
    fn with_fuji_ifd(mut raf: Vec<u8>, entries: &[(u16, u16, u32, u32)]) -> Vec<u8> {
        let raw = raf.len() as u32;
        raf[RAW_AT..RAW_AT + 4].copy_from_slice(&raw.to_be_bytes());
        raf.extend_from_slice(b"II*\0");
        raf.extend_from_slice(&8u32.to_le_bytes());
        raf.extend_from_slice(&ifd(entries));
        raf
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
    }

    #[test]
    fn a_file_that_isnt_a_raf_is_refused() {
        assert!(check(&[]).is_err());
        assert!(check(b"II*\0\x08\0\0\0").is_err());
    }

    #[test]
    fn an_entry_whose_values_rawler_cant_place_passes() {
        // rawler drops an entry whose values sit at u32::MAX before it makes the buffer.
        let raf = raf_with(&[(0x010f, 2, 4, 0), (0x0110, 12, u32::MAX, u32::MAX)], &[]);
        assert_eq!(check(&raf), Ok(()));
    }

    #[test]
    fn entries_that_would_take_more_memory_than_the_file_are_refused() {
        // 100 entries that each name the same 40,000 bytes.
        let entries: Vec<_> = (0..100).map(|n| (0x0100 + n, 7, 40_000, 0)).collect();
        let raf = raf_with(&entries, &vec![0; 40_000]);
        let err = check(&raf).unwrap_err();
        assert!(err.contains("memory"), "{err}");
    }

    #[test]
    fn a_sub_ifd_named_many_times_counts_each_time() {
        // A SubIFDs list names one IFD 1,000 times, and that IFD names 40,000 bytes.
        let list_at = 8 + 2 + 12 + 4;
        let sub_at = list_at + 4 * 1000;
        let mut tail: Vec<u8> = std::iter::repeat_n(sub_at, 1000)
            .flat_map(u32::to_le_bytes)
            .collect();
        tail.extend_from_slice(&ifd(&[(0x0100, 7, 40_000, 0)]));
        tail.resize(tail.len() + 40_000, 0);
        let raf = raf_with(&[(SUB_IFDS, TYPE_LONG, 1000, list_at)], &tail);
        let err = check(&raf).unwrap_err();
        assert!(err.contains("memory"), "{err}");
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
    fn the_next_ifd_after_an_inline_entry_rawler_cant_place_is_checked() {
        // An IFD 80 bytes before the TIFF holds an entry that rawler reads, then an inline one
        // whose place wraps past 32 bits. rawler stops reading that entry before its last 4 bytes,
        // so it takes them as the next IFD's offset.
        let mut raf = raf_with(&[(0x010f, 2, 4, 0)], &ifd(&[(0x829a, 5, u32::MAX, 0)]));
        raf[124..128].copy_from_slice(&(-80i32 as u32).to_le_bytes());
        let before = ifd(&[(0x0100, 5, 1, 0), (0x0101, 3, 1, 8 + 2 + 12 + 4)]);
        raf[40..40 + before.len()].copy_from_slice(&before);
        assert!(check(&raf).is_err());
    }

    #[test]
    fn a_raw_that_claims_more_pixels_than_cerno_develops_is_refused() {
        let err = check(&huge_dbp_raf()).unwrap_err();
        assert!(err.contains("65535 × 65535 pixels"), "{err}");
    }

    #[test]
    fn a_raw_of_the_most_pixels_cerno_develops_passes() {
        let fuji = [
            (RAW_WIDTH, TYPE_SHORT, 1, 8192),
            (RAW_HEIGHT, TYPE_SHORT, 1, 8192),
        ];
        let raf = with_fuji_ifd(raf_with(&[(0x010f, 2, 4, 0)], &[]), &fuji);
        assert_eq!(check(&raf), Ok(()));
        let fuji = [
            (RAW_WIDTH, TYPE_SHORT, 1, 8192),
            (RAW_HEIGHT, TYPE_SHORT, 1, 8193),
        ];
        let raf = with_fuji_ifd(raf_with(&[(0x010f, 2, 4, 0)], &[]), &fuji);
        assert!(check(&raf).is_err());
    }

    #[test]
    fn a_narrow_raw_whose_turned_square_is_too_big_is_refused() {
        // 65,535 × 1,024 is within the limit, but turned it takes 66,047 px a side. A side of 0
        // still leaves a square as wide as the other side.
        for (width, height) in [(65535, 1024), (65535, 0), (0, 65535)] {
            let fuji = [
                (RAW_WIDTH, TYPE_SHORT, 1, width),
                (RAW_HEIGHT, TYPE_SHORT, 1, height),
            ];
            let raf = with_fuji_ifd(raf_with(&[(0x010f, 2, 4, 0)], &[]), &fuji);
            assert!(check(&raf).is_err(), "{width} × {height}");
        }
        // A raw from the GFX 50.
        let fuji = [
            (RAW_WIDTH, TYPE_SHORT, 1, 8256),
            (RAW_HEIGHT, TYPE_SHORT, 1, 6192),
        ];
        let raf = with_fuji_ifd(raf_with(&[(0x010f, 2, 4, 0)], &[]), &fuji);
        assert_eq!(check(&raf), Ok(()));
    }

    #[test]
    fn a_size_in_floating_point_counts_as_any_size_and_one_in_text_as_none() {
        // rawler turns a float into a size, and takes 0 from text.
        let raw = |kind| {
            let fuji = [
                (RAW_WIDTH, kind, 1, 1e9f32.to_bits()),
                (RAW_HEIGHT, TYPE_SHORT, 1, 5000),
            ];
            with_fuji_ifd(raf_with(&[(0x010f, 2, 4, 0)], &[]), &fuji)
        };
        assert!(check(&raw(TYPE_FLOAT)).is_err());
        assert_eq!(check(&raw(2)), Ok(()));
    }

    #[test]
    fn the_size_in_the_raf_directory_is_checked() {
        let mut raf = raf_with(&[(0x010f, 2, 4, 0)], &[]);
        let directory = raf.len() as u32;
        raf[DIRECTORY_AT..DIRECTORY_AT + 4].copy_from_slice(&directory.to_be_bytes());
        raf.extend_from_slice(&2u32.to_be_bytes());
        // rawler reads the 3 bytes of a tag of 16-bit numbers as one number, so the next entry
        // starts on the third byte.
        raf.extend_from_slice(&[0x01, 0x10, 0x00, 0x03, 0xaa, 0xbb]);
        raf.extend_from_slice(&[0x01, 0x00, 0x00, 0x04, 0xff, 0xff, 0xff, 0xff]);
        let err = check(&raf).unwrap_err();
        assert!(err.contains("65535 × 65535 pixels"), "{err}");
        // A tag with only the height gives a width of 0.
        let mut raf = raf_with(&[(0x010f, 2, 4, 0)], &[]);
        let directory = raf.len() as u32;
        raf[DIRECTORY_AT..DIRECTORY_AT + 4].copy_from_slice(&directory.to_be_bytes());
        raf.extend_from_slice(&1u32.to_be_bytes());
        raf.extend_from_slice(&[0x01, 0x00, 0x00, 0x02, 0xff, 0xff]);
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
