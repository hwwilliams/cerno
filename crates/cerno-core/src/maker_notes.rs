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
    match entry(note, tag)? {
        // A short, or a long.
        (3, 1, [a, b, _, _]) => Some(u16::from_le_bytes([a, b]).into()),
        (4, 1, value) => Some(u32::from_le_bytes(value)),
        _ => None,
    }
}

/// Two short numbers kept under one tag of the Fujifilm maker notes.
pub(crate) fn pair(note: &[u8], tag: u16) -> Option<[u16; 2]> {
    match entry(note, tag)? {
        (3, 2, [a, b, c, d]) => Some([u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d])]),
        _ => None,
    }
}

/// What the Fujifilm maker notes hold under `tag`: the type, how many values, and the 4 bytes that
/// follow.
///
/// The notes start with `FUJIFILM` and the offset of their one IFD, little-endian, counted from
/// the start of the notes. The IFD is a count, then 12 bytes for each entry: the tag, the type,
/// how many values, and the values themselves when they fit in 4 bytes.
fn entry(note: &[u8], tag: u16) -> Option<(u16, u32, [u8; 4])> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(note.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(note.get(i..i + 4)?.try_into().ok()?));
    if !note.starts_with(b"FUJIFILM") {
        return None;
    }
    let ifd = usize::try_from(u32_at(8)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|n| {
        let entry = ifd.checked_add(2 + 12 * n)?;
        if u16_at(entry)? != tag {
            return None;
        }
        let value = note.get(entry + 8..entry + 12)?.try_into().ok()?;
        Some((u16_at(entry + 2)?, u32_at(entry + 4)?, value))
    })
}

#[cfg(test)]
pub(crate) mod tests {
    /// Fujifilm maker notes holding these tags, each a short.
    pub(crate) fn maker_notes(tags: &[(u16, u16)]) -> Vec<u8> {
        let tags: Vec<_> = tags.iter().map(|&(tag, value)| (tag, [value])).collect();
        let tags: Vec<_> = tags.iter().map(|(tag, value)| (*tag, &value[..])).collect();
        maker_notes_of(&tags)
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
}
