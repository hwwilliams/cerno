//! The metadata an exported file carries: the photo's EXIF without what the user chose to remove,
//! corrected for what the export changed (D-12, D-52).

use std::collections::BTreeSet;
use std::io;

use exif::experimental::Writer;
use exif::{Context, Exif, Field, In, Reader, Tag, Value};
use quick_xml::escape::escape;

use crate::maker_notes::{self, CAMERA, FACE_NAMES, LENS, POSITIONS, SERIAL_NUMBER};
use crate::settings::{Metadata, Settings};

/// The most an EXIF block may hold, from its TIFF header on. Its JPEG segment also holds the
/// segment's length and `Exif\0\0`.
const MOST_EXIF_BYTES: usize = u16::MAX as usize - 2 - 6;

/// The most characters an artist name or a copyright line may have.
pub const MOST_CREDIT_CHARS: usize = 1000;

/// What to remove from an exported file's metadata, and what to add (D-12, D-52).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MetadataChoices {
    /// What to leave out.
    pub remove: BTreeSet<Metadata>,
    /// The artist name to put in place of the camera's. Empty for none.
    pub artist: String,
    /// The copyright line to put in place of the camera's. Empty for none.
    pub copyright: String,
}

impl MetadataChoices {
    /// The choices made in Settings.
    pub fn from_settings(settings: &Settings) -> MetadataChoices {
        MetadataChoices {
            remove: settings.remove_metadata.clone(),
            artist: settings.artist.clone(),
            copyright: settings.copyright.clone(),
        }
    }

    /// The artist name and copyright line made safe to write. Each run of control characters,
    /// with line breaks and NUL among them, becomes one space, and spaces at either end go. Text
    /// longer than `MOST_CREDIT_CHARS` is an error of the kind `InvalidInput`.
    pub fn credits(&self) -> io::Result<Credits> {
        Ok(Credits {
            artist: credit("artist name", &self.artist)?,
            copyright: credit("copyright line", &self.copyright)?,
        })
    }
}

impl Default for MetadataChoices {
    fn default() -> MetadataChoices {
        MetadataChoices::from_settings(&Settings::default())
    }
}

/// The artist name and copyright line as they go into a file, empty for none.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credits {
    pub artist: String,
    pub copyright: String,
}

/// `text` made safe to write, as `MetadataChoices::credits` says. Its error names `what`.
fn credit(what: &str, text: &str) -> io::Result<String> {
    let mut out = String::new();
    let mut gap = false;
    for c in text.chars() {
        // The line and paragraph separators break lines too, and XML can't hold the last two.
        if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{FFFE}' | '\u{FFFF}') {
            gap = true;
            continue;
        }
        if std::mem::take(&mut gap) {
            out.push(' ');
        }
        out.push(c);
    }
    let out = out.trim();
    if out.chars().count() > MOST_CREDIT_CHARS {
        let why = format!("the {what} is longer than {MOST_CREDIT_CHARS} characters");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    Ok(out.to_owned())
}

/// A block of the photo's metadata that an export left out, since Cerno couldn't read it well
/// enough to remove what was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LeftOut {
    /// The whole EXIF block. The file has only what Cerno writes itself.
    Exif,
    /// The maker notes, which aren't Fujifilm's or won't read whole.
    MakerNotes,
}

/// The exported picture, as its EXIF describes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Shape {
    pub width: u32,
    pub height: u32,
    /// Whether the export turned or cropped the picture, or gave it a border, so a point on the stored
    /// photo is somewhere else on it.
    pub moved: bool,
}

/// The EXIF block for an exported file, from its TIFF header on, and what it left out. `camera` is
/// the photo's own EXIF block, when it has one.
///
/// Only the tags that `group` names are copied, without those in `remove`. Cerno writes the size,
/// orientation 1 and the sRGB colour space itself. It writes the artist and copyright too, when
/// they're set. The camera's thumbnail is left out.
fn exif_for(
    camera: Option<Vec<u8>>,
    shape: Shape,
    remove: &BTreeSet<Metadata>,
    credits: &Credits,
) -> (Vec<u8>, Vec<LeftOut>) {
    let mut left_out = Vec::new();
    let copied = match camera.map(|block| Reader::new().read_raw(block)) {
        None => Vec::new(),
        Some(Ok(exif)) => copied_fields(&exif, shape, remove, credits, &mut left_out),
        Some(Err(_)) => {
            left_out.push(LeftOut::Exif);
            Vec::new()
        }
    };
    let own = own_fields(shape, credits);
    if let Some(block) = write(copied.iter().chain(&own)) {
        return (block, left_out);
    }
    // A camera field that won't write, or more than the block can hold.
    let block = write(own.iter()).expect("Cerno's own fields fit, with the credits' limit");
    (block, vec![LeftOut::Exif])
}

