//! Loads a photo's picture for the browser view, at the size of the space it's shown in (D-02,
//! D-97).

use std::io;

use fast_image_resize::images::Image as Pixels;
use fast_image_resize::{PixelType, Resizer};
use turbojpeg::{Image, PixelFormat};

use crate::pairing::Photo;
use crate::preview::{Preview, orientation, raf_preview, whole_jpeg};
use crate::thumb::{Rgb, decompressor, fit, orient, scale_for};

/// The most pixels a picture may decode to: a 7728 × 5152 camera JPEG at full size, with room
/// to spare. More means a damaged file, or one made to use up memory.
const MOST_PIXELS: usize = 8192 * 8192;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The photo's picture, upright, at most `long` px on its long side. A smaller picture stays
/// its own size. A RAF+JPG pair shows the RAF's 4416 px preview, turned by the JPEG's
/// orientation, and the JPEG when the RAF's preview won't load (D-97). A JPEG is decoded at the
/// smallest scale that still fills `long`, then shrunk to it with a proper filter.
pub fn load_picture(photo: &Photo, long: u32) -> io::Result<Rgb> {
    let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
    if let Some(raf) = photo.raf() {
        let from_raf = raf_preview(raf).and_then(|mut preview| {
            if let Some(jpg) = photo.jpg() {
                preview.orientation = orientation(jpg)?;
            }
            picture(&preview, long).map_err(invalid)
        });
        match (from_raf, photo.jpg()) {
            (Err(_), Some(_)) => {}
            (from_raf, _) => return from_raf,
        }
    }
    let jpg = photo.jpg().expect("a photo has a RAF or a JPEG");
    picture(&whole_jpeg(jpg)?, long).map_err(invalid)
}

fn picture(preview: &Preview, long: u32) -> Result<Rgb, Error> {
    let mut d = decompressor()?;
    let header = d.read_header(&preview.jpeg)?;
    let factor = scale_for(header.width.max(header.height), long);
    let header = header.scaled(factor);
    let count = (header.width)
        .checked_mul(header.height)
        .filter(|&n| n > 0 && n <= MOST_PIXELS)
        .ok_or("the picture is empty, or too big to show")?;
    d.set_scaling_factor(factor)?;
    let mut pixels = vec![0u8; count * 3];
    d.decompress(
        &preview.jpeg,
        Image {
            pixels: pixels.as_mut_slice(),
            width: header.width,
            pitch: header.width * 3,
            height: header.height,
            format: PixelFormat::RGB,
        },
    )?;
    let (w, h) = (u32::try_from(header.width)?, u32::try_from(header.height)?);
    let (out_w, out_h) = fit(w, h, long.max(1));
    let pixels = if (out_w, out_h) == (w, h) {
        pixels
    } else {
        let decoded = Pixels::from_vec_u8(w, h, pixels, PixelType::U8x3)?;
        let mut small = Pixels::new(out_w, out_h, PixelType::U8x3);
        Resizer::new().resize(&decoded, &mut small, None)?;
        small.into_vec()
    };
    let (width, height, pixels) = orient(out_w, out_h, pixels, preview.orientation);
    Ok(Rgb {
        width,
        height,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::{camera_jpeg, photo, raf_with, solid_jpeg};

    /// Whether every pixel is near `rgb`.
    fn all(picture: &Rgb, rgb: [u8; 3]) -> bool {
        picture.pixels.len() == (picture.width * picture.height * 3) as usize
            && picture
                .pixels
                .chunks(3)
                .all(|px| (0..3).all(|i| px[i].abs_diff(rgb[i]) < 20))
    }

    #[test]
    fn a_pair_shows_its_rafs_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0]))),
                ("a.jpg", solid_jpeg(300, 200, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, 300).unwrap();
        assert_eq!((picture.width, picture.height), (300, 200));
        assert!(all(&picture, [200, 0, 0]));
    }

    #[test]
    fn a_pair_is_turned_by_its_jpegs_orientation() {
        let tmp = tempfile::tempdir().unwrap();
        let jpg = camera_jpeg(&solid_jpeg(60, 40, [0; 3]), Some(8), None, 400);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0]))),
                ("a.jpg", jpg),
            ],
        );
        let picture = load_picture(&p, 600).unwrap();
        assert_eq!((picture.width, picture.height), (400, 600));
    }

    #[test]
    fn a_pair_whose_raf_is_damaged_shows_its_jpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", vec![0; 200]),
                ("a.jpg", solid_jpeg(300, 200, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, 300).unwrap();
        assert!(all(&picture, [0, 0, 200]));
    }

    #[test]
    fn a_photo_with_one_file_shows_that_file() {
        let tmp = tempfile::tempdir().unwrap();
        let raf = photo(
            tmp.path(),
            &[("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0])))],
        );
        assert!(all(&load_picture(&raf, 600).unwrap(), [200, 0, 0]));
        let jpg = photo(tmp.path(), &[("b.jpg", solid_jpeg(600, 400, [0, 0, 200]))]);
        assert!(all(&load_picture(&jpg, 600).unwrap(), [0, 0, 200]));
    }

    #[test]
    fn a_picture_is_shrunk_to_its_space_but_never_grown() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[("a.jpg", solid_jpeg(2000, 1000, [0, 0, 200]))],
        );
        // Decoded at 1/4, 500 × 250, then shrunk to fit.
        let small = load_picture(&p, 300).unwrap();
        assert_eq!((small.width, small.height), (300, 150));
        assert!(all(&small, [0, 0, 200]));
        let whole = load_picture(&p, 5000).unwrap();
        assert_eq!((whole.width, whole.height), (2000, 1000));
    }

    #[test]
    fn a_damaged_picture_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let junk = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        assert_eq!(
            load_picture(&junk, 300).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // A header that claims 60,000 × 60,000 pixels.
        let huge = photo(tmp.path(), &[("b.jpg", claims_size(60_000))]);
        let e = load_picture(&huge, 60_000).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData);
        assert!(e.to_string().contains("too big"), "{e}");
    }

    #[test]
    fn a_picture_is_decoded_at_the_scale_of_its_space() {
        // 16,384 px square is too many pixels at full size, but 2,048 px at 1/8 fits.
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", claims_size(16_384))]);
        if let Err(e) = load_picture(&p, 300) {
            assert!(!e.to_string().contains("too big"), "{e}");
        }
        assert!(load_picture(&p, 16_384).is_err());
    }

    /// An 8 px JPEG whose header claims `side` × `side` pixels.
    fn claims_size(side: u16) -> Vec<u8> {
        let mut jpeg = solid_jpeg(8, 8, [0; 3]);
        let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        let [hi, lo] = side.to_be_bytes();
        jpeg[sof + 5..sof + 9].copy_from_slice(&[hi, lo, hi, lo]);
        jpeg
    }
}
