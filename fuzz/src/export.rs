//! The export test: exports a damaged JPEG or RAF with choices taken from the input, then reads the
//! file back with Cerno's EXIF reader and with rexif, which Cerno doesn't use (#230). An error is
//! fine, since a damaged file should give one. A panic, a hang, a file that won't decode, or a tag
//! that the choices remove still in the file is a bug.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::sync::LazyLock;

use cerno_core::export::{Export, Exported, IfTaken, export_photo};
use cerno_core::settings::Metadata;
use cerno_core::{MetadataChoices, Photo};
use exif::{Context, In, Reader, Tag, Value};
use turbojpeg::PixelFormat;

use crate::{photo, private_jpeg, private_raf, scratch};

/// The artist name and copyright line that the choices may set. Each differs from the camera's
/// in the seeds, so the check can tell them apart.
const ARTIST: &str = "Export Test Artist";
const COPYRIGHT: &str = "Export Test Copyright";

/// The intact files that a damaged one is paired with.
static JPEG: LazyLock<Vec<u8>> = LazyLock::new(|| private_jpeg(48, 32, true));
static RAF: LazyLock<Vec<u8>> = LazyLock::new(private_raf);

/// The choices an input makes, from its first `Choices::LEN` bytes.
#[derive(Clone, Debug, Default)]
pub struct Choices {
    /// What to leave out of the file.
    pub remove: BTreeSet<Metadata>,
    /// Whether the damaged file is a RAF. It's a JPEG otherwise.
    pub damaged_raf: bool,
    pub artist: bool,
    pub copyright: bool,
    /// Whether a pair starts from its RAF.
    pub from_raf: bool,
    pub sharpen: bool,
    /// The long side, as a step of 2 px from 1 px, so at most 511 px. A big export would spend
    /// the run on developing raws.
    pub long: u8,
    pub quality: u8,
    /// The size limit, in steps of 64 bytes from 64, when there is one.
    pub limit: Option<u8>,
}

impl Choices {
    /// How many bytes the choices take at the start of an input.
    pub const LEN: usize = 5;

    /// The choices at the start of `data`, and the damaged file after them. None for an input too
    /// short to hold them.
    pub fn read(data: &[u8]) -> Option<(Choices, &[u8])> {
        let (&[what, flags, long, quality, limit], file) = data.split_first_chunk()?;
        let bit = |byte: u8, n: u8| byte & (1 << n) != 0;
        let remove = (Metadata::ALL.into_iter().zip(0..))
            .filter(|&(_, n)| bit(what, n))
            .map(|(m, _)| m)
            .collect();
        let choices = Choices {
            remove,
            damaged_raf: bit(what, 7),
            artist: bit(flags, 0),
            copyright: bit(flags, 1),
            from_raf: bit(flags, 2),
            sharpen: bit(flags, 3),
            long,
            quality,
            limit: bit(flags, 4).then_some(limit),
        };
        Some((choices, file))
    }

    /// The bytes that `read` reads these choices from.
    pub fn bytes(&self) -> [u8; Choices::LEN] {
        let what = (Metadata::ALL.into_iter().zip(0..))
            .filter(|(m, _)| self.remove.contains(m))
            .fold(u8::from(self.damaged_raf) << 7, |byte, (_, n)| {
                byte | 1 << n
            });
        let flags = [
            self.artist,
            self.copyright,
            self.from_raf,
            self.sharpen,
            self.limit.is_some(),
        ];
        let flags = (flags.into_iter().zip(0..)).fold(0, |byte, (on, n)| byte | u8::from(on) << n);
        [
            what,
            flags,
            self.long,
            self.quality,
            self.limit.unwrap_or(0),
        ]
    }

    fn export(&self) -> Export {
        Export {
            long: Some(1 + 2 * u32::from(self.long)),
            quality: self.quality,
            most_bytes: self.limit.map(|n| 64 * (u64::from(n) + 1)),
            from_raf: self.from_raf,
            sharpen: self.sharpen,
        }
    }

    fn metadata(&self) -> MetadataChoices {
        let text = |on: bool, text: &str| if on { text.to_owned() } else { String::new() };
        MetadataChoices {
            remove: self.remove.clone(),
            artist: text(self.artist, ARTIST),
            copyright: text(self.copyright, COPYRIGHT),
        }
    }
}