/// The blocks to put after an exported JPEG's start marker, and what they left out: the EXIF that
/// `exif_for` gives, then the XMP that `xmp_for` gives when there is one. Each goes in an APP1
/// segment.
pub(crate) fn header(
    camera: Option<Vec<u8>>,
    shape: Shape,
    remove: &BTreeSet<Metadata>,
    credits: &Credits,
) -> (Vec<u8>, Vec<LeftOut>) {
    let (exif, left_out) = exif_for(camera, shape, remove, credits);
    let mut header = app1(b"Exif\0\0", &exif);
    if let Some(xmp) = xmp_for(credits) {
        header.extend(app1(XMP_NAME, xmp.as_bytes()));
    }
    (header, left_out)
}

/// What starts an APP1 segment that holds XMP.
const XMP_NAME: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";

/// An APP1 segment holding `name`, then `body`.
fn app1(name: &[u8], body: &[u8]) -> Vec<u8> {
    let len = u16::try_from(2 + name.len() + body.len()).expect("the block fits in a segment");
    [&[0xFF, 0xE1][..], &len.to_be_bytes(), name, body].concat()
}

/// An XMP packet with the artist as `dc:creator` and the copyright as `dc:rights`, or None when
/// neither is set. Many apps read these in place of the EXIF's, and XMP always holds UTF-8 text.
/// The photo's own XMP is never copied.
fn xmp_for(credits: &Credits) -> Option<String> {
    let mut properties = String::new();
    if !credits.artist.is_empty() {
        let artist = escape(&credits.artist);
        properties +=
            &format!("<dc:creator><rdf:Seq><rdf:li>{artist}</rdf:li></rdf:Seq></dc:creator>");
    }
    if !credits.copyright.is_empty() {
        let copyright = escape(&credits.copyright);
        properties += &format!(
            "<dc:rights><rdf:Alt><rdf:li xml:lang=\"x-default\">{copyright}</rdf:li></rdf:Alt></dc:rights>"
        );
    }
    if properties.is_empty() {
        return None;
    }
    Some(format!(
        "<?xpacket begin=\"\u{FEFF}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
         <x:xmpmeta xmlns:x=\"adobe:ns:meta/\">\
         <rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
         <rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\">\
         {properties}</rdf:Description></rdf:RDF></x:xmpmeta>\
         <?xpacket end=\"r\"?>"
    ))
}

/// What becomes of a camera tag in an exported file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// Copied unless the user chose to remove any of these.
    Removable(&'static [Metadata]),
    /// Copied, since it describes the shot and stays true of the export.
    Kept,
    /// A place or measure on the picture as the camera stored it, copied only when the export is
    /// that same picture.
    Positions,
    /// Copied unless the user set their own (D-52).
    Credit,
}

/// The group of a tag of the main IFD, or None for a tag that's dropped. A tag is dropped when the
/// export changed what it says, or when it's none of these.
fn group(tag: Tag) -> Option<Group> {
    use Group::Removable as R;
    Some(match tag {
        // The GPS clock gives the time of the shot too.
        Tag::GPSDateStamp | Tag::GPSTimeStamp => R(&[Metadata::Gps, Metadata::CaptureTime]),
        // Only the tags that EXIF defines for the GPS IFD give the location. Any other number
        // there is left out, as in the other IFDs (D-136).
        _ if tag.context() == Context::Gps
            && tag.number() <= Tag::GPSHPositioningError.number() =>
        {
            R(&[Metadata::Gps])
        }
        Tag::BodySerialNumber | Tag::LensSerialNumber => R(&[Metadata::SerialNumbers]),
        Tag::Make | Tag::Model | Tag::Software => R(&[Metadata::Camera]),
        Tag::LensMake
        | Tag::LensModel
        | Tag::LensSpecification
        | Tag::MaxApertureValue
        | Tag::FocalLength
        | Tag::FocalLengthIn35mmFilm => R(&[Metadata::Lens]),
        Tag::ExposureTime
        | Tag::FNumber
        | Tag::ShutterSpeedValue
        | Tag::ApertureValue
        | Tag::BrightnessValue
        | Tag::ExposureBiasValue
        | Tag::ExposureProgram
        | Tag::ExposureMode
        | Tag::MeteringMode
        | Tag::PhotographicSensitivity
        | Tag::SensitivityType
        | Tag::StandardOutputSensitivity
        | Tag::RecommendedExposureIndex
        | Tag::ISOSpeed => R(&[Metadata::Exposure]),
        Tag::DateTime
        | Tag::DateTimeOriginal
        | Tag::DateTimeDigitized
        | Tag::OffsetTime
        | Tag::OffsetTimeOriginal
        | Tag::OffsetTimeDigitized
        | Tag::SubSecTime
        | Tag::SubSecTimeOriginal
        | Tag::SubSecTimeDigitized => R(&[Metadata::CaptureTime]),
        Tag::MakerNote => R(&[Metadata::MakerNotes]),
        Tag::XResolution
        | Tag::YResolution
        | Tag::ResolutionUnit
        | Tag::ExifVersion
        | Tag::FlashpixVersion
        | Tag::Flash
        | Tag::LightSource
        | Tag::WhiteBalance
        | Tag::SensingMethod
        | Tag::FileSource
        | Tag::SceneType
        | Tag::CustomRendered
        | Tag::DigitalZoomRatio
        | Tag::SceneCaptureType
        | Tag::GainControl
        | Tag::Contrast
        | Tag::Saturation
        | Tag::Sharpness
        | Tag::SubjectDistance
        | Tag::SubjectDistanceRange
        | Tag::CompositeImage
        | Tag::CameraElevationAngle => Group::Kept,
        Tag::SubjectArea
        | Tag::SubjectLocation
        | Tag::FocalPlaneXResolution
        | Tag::FocalPlaneYResolution
        | Tag::FocalPlaneResolutionUnit => Group::Positions,
        Tag::Artist | Tag::Copyright => Group::Credit,
        _ => return None,
    })
}

