//! Reads the notes a Fujifilm camera leaves in a photo's EXIF, which hold its film simulation,
//! dynamic range and other settings that EXIF has no fields for.

use exif::{Exif, In, Tag, Value};

/// The maker notes in `exif`, whichever camera they're from.
pub(crate) fn maker_notes(exif: &Exif) -> Option<&[u8]> {
    match &exif.get_field(Tag::MakerNote, In::PRIMARY)?.value {
        Value::Undefined(note, _) => Some(note),
        _ => None,
    }
}

/// A number from the Fujifilm maker notes, by its tag.
pub(crate) fn number(note: &[u8], tag: u16) -> Option<u32> {
    let [number] = numbers(note, tag).ok()??;
    u32::try_from(number).ok()
}

/// Two short numbers kept under one tag of the Fujifilm maker notes.
pub(crate) fn pair(note: &[u8], tag: u16) -> Option<[u16; 2]> {
    let [a, b] = numbers(note, tag).ok()??;
    Some([u16::try_from(a).ok()?, u16::try_from(b).ok()?])
}

/// The maker notes aren't Fujifilm's, or they're damaged where a tag was looked for.
#[derive(Debug, PartialEq)]
pub(crate) struct Unreadable;

/// The whole numbers that the Fujifilm maker notes hold under `tag`, or `Ok(None)` when they have no
/// such tag. A tag that holds anything else than `N` whole numbers is an error. So is one whose
/// values would be among the entries themselves.
pub(crate) fn numbers<const N: usize>(
    note: &[u8],
    tag: u16,
) -> Result<Option<[i64; N]>, Unreadable> {
    for at in entry_starts(note).ok_or(Unreadable)? {
        let at = at.ok_or(Unreadable)?;
        if u16_at(note, at).ok_or(Unreadable)? == tag {
            let entry = entry_at(note, at).ok_or(Unreadable)?;
            let past_entries = || Some(u32_at(note, at + 8)? as usize >= entries_end(note)?);
            if !entry.inline && past_entries() != Some(true) {
                return Err(Unreadable);
            }
            return entry.numbers().map(Some).ok_or(Unreadable);
        }
    }
    Ok(None)
}

/// Whether the Fujifilm maker notes hold every entry they say they have. When they don't, a tag that
/// isn't found may be one that was lost.
pub(crate) fn has_every_entry(note: &[u8]) -> bool {
    note.starts_with(b"FUJIFILM") && entries_end(note).is_some_and(|end| end <= note.len())
}

/// Where the last entry of the Fujifilm maker notes ends.
fn entries_end(note: &[u8]) -> Option<usize> {
    let ifd = usize::try_from(u32_at(note, 8)?).ok()?;
    ifd.checked_add(2 + 12 * usize::from(u16_at(note, ifd)?))
}

/// Where each entry of the Fujifilm maker notes starts, or None when they aren't Fujifilm's. An
/// entry whose place won't count is None.
///
/// The notes start with `FUJIFILM` and the offset of their one IFD, little-endian, counted from
/// the start of the notes. The IFD is a count, then 12 bytes for each entry: the tag, the type,
/// how many values, and the values themselves when they fit in 4 bytes, or else their offset.
fn entry_starts(note: &[u8]) -> Option<impl Iterator<Item = Option<usize>>> {
    if !note.starts_with(b"FUJIFILM") {
        return None;
    }
    let ifd = usize::try_from(u32_at(note, 8)?).ok()?;
    let count = usize::from(u16_at(note, ifd)?);
    Some((0..count).map(move |n| ifd.checked_add(2 + 12 * n)))
}

fn u16_at(note: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(note.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(note: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(note.get(i..i + 4)?.try_into().ok()?))
}

/// The tag of the camera's serial number in the Fujifilm maker notes.
pub(crate) const SERIAL_NUMBER: u16 = 0x0010;

/// The tags of the Fujifilm maker notes that give places on the picture as the camera stored it:
/// the focus point and where faces are.
pub(crate) const POSITIONS: [u16; 5] = [0x1023, 0x4103, 0x4104, 0x4203, 0x4204];

/// The tags of the Fujifilm maker notes that name the camera's model.
pub(crate) const CAMERA: [u16; 2] = [0x1447, 0x1448];

/// The tags of the Fujifilm maker notes that describe the lens: its shortest and longest focal
/// lengths, and its widest aperture at each.
pub(crate) const LENS: [u16; 4] = [0x1404, 0x1405, 0x1406, 0x1407];

/// The tag of the Fujifilm maker notes that holds the names and birthdays of the people the camera
/// was taught to recognise. An export never copies it.
pub(crate) const FACE_NAMES: u16 = 0x4282;

/// One entry of the Fujifilm maker notes, with all of its value.
struct Entry<'a> {
    tag: u16,
    kind: u16,
    count: u32,
    /// The value's bytes: the 4 in the entry when it fits there, or else those its offset points
    /// at.
    value: &'a [u8],
    /// Whether the value fits in the entry.
    inline: bool,
}

