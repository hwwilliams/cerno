//! The export test: exports a damaged JPEG or RAF with choices taken from the input, then reads the
//! file back with Cerno's EXIF reader and with rexif, which Cerno doesn't use (#230). An error is
//! fine, since a damaged file should give one. A panic, a hang, a file that won't decode, or a tag
//! that the choices remove still in the file is a bug.

use std::collections::BTreeSet;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use cerno_core::border::WordChoices;
use cerno_core::export::{Export, Exported, IfTaken, export_photo};
use cerno_core::settings::Metadata;
use cerno_core::xmp::with_border;
use cerno_core::{Border, BorderLayout, BorderShape, BorderText, MetadataChoices, Photo, Settings};
use exif::{Context, In, Reader, Tag, Value};
use turbojpeg::PixelFormat;

use crate::{photo, private_jpeg, private_raf, scratch};

/// The artist name and copyright line that the choices may set. Each differs from the camera's
/// in the seeds, so the check can tell them apart.
const ARTIST: &str = "Export Test Artist";
const COPYRIGHT: &str = "Export Test Copyright";

/// The intact files that a damaged one is paired with, which the seeds start from too.
static JPEG: LazyLock<Vec<u8>> = LazyLock::new(|| private_jpeg(48, 32, true));
static RAF: LazyLock<Vec<u8>> = LazyLock::new(private_raf);

/// The sidecar of a photo with a crop, which keeps an uneven part near the photo's middle.
const CROPPED: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF
xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about=""
xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:HasCrop="True" crs:CropLeft="0.21"
crs:CropTop="0.13" crs:CropRight="0.83" crs:CropBottom="0.57" crs:CropAngle="0"/></rdf:RDF></x:xmpmeta>"#;

/// The file each export is saved to, in a folder of its own in the scratch folder.
static OUT: LazyLock<PathBuf> = LazyLock::new(|| {
    let folder = scratch().join("export-out");
    std::fs::create_dir_all(&folder).expect("the output folder can be made");
    folder.join("x.jpg")
});