/// The camera's fields to copy into the export, as `group` sorts them. A field whose type Cerno
/// doesn't know is dropped, since it won't write. The maker notes are built again without what's
/// removed. Notes that won't read are left out and named in `left_out`.
fn copied_fields(
    exif: &Exif,
    shape: Shape,
    remove: &BTreeSet<Metadata>,
    credits: &Credits,
    left_out: &mut Vec<LeftOut>,
) -> Vec<Field> {
    let side = |tag| exif.get_field(tag, In::PRIMARY)?.value.get_uint(0);
    let camera_size = side(Tag::PixelXDimension).zip(side(Tag::PixelYDimension));
    let same_picture = !shape.moved && camera_size == Some((shape.width, shape.height));
    let wanted = |field: &Field| match group(field.tag) {
        Some(Group::Removable(kinds)) => !kinds.iter().any(|m| remove.contains(m)),
        Some(Group::Kept) => true,
        Some(Group::Positions) => same_picture,
        Some(Group::Credit) => match field.tag {
            Tag::Artist => credits.artist.is_empty(),
            _ => credits.copyright.is_empty(),
        },
        None => false,
    };
    let mut fields = Vec::new();
    // Only the main IFD. The next one holds the camera's thumbnail.
    for field in exif
        .fields()
        .filter(|f| f.ifd_num == In::PRIMARY && !matches!(f.value, Value::Unknown(..)) && wanted(f))
    {
        if field.tag != Tag::MakerNote {
            fields.push(field.clone());
            continue;
        }
        let mut removed = vec![FACE_NAMES];
        for (kind, tags) in [
            (Metadata::SerialNumbers, &[SERIAL_NUMBER][..]),
            (Metadata::Camera, &CAMERA),
            (Metadata::Lens, &LENS),
        ] {
            if remove.contains(&kind) {
                removed.extend(tags);
            }
        }
        if !same_picture {
            removed.extend(POSITIONS);
        }
        let note = match &field.value {
            Value::Undefined(note, _) => maker_notes::without(note, &removed),
            _ => None,
        };
        match note {
            Some(note) => fields.push(Field {
                tag: field.tag,
                ifd_num: field.ifd_num,
                value: Value::Undefined(note, 0),
            }),
            None => left_out.push(LeftOut::MakerNotes),
        }
    }
    fields
}

/// The fields Cerno writes itself: the export's size, orientation 1, the sRGB colour space, and the
/// artist and copyright when they're set.
fn own_fields(shape: Shape, credits: &Credits) -> Vec<Field> {
    let field = |tag, value| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let mut fields = vec![
        field(Tag::Orientation, Value::Short(vec![1])),
        field(Tag::ColorSpace, Value::Short(vec![1])),
        field(Tag::PixelXDimension, Value::Long(vec![shape.width])),
        field(Tag::PixelYDimension, Value::Long(vec![shape.height])),
    ];
    for (tag, text) in [
        (Tag::Artist, &credits.artist),
        (Tag::Copyright, &credits.copyright),
    ] {
        if !text.is_empty() {
            fields.push(field(tag, Value::Ascii(vec![text.as_bytes().to_vec()])));
        }
    }
    fields
}