impl Entry<'_> {
    /// The entry's values, when they are `N` whole numbers.
    fn numbers<const N: usize>(&self) -> Option<[i64; N]> {
        if usize::try_from(self.count) != Ok(N) {
            return None;
        }
        let mut numbers = [0; N];
        let values = self.value.chunks_exact(value_size(self.kind)?);
        for (number, value) in numbers.iter_mut().zip(values) {
            *number = match (self.kind, value) {
                (1, &[a]) => a.into(),
                (6, &[a]) => a.cast_signed().into(),
                (3, &[a, b]) => u16::from_le_bytes([a, b]).into(),
                (4, &[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]).into(),
                (8, &[a, b]) => i16::from_le_bytes([a, b]).into(),
                (9, &[a, b, c, d]) => i32::from_le_bytes([a, b, c, d]).into(),
                _ => return None,
            };
        }
        Some(numbers)
    }
}

/// Every entry of the Fujifilm maker notes, or None when they aren't Fujifilm's or an entry won't
/// read whole.
fn entries(note: &[u8]) -> Option<Vec<Entry<'_>>> {
    entry_starts(note)?.map(|at| entry_at(note, at?)).collect()
}

/// The entry of the Fujifilm maker notes that starts at `at`, or None when it won't read whole. An
/// entry whose type Cerno doesn't know, or that points at another IFD, counts as one that won't read.
fn entry_at(note: &[u8], at: usize) -> Option<Entry<'_>> {
    let (kind, count) = (u16_at(note, at + 2)?, u32_at(note, at + 4)?);
    let size = value_size(kind)?.checked_mul(usize::try_from(count).ok()?)?;
    let inline = size <= 4;
    let value = if inline {
        note.get(at + 8..at + 12)?
    } else {
        let start = usize::try_from(u32_at(note, at + 8)?).ok()?;
        note.get(start..start.checked_add(size)?)?
    };
    Some(Entry {
        tag: u16_at(note, at)?,
        kind,
        count,
        value,
        inline,
    })
}

/// How many bytes one value of a TIFF type takes, or None for a type Cerno doesn't copy. Type 13
/// points at another IFD, which a copy would leave pointing at the wrong place.
fn value_size(kind: u16) -> Option<usize> {
    match kind {
        1 | 2 | 6 | 7 => Some(1),
        3 | 8 => Some(2),
        4 | 9 | 11 => Some(4),
        5 | 10 | 12 => Some(8),
        _ => None,
    }
}