/// The seeds for the export test, as a name, the choices' bytes and the file. Each file carries
/// everything an export can remove.
pub fn seeds() -> Vec<(&'static str, [u8; Choices::LEN], Vec<u8>)> {
    let all: BTreeSet<Metadata> = Metadata::ALL.into();
    let gps: BTreeSet<Metadata> = [Metadata::Gps].into();
    let jpeg = || private_jpeg(48, 32, true);
    let seeds = [
        // Full size, with only the GPS location removed, as Settings has it at first.
        (
            "jpeg-gps.bin",
            Choices {
                remove: gps.clone(),
                long: 255,
                quality: 90,
                ..Choices::default()
            },
            jpeg(),
        ),
        // Everything removed, with the artist and copyright set, resized and under a limit.
        (
            "jpeg-all.bin",
            Choices {
                remove: all.clone(),
                artist: true,
                copyright: true,
                long: 12,
                quality: 100,
                limit: Some(40),
                ..Choices::default()
            },
            jpeg(),
        ),
        // Nothing removed. A small export comes from the RAF's preview.
        (
            "raf-preview.bin",
            Choices {
                damaged_raf: true,
                from_raf: true,
                long: 8,
                quality: 80,
                ..Choices::default()
            },
            private_raf(),
        ),
        // An export bigger than the preview develops the raw.
        (
            "raf-raw.bin",
            Choices {
                remove: gps,
                damaged_raf: true,
                from_raf: true,
                sharpen: true,
                copyright: true,
                long: 40,
                quality: 70,
                ..Choices::default()
            },
            private_raf(),
        ),
    ];
    seeds
        .into_iter()
        .map(|(name, choices, file)| (name, choices.bytes(), file))
        .collect()
}

/// Exports the damaged file in `data` alone, then paired with an intact file, and checks each file
/// exported. Gives how many were exported.
pub fn check(data: &[u8]) -> usize {
    let Some((choices, file)) = Choices::read(data) else {
        return 0;
    };
    let (kind, name, other, intact) = match choices.damaged_raf {
        true => ("raf", "x.RAF", "x.JPG", &*JPEG),
        false => ("jpeg", "x.JPG", "x.RAF", &*RAF),
    };
    let alone = photo(&format!("export-{kind}-alone"), &[(name, file)]);
    let pair = photo(
        &format!("export-{kind}-pair"),
        &[(name, file), (other, intact)],
    );
    [alone, pair]
        .iter()
        .filter(|photo| export_and_check(photo, &choices))
        .count()
}

/// Exports `photo` as `choices` say and checks the file. Gives whether it was exported.
fn export_and_check(photo: &Photo, choices: &Choices) -> bool {
    let out = scratch().join("export-out");
    std::fs::create_dir_all(&out).expect("the output folder can be made");
    let to = out.join("x.jpg");
    let metadata = choices.metadata();
    let Ok(exported) = export_photo(photo, &choices.export(), &metadata, &to, IfTaken::Replace)
    else {
        return false;
    };
    let file = std::fs::read(&to).expect("the exported file reads");
    check_file(&file, &exported, &metadata);
    true
}

/// Checks an exported file: it decodes at the size `exported` gives, it holds only Cerno's blocks,
/// and both EXIF readers find the size, orientation 1 and the credits, and none of the tags that
/// `metadata` removes.
pub fn check_file(file: &[u8], exported: &Exported, metadata: &MetadataChoices) {
    let image = turbojpeg::decompress(file, PixelFormat::RGB).expect("the export decodes");
    let size = (image.width as u32, image.height as u32);
    assert_eq!(
        size,
        (exported.width, exported.height),
        "the export is the size Cerno says"
    );
    check_blocks(file, metadata);
    for tags in [Tags::kamadak(file), Tags::rexif(file)] {
        tags.check(size, metadata);
    }
}

/// Checks that the file's blocks before its picture are only those Cerno writes: the JFIF block,
/// one EXIF block, and one XMP block when the credits are set. So nothing of the photo's own
/// blocks, such as its FlashPix preview, is copied.
fn check_blocks(file: &[u8], metadata: &MetadataChoices) {
    let mut app = Vec::new();
    let mut at = 2;
    // Up to the start of the scan. Every block before it has a length.
    while let Some(&[0xFF, marker, high, low]) = file.get(at..at + 4) {
        if marker == 0xDA {
            break;
        }
        let len = usize::from(u16::from_be_bytes([high, low]));
        if (0xE0..=0xEF).contains(&marker) {
            let body = file.get(at + 4..at + 2 + len).expect("the block is whole");
            let name = body
                .iter()
                .position(|&b| b == 0)
                .map_or(body, |end| &body[..end]);
            app.push((marker, String::from_utf8_lossy(name).into_owned()));
        }
        at += 2 + len;
    }
    let mut expected = vec![(0xE0, "JFIF".to_owned()), (0xE1, "Exif".to_owned())];
    if !metadata.artist.is_empty() || !metadata.copyright.is_empty() {
        expected.push((0xE1, "http://ns.adobe.com/xap/1.0/".to_owned()));
    }
    assert_eq!(app, expected, "the export holds only Cerno's blocks");
}

