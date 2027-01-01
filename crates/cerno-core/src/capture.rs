//! When a photo was taken, for sorting a view (D-32). Only the start of each file is read.

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use exif::{Exif, In, Reader, Tag, Value};
use jiff::civil::DateTime;
use jiff::tz::{Offset, TimeZone};
use jiff::{SignedDuration, Timestamp};

use crate::pairing::Photo;
use crate::{file, zone};

/// The capture time from the photo's EXIF, as an instant. The JPEG is read first. A photo with
/// only a RAF, or whose JPEG has no EXIF, uses the EXIF in the RAF's built-in preview.
///
/// EXIF gives the camera's local time. With an offset (`OffsetTimeOriginal`) it becomes an exact
/// instant. Without one it is read as this computer's local time.
pub fn capture_time(photo: &Photo) -> Option<Timestamp> {
    read_capture_time(photo).0
}

type ReadExif = fn(&Path) -> io::Result<Option<Exif>>;

/// The capture time, and whether one of the files it's read from can't be read for lack of permission.
fn read_capture_time(photo: &Photo) -> (Option<Timestamp>, bool) {
    let mut refused = false;
    let mut time = |file: Option<&Path>, read_exif: ReadExif| match read_exif(file?) {
        Ok(exif) => exif_time(&exif?),
        Err(e) => {
            refused |= file::refused(&e);
            None
        }
    };
    let taken = time(photo.jpg(), jpeg_exif).or_else(|| time(photo.raf(), raf_exif));
    (taken, refused)
}

/// The time a view sorts by: the capture time, or the file's modified time when the EXIF has
/// none (D-76). A photo with neither sorts at the start of 1970.
pub fn sort_time(photo: &Photo) -> Timestamp {
    read_sort_time(photo).0
}

/// What `sort_time` gives, and whether a file of the photo's can't be read for lack of permission, so
/// that another time may come of it once it can.
pub(crate) fn read_sort_time(photo: &Photo) -> (Timestamp, bool) {
    #[cfg(test)]
    photo.images().for_each(crate::links::test_drives::wait);
    let (taken, refused) = read_capture_time(photo);
    let time = taken.or_else(|| modified(photo));
    (time.unwrap_or(Timestamp::UNIX_EPOCH), refused)
}

/// The JPEG's modified time, or the RAF's when the JPEG has none or can't be read. Or the
/// view-only file's.
pub(crate) fn modified(photo: &Photo) -> Option<Timestamp> {
    photo
        .jpg()
        .into_iter()
        .chain(photo.raf())
        .chain(photo.view_only_file())
        .find_map(|p| std::fs::metadata(p).ok()?.modified().ok())
        .and_then(|time| Timestamp::try_from(time).ok())
}

/// The EXIF of the JPEG at `path`. None when it has none Cerno can read, and an error when the
/// file itself can't be read.
pub(crate) fn jpeg_exif(path: &Path) -> io::Result<Option<Exif>> {
    parse(exif_segment(&mut BufReader::new(File::open(path)?)))
}

/// The EXIF in the RAF's built-in JPEG preview, as `jpeg_exif` gives it.
pub(crate) fn raf_exif(path: &Path) -> io::Result<Option<Exif>> {
    parse(raf_exif_segment(&mut BufReader::new(File::open(path)?)))
}

/// Whether the photo's JPEG or its RAF's preview has an EXIF block that won't read. Such a file gives
/// no details, as one without EXIF does.
pub(crate) fn has_damaged_exif(photo: &Photo) -> bool {
    type Segment = fn(&mut BufReader<File>) -> io::Result<Option<Vec<u8>>>;
    let files = [
        (photo.jpg(), exif_segment as Segment),
        (photo.raf(), raf_exif_segment),
    ];
    files.into_iter().any(|(file, segment)| {
        let tiff = file.and_then(|file| {
            let read = segment(&mut BufReader::new(File::open(file).ok()?));
            read.ok().flatten()
        });
        tiff.is_some_and(|tiff| Reader::new().read_raw(tiff).is_err())
    })
}

