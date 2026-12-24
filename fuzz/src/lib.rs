//! What Cerno's fuzz tests share: the small files they start from, the folder they write files to,
//! and the rule for which panics count as crashes (#156).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

use cerno_core::{Photo, pair};
use exif::experimental::Writer;
use exif::{Field, In, Rational, SRational, Tag, Value};
use turbojpeg::{Compressor, Image, PixelFormat};

pub mod export;
pub mod read;
pub mod settings;
pub mod sidecar;

/// The folder this process writes its files to, under the crate's own `target`. Cerno's readers
/// take paths, so each input goes to a file first. The folder is on disk, since `/tmp` may be
/// memory that other programs need.
pub fn scratch() -> &'static Path {
    static SCRATCH: OnceLock<PathBuf> = OnceLock::new();
    SCRATCH.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/scratch")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&dir).expect("the scratch folder can be made");
        dir
    })
}

/// The photo made of `files`, each a name and its bytes, written to the folder `dir` in the
/// scratch folder.
pub fn photo(dir: &str, files: &[(&str, &[u8])]) -> Photo {
    let dir = scratch().join(dir);
    std::fs::create_dir_all(&dir).expect("the folder can be made");
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).expect("the file can be written");
    }
    let mut photos = pair(files.iter().map(|(name, _)| dir.join(name)));
    assert_eq!(photos.len(), 1, "the files make one photo");
    photos.remove(0)
}

/// Makes a panic count as a crash unless rawler raised it. Cerno catches rawler's panics on
/// purpose (`develop.rs`), and a raw that won't develop then shows its preview. libFuzzer's own
/// hook reports and aborts on every panic, so it's passed only the others. A panic in Cerno's code
/// still aborts the run, even where Cerno catches it.
///
/// A panic counts as rawler's when rawler's code is on the stack. Where it was raised isn't
/// enough, since rawler's calls into other crates, such as byteorder, panic in those. A frame
/// that was inlined shows only its function's bare name, so a line with rawler's source folder
/// in Cargo's registry counts too. A checkout's own folder could be named `rawler-…`.
pub fn crash_on_panics_outside_rawler() {
    static SET: Once = Once::new();
    SET.call_once(|| {
        let libfuzzer = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let stack = std::backtrace::Backtrace::force_capture().to_string();
            let in_rawler = |line: &str| {
                line.contains(" rawler::")
                    || (line.contains("/registry/src/") && line.contains("/rawler-"))
            };
            if !stack.lines().any(in_rawler) {
                libfuzzer(info);
            }
        }));
    });
}

/// The files the fuzz tests start from, as the test, the file's name and its bytes. Most are made
/// here, and the rest are files that broke a fuzz test before. None comes from the sample photos
/// (D-20).
pub fn seeds() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let mut seeds = vec![
        ("jpeg", "plain.jpg", solid_jpeg(24, 16, [180, 90, 40])),
        ("jpeg", "camera.jpg", camera_jpeg()),
        ("raf", "preview.raf", raf(&camera_jpeg(), None)),
        ("raf", "claims-a-raw.raf", camera_raf()),
        ("develop", "x-t5.raf", developable_raf()),
    ];
    for (name, choices, file) in export::seeds() {
        seeds.push(("export", name, [&choices.bytes()[..], &file].concat()));
    }
    // Each sidecar starts with the byte that picks the mark and the turn to write.
    for (name, pick, xml) in sidecar::SEEDS {
        seeds.push(("sidecar", name, [&[pick], xml.as_bytes()].concat()));
    }
    for (name, data) in sidecar::FOUND {
        seeds.push(("sidecar", name, data.to_vec()));
    }
    for (name, text) in settings::SEEDS {
        seeds.push(("settings", name, text.as_bytes().to_vec()));
    }
    seeds
}

/// A JPEG of `width` × `height` pixels, all one colour.
fn solid_jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
    let pixels: Vec<u8> = rgb.into_iter().cycle().take(width * height * 3).collect();
    let mut c = Compressor::new().expect("turbojpeg starts");
    c.set_quality(90).expect("the quality is in range");
    let image = Image {
        pixels: pixels.as_slice(),
        width,
        pitch: width * 3,
        height,
        format: PixelFormat::RGB,
    };
    c.compress_to_vec(image).expect("the picture encodes")
}