/// Which IFD of the EXIF a tag is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ifd {
    Main,
    Exif,
    Gps,
    /// The thumbnail's IFD, or one that holds no tags Cerno writes.
    Other,
}

/// What an EXIF reader found in an exported file.
#[derive(Debug)]
struct Tags {
    /// Which reader it was.
    reader: &'static str,
    /// Each tag, with the IFD it's in.
    tags: Vec<(Ifd, u16)>,
    /// The maker notes' bytes.
    maker_notes: Option<Vec<u8>>,
    orientation: Option<u32>,
    width: Option<u32>,
    height: Option<u32>,
    artist: Option<String>,
    copyright: Option<String>,
}

impl Tags {
    /// The tags as Cerno's own EXIF reader, kamadak-exif, reads them.
    fn kamadak(file: &[u8]) -> Tags {
        let exif = (Reader::new().read_from_container(&mut Cursor::new(file)))
            .expect("Cerno's reader reads the export's EXIF");
        let mut tags = Tags::new("kamadak-exif");
        for field in exif.fields() {
            let ifd = match (field.ifd_num, field.tag.context()) {
                (In::PRIMARY, Context::Tiff) => Ifd::Main,
                (In::PRIMARY, Context::Exif) => Ifd::Exif,
                (In::PRIMARY, Context::Gps) => Ifd::Gps,
                _ => Ifd::Other,
            };
            tags.tags.push((ifd, field.tag.number()));
            let text = || match &field.value {
                Value::Ascii(parts) => parts.first().map(|t| String::from_utf8_lossy(t).into()),
                _ => None,
            };
            match field.tag {
                Tag::Orientation => tags.orientation = field.value.get_uint(0),
                Tag::PixelXDimension => tags.width = field.value.get_uint(0),
                Tag::PixelYDimension => tags.height = field.value.get_uint(0),
                Tag::Artist => tags.artist = text(),
                Tag::Copyright => tags.copyright = text(),
                Tag::MakerNote => match &field.value {
                    Value::Undefined(note, _) => tags.maker_notes = Some(note.clone()),
                    _ => panic!("the maker notes are bytes"),
                },
                _ => {}
            }
        }
        tags
    }

    /// The tags as rexif, a second reader, reads them.
    fn rexif(file: &[u8]) -> Tags {
        let exif = (rexif::parse_buffer_quiet(file).0).expect("rexif reads the export's EXIF");
        let mut tags = Tags::new("rexif");
        for entry in exif.entries {
            let ifd = match entry.kind {
                rexif::IfdKind::Ifd0 => Ifd::Main,
                rexif::IfdKind::Exif => Ifd::Exif,
                rexif::IfdKind::Gps => Ifd::Gps,
                _ => Ifd::Other,
            };
            let code = entry.ifd.tag;
            tags.tags.push((ifd, code));
            let number = || entry.value.to_i64(0).and_then(|n| u32::try_from(n).ok());
            let text = || match &entry.value {
                rexif::TagValue::Ascii(text) => Some(text.clone()),
                _ => None,
            };
            match (ifd, code) {
                (Ifd::Main, 0x0112) => tags.orientation = number(),
                (Ifd::Exif, 0xA002) => tags.width = number(),
                (Ifd::Exif, 0xA003) => tags.height = number(),
                (Ifd::Main, 0x013B) => tags.artist = text(),
                (Ifd::Main, 0x8298) => tags.copyright = text(),
                (Ifd::Exif, 0x927C) => tags.maker_notes = Some(entry.ifd.data.clone()),
                _ => {}
            }
        }
        tags
    }

    fn new(reader: &'static str) -> Tags {
        Tags {
            reader,
            tags: Vec::new(),
            maker_notes: None,
            orientation: None,
            width: None,
            height: None,
            artist: None,
            copyright: None,
        }
    }

