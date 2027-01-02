//! Small photo files made in code, for Cerno's benchmarks and fuzz tests. None comes from the
//! sample photos (D-20). Each maker returns the file's bytes, for the caller to write where it
//! likes. The crate also says where the sample photos are, for the tests that read them.

use std::io::Cursor;
use std::path::{Path, PathBuf};

use exif::experimental::Writer;
use exif::{Field, In, Rational, SRational, Tag, Value};
use turbojpeg::{Compressor, Image, PixelFormat};

/// The folder of the owner's sample photos, which git doesn't hold (D-20): `CERNO_SAMPLES`, or
/// `test-photos` at the repo root. `CERNO_SAMPLES` needs a full path, since cargo runs each test
/// in its own crate's folder.
pub fn sample_folder() -> PathBuf {
    std::env::var_os("CERNO_SAMPLES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos"),
        Into::into,
    )
}

/// A JPEG of `width` × `height` pixels, all one colour.
pub fn solid_jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
    let pixels: Vec<u8> = rgb.into_iter().cycle().take(width * height * 3).collect();
    picture_jpeg(width, height, &pixels)
}

/// A gray JPEG of `width` × `height` pixels. A big one takes a third of the memory of a colour one
/// to make.
pub fn gray_jpeg(width: usize, height: usize) -> Vec<u8> {
    let image = Image {
        pixels: vec![128; width * height],
        width,
        pitch: width,
        height,
        format: PixelFormat::GRAY,
    };
    let jpeg = turbojpeg::compress(image.as_deref(), 90, turbojpeg::Subsamp::Gray);
    jpeg.expect("the picture encodes").to_vec()
}

/// A progressive colour JPEG of `width` × `height` pixels, all gray, with colour at every pixel
/// (4:4:4). Decoding it takes 6 bytes of memory for each pixel, on top of the picture's own 3,
/// which is the most a colour JPEG asks for.
pub fn progressive_jpeg(width: usize, height: usize) -> Vec<u8> {
    let pixels = vec![128; width * height * 3];
    let mut c = Compressor::new().expect("turbojpeg starts");
    c.set_quality(90).expect("the quality is in range");
    c.set_subsamp(turbojpeg::Subsamp::None)
        .expect("4:4:4 is offered");
    c.set_progressive(true).expect("progressive is offered");
    let image = Image {
        pixels: pixels.as_slice(),
        width,
        pitch: width * 3,
        height,
        format: PixelFormat::RGB,
    };
    c.compress_to_vec(image).expect("the picture encodes")
}

/// A GIF of `width` × `height` pixels, with a frame for each of `colours`, all one colour.
pub fn gif(width: u16, height: u16, colours: &[[u8; 3]]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = gif::Encoder::new(&mut file, width, height, &[]).expect("the GIF starts");
    for colour in colours {
        let pixels = vec![0; usize::from(width) * usize::from(height)];
        let frame = gif::Frame::from_palette_pixels(width, height, pixels, *colour, None);
        encoder.write_frame(&frame).expect("the frame encodes");
    }
    drop(encoder);
    file
}

/// A PNG of `width` × `height` pixels, all one colour.
pub fn png(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut file = Vec::new();
    let mut encoder = png::Encoder::new(&mut file, width, height);
    encoder.set_color(png::ColorType::Rgb);
    let mut writer = encoder.write_header().expect("the PNG starts");
    let pixels = rgb.repeat(width as usize * height as usize);
    (writer.write_image_data(&pixels)).expect("the picture encodes");
    writer.finish().expect("the PNG ends");
    file
}

/// A BMP of `width` × `height` pixels, all one colour, with 24 bits each.
pub fn bmp(width: u32, height: u32, [r, g, b]: [u8; 3]) -> Vec<u8> {
    let mut row = [b, g, r].repeat(width as usize);
    row.resize(row.len().next_multiple_of(4), 0);
    let pixels = row.repeat(height as usize);
    let length = pixels.len() as u32;
    let mut file = b"BM".to_vec();
    // The file's length, a gap, where the pixels start, and the length of the header from here.
    file.extend(
        [54 + length, 0, 54, 40, width, height]
            .map(u32::to_le_bytes)
            .concat(),
    );
    file.extend([1u16, 24].map(u16::to_le_bytes).concat());
    // Not packed, then the pixels' length, their size in print twice, and no palette.
    file.extend([0, length, 0, 0, 0, 0].map(u32::to_le_bytes).concat());
    file.extend(pixels);
    file
}

/// An ICO that holds `pictures`, each with the width, height and bits per pixel that the ICO gives for
/// it.
pub fn ico(pictures: &[(u8, u8, u8, Vec<u8>)]) -> Vec<u8> {
    let mut file = vec![0, 0, 1, 0, pictures.len() as u8, 0];
    let mut offset = 6 + 16 * pictures.len();
    for (width, height, bits, picture) in pictures {
        file.extend([*width, *height, 0, 0, 1, 0, *bits, 0]);
        file.extend(
            [picture.len(), offset]
                .map(|n| (n as u32).to_le_bytes())
                .concat(),
        );
        offset += picture.len();
    }
    file.extend(pictures.iter().flat_map(|(.., picture)| picture));
    file
}