/// A JPEG as a Fujifilm camera writes one: EXIF with the shot details and maker notes first, then
/// FlashPix blocks holding a smaller preview, then the picture.
pub fn camera_jpeg() -> Vec<u8> {
    exif_jpeg(48, 32, [40, 120, 200], &camera_fields(48, 32, 6), true)
}

/// A JPEG of `width` × `height` pixels, all one colour, whose EXIF holds `fields`. With
/// `flashpix`, FlashPix blocks after the EXIF hold a preview half its size, as a Fujifilm camera
/// writes one.
fn exif_jpeg(
    width: usize,
    height: usize,
    rgb: [u8; 3],
    fields: &[Field],
    flashpix: bool,
) -> Vec<u8> {
    with_blocks(&solid_jpeg(width, height, rgb), |out| {
        segment(out, 0xE1, &exif_block(fields));
        if flashpix {
            self::flashpix(out, &solid_jpeg(width / 2, height / 2, rgb));
        }
    })
}

/// `jpeg` with the blocks that `add` writes put in right after its start marker.
fn with_blocks(jpeg: &[u8], add: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    add(&mut out);
    out.extend(&jpeg[2..]);
    out
}

/// A RAF holding `camera_jpeg` as its preview, whose header directory says the raw is 400 × 300.
pub fn camera_raf() -> Vec<u8> {
    raf(&camera_jpeg(), Some((400, 300)))
}

/// A RAF holding `preview`. With `raw`, its header directory says the raw is that width and
/// height, though it holds no raw data.
pub fn raf(preview: &[u8], raw: Option<(u16, u16)>) -> Vec<u8> {
    let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
    // The header ends with where the preview, the header directory and the raw data are, and
    // how long each is.
    raf.resize(108, 0);
    append(&mut raf, 84, preview);
    if let Some((width, height)) = raw {
        append(&mut raf, 92, &raf_directory(&[(0x111, &[height, width])]));
    }
    raf
}

/// The width and height of the raw in `developable_raf`. rawler cuts 120 px off the right of an
/// X-T5's raw, 5 off the top and 7 off the bottom, and the rest is enough for Markesteijn's filter.
const RAW_SIZE: (u16, u16) = (168, 60);

/// A RAF from an X-T5 that rawler develops: a header directory with the raw's size and white
/// balance, and 16-bit raw data that isn't compressed.
fn developable_raf() -> Vec<u8> {
    // The EXIF has to come right after the start of the preview, where rawler looks for it.
    raf_with_raw(&exif_jpeg(
        36,
        24,
        [120; 3],
        &camera_fields(36, 24, 1),
        false,
    ))
}

/// A RAF from an X-T5 holding `preview` and a raw that rawler develops, as in `developable_raf`.
/// The preview's EXIF has to name the camera.
fn raf_with_raw(preview: &[u8]) -> Vec<u8> {
    let (width, height) = RAW_SIZE;
    let mut raf = raf(preview, None);
    let directory = raf_directory(&[
        (0x100, &[height, width]),
        // The part the camera keeps: its top and left, then its height and width.
        (0x110, &[5, 0]),
        (0x111, &[height - 12, width - 120]),
        // Green, red, green and blue.
        (0x2ff0, &[302, 500, 302, 650]),
    ]);
    append(&mut raf, 92, &directory);
    let data: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| 1024 + (x * 37 + y * 91) % 4096))
        .flat_map(u16::to_be_bytes)
        .collect();
    append(&mut raf, 100, &data);
    raf
}

/// The EXIF fields of a photo `width` × `height` from an X-T5, turned by `orientation`, with the
/// shot details Cerno shows and the maker notes it reads.
fn camera_fields(width: u32, height: u32, orientation: u16) -> Vec<Field> {
    let notes = notes(CAMERA_NOTES);
    let fields = camera_values(width, height, orientation, notes);
    fields.into_iter().map(field).collect()
}

