//! Reads a BMP's picture (D-180).

use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

use image::codecs::bmp::BmpDecoder;
use image::{ColorType, ImageDecoder};

use crate::flat::{Channels, Decoded};
use crate::picture::invalid;
use crate::thumb::Rgb;
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The picture in the BMP at `path`, at its full size, and the orientation to turn it by, which is
/// always 1.
pub(crate) fn whole(path: &Path, whom: For) -> io::Result<(Rgb, u16)> {
    let file = BufReader::new(File::open(path)?);
    let decoder = BmpDecoder::new(file).map_err(|e| invalid(e.into()))?;
    read(decoder, whom).map_err(invalid)
}

/// The whole picture that `decoder` reads, once its size is checked.
pub(crate) fn read(decoder: impl ImageDecoder, whom: For) -> Result<(Rgb, u16), Error> {
    let (width, height) = decoder.dimensions();
    let _turn = whom.admit(width, height)?;
    let channels = match decoder.color_type() {
        ColorType::L8 => Channels::Gray,
        ColorType::Rgb8 => Channels::Rgb,
        ColorType::Rgba8 => Channels::Rgba,
        other => return Err(format!("Cerno can't read its colors, which are {other:?}").into()),
    };
    let mut pixels = vec![0; usize::try_from(decoder.total_bytes())?];
    decoder.read_image(&mut pixels)?;
    // Some programs leave the alpha at 0 without meaning it.
    if channels == Channels::Rgba {
        let (pixels, _) = pixels.as_chunks_mut::<4>();
        if pixels.iter().all(|pixel| pixel[3] == 0) {
            pixels.iter_mut().for_each(|pixel| pixel[3] = 255);
        }
    }
    let decoded = Decoded {
        width,
        height,
        channels,
        pixels,
        icc: None,
        exif: None,
    };
    Ok(decoded.flat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_only::{self, Format};
    use cerno_test_files::bmp;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        view_only::tests::read(Format::Bmp, bytes)
    }

    /// A BMP of 2 × 1 pixels with `bits` each, and its `palette` and `row`.
    fn two_pixels(bits: u8, palette: &[u8], row: &[u8]) -> Vec<u8> {
        let mut file = bmp(2, 1, RED);
        file.truncate(54);
        file[10] = 54 + palette.len() as u8;
        file[28] = bits;
        file[46] = (palette.len() / 4) as u8;
        [&file, palette, row].concat()
    }

    #[test]
    fn a_bmp_shows_its_colours_whichever_way_it_holds_them() {
        let palette = [0, 0, 255, 0, 255, 0, 0, 0];
        for file in [
            two_pixels(24, &[], &[0, 0, 255, 255, 0, 0, 0, 0]),
            two_pixels(32, &[], &[0, 0, 255, 0, 255, 0, 0, 0]),
            two_pixels(16, &[], &[0x00, 0x7C, 0x1F, 0x00]),
            two_pixels(8, &palette, &[0, 1, 0, 0]),
            two_pixels(1, &palette, &[0b0100_0000, 0, 0, 0]),
        ] {
            assert_eq!(read(&file).unwrap().pixels, [RED, BLUE].concat());
        }
    }

    #[test]
    fn see_through_pixels_are_on_white() {
        let read = |alphas| read(&with_alpha(alphas)).unwrap().pixels;
        assert_eq!(read([255, 0]), [RED, WHITE].concat());
        // Alpha that is 0 everywhere isn't meant.
        assert_eq!(read([0, 0]), [RED, RED].concat());
    }

    /// Two red pixels with these alphas. The header is the kind that says where each colour's bits are,
    /// and the alpha's.
    fn with_alpha([first, second]: [u8; 2]) -> Vec<u8> {
        let mut file = two_pixels(32, &[], &[0, 0, 255, first, 0, 0, 255, second]);
        file[10] = 122;
        file[14] = 108;
        file[30] = 3;
        let masks: Vec<u8> = [0x00FF_0000u32, 0xFF00, 0xFF, 0xFF00_0000]
            .into_iter()
            .flat_map(u32::to_le_bytes)
            .chain([0; 52])
            .collect();
        file.splice(54..54, masks);
        file
    }

    #[test]
    fn a_damaged_bmp_or_one_that_claims_a_huge_picture_is_an_error() {
        let file = bmp(20, 10, RED);
        assert!(read(&file).is_ok());
        for end in [0, 1, 20, 53, 54, 300] {
            assert!(read(&file[..end]).is_err(), "{end}");
        }
        let mut huge = file;
        huge[18..22].copy_from_slice(&60_000u32.to_le_bytes());
        huge[22..26].copy_from_slice(&60_000u32.to_le_bytes());
        let e = read(&huge).unwrap_err().to_string();
        assert!(e.contains("too big"), "{e}");
    }
}