/// A picture as `bmp` makes it, in the form that an ICO holds: with no file header, twice the height,
/// and a mask after it, which here hides nothing.
pub fn ico_bitmap(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut picture = bmp(width, height, rgb).split_off(14);
    picture[8..12].copy_from_slice(&(height * 2).to_le_bytes());
    let mask = width.div_ceil(32) * 4 * height;
    picture.resize(picture.len() + mask as usize, 0);
    picture
}

/// An SVG of `width` × `height`, with `parts` in it.
pub fn svg(width: u32, height: u32, parts: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{parts}</svg>"#
    )
}

/// The parts of a 200 × 100 SVG that takes minutes to draw: thousands of shapes as big as the picture,
/// each blurred.
pub fn slow_svg_parts() -> String {
    let blur = r#"<filter id="b"><feGaussianBlur stdDeviation="50"/></filter>"#;
    let shape = r##"<path filter="url(#b)" d="M0 0H200V100H0Z"/>"##;
    format!("{blur}{}", shape.repeat(5000))
}

/// A WebP of `width` × `height` pixels, all one colour.
pub fn webp(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut file = Vec::new();
    let pixels = rgb.repeat(width as usize * height as usize);
    let encoder = image_webp::WebPEncoder::new(&mut file);
    (encoder.encode(&pixels, width, height, image_webp::ColorType::Rgb8))
        .expect("the picture encodes");
    file
}

/// A lossy WebP of `width` × `height` pixels, all one colour, with alpha.
pub fn lossy_webp(width: u32, height: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut file = Vec::new();
    let pixels = rgba.repeat(width as usize * height as usize);
    let mut encoder = image_webp::WebPEncoder::new(&mut file);
    let mut params = image_webp::EncoderParams::default();
    params.use_lossy = true;
    encoder.set_params(params);
    (encoder.encode(&pixels, width, height, image_webp::ColorType::Rgba8))
        .expect("the picture encodes");
    file
}

/// A JPEG of `width` × `height` pixels, with the RGB `pixels` given row by row.
pub fn picture_jpeg(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    assert_eq!(
        pixels.len(),
        width * height * 3,
        "three bytes for each pixel"
    );
    let mut c = Compressor::new().expect("turbojpeg starts");
    c.set_quality(90).expect("the quality is in range");
    let image = Image {
        pixels,
        width,
        pitch: width * 3,
        height,
        format: PixelFormat::RGB,
    };
    c.compress_to_vec(image).expect("the picture encodes")
}

/// A small JPEG as a Fujifilm camera writes one, 48 × 32 px with a 24 × 16 px preview.
/// `camera_jpeg_of` describes it.
pub fn camera_jpeg() -> Vec<u8> {
    camera_jpeg_of(48, 32, Some((24, 16)))
}

/// A JPEG of `width` × `height` px as a Fujifilm camera writes one. EXIF with the shot details and
/// maker notes comes first. Then come FlashPix blocks holding a `preview` px picture, when there is
/// one, and then the photo. The EXIF turns it a quarter turn clockwise. An X100VI's camera JPEG
/// holds a 640 × 480 preview, and the JPEG inside its RAF holds none.
pub fn camera_jpeg_of(width: usize, height: usize, preview: Option<(usize, usize)>) -> Vec<u8> {
    let fields = camera_fields(u32_of(width), u32_of(height), 6);
    exif_jpeg(width, height, [40, 120, 200], &fields, preview)
}

/// `picture_jpeg` with EXIF from an X-T5 that holds the shot details Cerno shows and the maker
/// notes it reads. The EXIF leaves the picture upright.
pub fn upright_camera_jpeg(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    turned_camera_jpeg(width, height, pixels, 1)
}

/// `upright_camera_jpeg` whose EXIF asks for `orientation`. A camera stores a portrait wider than
/// tall and asks for the turn this way.
pub fn turned_camera_jpeg(width: usize, height: usize, pixels: &[u8], orientation: u16) -> Vec<u8> {
    let fields = camera_fields(u32_of(width), u32_of(height), orientation);
    let picture = as_a_cameras(picture_jpeg(width, height, pixels), width, height);
    with_blocks(&picture, |out| {
        segment(out, 0xE1, &exif_block(&fields));
    })
}