/// The tags and values of `camera_fields`, with `notes` as the maker notes.
fn camera_values(width: u32, height: u32, orientation: u16, notes: Vec<u8>) -> Vec<(Tag, Value)> {
    vec![
        (Tag::Make, ascii("FUJIFILM")),
        (Tag::Model, ascii("X-T5")),
        (Tag::Orientation, Value::Short(vec![orientation])),
        (Tag::DateTimeOriginal, ascii("2026:12:20 13:25:48")),
        (Tag::OffsetTimeOriginal, ascii("+01:00")),
        (Tag::ExposureTime, rationals(&[(1, 250)])),
        (Tag::FNumber, rationals(&[(56, 10)])),
        (Tag::PhotographicSensitivity, Value::Short(vec![400])),
        (Tag::FocalLength, rationals(&[(230, 10)])),
        (Tag::LensModel, ascii("XF23mmF1.4 R LM WR")),
        (Tag::PixelXDimension, Value::Long(vec![width])),
        (Tag::PixelYDimension, Value::Long(vec![height])),
        (Tag::MakerNote, Value::Undefined(notes, 0)),
    ]
}

fn ascii(text: &str) -> Value {
    Value::Ascii(vec![text.as_bytes().to_vec()])
}

fn srational(num: i32, denom: i32) -> Value {
    Value::SRational(vec![SRational { num, denom }])
}

fn rationals(values: &[(u32, u32)]) -> Value {
    Value::Rational(
        values
            .iter()
            .map(|&(num, denom)| Rational { num, denom })
            .collect(),
    )
}

/// A field of the EXIF's main IFD, or of the IFD that the tag belongs in under it.
fn field((tag, value): (Tag, Value)) -> Field {
    Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    }
}

/// The fields of a photo `width` × `height` from an X-T5 that carries everything an export can
/// remove. That's `camera_fields` with every tag of each choice in Settings, a GPS location and its
/// time, the camera's artist and copyright, and a focus point. Its maker notes hold a serial
/// number, the camera's and the lens's tags, the names of faces and a focus point as well.
fn private_fields(width: u32, height: u32) -> Vec<Field> {
    let private: &[(u16, u16, &[u8])] = &[
        (0x0010, 2, b"FF02B4SECRET0001 Y0001\0"),
        // The lens's shortest and longest focal lengths, and its widest aperture at each.
        (0x1404, 5, &[23, 0, 0, 0, 1, 0, 0, 0]),
        (0x1405, 5, &[23, 0, 0, 0, 1, 0, 0, 0]),
        (0x1406, 5, &[14, 0, 0, 0, 10, 0, 0, 0]),
        (0x1407, 5, &[14, 0, 0, 0, 10, 0, 0, 0]),
        // The camera's model, in two tags.
        (0x1447, 2, b"X-T5\0"),
        (0x1448, 2, b"X-T5\0"),
        (0x4282, 7, b"Ada Lovelace 1815-12-10"),
    ];
    let notes = notes(&[CAMERA_NOTES, private].concat());
    let mut values = camera_values(width, height, 1, notes);
    values.extend([
        (Tag::Software, ascii("Digital Camera X-T5 Ver5.00")),
        (Tag::Artist, ascii("Camera Owner")),
        (Tag::Copyright, ascii("Camera Owner's copyright")),
        (Tag::BodySerialNumber, ascii("BODYSECRET0001")),
        (Tag::LensSerialNumber, ascii("LENSSECRET0001")),
        (Tag::LensMake, ascii("FUJIFILM")),
        (
            Tag::LensSpecification,
            rationals(&[(23, 1), (23, 1), (14, 10), (14, 10)]),
        ),
        (Tag::MaxApertureValue, rationals(&[(97, 100)])),
        (Tag::FocalLengthIn35mmFilm, Value::Short(vec![35])),
        (Tag::ShutterSpeedValue, srational(797, 100)),
        (Tag::ApertureValue, rationals(&[(497, 100)])),
        (Tag::BrightnessValue, srational(-120, 100)),
        (Tag::ExposureBiasValue, srational(-1, 3)),
        (Tag::ExposureProgram, Value::Short(vec![3])),
        (Tag::ExposureMode, Value::Short(vec![0])),
        (Tag::MeteringMode, Value::Short(vec![5])),
        (Tag::SensitivityType, Value::Short(vec![2])),
        (Tag::StandardOutputSensitivity, Value::Long(vec![400])),
        (Tag::RecommendedExposureIndex, Value::Long(vec![400])),
        (Tag::ISOSpeed, Value::Long(vec![400])),
        (Tag::ISOSpeedLatitudeyyy, Value::Long(vec![400])),
        (Tag::ISOSpeedLatitudezzz, Value::Long(vec![400])),
        (Tag::DateTime, ascii("2026:12:20 13:25:48")),
        (Tag::DateTimeDigitized, ascii("2026:12:20 13:25:48")),
        (Tag::OffsetTime, ascii("+01:00")),
        (Tag::OffsetTimeDigitized, ascii("+01:00")),
        (Tag::SubSecTime, ascii("123")),
        (Tag::SubSecTimeOriginal, ascii("123")),
        (Tag::SubSecTimeDigitized, ascii("123")),
        (Tag::SubjectArea, Value::Short(vec![24, 16, 8, 8])),
        (Tag::GPSLatitudeRef, ascii("N")),
        (
            Tag::GPSLatitude,
            rationals(&[(51, 1), (30, 1), (2604, 100)]),
        ),
        (Tag::GPSLongitudeRef, ascii("W")),
        (Tag::GPSLongitude, rationals(&[(0, 1), (7, 1), (3972, 100)])),
        (Tag::GPSAltitude, rationals(&[(35, 1)])),
        (Tag::GPSDateStamp, ascii("2026:12:20")),
        (Tag::GPSTimeStamp, rationals(&[(12, 1), (25, 1), (48, 1)])),
    ]);
    values.into_iter().map(field).collect()
}