/// The Fujifilm maker notes built again without the entries whose tags are in `left_out`. None
/// when they aren't Fujifilm's or an entry won't read whole, since then Cerno can't tell what they
/// hold.
///
/// Only the entries are copied, so bytes that no entry points at are dropped too. A value too big
/// for its entry moves to just after the IFD. Its offset still counts from the start of the notes.
pub(crate) fn without(note: &[u8], left_out: &[u16]) -> Option<Vec<u8>> {
    let kept: Vec<Entry> = entries(note)?
        .into_iter()
        .filter(|e| !left_out.contains(&e.tag))
        .collect();
    let mut out = b"FUJIFILM".to_vec();
    out.extend(12u32.to_le_bytes());
    out.extend(u16::try_from(kept.len()).ok()?.to_le_bytes());
    // The IFD's count and entries, and the 4 bytes for the next IFD, which there isn't.
    let data_start = out.len() + 12 * kept.len() + 4;
    let mut data = Vec::new();
    for e in &kept {
        out.extend(e.tag.to_le_bytes());
        out.extend(e.kind.to_le_bytes());
        out.extend(e.count.to_le_bytes());
        if e.inline {
            out.extend(e.value);
        } else {
            out.extend(u32::try_from(data_start + data.len()).ok()?.to_le_bytes());
            data.extend(e.value);
            // Each value starts on an even byte, as TIFF asks.
            if data.len() % 2 == 1 {
                data.push(0);
            }
        }
    }
    out.extend(0u32.to_le_bytes());
    out.extend(data);
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::preview::tests::holds;
    use std::slice;

    /// Fujifilm maker notes holding these tags, each a short.
    pub(crate) fn maker_notes(tags: &[(u16, u16)]) -> Vec<u8> {
        let tags = tags
            .iter()
            .map(|(tag, value)| (*tag, slice::from_ref(value)));
        maker_notes_of(&tags.collect::<Vec<_>>())
    }

    /// Fujifilm maker notes holding these tags, each one or two shorts.
    pub(crate) fn maker_notes_of(tags: &[(u16, &[u16])]) -> Vec<u8> {
        let mut note = b"FUJIFILM".to_vec();
        note.extend(12u32.to_le_bytes());
        note.extend((tags.len() as u16).to_le_bytes());
        for &(tag, values) in tags {
            note.extend(tag.to_le_bytes());
            note.extend(3u16.to_le_bytes());
            note.extend((values.len() as u32).to_le_bytes());
            for i in 0..2 {
                note.extend(values.get(i).unwrap_or(&0).to_le_bytes());
            }
        }
        note
    }

    /// Fujifilm maker notes holding these entries: the tag, the type, how many values and their
    /// bytes. A value of more than 4 bytes goes after the IFD, then `extra`.
    pub(crate) fn notes_with(entries: &[(u16, u16, u32, &[u8])], extra: &[u8]) -> Vec<u8> {
        let mut note = b"FUJIFILM".to_vec();
        note.extend(12u32.to_le_bytes());
        note.extend((entries.len() as u16).to_le_bytes());
        let mut data: Vec<u8> = Vec::new();
        let data_start = 12 + 2 + 12 * entries.len() + 4;
        for &(tag, kind, count, value) in entries {
            note.extend(tag.to_le_bytes());
            note.extend(kind.to_le_bytes());
            note.extend(count.to_le_bytes());
            if value.len() <= 4 {
                let mut inline = value.to_vec();
                inline.resize(4, 0);
                note.extend(inline);
            } else {
                note.extend(((data_start + data.len()) as u32).to_le_bytes());
                data.extend(value);
            }
        }
        note.extend(0u32.to_le_bytes());
        note.extend(data);
        note.extend(extra);
        note
    }

    /// Whether the notes have an entry for `tag`.
    pub(crate) fn has_tag(note: &[u8], tag: u16) -> bool {
        entries(note).unwrap().iter().any(|e| e.tag == tag)
    }

    /// Each entry as the tag, the type, how many values and their bytes.
    fn listed(note: &[u8]) -> Vec<(u16, u16, u32, Vec<u8>)> {
        entries(note)
            .unwrap()
            .iter()
            .map(|e| (e.tag, e.kind, e.count, e.value.to_vec()))
            .collect()
    }

    const SERIAL: &[u8] = b"FF02B4123456789 Y00001\0";

    /// Notes with the version, a serial number, a film mode, a focus point and a rational.
    fn camera_notes(extra: &[u8]) -> Vec<u8> {
        notes_with(
            &[
                (0x0000, 7, 4, b"0130"),
                (SERIAL_NUMBER, 2, SERIAL.len() as u32, SERIAL),
                (0x1401, 3, 1, &0x0600u16.to_le_bytes()),
                (0x1023, 3, 2, &[10, 0, 20, 0]),
                (0x1011, 10, 1, &[1, 0, 0, 0, 3, 0, 0, 0]),
            ],
            extra,
        )
    }

    #[test]
    fn the_maker_notes_lose_only_the_entries_left_out() {
        let note = camera_notes(&[]);
        assert_eq!(listed(&without(&note, &[]).unwrap()), listed(&note));
        let cleaned = without(&note, &[SERIAL_NUMBER]).unwrap();
        let mut expected = listed(&note);
        expected.retain(|e| e.0 != SERIAL_NUMBER);
        assert_eq!(listed(&cleaned), expected);
        assert!(!holds(&cleaned, b"FF02B4"));
        assert_eq!(number(&cleaned, 0x1401), Some(0x0600));
        assert_eq!(pair(&cleaned, 0x1023), Some([10, 20]));
        let no_focus = without(&note, &POSITIONS).unwrap();
        assert_eq!(pair(&no_focus, 0x1023), None);
        assert!(holds(&no_focus, b"FF02B4"));
    }

    #[test]
    fn bytes_no_entry_points_at_are_dropped() {
        // A copy of the serial number past the values, where no entry points.
        let note = camera_notes(b"FF02B4123456789");
        let cleaned = without(&note, &[SERIAL_NUMBER]).unwrap();
        assert!(!holds(&cleaned, b"FF02B4"));
        assert_eq!(listed(&cleaned).len(), 4);
    }

    #[test]
    fn values_of_an_odd_length_leave_the_next_one_on_an_even_byte() {
        let note = notes_with(
            &[(0x0001, 2, 5, b"abcd\0"), (0x0002, 2, 7, b"efghij\0")],
            &[],
        );
        let rebuilt = without(&note, &[]).unwrap();
        assert_eq!(listed(&rebuilt), listed(&note));
        let second_at = u32::from_le_bytes(rebuilt[12 + 2 + 12 + 8..][..4].try_into().unwrap());
        assert_eq!(second_at % 2, 0);
    }

    #[test]
    fn maker_notes_that_wont_read_whole_give_none() {
        let note = camera_notes(&[]);
        let changed = |at: usize, bytes: &[u8]| {
            let mut n = note.clone();
            n[at..at + bytes.len()].copy_from_slice(bytes);
            n
        };
        // The serial number's entry is the second, at byte 26.
        let serial = 12 + 2 + 12;
        let damaged = [
            ("another maker's", changed(0, b"NIKON\0\0\0")),
            ("IFD past the end", changed(8, &9999u32.to_le_bytes())),
            (
                "value past the end",
                changed(serial + 8, &9999u32.to_le_bytes()),
            ),
            ("unknown type", changed(serial + 2, &99u16.to_le_bytes())),
            ("another IFD", changed(serial + 2, &13u16.to_le_bytes())),
            (
                "too many values",
                changed(serial + 4, &u32::MAX.to_le_bytes()),
            ),
            ("cut short", note[..note.len() - 3].to_vec()),
        ];
        for (what, note) in damaged {
            assert!(without(&note, &[SERIAL_NUMBER]).is_none(), "{what}");
        }
    }

    #[test]
    fn whole_numbers_read_signed_and_from_past_the_entries() {
        let note = notes_with(
            &[
                (1, 9, 1, &(-16i32).to_le_bytes()),
                (2, 9, 2, &[20, 0, 0, 0, 0xd8, 0xff, 0xff, 0xff]),
                (3, 8, 1, &(-2i16).to_le_bytes()),
                (4, 4, 1, &70_000u32.to_le_bytes()),
                (5, 2, 4, b"abc\0"),
            ],
            &[],
        );
        assert_eq!(numbers(&note, 1), Ok(Some([-16])));
        assert_eq!(numbers(&note, 2), Ok(Some([20, -40])));
        assert_eq!(numbers(&note, 3), Ok(Some([-2])));
        assert_eq!(numbers(&note, 4), Ok(Some([70_000])));
        assert_eq!(numbers::<1>(&note, 6), Ok(None), "no such tag");
        assert_eq!(numbers::<1>(&note, 2), Err(Unreadable), "two, not one");
        assert_eq!(numbers::<4>(&note, 5), Err(Unreadable), "text");
        // The pair is the last thing in the notes, and its entry says where it is.
        let cut = &note[..note.len() - 1];
        assert_eq!(numbers::<2>(cut, 2), Err(Unreadable));
        assert_eq!(numbers(cut, 1), Ok(Some([-16])));
        // Cut in the list of entries, a tag that isn't found may have been there.
        assert_eq!(numbers::<1>(&note[..40], 6), Err(Unreadable));
        assert_eq!(numbers::<1>(b"another camera's", 1), Err(Unreadable));
        assert!(has_every_entry(cut) && !has_every_entry(&note[..73]));
        // The pair's offset points at the first entry.
        let mut inside = note.clone();
        inside[14 + 12 + 8] = 14;
        assert_eq!(numbers::<2>(&inside, 2), Err(Unreadable));
        // Neither fits what's asked for.
        assert_eq!((number(&note, 1), pair(&note, 2)), (None, None));
    }

    /// Each sample's maker notes lose their serial number and keep every other entry. Needs
    /// the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn the_sample_maker_notes_lose_their_serial_number() {
        let photos = crate::details::tests::samples();
        assert!(!photos.is_empty());
        for photo in photos {
            let jpg = photo.jpg().map(|jpg| std::fs::read(jpg).unwrap());
            let raf = photo
                .raf()
                .map(|raf| crate::preview::raf_preview(raf).unwrap().jpeg);
            for jpeg in jpg.into_iter().chain(raf) {
                let exif = crate::preview::exif_block(&jpeg).unwrap();
                let exif = exif::Reader::new().read_raw(exif).unwrap();
                let note = super::maker_notes(&exif).unwrap();
                let serial = entries(note)
                    .unwrap()
                    .into_iter()
                    .find(|e| e.tag == SERIAL_NUMBER)
                    .unwrap()
                    .value
                    .to_vec();
                let cleaned = without(note, &[SERIAL_NUMBER]).unwrap();
                let mut expected = listed(note);
                expected.retain(|e| e.0 != SERIAL_NUMBER);
                // Compared without printing, so a failure doesn't show the serial number.
                assert!(listed(&cleaned) == expected, "{photo:?}");
                let serial = serial
                    .trim_ascii_end()
                    .strip_suffix(b"\0")
                    .unwrap_or(&serial);
                assert!(serial.len() > 4 && !holds(&cleaned, serial), "{photo:?}");
            }
        }
    }
}