/// A JPEG of `width` × `height` pixels, all one colour, whose EXIF holds `fields`. With a
/// `preview` size, FlashPix blocks after the EXIF hold a preview of that size, as a Fujifilm camera
/// writes one.
fn exif_jpeg(
    width: usize,
    height: usize,
    rgb: [u8; 3],
    fields: &[Field],
    preview: Option<(usize, usize)>,
) -> Vec<u8> {
    let picture = as_a_cameras(solid_jpeg(width, height, rgb), width, height);
    with_blocks(&picture, |out| {
        segment(out, 0xE1, &exif_block(fields));
        if let Some((w, h)) = preview {
            flashpix(out, &solid_jpeg(w, h, rgb));
        }
    })
}

/// `jpeg`, `width` × `height`, as a camera's where that's possible. A picture too big for
/// `with_restart_interval` stays as it is, so Cerno takes it for one that was coded again.
fn as_a_cameras(jpeg: Vec<u8>, width: usize, height: usize) -> Vec<u8> {
    if width.div_ceil(8) * height.div_ceil(8) > 0xFFFF {
        return jpeg;
    }
    with_restart_interval(&jpeg)
}

/// `jpeg` with the block that says its picture data has restart markers, as a Fujifilm camera's
/// does. Cerno takes a JPEG without it for one that another app coded again. The interval is the
/// longest there is, so a picture of up to 65,535 blocks of 8 × 8 pixels needs no marker. A bigger
/// one would no longer decode.
pub fn with_restart_interval(jpeg: &[u8]) -> Vec<u8> {
    with_blocks(jpeg, |out| segment(out, 0xDD, &[0xFF, 0xFF]))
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

/// A small RAF from an X-T5 that rawler develops, with a raw of 168 × 60 px. rawler cuts 120 px
/// off the right of an X-T5's raw, 5 off the top and 7 off the bottom, and the rest is enough for
/// Markesteijn's filter. `developable_raf_of` describes it.
pub fn developable_raf() -> Vec<u8> {
    developable_raf_of(168, 60)
}

/// A RAF from an X-T5 that rawler develops, with a raw of `width` × `height` px: a header
/// directory with the raw's size and white balance, and 16-bit raw data that isn't compressed. The
/// raw has to be over 120 px wide and 12 px high, for the part rawler cuts off. The smallest size
/// known to develop is the 168 × 60 px of `developable_raf`.
pub fn developable_raf_of(width: u16, height: u16) -> Vec<u8> {
    // The EXIF has to come right after the start of the preview, where rawler looks for it.
    let preview = exif_jpeg(36, 24, [120; 3], &camera_fields(36, 24, 1), None);
    raf_with_raw(&preview, width, height)
}

/// A RAF from an X-T5 holding `preview` and a raw of `width` × `height` px that rawler develops,
/// as in `developable_raf_of`. The preview's EXIF has to name the camera.
fn raf_with_raw(preview: &[u8], width: u16, height: u16) -> Vec<u8> {
    assert!(width > 120 && height > 12, "the raw keeps some pixels");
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
    let level = |x: u16, y: u16| {
        let wave = (u32::from(x) * 37 + u32::from(y) * 91) % 4096;
        1024 + u16::try_from(wave).expect("under 4096")
    };
    let data: Vec<u8> = (0..height)
        .flat_map(|y| (0..width).map(move |x| level(x, y)))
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
/// after the EXIF hold a preview half its size, as a Fujifilm camera writes one.
pub fn private_jpeg(width: usize, height: usize, preview: bool) -> Vec<u8> {
    let fields = private_fields(u32_of(width), u32_of(height));
    let preview = preview.then_some((width / 2, height / 2));
    exif_jpeg(width, height, [200, 80, 60], &fields, preview)
}

/// A RAF from an X-T5 with a raw that rawler develops, as in `developable_raf`. Its preview is a
/// `private_jpeg` that's smaller than the raw.
pub fn private_raf() -> Vec<u8> {
    raf_with_raw(&private_jpeg(36, 24, false), 168, 60)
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
    list.extend(u32_of(stream.len()).to_be_bytes());
    list.push(0);
    list.extend(utf16("/FUJIFILM/Preview"));
    segment(out, 0xE2, &[b"FPXR\0".as_slice(), &list].concat());
    let part = stream.len().div_ceil(2);
    for (n, chunk) in stream.chunks(part).enumerate() {
        let mut block = b"FPXR\0".to_vec();
        block.extend([0, 2, 0, 1]);
        block.extend(u32_of(n * part).to_be_bytes());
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
    let length = u16::try_from(body.len() + 2).expect("the block fits in a JPEG segment");
    out.extend(length.to_be_bytes());
    out.extend(body);
}

/// Adds `block` to the end of a RAF, and writes where it starts and how long it is to the header at
/// `at`, big-endian.
fn append(raf: &mut Vec<u8>, at: usize, block: &[u8]) {
    let start = u32_of(raf.len()).to_be_bytes();
    raf[at..at + 4].copy_from_slice(&start);
    raf[at + 4..at + 8].copy_from_slice(&u32_of(block.len()).to_be_bytes());
    raf.extend(block);
}

fn u32_of(n: usize) -> u32 {
    u32::try_from(n).expect("the file is small")
}