/// A JPEG `width` × `height` whose EXIF holds `private_fields`. With `preview`, FlashPix blocks
/// after the EXIF hold a smaller preview, as in `exif_jpeg`.
pub fn private_jpeg(width: usize, height: usize, preview: bool) -> Vec<u8> {
    let fields = private_fields(width as u32, height as u32);
    exif_jpeg(width, height, [200, 80, 60], &fields, preview)
}

/// A RAF from an X-T5 with a raw that rawler develops, as in `developable_raf`. Its preview is a
/// `private_jpeg` that's smaller than the raw.
pub fn private_raf() -> Vec<u8> {
    raf_with_raw(&private_jpeg(36, 24, false))
}

/// The entries of Fujifilm maker notes with the details Cerno reads from them: the film
/// simulation, the focus point, the frame of a burst and the dynamic range. Each is a tag, a TIFF
/// type and the values' bytes, as `notes` takes them.
const CAMERA_NOTES: &[(u16, u16, &[u8])] = &[
    // Saturation, then the film simulation: Classic Chrome.
    (0x1003, 3, &[0, 0]),
    (0x1401, 3, &[0x00, 0x06]),
    // The focus point, as a pixel.
    (0x1023, 3, &[20, 0, 12, 0]),
    // The frame of a burst, and the camera's count of photos: 1234.
    (0x1101, 3, &[2, 0]),
    (0x1438, 3, &[0xD2, 0x04]),
    // The dynamic range: DR200, set by hand.
    (0x140b, 3, &[0, 0]),
    (0x1403, 3, &[200, 0]),
];

/// Fujifilm maker notes holding `entries`: each a tag, a TIFF type and the values' bytes. A value
/// of up to 4 bytes goes in its entry, padded with zeros. A longer one goes after the IFD.
fn notes(entries: &[(u16, u16, &[u8])]) -> Vec<u8> {
    let size = |kind| match kind {
        3 => 2,
        5 => 8,
        _ => 1,
    };
    let mut note = b"FUJIFILM".to_vec();
    note.extend(12u32.to_le_bytes());
    note.extend((entries.len() as u16).to_le_bytes());
    let data_start = note.len() + 12 * entries.len() + 4;
    let mut data: Vec<u8> = Vec::new();
    for &(tag, kind, value) in entries {
        note.extend(tag.to_le_bytes());
        note.extend(kind.to_le_bytes());
        note.extend(((value.len() / size(kind)) as u32).to_le_bytes());
        if value.len() <= 4 {
            note.extend(value);
            note.extend(vec![0; 4 - value.len()]);
        } else {
            note.extend(((data_start + data.len()) as u32).to_le_bytes());
            data.extend(value);
        }
    }
    note.extend(0u32.to_le_bytes());
    note.extend(data);
    note
}

/// An APP1 block's contents: the EXIF holding `fields`, little-endian as Fujifilm writes it.
/// rawler reads the maker notes in the EXIF's byte order, so a big-endian EXIF would make it read
/// the notes' counts backwards.
fn exif_block(fields: &[Field]) -> Vec<u8> {
    let mut w = Writer::new();
    for field in fields {
        w.push_field(field);
    }
    let mut tiff = Cursor::new(Vec::new());
    w.write(&mut tiff, true).expect("the EXIF writes");
    [b"Exif\0\0".as_slice(), &tiff.into_inner()].concat()
}