    /// Checks the tags against the picture's size and the choices.
    fn check(&self, (width, height): (u32, u32), metadata: &MetadataChoices) {
        let reader = self.reader;
        assert_eq!(self.orientation, Some(1), "{reader}: the export is upright");
        assert_eq!(
            (self.width, self.height),
            (Some(width), Some(height)),
            "{reader}: the EXIF gives the picture's size"
        );
        for (credit, set) in [
            (&self.artist, &metadata.artist),
            (&self.copyright, &metadata.copyright),
        ] {
            if !set.is_empty() {
                assert_eq!(
                    credit.as_ref(),
                    Some(set),
                    "{reader}: the export has the credits set"
                );
            }
        }
        assert!(
            !self.tags.iter().any(|&(ifd, _)| ifd == Ifd::Other),
            "{reader}: the export has only the main, EXIF and GPS IFDs: {:?}",
            self.tags
        );
        for kind in &metadata.remove {
            let (exif, notes) = removed(*kind);
            for &(ifd, code) in &self.tags {
                let gps = *kind == Metadata::Gps && (ifd == Ifd::Gps || code == GPS_POINTER);
                assert!(
                    !gps && !exif.contains(&code),
                    "{reader}: the export keeps tag {code:#06x} of {kind:?}, which is removed"
                );
            }
            let kept = self.note_tags();
            if let Some(tag) = kept.iter().find(|tag| notes.contains(tag)) {
                panic!(
                    "{reader}: the maker notes keep tag {tag:#06x} of {kind:?}, which is removed"
                );
            }
        }
        assert!(
            !self.note_tags().contains(&FACE_NAMES),
            "{reader}: the maker notes keep the names of faces"
        );
    }

    /// The tags in the maker notes. Cerno copies only Fujifilm's notes, and rebuilds them, so they
    /// always read whole.
    fn note_tags(&self) -> Vec<u16> {
        let Some(note) = &self.maker_notes else {
            return Vec::new();
        };
        let reader = self.reader;
        assert!(
            note.starts_with(b"FUJIFILM"),
            "{reader}: the maker notes are Fujifilm's"
        );
        let u16_at = |i: usize| {
            let bytes = note.get(i..i + 2).expect("the maker notes read whole");
            u16::from_le_bytes([bytes[0], bytes[1]])
        };
        let ifd = note.get(8..12).expect("the maker notes give their IFD");
        let ifd = u32::from_le_bytes(ifd.try_into().expect("four bytes")) as usize;
        (0..usize::from(u16_at(ifd)))
            .map(|n| u16_at(ifd + 2 + 12 * n))
            .collect()
    }
}

/// The tag of the main IFD that points at the GPS IFD.
const GPS_POINTER: u16 = 0x8825;

/// The tag in the Fujifilm maker notes that holds the names and birthdays of faces, which an export
/// never copies (D-136).
const FACE_NAMES: u16 = 0x4282;