/// The choices an input makes, from its first `Choices::LEN` bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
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
    /// Whether the photo has a crop, which the export applies.
    pub crop: bool,
    /// Whether the photo has a border, which the export adds. Its layout and shape follow from `long` and
    /// `quality`, and its text shows every shot detail, so the damaged file's own text is drawn.
    pub border: bool,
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
            crop: bit(flags, 5),
            border: bit(flags, 6),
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
            self.crop,
            self.border,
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

    /// The name of the damaged file in a photo's folder.
    fn damaged_name(&self) -> &'static str {
        if self.damaged_raf { "x.RAF" } else { "x.JPG" }
    }

    /// Exports `photo` to `to` as these choices say, and gives the file and what Cerno says of it.
    fn export_photo(&self, photo: &Photo, to: &Path) -> Option<(Vec<u8>, Exported)> {
        let metadata = self.metadata();
        let exported = export_photo(photo, &self.export(), &metadata, to, IfTaken::Replace).ok()?;
        let file = std::fs::read(to).expect("the exported file reads");
        Some((file, exported))
    }

    fn export(&self) -> Export {
        Export {
            long: Some(1 + 2 * u32::from(self.long)),
            quality: self.quality,
            most_bytes: self.limit.map(|n| 64 * (u64::from(n) + 1)),
            from_raf: self.from_raf,
            sharpen: self.sharpen,
            crop: self.crop,
            border: (self.border).then(|| WordChoices::from_settings(&Settings::default())),
        }
    }

    /// The photo's sidecar, when it has a crop or a border.
    fn sidecar(&self) -> Option<String> {
        let cropped = self.crop.then_some(CROPPED);
        if !self.border {
            return cropped.map(str::to_owned);
        }
        let text = BorderText {
            camera: true,
            exposure: true,
            recipe_name: true,
            film: true,
            recipe_settings: true,
            date: true,
            file_name: true,
        };
        let border = Border::new(
            [self.quality, 128, self.long],
            f64::from(self.quality) / 1000.0,
            BorderShape::ALL[usize::from(self.quality % 4)],
            BorderLayout::ALL[usize::from(self.long % 4)],
            text,
        );
        with_border(cropped, border).expect("the border can be written")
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

/// The seeds for the export test, as a name, the choices and the file. Each file carries everything
/// an export can remove.
pub fn seeds() -> Vec<(&'static str, Choices, Vec<u8>)> {
    let all: BTreeSet<Metadata> = Metadata::ALL.into();
    let gps: BTreeSet<Metadata> = [Metadata::Gps].into();
    vec![
        // Full size, with only the GPS location removed, as Settings has it at first.
        (
            "jpeg-gps.bin",
            Choices {
                remove: gps.clone(),
                long: 255,
                quality: 90,
                ..Choices::default()
            },
            JPEG.clone(),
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
            JPEG.clone(),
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
            RAF.clone(),
        ),
        // An export bigger than the preview develops the raw.
        (
            "raf-raw.bin",
            Choices {
                remove: gps,
                damaged_raf: true,
                from_raf: true,
                sharpen: true,
                crop: true,
                copyright: true,
                long: 40,
                quality: 70,
                ..Choices::default()
            },
            RAF.clone(),
        ),
        // A border with every shot detail, around a crop.
        (
            "jpeg-border.bin",
            Choices {
                crop: true,
                border: true,
                long: 162,
                quality: 85,
                ..Choices::default()
            },
            JPEG.clone(),
        ),
    ]
}

/// Exports the damaged file in `data` alone, then paired with an intact file, and checks each file
/// exported. Gives what Cerno says of each.
pub fn check(data: &[u8]) -> Vec<Exported> {
    let Some((choices, file)) = Choices::read(data) else {
        return Vec::new();
    };
    let name = choices.damaged_name();
    let (kind, other, intact) = match choices.damaged_raf {
        true => ("raf", "x.JPG", &*JPEG),
        false => ("jpeg", "x.RAF", &*RAF),
    };
    // Photos without a sidecar get folders of their own, where none is left from another input.
    let sidecar = choices.sidecar();
    let kind = match sidecar {
        Some(_) => format!("{kind}-sidecar"),
        None => kind.to_owned(),
    };
    let sidecar = (sidecar.as_ref()).map(|text| ("x.xmp", text.as_bytes()));
    let made = |folder: &str, files: &[(&str, &[u8])]| {
        let files: Vec<_> = files.iter().copied().chain(sidecar).collect();
        photo(&format!("export-{kind}-{folder}"), &files)
    };
    let alone = made("alone", &[(name, file)]);
    let pair = made("pair", &[(name, file), (other, intact)]);
    let metadata = choices.metadata();
    [alone, pair]
        .iter()
        .filter_map(|photo| choices.export_photo(photo, &OUT))
        .map(|(file, exported)| {
            check_file(&file, &exported, &metadata);
            exported
        })
        .collect()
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
#[derive(Debug, Default)]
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
        let mut tags = Tags {
            reader: "kamadak-exif",
            ..Tags::default()
        };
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
        let mut tags = Tags {
            reader: "rexif",
            ..Tags::default()
        };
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
            let context = match ifd {
                Ifd::Main => Context::Tiff,
                Ifd::Exif => Context::Exif,
                Ifd::Gps => Context::Gps,
                Ifd::Other => continue,
            };
            match Tag(context, code) {
                Tag::Orientation => tags.orientation = number(),
                Tag::PixelXDimension => tags.width = number(),
                Tag::PixelYDimension => tags.height = number(),
                Tag::Artist => tags.artist = text(),
                Tag::Copyright => tags.copyright = text(),
                Tag::MakerNote => tags.maker_notes = Some(entry.ifd.data.clone()),
                _ => {}
            }
        }
        tags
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
        let kept_notes = self.note_tags();
        for &kind in &metadata.remove {
            let (exif, notes) = removed(kind);
            for &(ifd, code) in &self.tags {
                assert!(
                    !removes(kind, exif, ifd, code),
                    "{reader}: the export keeps tag {code:#06x} of {kind:?}, which is removed"
                );
            }
            if let Some(tag) = kept_notes.iter().find(|tag| notes.contains(tag)) {
                panic!(
                    "{reader}: the maker notes keep tag {tag:#06x} of {kind:?}, which is removed"
                );
            }
        }
        assert!(
            !kept_notes.contains(&FACE_NAMES),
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

/// The tag in the Fujifilm maker notes that holds the names and birthdays of faces, which an export
/// never copies (D-136).
const FACE_NAMES: u16 = 0x4282;

/// The EXIF tags and the Fujifilm maker notes' tags that a choice removes (D-12, D-136). The GPS
/// location is every tag of the GPS IFD, which `removes` looks for by its IFD.
fn removed(kind: Metadata) -> (&'static [Tag], &'static [u16]) {
    match kind {
        Metadata::Gps => (&[Tag::GPSInfoIFDPointer], &[]),
        Metadata::SerialNumbers => (&[Tag::BodySerialNumber, Tag::LensSerialNumber], &[0x0010]),
        Metadata::Camera => (&[Tag::Make, Tag::Model, Tag::Software], &[0x1447, 0x1448]),
        Metadata::Lens => (
            &[
                Tag::LensSpecification,
                Tag::LensMake,
                Tag::LensModel,
                Tag::MaxApertureValue,
                Tag::FocalLength,
                Tag::FocalLengthIn35mmFilm,
            ],
            &[0x1404, 0x1405, 0x1406, 0x1407],
        ),
        Metadata::Exposure => (
            &[
                Tag::ExposureTime,
                Tag::FNumber,
                Tag::ShutterSpeedValue,
                Tag::ApertureValue,
                Tag::BrightnessValue,
                Tag::ExposureBiasValue,
                Tag::ExposureProgram,
                Tag::ExposureMode,
                Tag::MeteringMode,
                Tag::PhotographicSensitivity,
                Tag::SensitivityType,
                Tag::StandardOutputSensitivity,
                Tag::RecommendedExposureIndex,
                Tag::ISOSpeed,
                Tag::ISOSpeedLatitudeyyy,
                Tag::ISOSpeedLatitudezzz,
            ],
            &[],
        ),
        Metadata::CaptureTime => (
            &[
                Tag::DateTime,
                Tag::DateTimeOriginal,
                Tag::DateTimeDigitized,
                Tag::OffsetTime,
                Tag::OffsetTimeOriginal,
                Tag::OffsetTimeDigitized,
                Tag::SubSecTime,
                Tag::SubSecTimeOriginal,
                Tag::SubSecTimeDigitized,
                Tag::GPSDateStamp,
                Tag::GPSTimeStamp,
            ],
            &[],
        ),
        Metadata::MakerNotes => (&[Tag::MakerNote], &[]),
    }
}

/// Whether the tag `code` in `ifd` is one that `kind` removes, given its `exif` tags from
/// `removed`. A tag counts by its number in any IFD, so one that a damaged file put in the wrong
/// IFD counts too. GPS tags count only in the GPS IFD, where every tag counts for the GPS location.
fn removes(kind: Metadata, exif: &[Tag], ifd: Ifd, code: u16) -> bool {
    let in_gps = ifd == Ifd::Gps;
    (kind == Metadata::Gps && in_gps)
        || (exif.iter()).any(|tag| tag.1 == code && (tag.0 != Context::Gps || in_gps))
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
        let data = [&choices.bytes()[..], b"rest"].concat();
        let (read, file) = Choices::read(&data).unwrap();
        assert_eq!(read, choices);
        assert_eq!(file, b"rest");
    }

    /// A seed that Cerno can't export would leave the fuzzer far from the code it tests. Each seed
    /// exports alone and paired, and the seeds reach each source: the JPEG, the RAF's preview and
    /// the developed raw. `check` writes to one file, so the seeds take turns.
    #[test]
    fn every_seed_exports_and_reaches_each_source() {
        use cerno_core::export::Source;
        let mut sources = Vec::new();
        for (name, choices, file) in seeds() {
            let exported = check(&[&choices.bytes()[..], &file].concat());
            assert_eq!(exported.len(), 2, "{name} exports alone and paired");
            sources.extend(exported.iter().map(|e| e.source));
        }
        for source in [Source::Jpeg, Source::RafPreview, Source::Raw] {
            assert!(sources.contains(&source), "a seed exports from {source:?}");
        }
    }

    /// An export of the seed JPEG with nothing removed, and its file.
    fn kept_export() -> (Vec<u8>, Exported) {
        // Each test that calls this has a photo and a file of its own, since the tests run at
        // once.
        let folder = format!("plant-{:?}", std::thread::current().id());
        let photo = photo(&folder, &[("x.JPG", &JPEG)]);
        let choices = Choices {
            long: 255,
            quality: 90,
            ..Choices::default()
        };
        let to = scratch().join(format!("{folder}.jpg"));
        choices.export_photo(&photo, &to).unwrap()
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

    /// The seed JPEG's own EXIF holds the names of faces, which no export keeps.
    #[test]
    fn the_names_of_faces_fail() {
        for tags in [Tags::kamadak(&JPEG), Tags::rexif(&JPEG)] {
            let message = panic_message(|| tags.check((48, 32), &removing(&[])));
            assert!(message.contains("names of faces"), "{message}");
        }
    }

    /// A camera JPEG has blocks that Cerno never writes, such as its FlashPix preview.
    #[test]
    fn the_cameras_own_blocks_fail() {
        let message = panic_message(|| check_blocks(&JPEG, &removing(&[])));
        assert!(message.contains("only Cerno's blocks"), "{message}");
    }
}
