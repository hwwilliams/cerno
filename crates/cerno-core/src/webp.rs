//! Reads a WebP's picture (D-180).

use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

use image_webp::WebPDecoder;

use crate::flat::{Channels, Decoded};
use crate::picture::{invalid, pixel_count};
use crate::thumb::Rgb;
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The most bytes a colour profile or an EXIF block may have.
const MOST_METADATA: usize = 64 << 20;

/// The picture in the WebP at `path`, at its full size, and the orientation to turn it by. An
/// animated WebP gives its first frame.
pub(crate) fn whole(path: &Path, whom: For) -> io::Result<(Rgb, u16)> {
    decode(File::open(path)?, whom).map_err(invalid)
}

fn decode(file: File, whom: For) -> Result<(Rgb, u16), Error> {
    let mut decoder = WebPDecoder::new(BufReader::new(file))?;
    decoder.set_memory_limit(MOST_METADATA);
    let (width, height) = decoder.dimensions();
    let count = pixel_count(width as usize, height as usize)?;
    let _turn = whom.turn(count);
    let channels = if decoder.has_alpha() {
        Channels::Rgba
    } else {
        Channels::Rgb
    };
    let size = decoder
        .output_buffer_size()
        .ok_or("the picture is too big")?;
    let mut pixels = vec![0; size];
    decoder.read_image(&mut pixels)?;
    let decoded = Decoded {
        width,
        height,
        channels,
        pixels,
        // Damage in either leaves the picture as it is.
        icc: decoder.icc_profile().ok().flatten(),
        exif: decoder.exif_metadata().ok().flatten().map(without_name),
    };
    Ok(decoded.flat())
}

/// The EXIF block from its TIFF header on. Some programs put the name that a JPEG has before it.
fn without_name(mut exif: Vec<u8>) -> Vec<u8> {
    if exif.starts_with(b"Exif\0\0") {
        exif.drain(..6);
    }
    exif
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::tests::{ADOBE, adobe_in_srgb, near};
    use crate::picture::{Size, load_picture};
    use crate::preview::tests::{exif_block, photo};
    use crate::thumb::make_thumbnail;
    use crate::view_only::{self, Format};
    use cerno_test_files::webp;
    use exif::{Tag, Value};
    use image_webp::{ColorType, WebPEncoder};
    use moxcms::ColorProfile;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.webp");
        std::fs::write(&path, bytes).unwrap();
        Ok(view_only::picture(Format::WebP, &path, Size::long_side(100), For::Picture)?.rgb)
    }

    /// A WebP one pixel high, holding `data`, with what `add` puts in it.
    fn row(color: ColorType, data: &[u8], add: impl FnOnce(&mut WebPEncoder<&mut Vec<u8>>)) -> Rgb {
        let samples = if color == ColorType::Rgba8 { 4 } else { 3 };
        let mut file = Vec::new();
        let mut encoder = WebPEncoder::new(&mut file);
        add(&mut encoder);
        let width = (data.len() / samples) as u32;
        encoder.encode(data, width, 1, color).unwrap();
        read(&file).unwrap()
    }

    /// A chunk of a WebP: its name, its length and its `data`, made even in length.
    fn chunk(name: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut chunk = [name, &(data.len() as u32).to_le_bytes()[..], data].concat();
        chunk.resize(chunk.len().next_multiple_of(2), 0);
        chunk
    }

    fn riff(chunks: &[Vec<u8>]) -> Vec<u8> {
        chunk(b"RIFF", &[b"WEBP".to_vec(), chunks.concat()].concat())
    }

    /// The bytes of `n`, as WebP holds sizes: three of them, the lowest first.
    fn three(n: u32) -> Vec<u8> {
        n.to_le_bytes()[..3].to_vec()
    }

    #[test]
    fn a_webp_gives_a_picture_and_a_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = photo(tmp.path(), &[("a.WebP", webp(600, 300, RED))]);
        let picture = load_picture(&photo, Size::long_side(200)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (200, 100));
        assert_eq!(picture.full, (600, 300));
        assert!(picture.rgb.pixels.chunks(3).all(|pixel| pixel == RED));
        let thumbnail = make_thumbnail(&photo).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
    }

    #[test]
    fn see_through_pixels_are_on_white() {
        let data = [255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 255, 51];
        let rgb = row(ColorType::Rgba8, &data, |_| ());
        assert_eq!(rgb.pixels, [RED, WHITE, [204, 204, 255]].concat());
    }

    #[test]
    fn a_webp_with_a_profile_is_converted_to_srgb() {
        let icc = ColorProfile::new_adobe_rgb().encode().unwrap();
        let rgb = row(ColorType::Rgb8, &ADOBE, |to| to.set_icc_profile(icc));
        let got = <[u8; 3]>::try_from(rgb.pixels).unwrap();
        assert!(near(got, adobe_in_srgb()), "{got:?}");
    }

    #[test]
    fn a_webp_shows_upright_by_its_exif() {
        let exif = exif_block(&[(Tag::Orientation, Value::Short(vec![8]))]);
        for exif in [exif.clone(), [b"Exif\0\0", &exif[..]].concat()] {
            let data = [RED, BLUE].concat();
            let rgb = row(ColorType::Rgb8, &data, |to| to.set_exif_metadata(exif));
            assert_eq!((rgb.width, rgb.height), (1, 2));
            assert_eq!(rgb.pixels, [BLUE, RED].concat());
        }
    }

    #[test]
    fn an_animated_webp_shows_its_first_frame() {
        let size = [three(3), three(1)].concat();
        let frame = |colour| {
            // Its place, its size, how long it shows, and how it's drawn.
            let head = [three(0), three(0), size.clone(), three(100), vec![0]].concat();
            // The picture alone, without the file's own header.
            chunk(b"ANMF", &[head, webp(4, 2, colour)[12..].to_vec()].concat())
        };
        let animated = 1 << 1;
        let file = riff(&[
            chunk(b"VP8X", &[vec![animated, 0, 0, 0], size.clone()].concat()),
            chunk(b"ANIM", &[0; 6]),
            frame(RED),
            frame(BLUE),
        ]);
        let rgb = read(&file).unwrap();
        assert_eq!((rgb.width, rgb.height), (4, 2));
        assert_eq!(rgb.pixels, RED.repeat(8));
    }

    #[test]
    fn a_damaged_or_huge_webp_is_an_error() {
        let whole = webp(60, 40, RED);
        assert!(read(&whole).is_ok());
        assert!(read(&whole[..whole.len() / 2]).is_err());
        assert!(read(b"").is_err());
        assert!(read(b"not a WebP").is_err());
        // A small file whose header claims more pixels than a picture may have.
        let size = [three(16_000 - 1), three(16_000 - 1)].concat();
        let huge = riff(&[
            chunk(b"VP8X", &[vec![0; 4], size].concat()),
            whole[12..].to_vec(),
        ]);
        assert!(read(&huge).is_err());
    }
}
