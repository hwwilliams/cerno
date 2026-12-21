//! When a photo was taken, for sorting a view (D-32). Only the start of each file is read.

use std::fs::File;
use std::io::{self, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use chrono::{DateTime, FixedOffset, Local, NaiveDateTime, TimeDelta, TimeZone, Utc};
use exif::{In, Reader, Tag, Value};

use crate::pairing::Photo;

/// EXIF sits in one segment of at most 64 KB near the start of a JPEG. Reading twice that covers
/// any segment in front of it.
const HEAD: u64 = 128 * 1024;

/// The capture time from the photo's EXIF, as an instant. The JPEG is read first. A photo with
/// only a RAF, or whose JPEG has no EXIF, uses the EXIF in the RAF's built-in preview.
///
/// EXIF gives the camera's local time. With an offset (`OffsetTimeOriginal`) it becomes an exact
/// instant. Without one it is read as this computer's local time.
pub fn capture_time(photo: &Photo) -> Option<DateTime<Utc>> {
    photo
        .jpg()
        .and_then(|p| read_at(p, 0, HEAD).ok())
        .and_then(|head| exif_time(&head))
        .or_else(|| photo.raf().and_then(raf_time))
}

/// The time a view sorts by: the capture time, or the file's modified time when the EXIF has
/// none (D-76). A photo with neither sorts at the start of 1970.
pub fn sort_time(photo: &Photo) -> DateTime<Utc> {
    capture_time(photo)
        .or_else(|| modified(photo))
        .unwrap_or(DateTime::UNIX_EPOCH)
}

fn modified(photo: &Photo) -> Option<DateTime<Utc>> {
    let path = photo.jpg().or(photo.raf())?;
    Some(std::fs::metadata(path).ok()?.modified().ok()?.into())
}

fn read_at(path: &Path, offset: u64, len: u64) -> io::Result<Vec<u8>> {
    let mut f = File::open(path)?;
    f.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    f.take(len).read_to_end(&mut buf)?;
    Ok(buf)
}

/// A RAF starts with `FUJIFILMCCD-RAW`. The offset and length of its built-in JPEG preview sit at
/// bytes 84 and 88, big-endian.
fn raf_time(path: &Path) -> Option<DateTime<Utc>> {
    let head = read_at(path, 0, 92).ok()?;
    if head.len() < 92 || !head.starts_with(b"FUJIFILMCCD-RAW") {
        return None;
    }
    let be = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().unwrap()) as u64;
    exif_time(&read_at(path, be(84), be(88).min(HEAD)).ok()?)
}

fn exif_time(jpeg: &[u8]) -> Option<DateTime<Utc>> {
    let exif = Reader::new()
        .read_from_container(&mut Cursor::new(jpeg))
        .ok()?;
    let ascii = |tag: Tag| match &exif.get_field(tag, In::PRIMARY)?.value {
        Value::Ascii(v) => v
            .first()
            .map(|s| String::from_utf8_lossy(s).trim().to_string()),
        _ => None,
    };
    let mut local =
        NaiveDateTime::parse_from_str(&ascii(Tag::DateTimeOriginal)?, "%Y:%m:%d %H:%M:%S").ok()?;
    if let Some(nanos) = ascii(Tag::SubSecTimeOriginal).and_then(|s| subsec_nanos(&s)) {
        local += TimeDelta::nanoseconds(nanos);
    }
    let instant = match ascii(Tag::OffsetTimeOriginal).and_then(|s| parse_offset(&s)) {
        Some(offset) => offset
            .from_local_datetime(&local)
            .single()?
            .with_timezone(&Utc),
        None => Local
            .from_local_datetime(&local)
            .earliest()?
            .with_timezone(&Utc),
    };
    Some(instant)
}

/// `SubSecTimeOriginal` holds the digits after the decimal point: "93" is 0.93 s.
fn subsec_nanos(digits: &str) -> Option<i64> {
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let nine: String = digits
        .chars()
        .chain(std::iter::repeat('0'))
        .take(9)
        .collect();
    nine.parse().ok()
}