/// The EXIF tags and the Fujifilm maker notes' tags that a choice removes (D-12, D-136). The GPS
/// location is every tag of the GPS IFD, which `Tags::check` looks for by its IFD.
fn removed(kind: Metadata) -> (&'static [u16], &'static [u16]) {
    match kind {
        Metadata::Gps => (&[], &[]),
        Metadata::SerialNumbers => (&[0xA431, 0xA435], &[0x0010]),
        Metadata::Camera => (&[0x010F, 0x0110, 0x0131], &[0x1447, 0x1448]),
        Metadata::Lens => (
            &[0xA432, 0xA433, 0xA434, 0x9205, 0x920A, 0xA405],
            &[0x1404, 0x1405, 0x1406, 0x1407],
        ),
        Metadata::Exposure => (
            &[
                0x829A, 0x829D, 0x9201, 0x9202, 0x9203, 0x9204, 0x8822, 0xA402, 0x9207, 0x8827,
                0x8830, 0x8831, 0x8832, 0x8833, 0x8834, 0x8835,
            ],
            &[],
        ),
        // With the GPS date and time, in the GPS IFD. No other IFD uses these two numbers.
        Metadata::CaptureTime => (
            &[
                0x0132, 0x9003, 0x9004, 0x9010, 0x9011, 0x9012, 0x9290, 0x9291, 0x9292, 0x001D,
                0x0007,
            ],
            &[],
        ),
        Metadata::MakerNotes => (&[0x927C], &[]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choices_read_back() {
        let choices = Choices {
            remove: [Metadata::Gps, Metadata::MakerNotes].into(),
            damaged_raf: true,
            copyright: true,
            sharpen: true,
            long: 7,
            quality: 3,
            limit: Some(9),
            ..Choices::default()
        };
        let bytes = choices.bytes();
        let data = [&bytes[..], b"rest"].concat();
        let (read, file) = Choices::read(&data).unwrap();
        assert_eq!(read.bytes(), bytes);
        assert_eq!(read.remove, choices.remove);
        assert_eq!(file, b"rest");
    }

    /// A seed that Cerno can't export would leave the fuzzer far from the code it tests. Each seed
    /// exports alone and paired.
    #[test]
    fn every_seed_exports_and_passes() {
        for (name, choices, file) in seeds() {
            let data = [&choices[..], &file].concat();
            assert_eq!(check(&data), 2, "{name} exports alone and paired");
        }
    }

    /// The seeds reach each source: the JPEG, the RAF's preview and the developed raw.
    #[test]
    fn the_seeds_reach_each_source() {
        use cerno_core::export::Source;
        let mut sources = Vec::new();
        for (seed, bytes, file) in seeds() {
            let (choices, _) = Choices::read(&bytes).unwrap();
            let name = if choices.damaged_raf {
                "x.RAF"
            } else {
                "x.JPG"
            };
            let photo = photo(&format!("seed-{seed}"), &[(name, &file)]);
            let to = scratch().join(format!("seed-out-{seed}.jpg"));
            let exported = export_photo(
                &photo,
                &choices.export(),
                &choices.metadata(),
                &to,
                IfTaken::Replace,
            )
            .unwrap();
            sources.push(exported.source);
        }
        for source in [Source::Jpeg, Source::RafPreview, Source::Raw] {
            assert!(sources.contains(&source), "a seed exports from {source:?}");
        }
    }

    /// An export of the seed JPEG with nothing removed, and its file.
    fn kept_export() -> (Vec<u8>, Exported) {
        let photo = photo("plant", &[("x.JPG", &JPEG)]);
        let to = scratch().join("plant-out.jpg");
        let choices = Choices {
            long: 255,
            quality: 90,
            ..Choices::default()
        };
        let exported = export_photo(
            &photo,
            &choices.export(),
            &choices.metadata(),
            &to,
            IfTaken::Replace,
        )
        .unwrap();
        (std::fs::read(&to).unwrap(), exported)
    }

    /// The message of the panic that `check` raises.
    fn panic_message(check: impl FnOnce() + std::panic::UnwindSafe) -> String {
        let payload = std::panic::catch_unwind(check).expect_err("the check fails");
        let text = payload.downcast_ref::<&str>().map(|text| text.to_string());
        (payload.downcast_ref::<String>().cloned())
            .or(text)
            .unwrap_or_default()
    }

    fn removing(remove: &[Metadata]) -> MetadataChoices {
        MetadataChoices {
            remove: remove.iter().copied().collect(),
            ..MetadataChoices::default()
        }
    }

    /// Each reader on its own finds the tags of each choice in an export that keeps them.
    #[test]
    fn each_reader_finds_what_a_choice_would_remove() {
        let (file, exported) = kept_export();
        let size = (exported.width, exported.height);
        for tags in [Tags::kamadak(&file), Tags::rexif(&file)] {
            for kind in Metadata::ALL {
                let message = panic_message(|| tags.check(size, &removing(&[kind])));
                let reader = tags.reader;
                assert!(
                    message.contains(&format!("{kind:?}")),
                    "{reader}: {message}"
                );
            }
            // With nothing removed, the same tags pass.
            tags.check(size, &removing(&[]));
        }
        check_file(&file, &exported, &removing(&[]));
    }

    /// The serial number in the maker notes is found without the EXIF's.
    #[test]
    fn the_maker_notes_are_checked_on_their_own() {
        let (file, exported) = kept_export();
        let size = (exported.width, exported.height);
        for mut tags in [Tags::kamadak(&file), Tags::rexif(&file)] {
            tags.tags
                .retain(|&(_, code)| !matches!(code, 0xA431 | 0xA435));
            let message = panic_message(|| tags.check(size, &removing(&[Metadata::SerialNumbers])));
            assert!(message.contains("maker notes keep tag 0x0010"), "{message}");
        }
    }

    /// A camera JPEG has blocks that Cerno never writes, such as its FlashPix preview.
    #[test]
    fn the_cameras_own_blocks_fail() {
        let message = panic_message(|| check_blocks(&JPEG, &removing(&[])));
        assert!(message.contains("only Cerno's blocks"), "{message}");
    }
}