/// Parses an EXIF block. A file that ends too soon has none.
fn parse(segment: io::Result<Option<Vec<u8>>>) -> io::Result<Option<Exif>> {
    match segment {
        Ok(tiff) => Ok(tiff.and_then(|tiff| Reader::new().read_raw(tiff).ok())),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(None),
        Err(e) => Err(e),
    }
}

/// A RAF starts with `FUJIFILMCCD-RAW`. The offset of its built-in JPEG preview sits at byte 84,
/// big-endian.
fn raf_exif_segment(r: &mut BufReader<File>) -> io::Result<Option<Vec<u8>>> {
    let mut head = [0u8; 88];
    r.read_exact(&mut head)?;
    if !head.starts_with(b"FUJIFILMCCD-RAW") {
        return Ok(None);
    }
    let offset = u32::from_be_bytes(head[84..88].try_into().unwrap());
    r.seek(SeekFrom::Start(offset.into()))?;
    exif_segment(r)
}

/// Walks a JPEG's segments to its EXIF, skipping the others unread. It stops where the image
/// data starts, so only the headers at the front of the file are read.
fn exif_segment(r: &mut BufReader<File>) -> io::Result<Option<Vec<u8>>> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b)?;
    if b != [0xFF, 0xD8] {
        return Ok(None);
    }
    loop {
        r.read_exact(&mut b[..1])?;
        if b[0] != 0xFF {
            return Ok(None);
        }
        // A marker may follow any number of 0xFF fill bytes.
        while b[0] == 0xFF {
            r.read_exact(&mut b[..1])?;
        }
        let marker = b[0];
        match marker {
            // Start of scan, where the image data follows, or the end of the image. EXIF never comes
            // after either.
            0xDA | 0xD9 => return Ok(None),
            // Markers that stand alone, with no length or contents.
            0x01 | 0xD0..=0xD8 => continue,
            _ => {}
        }
        r.read_exact(&mut b)?;
        let Some(len) = u16::from_be_bytes(b).checked_sub(2) else {
            return Ok(None);
        };
        if marker == 0xE1 {
            let mut seg = Vec::with_capacity(len.into());
            r.by_ref().take(len.into()).read_to_end(&mut seg)?;
            if let Some(tiff) = seg.strip_prefix(b"Exif\0\0") {
                return Ok(Some(tiff.to_vec()));
            }
        } else {
            r.seek_relative(len.into())?;
        }
    }
}

/// The text in an EXIF field, without the spaces around it. None when it's empty.
pub(crate) fn text(exif: &Exif, tag: Tag) -> Option<String> {
    let Value::Ascii(parts) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let text = String::from_utf8_lossy(parts.first()?).trim().to_string();
    (!text.is_empty()).then_some(text)
}

/// When the photo was taken, by the camera's own clock, to the second.
pub(crate) fn camera_time(exif: &Exif) -> Option<DateTime> {
    DateTime::strptime("%Y:%m:%d %H:%M:%S", text(exif, Tag::DateTimeOriginal)?).ok()
}

fn exif_time(exif: &Exif) -> Option<Timestamp> {
    let mut local = camera_time(exif)?;
    if let Some(nanos) = text(exif, Tag::SubSecTimeOriginal).and_then(|s| subsec_nanos(&s)) {
        local = local
            .checked_add(SignedDuration::from_nanos(nanos))
            .unwrap_or(local);
    }
    Some(
        match text(exif, Tag::OffsetTimeOriginal).and_then(|s| parse_offset(&s)) {
            Some(offset) => in_zone(&TimeZone::fixed(offset), local),
            None => in_zone(&zone::local(), local),
        },
    )
}

