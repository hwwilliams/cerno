//! Makes a photo's thumbnail: 512 px on its long side, upright, as a JPEG (D-55).

use std::io;

use fast_image_resize::images::Image as Pixels;
use fast_image_resize::{PixelType, ResizeOptions, Resizer};
use turbojpeg::{Compressor, Decompressor, Image, PixelFormat, Subsamp};

use crate::pairing::Photo;
use crate::preview::{Preview, preview};

/// A thumbnail's long side, in pixels (D-55).
pub const THUMBNAIL_SIZE: u32 = 512;

/// The JPEG quality thumbnails are saved at.
const QUALITY: i32 = 80;

/// A photo's thumbnail, as a JPEG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// Makes the photo's thumbnail from the preview inside its files (D-02). The preview's black bars
/// are cut off, and the thumbnail is turned by the photo's EXIF orientation. A preview smaller
/// than 512 px stays its own size.
pub fn make_thumbnail(photo: &Photo) -> io::Result<Thumbnail> {
    thumbnail(&preview(photo)?).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn thumbnail(preview: &Preview) -> Result<Thumbnail, Box<dyn std::error::Error + Send + Sync>> {
    let (width, height, pixels) = decode(&preview.jpeg)?;
    let (left, top, w, h) = without_bars(width, height, preview.shape);
    let scale = f64::from(THUMBNAIL_SIZE) / f64::from(w.max(h));
    let (out_w, out_h) = if scale < 1.0 {
        let fit = |side: u32| ((f64::from(side) * scale).round() as u32).max(1);
        (fit(w), fit(h))
    } else {
        (w, h)
    };
    let source = Pixels::from_vec_u8(width, height, pixels, PixelType::U8x3)?;
    let mut small = Pixels::new(out_w, out_h, PixelType::U8x3);
    let options = ResizeOptions::new().crop(left.into(), top.into(), w.into(), h.into());
    Resizer::new().resize(&source, &mut small, &options)?;
    let (width, height, pixels) = orient(out_w, out_h, small.buffer(), preview.orientation);
    Ok(Thumbnail {
        width,
        height,
        jpeg: encode(width, height, &pixels)?,
    })
}

/// Decodes `jpeg` to RGB at the smallest size libjpeg-turbo offers that still covers 512 px on
/// the long side. The RAF's 4416 px preview decodes at 1/8 size.
fn decode(jpeg: &[u8]) -> Result<(u32, u32, Vec<u8>), turbojpeg::Error> {
    let mut d = Decompressor::new()?;
    let header = d.read_header(jpeg)?;
    let long = header.width.max(header.height);
    let target = THUMBNAIL_SIZE as usize;
    let mut factors = Decompressor::supported_scaling_factors();
    factors.retain(|f| f.num() <= f.denom());
    factors.sort_by_key(|f| f.scale(long));
    let factor = factors
        .iter()
        .find(|f| f.scale(long) >= target)
        .or(factors.last())
        .copied()
        .unwrap_or(turbojpeg::ScalingFactor::ONE);
    d.set_scaling_factor(factor)?;
    let header = header.scaled(factor);
    let mut pixels = vec![0u8; header.width * header.height * 3];
    d.decompress(
        jpeg,
        Image {
            pixels: pixels.as_mut_slice(),
            width: header.width,
            pitch: header.width * 3,
            height: header.height,
            format: PixelFormat::RGB,
        },
    )?;
    let side = |n: usize| u32::try_from(n).expect("a JPEG side fits in 16 bits");
    Ok((side(header.width), side(header.height), pixels))
}

/// The part of a `width` × `height` preview that shows the photo, as left, top, width and
/// height. A preview of another shape than the photo has black bars on two sides, which this
/// leaves out. The 640 × 480 preview of a 3:2 photo keeps 640 × 427.
fn without_bars(width: u32, height: u32, shape: Option<(u32, u32)>) -> (u32, u32, u32, u32) {
    let whole = (0, 0, width, height);
    let Some((photo_w, photo_h)) = shape.filter(|&(w, h)| w > 0 && h > 0) else {
        return whole;
    };
    let (pw, ph) = (u64::from(photo_w), u64::from(photo_h));
    let (w, h) = (u64::from(width), u64::from(height));
    // The photo is wider than the preview: bars above and below.
    let fit_h = (w * ph + pw / 2) / pw;
    if fit_h < h {
        let fit_h = fit_h.max(1) as u32;
        return (0, (height - fit_h) / 2, width, fit_h);
    }
    // The photo is taller than the preview: bars on the left and right.
    let fit_w = (h * pw + ph / 2) / ph;
    if fit_w < w {
        let fit_w = fit_w.max(1) as u32;
        return ((width - fit_w) / 2, 0, fit_w, height);
    }
    whole
}

/// Turns RGB pixels upright by an EXIF orientation from 1 to 8. Orientations 5 to 8 swap width
/// and height.
fn orient(width: u32, height: u32, pixels: &[u8], orientation: u16) -> (u32, u32, Vec<u8>) {
    if !(2..=8).contains(&orientation) {
        return (width, height, pixels.to_vec());
    }
    let (w, h) = (width as usize, height as usize);
    let (out_w, out_h) = if orientation >= 5 { (h, w) } else { (w, h) };
    let mut out = vec![0u8; pixels.len()];
    for y in 0..out_h {
        for x in 0..out_w {
            // Where the pixel at (x, y) of the upright picture sits in the stored one.
            let (sx, sy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (y, h - 1 - x),
                7 => (w - 1 - y, h - 1 - x),
                _ => (w - 1 - y, x),
            };
            let from = (sy * w + sx) * 3;
            let to = (y * out_w + x) * 3;
            out[to..to + 3].copy_from_slice(&pixels[from..from + 3]);
        }
    }
    (out_w as u32, out_h as u32, out)
}

fn encode(width: u32, height: u32, pixels: &[u8]) -> Result<Vec<u8>, turbojpeg::Error> {
    let mut c = Compressor::new()?;
    c.set_quality(QUALITY)?;
    c.set_subsamp(Subsamp::Sub2x2)?;
    c.compress_to_vec(Image {
        pixels,
        width: width as usize,
        pitch: width as usize * 3,
        height: height as usize,
        format: PixelFormat::RGB,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::{camera_jpeg, photo, raf_with, solid_jpeg};
    use std::path::Path;
    use turbojpeg::{Compressor, Image, PixelFormat};

    /// A JPEG of `width` × `height` pixels with black bars `bar` rows deep at the top and
    /// bottom, coloured `rgb` between them.
    fn barred_jpeg(width: usize, height: usize, bar: usize, rgb: [u8; 3]) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(width * height * 3);
        for y in 0..height {
            let colour = if y < bar || y >= height - bar {
                [0, 0, 0]
            } else {
                rgb
            };
            for _ in 0..width {
                pixels.extend(colour);
            }
        }
        let mut c = Compressor::new().unwrap();
        c.set_quality(95).unwrap();
        let image = Image {
            pixels: pixels.as_slice(),
            width,
            pitch: width * 3,
            height,
            format: PixelFormat::RGB,
        };
        c.compress_to_vec(image).unwrap()
    }

    /// The thumbnail's pixels, decoded.
    fn pixels(t: &Thumbnail) -> Vec<u8> {
        turbojpeg::decompress(&t.jpeg, PixelFormat::RGB)
            .unwrap()
            .pixels
    }

    /// The pixel at (x, y) of a thumbnail.
    fn at(t: &Thumbnail, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * t.width + x) * 3) as usize;
        pixels(t)[i..i + 3].try_into().unwrap()
    }

    fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) < 40)
    }

    /// A camera JPEG of a 3:2 photo, with its 640 × 480 preview red between black bars.
    fn camera_photo(dir: &Path, orientation: u16) -> Photo {
        let preview = barred_jpeg(640, 480, 26, [220, 30, 30]);
        let main = solid_jpeg(96, 64, [30, 30, 220]);
        let file = camera_jpeg(&main, Some(orientation), Some(&preview), 30_000);
        photo(dir, &[("a.jpg", file)])
    }

    #[test]
    fn a_camera_jpegs_thumbnail_comes_from_its_preview_without_the_bars() {
        let tmp = tempfile::tempdir().unwrap();
        let t = make_thumbnail(&camera_photo(tmp.path(), 1)).unwrap();
        assert_eq!((t.width, t.height), (512, 341));
        // Red right up to the top and bottom edges, so no bar is left.
        for (x, y) in [(256, 0), (256, 170), (0, 340), (511, 340)] {
            assert!(
                near(at(&t, x, y), [220, 30, 30]),
                "{x},{y}: {:?}",
                at(&t, x, y)
            );
        }
    }

    #[test]
    fn a_portrait_photo_is_turned_upright() {
        let tmp = tempfile::tempdir().unwrap();
        let t = make_thumbnail(&camera_photo(tmp.path(), 8)).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        assert!(near(at(&t, 0, 0), [220, 30, 30]));
        assert!(near(at(&t, 340, 511), [220, 30, 30]));
    }

    #[test]
    fn a_raf_only_photo_uses_the_rafs_preview_at_a_smaller_size() {
        let tmp = tempfile::tempdir().unwrap();
        let inner = camera_jpeg(&solid_jpeg(2208, 1472, [30, 200, 30]), Some(6), None, 0);
        let t = make_thumbnail(&photo(tmp.path(), &[("a.raf", raf_with(&inner))])).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        assert!(near(at(&t, 170, 256), [30, 200, 30]));
    }

    #[test]
    fn a_small_jpeg_keeps_its_size() {
        let tmp = tempfile::tempdir().unwrap();
        let small = photo(tmp.path(), &[("a.jpg", solid_jpeg(300, 200, [0; 3]))]);
        let t = make_thumbnail(&small).unwrap();
        assert_eq!((t.width, t.height), (300, 200));
    }

    #[test]
    fn a_damaged_jpeg_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        // Headers that end at once, with no picture after them.
        let err = make_thumbnail(&photo(
            tmp.path(),
            &[("a.jpg", b"\xFF\xD8\xFF\xDA".to_vec())],
        ));
        assert_eq!(err.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }

    #[test]
    fn bars_are_found_on_either_side() {
        // A 3:2 photo in a 4:3 preview: bars above and below.
        assert_eq!(
            without_bars(640, 480, Some((7728, 5152))),
            (0, 26, 640, 427)
        );
        // A 1:1 photo in a 4:3 preview: bars left and right.
        assert_eq!(
            without_bars(640, 480, Some((4000, 4000))),
            (80, 0, 480, 480)
        );
        // The same shape, or no shape known, keeps it all.
        assert_eq!(without_bars(640, 480, Some((4000, 3000))), (0, 0, 640, 480));
        assert_eq!(without_bars(640, 480, None), (0, 0, 640, 480));
    }

    #[test]
    fn every_orientation_puts_the_top_left_corner_in_its_place() {
        // A 2 × 1 picture: the left pixel is 1, the right one is 2.
        let px = [1, 1, 1, 2, 2, 2];
        let first = |o| {
            let (w, h, out) = orient(2, 1, &px, o);
            (w, h, out[0])
        };
        assert_eq!(first(1), (2, 1, 1));
        assert_eq!(first(2), (2, 1, 2));
        assert_eq!(first(3), (2, 1, 2));
        assert_eq!(first(4), (2, 1, 1));
        assert_eq!(first(5), (1, 2, 1));
        assert_eq!(first(6), (1, 2, 1));
        assert_eq!(first(7), (1, 2, 2));
        assert_eq!(first(8), (1, 2, 2));
    }

    #[test]
    #[ignore = "reads test-photos/, which git doesn't hold"]
    fn the_sample_portraits_come_out_upright() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos");
        // The samples whose EXIF says to turn them 90° to the left.
        let portraits =
            ["0001", "0002", "0005", "0032", "0034", "0037"].map(|n| format!("2026-12-20_{n}"));
        for photo in crate::scan_folder(&dir).unwrap() {
            let t = make_thumbnail(&photo).unwrap();
            let base = photo.base().to_str().unwrap();
            let portrait = portraits.iter().any(|p| p == base);
            let size = if portrait { (341, 512) } else { (512, 341) };
            assert_eq!((t.width, t.height), size, "{base}");
        }
    }
}