/// FlashPix blocks holding `preview`, as a Fujifilm camera stores one in its JPEGs. The preview
/// is split over two blocks.
fn flashpix(out: &mut Vec<u8>, preview: &[u8]) {
    let utf16 = |s: &str| -> Vec<u8> {
        (s.encode_utf16().chain([0]))
            .flat_map(u16::to_le_bytes)
            .collect()
    };
    // The camera writes a header before the JPEG.
    let stream = [vec![0u8; 47], preview.to_vec()].concat();
    let mut list = vec![0, 1, 0, 2];
    list.extend(u32::MAX.to_be_bytes());
    list.push(0);
    list.extend(utf16("/FUJIFILM"));
    list.extend([0x9B; 16]);
    list.extend((stream.len() as u32).to_be_bytes());
    list.push(0);
    list.extend(utf16("/FUJIFILM/Preview"));
    segment(out, 0xE2, &[b"FPXR\0".as_slice(), &list].concat());
    let part = stream.len().div_ceil(2);
    for (n, chunk) in stream.chunks(part).enumerate() {
        let mut block = b"FPXR\0".to_vec();
        block.extend([0, 2, 0, 1]);
        block.extend(((n * part) as u32).to_be_bytes());
        block.extend(chunk);
        segment(out, 0xE2, &block);
    }
}

/// A RAF's header directory: a count, then each entry's tag, length and shorts, big-endian.
fn raf_directory(entries: &[(u16, &[u16])]) -> Vec<u8> {
    let mut out = (entries.len() as u32).to_be_bytes().to_vec();
    for (tag, values) in entries {
        out.extend(tag.to_be_bytes());
        out.extend((values.len() as u16 * 2).to_be_bytes());
        out.extend(values.iter().flat_map(|v| v.to_be_bytes()));
    }
    out
}

/// A JPEG block with this marker and contents.
fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
    out.extend([0xFF, marker]);
    out.extend(((body.len() + 2) as u16).to_be_bytes());
    out.extend(body);
}

/// Adds `block` to the end of a RAF, and writes where it starts and how long it is to the header at
/// `at`, big-endian.
fn append(raf: &mut Vec<u8>, at: usize, block: &[u8]) {
    let u32_of = |n: usize| u32::try_from(n).expect("the seed is small").to_be_bytes();
    let start = u32_of(raf.len());
    raf[at..at + 4].copy_from_slice(&start);
    raf[at + 4..at + 8].copy_from_slice(&u32_of(block.len()));
    raf.extend(block);
}

#[cfg(test)]
mod tests {
    use super::*;
    use cerno_core::{Size, develop_picture, load_picture, make_thumbnail, shot_details};

    /// A seed that Cerno refuses at the start would leave the fuzzer far from the code it tests.
    #[test]
    fn the_camera_jpeg_gives_details_a_thumbnail_and_a_picture() {
        let jpeg = camera_jpeg();
        let photo = photo("seed-jpeg", &[("x.JPG", &jpeg)]);
        let details = shot_details(&photo).unwrap();
        assert_eq!(details.film_simulation.as_deref(), Some("Classic Chrome"));
        assert!(details.focus.is_some() && details.frame.is_some());
        let thumbnail = make_thumbnail(&photo).unwrap();
        // Turned by the orientation.
        assert!(thumbnail.height > thumbnail.width);
        load_picture(&photo, Size::long_side(100)).unwrap();
    }

    #[test]
    fn the_raf_shows_its_preview() {
        let raf = camera_raf();
        let photo = photo("seed-raf", &[("x.RAF", &raf)]);
        assert!(shot_details(&photo).unwrap().iso.is_some());
        make_thumbnail(&photo).unwrap();
        let picture = load_picture(&photo, Size::long_side(1000)).unwrap();
        assert_eq!(picture.preview, Some(48));
    }

    #[test]
    fn the_x_t5_raf_develops() {
        let raf = developable_raf();
        let photo = photo("seed-develop", &[("x.RAF", &raf)]);
        let picture = develop_picture(&photo, Size::long_side(1000), true).unwrap();
        assert!(picture.rgb.width > 0);
    }
}