/// The instant a wall-clock time in `zone` names. A time repeated when clocks go back is read as
/// the first one. A time skipped when clocks go forward, which a camera left on the old time can
/// still write, is read with the offset in force before the change. jiff calls that rule
/// "compatible".
fn in_zone(zone: &TimeZone, local: DateTime) -> Timestamp {
    // Only a time within a day of jiff's limits, the years -9999 and 9999, has no instant. It
    // sorts at that end.
    let limit = if local.year() < 0 {
        Timestamp::MIN
    } else {
        Timestamp::MAX
    };
    zone.to_timestamp(local).unwrap_or(limit)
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

/// `OffsetTimeOriginal` is always "+HH:MM" or "-HH:MM". Anything else counts as no offset.
fn parse_offset(s: &str) -> Option<Offset> {
    let b = s.as_bytes();
    if b.len() != 6 || b[3] != b':' {
        return None;
    }
    let sign = match b[0] {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let two = |d: &[u8]| -> Option<i32> {
        d.iter()
            .all(u8::is_ascii_digit)
            .then(|| i32::from(d[0] - b'0') * 10 + i32::from(d[1] - b'0'))
    };
    let (h, m) = (two(&b[1..3])?, two(&b[4..6])?);
    if h > 23 || m > 59 {
        return None;
    }
    Offset::from_seconds(sign * (h * 3600 + m * 60)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pair;
    use std::path::PathBuf;

    /// A minimal JPEG holding only an EXIF segment with the given text fields.
    fn jpeg_with(fields: &[(Tag, &str)]) -> Vec<u8> {
        let ascii = |&(tag, text): &(Tag, &str)| (tag, Value::Ascii(vec![text.into()]));
        let fields: Vec<_> = fields.iter().map(ascii).collect();
        crate::preview::tests::jpeg_with(&[0xFF, 0xD8, 0xFF, 0xD9], &fields)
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

    fn utc(s: &str) -> Timestamp {
        s.parse().unwrap()
    }

    fn naive(s: &str) -> DateTime {
        DateTime::strptime("%Y-%m-%d %H:%M:%S", s).unwrap()
    }

    fn zone(name: &str) -> TimeZone {
        TimeZone::get(name).unwrap()
    }

    fn set_modified(path: &Path, when: Timestamp) {
        File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(when.try_into().unwrap())
            .unwrap();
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
        let expected = in_zone(&zone::local(), naive("2026-06-01 12:00:00"));
        assert_eq!(capture_time(&p), Some(expected));
    }

    /// Takes the zones from the system's database, so the result doesn't depend on this computer's
    /// own zone.
    #[test]
    fn local_times_follow_the_zone_and_its_clock_changes() {
        let ny = zone("America/New_York");
        assert_eq!(
            in_zone(&ny, naive("2026-06-01 12:00:00")),
            utc("2026-06-01T16:00:00Z")
        );
        assert_eq!(
            in_zone(&ny, naive("2026-01-01 12:00:00")),
            utc("2026-01-01T17:00:00Z")
        );
        // Clocks went forward at 02:00 on 8 March, so 02:30 never happened there.
        assert_eq!(
            in_zone(&ny, naive("2026-03-08 02:30:00")),
            utc("2026-03-08T07:30:00Z")
        );
        // Clocks went back at 02:00 on 1 November, so 01:30 happened twice.
        assert_eq!(
            in_zone(&ny, naive("2026-11-01 01:30:00")),
            utc("2026-11-01T05:30:00Z")
        );
    }

    /// East of UTC, the offset before the change has to come from a local time, not a UTC one.
    #[test]
    fn a_skipped_time_east_of_utc_uses_the_offset_before_the_change() {
        // Berlin went from +01:00 to +02:00 at 02:00 on 29 March.
        let berlin = zone("Europe/Berlin");
        assert_eq!(
            in_zone(&berlin, naive("2026-03-29 02:30:00")),
            utc("2026-03-29T01:30:00Z")
        );
        // Samoa skipped all of 30 December 2011, going from -10:00 to +14:00.
        let samoa = zone("Pacific/Apia");
        assert_eq!(
            in_zone(&samoa, naive("2011-12-30 12:00:00")),
            utc("2011-12-30T22:00:00Z")
        );
    }

    #[test]
    fn finds_exif_behind_large_segments() {
        let tmp = tempfile::tempdir().unwrap();
        let exif = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 13:25:48"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        // Two full 64 KB segments, such as an ICC profile, then the EXIF: more than 128 KB in.
        let mut jpeg = vec![0xFF, 0xD8];
        for _ in 0..2 {
            jpeg.extend([0xFF, 0xE2, 0xFF, 0xFF]);
            jpeg.extend(vec![0u8; 0xFFFF - 2]);
        }
        jpeg.extend(&exif[2..]);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(capture_time(&p), Some(utc("2026-12-20T13:25:48Z")));
    }

    #[test]
    fn finds_exif_behind_a_marker_that_stands_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let exif = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 13:25:48"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let jpeg = [&exif[..2], &[0xFF, 0x01, 0xFF, 0xD0], &exif[2..]].concat();
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(capture_time(&p), Some(utc("2026-12-20T13:25:48Z")));
    }

    #[test]
    fn the_jpeg_time_wins_over_the_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 10:00:00"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let preview = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 11:00:00"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let p = photo(
            tmp.path(),
            &[("a.jpg", jpeg), ("a.raf", raf_with(&preview))],
        );
        assert_eq!(capture_time(&p), Some(utc("2026-12-20T10:00:00Z")));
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
        for (name, bytes) in [("a.jpg", &b"not a jpeg"[..]), ("a.gif", b"GIF89a")] {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &[(name, bytes.to_vec())]);
            let when = utc("2025-03-04T05:06:07Z");
            set_modified(p.key().unwrap(), when);
            assert_eq!(capture_time(&p), None, "{name}");
            assert_eq!(sort_time(&p), when, "{name}");
        }
    }

    #[test]
    fn sorts_by_the_capture_time_over_the_modified_time() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(&[
            (Tag::DateTimeOriginal, "2026:12:20 13:25:48"),
            (Tag::OffsetTimeOriginal, "+00:00"),
        ]);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        set_modified(p.jpg().unwrap(), utc("2025-03-04T05:06:07Z"));
        assert_eq!(sort_time(&p), utc("2026-12-20T13:25:48Z"));
    }

    #[test]
    fn a_raf_without_exif_uses_its_modified_time() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.raf", b"not a raf".to_vec())]);
        let when = utc("2025-03-04T05:06:07Z");
        set_modified(p.raf().unwrap(), when);
        assert_eq!(sort_time(&p), when);
    }

    #[test]
    fn a_missing_jpeg_falls_back_to_the_raf_modified_time() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[("a.jpg", Vec::new()), ("a.raf", b"not a raf".to_vec())],
        );
        let when = utc("2025-03-04T05:06:07Z");
        set_modified(p.raf().unwrap(), when);
        std::fs::remove_file(p.jpg().unwrap()).unwrap();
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
            Offset::from_seconds(5 * 3600 + 30 * 60).ok()
        );
        assert_eq!(parse_offset("-04:00"), Offset::from_seconds(-4 * 3600).ok());
        assert_eq!(parse_offset("04:00"), None);
        for bad in [
            "+999999:00",
            "+01:-30",
            "--04:00",
            "+00:90",
            "+24:00",
            "Z",
            "+0400",
        ] {
            assert_eq!(parse_offset(bad), None, "{bad}");
        }
        assert_eq!(subsec_nanos("93"), Some(930_000_000));
        assert_eq!(subsec_nanos("5"), Some(500_000_000));
        assert_eq!(subsec_nanos(""), None);
        assert_eq!(subsec_nanos("9a"), None);
    }

    /// Reads the owner's sample files, which git doesn't hold. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn reads_the_sample_files() {
        let photos = crate::details::tests::samples();
        let first = photos
            .iter()
            .find(|p| p.base() == "2026-12-20_0001")
            .unwrap();
        assert_eq!(capture_time(first), Some(utc("2026-12-20T17:25:48.93Z")));
        // The RAF's preview carries the same time as the JPEG.
        let raf = crate::pair([first.raf().unwrap().to_path_buf()]).remove(0);
        assert_eq!(capture_time(&raf), Some(utc("2026-12-20T17:25:48.93Z")));
        assert!(photos.iter().all(|p| capture_time(p).is_some()));
    }
}