/// An EXIF block holding `fields`, little-endian as the camera writes it. None when a field won't
/// write, or the block is too big for a JPEG.
fn write<'a>(fields: impl Iterator<Item = &'a Field>) -> Option<Vec<u8>> {
    let mut writer = Writer::new();
    for field in fields {
        writer.push_field(field);
    }
    let mut block = io::Cursor::new(Vec::new());
    writer.write(&mut block, true).ok()?;
    Some(block.into_inner()).filter(|block| block.len() <= MOST_EXIF_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::text;
    use crate::details::tests::{ascii, rational};
    use crate::maker_notes::maker_notes as notes;
    use crate::maker_notes::tests::{has_tag, notes_with};
    use crate::preview::tests::holds;

    const BODY_SERIAL: &str = "BODY0123456789";
    const LENS_SERIAL: &str = "LENS9876543210";
    const NOTE_SERIAL: &[u8] = b"FF02B4NOTE123456 Y0001\0";
    const FILM_MODE: u16 = 0x1401;
    const FOCUS_PIXEL: u16 = 0x1023;

    fn field(tag: Tag, value: Value) -> Field {
        Field {
            tag,
            ifd_num: In::PRIMARY,
            value,
        }
    }

    /// Fujifilm maker notes with a film mode, a focus point, a serial number, the model, the lens's
    /// shortest focal length and the names of faces.
    fn camera_notes() -> Vec<u8> {
        notes_with(
            &[
                (FILM_MODE, 3, 1, &0x0600u16.to_le_bytes()),
                (FOCUS_PIXEL, 3, 2, &[30, 0, 20, 0]),
                (SERIAL_NUMBER, 2, NOTE_SERIAL.len() as u32, NOTE_SERIAL),
                (CAMERA[0], 2, 7, b"X100VI\0"),
                (LENS[0], 5, 1, &[23, 0, 0, 0, 1, 0, 0, 0]),
                (FACE_NAMES, 7, 12, b"FACE-NAMES!!"),
            ],
            &[],
        )
    }

    /// One field for each group, a GPS location, and the fields an export changes.
    fn camera_fields() -> Vec<Field> {
        vec![
            field(Tag::Make, ascii("FUJIFILM")),
            field(Tag::Model, ascii("X100VI")),
            field(Tag::Orientation, Value::Short(vec![6])),
            field(Tag::XResolution, rational(72, 1)),
            field(Tag::Artist, ascii("The Camera's Owner")),
            field(Tag::Copyright, ascii("The Camera's Line")),
            field(Tag::ExposureTime, rational(1, 250)),
            field(Tag::DateTimeOriginal, ascii("2026:12:20 10:00:00")),
            field(Tag::LensModel, ascii("A Lens")),
            field(Tag::Flash, Value::Short(vec![16])),
            field(Tag::BodySerialNumber, ascii(BODY_SERIAL)),
            field(Tag::LensSerialNumber, ascii(LENS_SERIAL)),
            field(Tag::MakerNote, Value::Undefined(camera_notes(), 0)),
            field(Tag::ColorSpace, Value::Short(vec![0xFFFF])),
            field(Tag::PixelXDimension, Value::Long(vec![600])),
            field(Tag::PixelYDimension, Value::Long(vec![400])),
            field(Tag::SubjectArea, Value::Short(vec![30, 20])),
            field(Tag::InteroperabilityIndex, ascii("R03")),
            field(Tag::GPSLatitudeRef, ascii("N")),
            field(
                Tag::GPSLatitude,
                Value::Rational(vec![(48, 1).into(), (51, 1).into(), (2959, 100).into()]),
            ),
            field(Tag::GPSLongitudeRef, ascii("E")),
            field(Tag::GPSDateStamp, ascii("2026:12:20")),
        ]
    }

    /// An EXIF block holding `fields`, with a thumbnail in the next IFD.
    fn block_of(fields: &[Field]) -> Vec<u8> {
        let thumbnail_fields = [Field {
            tag: Tag::Orientation,
            ifd_num: In::THUMBNAIL,
            value: Value::Short(vec![6]),
        }];
        let thumbnail = b"\xFF\xD8THUMBNAIL-BYTES\xFF\xD9";
        let mut w = Writer::new();
        for f in fields.iter().chain(&thumbnail_fields) {
            w.push_field(f);
        }
        w.set_jpeg(thumbnail, In::THUMBNAIL);
        let mut block = io::Cursor::new(Vec::new());
        w.write(&mut block, true).unwrap();
        block.into_inner()
    }

    fn camera_block() -> Vec<u8> {
        block_of(&camera_fields())
    }

    const SHRUNK: Shape = Shape {
        width: 300,
        height: 200,
        moved: false,
    };

    fn removing(remove: &[Metadata]) -> MetadataChoices {
        MetadataChoices {
            remove: remove.iter().copied().collect(),
            ..MetadataChoices::default()
        }
    }

    /// `exif_for` with these choices, made into credits first.
    fn exif_with(
        camera: Option<&[u8]>,
        shape: Shape,
        choices: &MetadataChoices,
    ) -> io::Result<(Vec<u8>, Vec<LeftOut>)> {
        let credits = choices.credits()?;
        Ok(exif_for(
            camera.map(<[u8]>::to_vec),
            shape,
            &choices.remove,
            &credits,
        ))
    }

    fn exported(camera: &[u8], shape: Shape, choices: &MetadataChoices) -> (Vec<u8>, Exif) {
        let (block, left_out) = exif_with(Some(camera), shape, choices).unwrap();
        assert_eq!(left_out, []);
        let exif = Reader::new().read_raw(block.clone()).unwrap();
        (block, exif)
    }

    fn has(exif: &Exif, tag: Tag) -> bool {
        exif.get_field(tag, In::PRIMARY).is_some()
    }

    #[test]
    fn the_default_choices_leave_no_location_and_no_serial_number() {
        let (block, exif) = exported(&camera_block(), SHRUNK, &MetadataChoices::default());
        assert!(exif.fields().all(|f| f.tag.context() != Context::Gps));
        assert!(!has(&exif, Tag::BodySerialNumber) && !has(&exif, Tag::LensSerialNumber));
        for serial in [BODY_SERIAL.as_bytes(), LENS_SERIAL.as_bytes(), b"FF02B4"] {
            assert!(!holds(&block, serial));
        }
        // The rest of the maker notes stay.
        assert_eq!(
            maker_notes::number(notes(&exif).unwrap(), FILM_MODE),
            Some(0x0600)
        );
        for tag in [Tag::Make, Tag::Model, Tag::LensModel, Tag::ExposureTime] {
            assert!(has(&exif, tag), "{tag}");
        }
    }

    /// A damaged file can hold a tag in its GPS IFD under a number that EXIF doesn't define there,
    /// such as the body serial number's. The export leaves it out, even with the location kept.
    #[test]
    fn a_tag_the_gps_ifd_doesnt_define_is_left_out() {
        let hidden = Tag(Context::Gps, Tag::BodySerialNumber.number());
        let mut fields = camera_fields();
        fields.push(field(hidden, ascii(BODY_SERIAL)));
        fields.push(field(Tag::GPSHPositioningError, rational(5, 1)));
        let choices = removing(&[Metadata::SerialNumbers]);
        let (block, exif) = exported(&block_of(&fields), SHRUNK, &choices);
        assert!(!has(&exif, hidden) && !holds(&block, BODY_SERIAL.as_bytes()));
        // The last tag that EXIF defines for the GPS IFD stays.
        assert!(has(&exif, Tag::GPSLatitude) && has(&exif, Tag::GPSHPositioningError));
    }

    #[test]
    fn each_choice_removes_its_own_details_and_leaves_the_others() {
        let shows = |exif: &Exif, m: Metadata| match m {
            Metadata::Gps => has(exif, Tag::GPSLatitude),
            Metadata::SerialNumbers => {
                has(exif, Tag::BodySerialNumber)
                    || has(exif, Tag::LensSerialNumber)
                    || notes(exif).is_some_and(|n| holds(n, b"FF02B4"))
            }
            Metadata::Camera => {
                has(exif, Tag::Make)
                    || has(exif, Tag::Model)
                    || notes(exif).is_some_and(|n| has_tag(n, CAMERA[0]))
            }
            Metadata::Lens => {
                has(exif, Tag::LensModel) || notes(exif).is_some_and(|n| has_tag(n, LENS[0]))
            }
            Metadata::Exposure => has(exif, Tag::ExposureTime),
            Metadata::CaptureTime => {
                has(exif, Tag::DateTimeOriginal) || has(exif, Tag::GPSDateStamp)
            }
            Metadata::MakerNotes => notes(exif).is_some(),
        };
        let camera = camera_block();
        for m in Metadata::ALL {
            let (_, exif) = exported(&camera, SHRUNK, &removing(&[m]));
            for other in Metadata::ALL {
                assert_eq!(shows(&exif, other), other != m, "removing {m:?}: {other:?}");
            }
            assert!(has(&exif, Tag::Flash), "{m:?}");
            // Removing the capture time takes the GPS clock too, and leaves the location.
            if m == Metadata::CaptureTime {
                assert!(!has(&exif, Tag::GPSDateStamp) && has(&exif, Tag::GPSLatitude));
            }
        }
        // With nothing removed, the maker notes keep their serial number and film mode.
        let (_, exif) = exported(&camera, SHRUNK, &removing(&[]));
        let note = notes(&exif).unwrap();
        assert!(holds(note, NOTE_SERIAL));
        assert_eq!(maker_notes::number(note, FILM_MODE), Some(0x0600));
    }

    #[test]
    fn the_size_orientation_and_colour_space_are_the_exports() {
        let (block, exif) = exported(&camera_block(), SHRUNK, &MetadataChoices::default());
        let number = |tag| exif.get_field(tag, In::PRIMARY).unwrap().value.get_uint(0);
        assert_eq!(number(Tag::Orientation), Some(1));
        assert_eq!(number(Tag::ColorSpace), Some(1));
        assert_eq!(number(Tag::PixelXDimension), Some(300));
        assert_eq!(number(Tag::PixelYDimension), Some(200));
        assert!(!has(&exif, Tag::InteroperabilityIndex));
        assert!(has(&exif, Tag::XResolution));
        // No thumbnail.
        assert!(exif.fields().all(|f| f.ifd_num == In::PRIMARY));
        assert!(!holds(&block, b"THUMBNAIL-BYTES"));
    }

    #[test]
    fn the_artist_and_copyright_replace_the_cameras_when_set() {
        let camera = camera_block();
        let (_, exif) = exported(&camera, SHRUNK, &MetadataChoices::default());
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "The Camera's Owner");
        assert_eq!(text(&exif, Tag::Copyright).unwrap(), "The Camera's Line");
        let set = MetadataChoices {
            artist: "Ana Lima".into(),
            copyright: "© 2026 Ana Lima".into(),
            ..MetadataChoices::default()
        };
        let (block, exif) = exported(&camera, SHRUNK, &set);
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "Ana Lima");
        assert_eq!(text(&exif, Tag::Copyright).unwrap(), "© 2026 Ana Lima");
        assert!(!holds(&block, b"The Camera's"));
        // Each replaces only its own.
        let artist_only = MetadataChoices {
            copyright: String::new(),
            ..set
        };
        let (_, exif) = exported(&camera, SHRUNK, &artist_only);
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "Ana Lima");
        assert_eq!(text(&exif, Tag::Copyright).unwrap(), "The Camera's Line");
    }

    #[test]
    fn positions_stay_only_on_the_cameras_own_picture() {
        let camera = camera_block();
        let shape = |width, height, moved| Shape {
            width,
            height,
            moved,
        };
        for (shape, kept) in [
            (shape(600, 400, false), true),
            (SHRUNK, false),
            (shape(600, 400, true), false),
        ] {
            let (_, exif) = exported(&camera, shape, &MetadataChoices::default());
            let focus = maker_notes::pair(notes(&exif).unwrap(), FOCUS_PIXEL);
            assert_eq!(focus.is_some(), kept, "{shape:?}");
            assert_eq!(has(&exif, Tag::SubjectArea), kept, "{shape:?}");
            assert_eq!(
                maker_notes::number(notes(&exif).unwrap(), FILM_MODE),
                Some(0x0600)
            );
        }
    }

    #[test]
    fn the_names_of_faces_are_never_copied() {
        let (block, exif) = exported(&camera_block(), SHRUNK, &removing(&[]));
        assert!(!has_tag(notes(&exif).unwrap(), FACE_NAMES));
        assert!(!holds(&block, b"FACE-NAMES"));
    }

    #[test]
    fn a_field_of_a_type_cerno_doesnt_know_is_dropped_alone() {
        let mut fields = camera_fields();
        fields.push(field(Tag::GPSAltitude, rational(12345, 1)));
        let mut camera = block_of(&fields);
        // GPSAltitude's entry, as tag, type and count, given a type that no reader knows.
        let entry = [6, 0, 5, 0, 1, 0, 0, 0];
        let at = camera.windows(8).position(|w| w == entry).unwrap();
        camera[at + 2] = 99;
        let (_, exif) = exported(&camera, SHRUNK, &removing(&[]));
        assert!(!has(&exif, Tag::GPSAltitude));
        assert!(has(&exif, Tag::GPSLatitude) && has(&exif, Tag::Model));
    }

    #[test]
    fn tags_in_no_group_are_dropped() {
        let mut fields = camera_fields();
        fields.extend([
            field(Tag::ImageUniqueID, ascii("UNIQUE-ID-0001")),
            field(Tag::CameraOwnerName, ascii("OWNER-NAME")),
            field(Tag::ImageDescription, ascii("DESCRIPTION")),
            field(
                Tag(Context::Tiff, 0xC4A5),
                Value::Undefined(b"PrintIM-0300".to_vec(), 0),
            ),
        ]);
        let (block, _) = exported(&block_of(&fields), SHRUNK, &removing(&[]));
        for left_out in [&b"UNIQUE-ID"[..], b"OWNER-NAME", b"DESCRIPTION", b"PrintIM"] {
            assert!(!holds(&block, left_out));
        }
    }

    /// The fields of a block with only what Cerno writes itself, with no artist or copyright set.
    fn only_own(block: &[u8]) {
        let exif = Reader::new().read_raw(block.to_vec()).unwrap();
        let mut tags: Vec<Tag> = exif.fields().map(|f| f.tag).collect();
        tags.sort();
        let mut own = [
            Tag::Orientation,
            Tag::ColorSpace,
            Tag::PixelXDimension,
            Tag::PixelYDimension,
        ];
        own.sort();
        assert_eq!(tags, own);
    }

    #[test]
    fn an_exif_block_that_wont_read_is_never_copied() {
        let camera = camera_block();
        // Cut short, and with the first IFD pointing past the end.
        let mut pointing_away = camera.clone();
        pointing_away[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
        for damaged in [
            camera[..camera.len() / 2].to_vec(),
            pointing_away,
            b"junk".to_vec(),
        ] {
            let (block, left_out) =
                exif_with(Some(&damaged), SHRUNK, &MetadataChoices::default()).unwrap();
            assert_eq!(left_out, [LeftOut::Exif]);
            only_own(&block);
            assert!(!holds(&block, BODY_SERIAL.as_bytes()));
        }
    }

    #[test]
    fn maker_notes_that_wont_read_are_left_out() {
        let mut fields = camera_fields();
        let notes_at = fields.iter().position(|f| f.tag == Tag::MakerNote).unwrap();
        fields[notes_at].value = Value::Undefined(b"NIKON\0\x02\x10\0\0SERIAL-IN-HERE".to_vec(), 0);
        let camera = block_of(&fields);
        let (block, left_out) = exif_with(Some(&camera), SHRUNK, &removing(&[])).unwrap();
        assert_eq!(left_out, [LeftOut::MakerNotes]);
        let exif = Reader::new().read_raw(block.clone()).unwrap();
        assert!(notes(&exif).is_none() && !holds(&block, b"SERIAL-IN-HERE"));
        assert!(has(&exif, Tag::Model));
        // Nothing is said of notes the user removed anyway.
        let removed = removing(&[Metadata::MakerNotes]);
        assert_eq!(exif_with(Some(&camera), SHRUNK, &removed).unwrap().1, []);
    }

    #[test]
    fn a_photo_without_exif_gets_only_cernos_own() {
        let (block, left_out) = exif_with(None, SHRUNK, &MetadataChoices::default()).unwrap();
        assert_eq!(left_out, []);
        only_own(&block);
    }

    #[test]
    fn a_block_too_big_for_a_jpeg_keeps_only_cernos_own() {
        let mut fields = camera_fields();
        fields.push(field(Tag::LensModel, ascii(&"x".repeat(70_000))));
        let (block, left_out) = exif_with(
            Some(&block_of(&fields)),
            SHRUNK,
            &MetadataChoices::default(),
        )
        .unwrap();
        assert_eq!(left_out, [LeftOut::Exif]);
        only_own(&block);
    }

    #[test]
    fn control_characters_in_the_credits_become_spaces() {
        let choices = MetadataChoices {
            artist: "\0 Ana\u{2028}Lima\u{7}\r\n\u{FFFF} ".into(),
            copyright: "\t\u{85}© 2026\u{1b}[31m Ana\0".into(),
            ..MetadataChoices::default()
        };
        let credits = choices.credits().unwrap();
        assert_eq!(credits.artist, "Ana Lima");
        assert_eq!(credits.copyright, "© 2026 [31m Ana");
        let (_, exif) = exported(&camera_block(), SHRUNK, &choices);
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "Ana Lima");
        // Text that's only control characters and spaces adds nothing.
        let blank = MetadataChoices {
            artist: " \0\n ".into(),
            ..MetadataChoices::default()
        };
        assert_eq!(blank.credits().unwrap().artist, "");
        let (_, exif) = exported(&camera_block(), SHRUNK, &blank);
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "The Camera's Owner");
    }

    /// The bodies of the APP1 segments in `header`, in order.
    fn segments(mut header: &[u8]) -> Vec<&[u8]> {
        let mut bodies = Vec::new();
        while let [0xFF, 0xE1, high, low, rest @ ..] = header {
            let len = usize::from(u16::from_be_bytes([*high, *low])) - 2;
            bodies.push(&rest[..len]);
            header = &rest[len..];
        }
        assert!(header.is_empty());
        bodies
    }

    /// The header's XMP, when it has one.
    fn xmp_of(header: &[u8]) -> Option<String> {
        let found = segments(header)
            .into_iter()
            .filter_map(|body| body.strip_prefix(XMP_NAME))
            .map(|xmp| String::from_utf8(xmp.to_vec()).unwrap())
            .collect::<Vec<_>>();
        assert!(found.len() <= 1);
        found.into_iter().next()
    }

    /// The text of each element named `name` in `xmp`, unescaped.
    fn texts(xmp: &str, name: &str) -> Vec<String> {
        use quick_xml::events::Event;
        let mut reader = quick_xml::Reader::from_str(xmp);
        let (mut text, mut found) = (None::<String>, Vec::new());
        loop {
            let before = reader.buffer_position() as usize;
            let event = reader.read_event().unwrap();
            let after = reader.buffer_position() as usize;
            match event {
                Event::Start(e) if e.name().as_ref() == name => {
                    text = Some(String::new());
                }
                Event::Text(_) | Event::GeneralRef(_) => {
                    if let Some(text) = &mut text {
                        text.push_str(&quick_xml::escape::unescape(&xmp[before..after]).unwrap());
                    }
                }
                Event::End(_) => found.extend(text.take()),
                Event::Eof => return found,
                _ => {}
            }
        }
    }

    fn header_with(choices: &MetadataChoices) -> Vec<u8> {
        let credits = choices.credits().unwrap();
        header(Some(camera_block()), SHRUNK, &choices.remove, &credits).0
    }

    #[test]
    fn the_header_holds_the_exif_then_the_credits_in_xmp() {
        let set = MetadataChoices {
            artist: "Ana <\"AL\"> & Lima".into(),
            copyright: "© 2026 Ana Lima's".into(),
            ..MetadataChoices::default()
        };
        let header = header_with(&set);
        let bodies = segments(&header);
        assert_eq!(bodies.len(), 2);
        let exif = Reader::new()
            .read_raw(bodies[0].strip_prefix(b"Exif\0\0").unwrap().to_vec())
            .unwrap();
        assert_eq!(text(&exif, Tag::Artist).unwrap(), set.artist);
        let xmp = xmp_of(&header).unwrap();
        assert_eq!(
            texts(&xmp, "rdf:li"),
            [set.artist.as_str(), set.copyright.as_str()]
        );
        assert!(xmp.contains("<dc:creator>") && xmp.contains("<dc:rights>"));
        // Each is left out of the XMP when it isn't set.
        let copyright_only = MetadataChoices {
            artist: String::new(),
            ..set.clone()
        };
        let xmp = xmp_of(&header_with(&copyright_only)).unwrap();
        assert!(!xmp.contains("dc:creator"));
        assert_eq!(texts(&xmp, "rdf:li"), [set.copyright.as_str()]);
    }

    #[test]
    fn without_credits_the_header_has_no_xmp() {
        let header = header_with(&MetadataChoices::default());
        assert_eq!(xmp_of(&header), None);
        let bodies = segments(&header);
        assert_eq!(bodies.len(), 1);
        // The camera's own credits stay in the EXIF, and aren't put in XMP.
        let exif = Reader::new()
            .read_raw(bodies[0].strip_prefix(b"Exif\0\0").unwrap().to_vec())
            .unwrap();
        assert_eq!(text(&exif, Tag::Artist).unwrap(), "The Camera's Owner");
    }

    #[test]
    fn credits_past_the_limit_are_an_error() {
        let at_limit = MetadataChoices {
            artist: "é".repeat(MOST_CREDIT_CHARS),
            copyright: "©".repeat(MOST_CREDIT_CHARS),
            ..MetadataChoices::default()
        };
        let (block, _) = exif_with(None, SHRUNK, &at_limit).unwrap();
        let exif = Reader::new().read_raw(block).unwrap();
        assert_eq!(text(&exif, Tag::Artist).unwrap(), at_limit.artist);
        for (artist, copyright, what) in [
            (
                "é".repeat(MOST_CREDIT_CHARS + 1),
                String::new(),
                "artist name",
            ),
            (String::new(), "x".repeat(70_000), "copyright line"),
        ] {
            let long = MetadataChoices {
                artist,
                copyright,
                ..MetadataChoices::default()
            };
            let e = exif_with(None, SHRUNK, &long).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidInput);
            assert!(e.to_string().contains(what), "{e}");
        }
    }
}