/// `OffsetTimeOriginal` looks like "-04:00".
fn parse_offset(s: &str) -> Option<FixedOffset> {
    let (sign, rest) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => return None,
    };
    let (h, m) = rest.split_once(':')?;
    let secs = h.parse::<i32>().ok()? * 3600 + m.parse::<i32>().ok()? * 60;
    FixedOffset::east_opt(sign * secs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair;
    use exif::Field;
    use exif::experimental::Writer;
    use std::path::PathBuf;

    /// A minimal JPEG holding only an EXIF segment with the given text fields.
    fn jpeg_with(fields: &[(Tag, &str)]) -> Vec<u8> {
        let fields: Vec<Field> = fields
            .iter()
            .map(|(tag, v)| Field {
                tag: *tag,
                ifd_num: In::PRIMARY,
                value: Value::Ascii(vec![v.as_bytes().to_vec()]),
            })
            .collect();
        let mut w = Writer::new();
        for f in &fields {
            w.push_field(f);
        }
        let mut tiff = Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        let tiff = tiff.into_inner();
        let mut jpeg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpeg.extend(((tiff.len() + 8) as u16).to_be_bytes());
        jpeg.extend(b"Exif\0\0");
        jpeg.extend(tiff);
        jpeg.extend([0xFF, 0xD9]);
        jpeg
    }

    /// A RAF header pointing at an embedded JPEG preview.
    fn raf_with(preview: &[u8]) -> Vec<u8> {
        let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        raf.resize(84, 0);
        raf.extend(100u32.to_be_bytes());
        raf.extend((preview.len() as u32).to_be_bytes());
        raf.resize(100, 0);
        raf.extend(preview);
        raf
    }

    fn photo(dir: &Path, files: &[(&str, Vec<u8>)]) -> Photo {
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let mut photos = pair(
            files
                .iter()
                .map(|(n, _)| dir.join(n))
                .collect::<Vec<PathBuf>>(),
        );
        assert_eq!(photos.len(), 1);
        photos.remove(0)
    }

    fn utc(s: &str) -> DateTime<Utc> {
        s.parse().unwrap()
    }

    #[test]
    fn reads_the_time_and_offset_from_a_jpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 13:25:48"),
            (Tag::OffsetTimeOriginal, "-04:00"),
        ]);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(capture_time(&p), Some(utc("2026-12-20T17:25:48Z")));
    }

    #[test]
    fn adds_the_fraction_of_a_second() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 13:25:48"),
            (Tag::SubSecTimeOriginal, "93"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(capture_time(&p), Some(utc("2026-12-20T13:25:48.93Z")));
    }

    #[test]
    fn a_time_with_no_offset_is_read_as_local_time() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(&[(Tag::DateTimeOriginal, "2026:06:01 12:00:00")]);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        let local =
            NaiveDateTime::parse_from_str("2026-06-01 12:00:00", "%Y-%m-%d %H:%M:%S").unwrap();
        let expected = Local
            .from_local_datetime(&local)
            .earliest()
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(capture_time(&p), Some(expected));
    }

    #[test]
    fn a_raf_on_its_own_uses_its_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:21 01:40:56"),
            (Tag::OffsetTimeOriginal, "-04:00"),
        ]);
        let p = photo(tmp.path(), &[("a.raf", raf_with(&preview))]);
        assert_eq!(capture_time(&p), Some(utc("2026-12-21T05:40:56Z")));
    }

    #[test]
    fn a_jpeg_without_exif_falls_back_to_the_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:21 01:40:56"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let p = photo(
            tmp.path(),
            &[
                ("a.jpg", vec![0xFF, 0xD8, 0xFF, 0xD9]),
                ("a.raf", raf_with(&preview)),
            ],
        );
        assert_eq!(capture_time(&p), Some(utc("2026-12-21T01:40:56Z")));
    }

    #[test]
    fn without_exif_the_modified_time_is_used() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        let when = utc("2025-03-04T05:06:07Z");
        File::options()
            .write(true)
            .open(p.jpg().unwrap())
            .unwrap()
            .set_modified(when.into())
            .unwrap();
        assert_eq!(capture_time(&p), None);
        assert_eq!(sort_time(&p), when);
    }

    #[test]
    fn broken_files_give_no_time_and_do_not_panic() {
        let tmp = tempfile::tempdir().unwrap();
        let mut raf = raf_with(b"garbage");
        raf[84..88].copy_from_slice(&u32::MAX.to_be_bytes());
        let p = photo(
            tmp.path(),
            &[("a.jpg", vec![0xFF, 0xD8, 0xFF]), ("a.raf", raf)],
        );
        assert_eq!(capture_time(&p), None);
    }

    #[test]
    fn parses_offsets_and_fractions() {
        assert_eq!(
            parse_offset("+05:30"),
            FixedOffset::east_opt(5 * 3600 + 30 * 60)
        );
        assert_eq!(parse_offset("-04:00"), FixedOffset::east_opt(-4 * 3600));
        assert_eq!(parse_offset("04:00"), None);
        assert_eq!(subsec_nanos("93"), Some(930_000_000));
        assert_eq!(subsec_nanos("5"), Some(500_000_000));
        assert_eq!(subsec_nanos(""), None);
        assert_eq!(subsec_nanos("9a"), None);
    }

    /// Reads the owner's sample files, which git doesn't hold. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn reads_the_sample_files() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos");
        let photos = crate::scan_folder(&dir).unwrap();
        let first = photos
            .iter()
            .find(|p| p.base() == "2026-12-20_0001")
            .unwrap();
        assert_eq!(capture_time(first), Some(utc("2026-12-20T17:25:48.93Z")));
        // The RAF's preview carries the same time as the JPEG.
        let raf = first.raf().unwrap();
        assert_eq!(raf_time(raf), Some(utc("2026-12-20T17:25:48.93Z")));
        assert!(photos.iter().all(|p| capture_time(p).is_some()));
    }
}
