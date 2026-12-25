//! Makes a decoded picture ready to show: in sRGB, and with nothing see-through (D-180).

use moxcms::DataColorSpace;

use crate::colour::{built_in, convert, gray_levels};
use crate::preview::exif_orientation;
use crate::thumb::Rgb;

/// What comes before the EXIF in a JPEG. Some programs put it in other formats too.
const EXIF_NAME: &[u8] = b"Exif\0\0";

/// What each pixel of a decoded picture holds, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Channels {
    Gray,
    GrayAlpha,
    Rgb,
    Rgba,
}

/// A picture as its decoder gives it.
pub(crate) struct Decoded {
    pub width: u32,
    pub height: u32,
    pub channels: Channels,
    pub pixels: Vec<u8>,
    /// The colour profile built into the file.
    pub icc: Option<Vec<u8>>,
    /// The file's EXIF, with or without the name that a JPEG has before it.
    pub exif: Option<Vec<u8>>,
}

impl Decoded {
    /// The picture in sRGB, and the EXIF orientation to turn it by, from 1 to 8. What it leaves
    /// see-through is white.
    pub(crate) fn flat(self) -> (Rgb, u16) {
        let icc = self.icc.as_deref();
        let mut pixels = self.pixels;
        let pixels = match self.channels {
            Channels::Gray => {
                let levels = gray_levels(icc);
                (pixels.iter())
                    .flat_map(|&gray| levels[usize::from(gray)])
                    .collect()
            }
            Channels::GrayAlpha => {
                let levels = gray_levels(icc);
                let (pixels, _) = pixels.as_chunks::<2>();
                (pixels.iter())
                    .flat_map(|&[gray, alpha]| on_white(levels[usize::from(gray)], alpha))
                    .collect()
            }
            Channels::Rgb | Channels::Rgba => {
                let see_through = self.channels == Channels::Rgba;
                if let Some(profile) = icc.and_then(|icc| built_in(icc, DataColorSpace::Rgb)) {
                    convert(&mut pixels, see_through, &profile);
                }
                if see_through {
                    without_alpha(&mut pixels);
                }
                pixels
            }
        };
        let exif = self.exif.map(|exif| match exif.strip_prefix(EXIF_NAME) {
            Some(tiff) => tiff.to_vec(),
            None => exif,
        });
        let orientation = exif.and_then(exif_orientation).unwrap_or(1);
        let rgb = Rgb {
            width: self.width,
            height: self.height,
            pixels,
        };
        (rgb, orientation)
    }
}

/// Puts RGBA `pixels` on white, in place, so a big picture isn't held twice.
pub(crate) fn without_alpha(pixels: &mut Vec<u8>) {
    let count = pixels.len() / 4;
    for i in 0..count {
        let [r, g, b, alpha] = [0, 1, 2, 3].map(|part| pixels[i * 4 + part]);
        pixels[i * 3..i * 3 + 3].copy_from_slice(&on_white([r, g, b], alpha));
    }
    pixels.truncate(count * 3);
    pixels.shrink_to_fit();
}

fn on_white(colour: [u8; 3], alpha: u8) -> [u8; 3] {
    // Most pictures with alpha are opaque.
    if alpha == 255 {
        return colour;
    }
    let alpha = u16::from(alpha);
    colour.map(|part| ((u16::from(part) * alpha + 255 * (255 - alpha) + 127) / 255) as u8)
}
