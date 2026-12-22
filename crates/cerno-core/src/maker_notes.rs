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
///
/// The notes start with `FUJIFILM` and the offset of their one IFD, little-endian, counted from
/// the start of the notes. The IFD is a count, then 12 bytes for each entry: the tag, the type,
/// how many values, and the value itself when it fits in 4 bytes. Only single numbers are read.
pub(crate) fn number(note: &[u8], tag: u16) -> Option<u32> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(note.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(note.get(i..i + 4)?.try_into().ok()?));
    if !note.starts_with(b"FUJIFILM") {
        return None;
    }
    let ifd = usize::try_from(u32_at(8)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).find_map(|n| {
        let entry = ifd.checked_add(2 + 12 * n)?;
        if u16_at(entry)? != tag || u32_at(entry + 4)? != 1 {
            return None;
        }
        match u16_at(entry + 2)? {
            // A short, or a long.
            3 => u16_at(entry + 8).map(u32::from),
            4 => u32_at(entry + 8),
            _ => None,
        }
    })
}

#[cfg(test)]
pub(crate) mod tests {
    /// Fujifilm maker notes holding these tags, each a short.
    pub(crate) fn maker_notes(tags: &[(u16, u16)]) -> Vec<u8> {
        let mut note = b"FUJIFILM".to_vec();
        note.extend(12u32.to_le_bytes());
        note.extend((tags.len() as u16).to_le_bytes());
        for &(tag, value) in tags {
            note.extend(tag.to_le_bytes());
            note.extend(3u16.to_le_bytes());
            note.extend(1u32.to_le_bytes());
            note.extend(value.to_le_bytes());
            note.extend([0, 0]);
        }
        note
    }
}
