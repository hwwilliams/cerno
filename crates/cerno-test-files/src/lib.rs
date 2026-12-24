//! Small photo files made in code, for Cerno's benchmarks and fuzz tests. None comes from the
//! sample photos (D-20). Each maker returns the file's bytes, for the caller to write where it
//! likes.

use std::io::Cursor;

use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use turbojpeg::{Compressor, Image, PixelFormat};

/// A JPEG of `width` × `height` pixels, all one colour.
pub fn solid_jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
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
    let colour = [40, 120, 200];
    with_blocks(&solid_jpeg(width, height, colour), |out| {
        let fields = camera_fields(u32_of(width), u32_of(height), 6);
        segment(out, 0xE1, &exif_block(&fields));
        if let Some((w, h)) = preview {
            flashpix(out, &solid_jpeg(w, h, colour));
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
    assert!(width > 120 && height > 12, "the raw keeps some pixels");
    // The EXIF has to come right after the start of the preview, where rawler looks for it.
    let preview = with_blocks(&solid_jpeg(36, 24, [120, 120, 120]), |out| {
        segment(out, 0xE1, &exif_block(&camera_fields(36, 24, 1)));
    });
    let mut raf = raf(&preview, None);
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
    let ascii = |text: &str| Value::Ascii(vec![text.as_bytes().to_vec()]);
    let rational = |num, denom| Value::Rational(vec![Rational { num, denom }]);
    let fields = [
        (Tag::Make, ascii("FUJIFILM")),
        (Tag::Model, ascii("X-T5")),
        (Tag::Orientation, Value::Short(vec![orientation])),
        (Tag::DateTimeOriginal, ascii("2026:12:20 13:25:48")),
        (Tag::OffsetTimeOriginal, ascii("+01:00")),
        (Tag::ExposureTime, rational(1, 250)),
        (Tag::FNumber, rational(56, 10)),
        (Tag::PhotographicSensitivity, Value::Short(vec![400])),
        (Tag::FocalLength, rational(230, 10)),
        (Tag::LensModel, ascii("XF23mmF1.4 R LM WR")),
        (Tag::PixelXDimension, Value::Long(vec![width])),
        (Tag::PixelYDimension, Value::Long(vec![height])),
        (Tag::MakerNote, Value::Undefined(maker_notes(), 0)),
    ];
    let field = |(tag, value)| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    fields.into_iter().map(field).collect()
}

/// Fujifilm maker notes with the details Cerno reads from them: the film simulation, the focus
/// point, the frame of a burst and the dynamic range.
fn maker_notes() -> Vec<u8> {
    let tags: &[(u16, &[u16])] = &[
        // Saturation, then the film simulation: Classic Chrome.
        (0x1003, &[0]),
        (0x1401, &[0x600]),
        // The focus point, as a pixel.
        (0x1023, &[20, 12]),
        // The frame of a burst, and the camera's count of photos.
        (0x1101, &[2]),
        (0x1438, &[1234]),
        // The dynamic range: DR200, set by hand.
        (0x140b, &[0]),
        (0x1403, &[200]),
    ];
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
    note.extend(0u32.to_le_bytes());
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
