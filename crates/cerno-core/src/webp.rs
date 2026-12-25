//! Reads a WebP's picture (D-180).

use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use image_webp::WebPDecoder;

use crate::flat::{Channels, Decoded};
use crate::picture::invalid;
use crate::thumb::Rgb;
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The most bytes a colour profile or an EXIF block may have.
const MOST_METADATA: usize = 64 << 20;

/// The picture in the WebP at `path`, at its full size, and the orientation to turn it by. An
/// animated WebP gives its first frame.
pub(crate) fn whole(path: &Path, whom: For) -> io::Result<(Rgb, u16)> {
    decode(path, whom).map_err(invalid)
}

fn decode(path: &Path, whom: For) -> Result<(Rgb, u16), Error> {
    let mut decoder = WebPDecoder::new(BufReader::new(File::open(path)?))?;
    decoder.set_memory_limit(MOST_METADATA);
    let (width, height) = decoder.dimensions();
    let _turn = whom.admit(width, height)?;
    let inner = BufReader::new(File::open(path)?);
    if !lossy_size_fits(inner, decoder.is_animated(), (width, height))? {
        return Err("the picture isn't the size the file says".into());
    }
    if decoder.is_animated() {
        // The first frame may leave a part of the picture empty, which would be black.
        decoder.set_background_color([255; 4])?;
    }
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
        // One that can't be read leaves the picture as it is.
        icc: decoder.icc_profile().ok().flatten(),
        exif: decoder.exif_metadata().ok().flatten(),
    };
    Ok(decoded.flat())
}

/// Whether the lossy picture that the decoder reads is of the `size` that the file gives for it, or
/// for its first frame. The decoder makes room for the picture's own size first and compares the two
/// later, or not at all, so a small file could take 400 MB or make it panic. A file that ends too
/// soon passes, because the decoder gives an error for that.
fn lossy_size_fits(
    mut file: impl Read + Seek,
    animated: bool,
    mut size: (u32, u32),
) -> io::Result<bool> {
    let three = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], 0]);
    file.seek(SeekFrom::Start(12))?;
    let (mut in_frame, mut after_alpha) = (false, false);
    loop {
        let mut head = [0; 8];
        let mut start = [0; 16];
        if let Err(e) = file.read_exact(&mut head) {
            return ended(e);
        }
        let length = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        match &head[..4] {
            b"ANMF" if animated && !in_frame => {
                if let Err(e) = file.read_exact(&mut start) {
                    return ended(e);
                }
                size = (three(&start[6..]) + 1, three(&start[9..]) + 1);
                in_frame = true;
                continue;
            }
            b"VP8L" if in_frame == animated && !after_alpha => return Ok(true),
            // In a frame, whatever follows the alpha is read as a lossy picture.
            name if in_frame == animated && (name == b"VP8 " || after_alpha) => {
                if let Err(e) = file.read_exact(&mut start[..10]) {
                    return ended(e);
                }
                let side = |at| u32::from(u16::from_le_bytes([start[at], start[at + 1]]) & 0x3FFF);
                return Ok((side(6), side(8)) == size);
            }
            name => after_alpha = in_frame && name == b"ALPH",
        }
        file.seek_relative(i64::from(length) + i64::from(length % 2))?;
    }
}

fn ended(e: io::Error) -> io::Result<bool> {
    if e.kind() == io::ErrorKind::UnexpectedEof {
        return Ok(true);
    }
    Err(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::tests::{ADOBE, adobe_in_srgb, near};
    use crate::preview::tests::exif_block;
    use crate::view_only::{self, Format};
    use cerno_test_files::webp;
    use exif::{Tag, Value};
    use image_webp::{ColorType, EncoderParams, WebPEncoder};
    use moxcms::ColorProfile;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        view_only::tests::read(Format::WebP, bytes)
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

    /// A lossy WebP of 40 × 20 pixels, all of `colour`.
    fn lossy(color: ColorType, colour: &[u8]) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = WebPEncoder::new(&mut file);
        let mut params = EncoderParams::default();
        params.use_lossy = true;
        encoder.set_params(params);
        (encoder.encode(&colour.repeat(40 * 20), 40, 20, color)).unwrap();
        file
    }

    /// An animated WebP of 4 × 2 pixels, without alpha in its header, with these frames.
    fn animated(frames: &[Vec<u8>]) -> Vec<u8> {
        let size = [three(3), three(1)].concat();
        let animated = 1 << 1;
        let head = [
            chunk(b"VP8X", &[vec![animated, 0, 0, 0], size].concat()),
            chunk(b"ANIM", &[0; 6]),
        ];
        riff(&[&head[..], frames].concat())
    }

    /// A frame at the top left that says it's `width` × `height`, holding `picture`.
    fn frame(width: u32, height: u32, picture: &[u8]) -> Vec<u8> {
        // Its place, its size, how long it shows, and how it's drawn.
        let size = [three(width - 1), three(height - 1)].concat();
        let head = [three(0), three(0), size, three(100), vec![0]].concat();
        chunk(b"ANMF", &[&head[..], picture].concat())
    }

    #[test]
    fn a_lossy_webp_shows_its_colours() {
        for (color, colour, expected) in [
            (ColorType::Rgb8, &[200, 60, 30][..], [200, 60, 30]),
            (ColorType::Rgba8, &[200, 60, 30, 255], [200, 60, 30]),
            (ColorType::Rgba8, &[200, 60, 30, 0], WHITE),
        ] {
            let rgb = read(&lossy(color, colour)).unwrap();
            assert_eq!((rgb.width, rgb.height), (40, 20));
            let close = |pixel: &[u8]| pixel.iter().zip(expected).all(|(a, b)| a.abs_diff(b) <= 6);
            assert!(rgb.pixels.chunks(3).all(close), "{:?}", &rgb.pixels[..3]);
        }
    }

    #[test]
    fn a_lossy_picture_of_another_size_than_the_file_says_is_an_error() {
        let says = "the picture isn't the size the file says";
        let error = |file: &[u8]| read(file).unwrap_err().to_string();
        let plain = lossy(ColorType::Rgb8, &RED);
        let one = [three(0), three(0)].concat();
        let still = riff(&[
            chunk(b"VP8X", &[vec![0; 4], one].concat()),
            plain[12..].to_vec(),
        ]);
        assert_eq!(error(&still), says);
        assert_eq!(error(&animated(&[frame(4, 2, &plain[12..])])), says);
        // With alpha for 4 × 2 pixels, which the decoder doesn't compare.
        let alpha = chunk(b"ALPH", &[0; 9]);
        let picture = [&alpha, &plain[12..]].concat();
        assert_eq!(error(&animated(&[frame(4, 2, &picture)])), says);
    }

    #[test]
    fn an_animated_webp_shows_its_first_frame() {
        // The picture alone, without the file's own header.
        let picture = |width, colour| webp(width, 2, colour)[12..].to_vec();
        let file = animated(&[
            frame(4, 2, &picture(4, RED)),
            frame(4, 2, &picture(4, BLUE)),
        ]);
        let rgb = read(&file).unwrap();
        assert_eq!((rgb.width, rgb.height), (4, 2));
        assert_eq!(rgb.pixels, RED.repeat(8));
        // What the frame doesn't cover is white.
        let rgb = read(&animated(&[frame(2, 2, &picture(2, RED))])).unwrap();
        assert_eq!(rgb.pixels, [RED, RED, WHITE, WHITE].concat().repeat(2));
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
        let error = read(&huge).unwrap_err().to_string();
        assert_eq!(error, "the picture is empty, or too big to load whole");
    }
}
