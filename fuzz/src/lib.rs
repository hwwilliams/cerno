//! What Cerno's fuzz tests share: the small files they start from, the folder they write files to,
//! and the rule for which panics count as crashes (#156).

use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

use cerno_core::{Photo, pair};
use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use turbojpeg::{Compressor, Image, PixelFormat};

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
    with_blocks(&solid_jpeg(48, 32, [40, 120, 200]), |out| {
        segment(out, 0xE1, &exif_block(&camera_fields(48, 32, 6)));
        flashpix(out, &solid_jpeg(24, 16, [40, 120, 200]));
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
    let (width, height) = RAW_SIZE;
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
