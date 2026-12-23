//! Saves a photo as a resized sRGB JPEG in another folder (D-51). The photo's own files never
//! change.

use std::io;

use crate::colour::to_srgb;
use crate::develop::develop_raw;
use crate::pairing::Photo;
use crate::picture::{RafSizes, Size, invalid, picture, raf_sizes, size, upright};
use crate::preview::{Preview, camera_orientation, whole_jpeg};
use crate::settings::MB;
use crate::sidecar::shown_orientation;
use crate::thumb::Rgb;

/// The lowest JPEG quality an export uses, also to fit a size limit (D-49).
pub const LOWEST_QUALITY: u8 = 50;

/// How to export a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Export {
    /// The long side in pixels, or None for full size. A smaller photo keeps its own size.
    pub long: Option<u32>,
    /// The JPEG quality, from 50 to 100. A quality outside that counts as the nearest one in it.
    pub quality: u8,
    /// The most bytes the file may hold, when there's a limit (D-49).
    pub most_bytes: Option<u64>,
    /// Whether a RAF+JPEG pair starts from its RAF in place of its camera JPEG (D-23).
    pub from_raf: bool,
    /// Whether a developed raw is sharpened (D-108).
    pub sharpen: bool,
}

impl Export {
    fn size(&self) -> Size {
        Size::long_side(self.long.unwrap_or(u32::MAX))
    }
}

/// Which picture an export starts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// The camera JPEG, or the photo's only JPEG.
    Jpeg,
    /// The 4416 px preview built into the RAF.
    RafPreview,
    /// The RAF's raw, developed (D-67).
    Raw,
}

/// The upright sRGB picture to save for `photo`, and where it came from. A pair starts from its camera
/// JPEG, or from its RAF when `export.from_raf` says so (D-23). A RAF gives its preview when that
/// is big enough for the size asked for, and its developed raw when it isn't (D-67). The picture is
/// turned by the orientation in the sidecar, or else by the camera's (D-105).
pub fn export_picture(photo: &Photo, export: &Export) -> io::Result<(Rgb, Source)> {
    let turned = shown_orientation(photo).or_else(|| camera_orientation(photo).ok());
    let raf = photo
        .raf()
        .filter(|_| export.from_raf || photo.jpg().is_none());
    match (raf, photo.jpg()) {
        (None, Some(jpg)) => {
            let jpeg = whole_jpeg(jpg)?.turned_by(turned);
            Ok((jpeg_picture(&jpeg, export)?, Source::Jpeg))
        }
        (Some(raf), _) => {
            let RafSizes {
                preview,
                size: (w, h),
                full,
                ..
            } = raf_sizes(raf, turned)?;
            let long = export.size().long(full);
            if long <= w.max(h) {
                return Ok((jpeg_picture(&preview, export)?, Source::RafPreview));
            }
            let rgb = develop_raw(raf, &preview, (w, h), long, export.sharpen)?;
            Ok((rgb, Source::Raw))
        }
        (None, None) => unreachable!("a photo has a RAF or a JPEG"),
    }
}

/// The JPEG's picture at the size `export` asks for, upright and in sRGB.
fn jpeg_picture(jpeg: &Preview, export: &Export) -> io::Result<Rgb> {
    let full = upright(size(jpeg).map_err(invalid)?, jpeg.orientation);
    let mut rgb = picture(jpeg, export.size().long(full)).map_err(invalid)?;
    to_srgb(&mut rgb, &jpeg.jpeg);
    Ok(rgb)
}

/// `rgb` as a JPEG file at `export`'s quality, with `header` after the JPEG's start marker. The
/// header is for blocks such as the metadata, which count toward the size. With a size limit, the
/// quality goes down until the file fits (D-49). Gives the file and its quality. A file still too
/// big at quality 50 is an error of the kind `FileTooLarge`, and nothing is given.
pub fn encode(rgb: &Rgb, export: &Export, header: &[u8]) -> io::Result<(Vec<u8>, u8)> {
    let quality = export.quality.clamp(LOWEST_QUALITY, 100);
    let whole = |jpeg: &[u8]| (jpeg.len() + header.len()) as u64;
    let first = jpeg_at(rgb, quality)?;
    let Some(most) = export.most_bytes.filter(|&most| whole(&first) > most) else {
        return Ok((with_header(&first, header), quality));
    };
    // The highest quality that fits, halving the qualities left each time. That counts on the
    // file growing with the quality, which it nearly always does.
    let mut best = None;
    let mut at_lowest = whole(&first);
    let (mut low, mut high) = (LOWEST_QUALITY, quality - 1);
    while low <= high {
        let middle = low + (high - low) / 2;
        let file = jpeg_at(rgb, middle)?;
        if whole(&file) <= most {
            best = Some((file, middle));
            low = middle + 1;
        } else {
            // When nothing fits, the last try is at 50.
            at_lowest = whole(&file);
            high = middle - 1;
        }
    }
    let Some((file, quality)) = best else {
        // The size rounded up and the limit down, so the two never read the same.
        let hundredths = |bytes: u64, up: bool| {
            let n = if up {
                bytes.div_ceil(MB / 100)
            } else {
                bytes / (MB / 100)
            };
            format!("{}.{:02} MB", n / 100, n % 100)
        };
        let why = format!(
            "it's {} even at quality {LOWEST_QUALITY}, more than the {} limit",
            hundredths(at_lowest, true),
            hundredths(most, false),
        );
        return Err(io::Error::new(io::ErrorKind::FileTooLarge, why));
    };
    Ok((with_header(&file, header), quality))
}

/// `rgb` as a JPEG at `quality`. The colours are halved across, as the camera's JPEGs have them.
fn jpeg_at(rgb: &Rgb, quality: u8) -> io::Result<Vec<u8>> {
    let failed = |e: turbojpeg::Error| io::Error::other(e);
    let mut c = turbojpeg::Compressor::new().map_err(failed)?;
    c.set_quality(i32::from(quality)).map_err(failed)?;
    c.set_subsamp(turbojpeg::Subsamp::Sub2x1).map_err(failed)?;
    c.set_optimize(true).map_err(failed)?;
    let image = turbojpeg::Image {
        pixels: rgb.pixels.as_slice(),
        width: rgb.width as usize,
        pitch: rgb.width as usize * 3,
        height: rgb.height as usize,
        format: turbojpeg::PixelFormat::RGB,
    };
    c.compress_to_vec(image).map_err(failed)
}

/// `jpeg` with `header` after its start marker.
fn with_header(jpeg: &[u8], header: &[u8]) -> Vec<u8> {
    [&jpeg[..2], header, &jpeg[2..]].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::{
        camera_jpeg, jpeg, jpeg_with, photo, raf_claiming, raf_with, solid_jpeg,
    };
    use crate::thumb::Turn;
    use exif::{Tag, Value};

    /// A photo's files, by name.
    type Files<'a> = &'a [(&'a str, Vec<u8>)];

    const RED: [u8; 3] = [200, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 200];

    fn sized(long: Option<u32>, from_raf: bool) -> Export {
        Export {
            long,
            quality: 90,
            most_bytes: None,
            from_raf,
            sharpen: true,
        }
    }

    /// Whether every pixel is near `rgb`.
    fn all(picture: &Rgb, rgb: [u8; 3]) -> bool {
        picture.pixels.len() == (picture.width * picture.height * 3) as usize
            && picture
                .pixels
                .chunks(3)
                .all(|px| (0..3).all(|i| px[i].abs_diff(rgb[i]) < 20))
    }

    #[test]
    fn a_jpeg_is_shrunk_to_the_long_side_or_kept_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(600, 400, BLUE))]);
        for (long, size) in [
            (Some(300), (300, 200)),
            (Some(1000), (600, 400)),
            (None, (600, 400)),
        ] {
            let (rgb, source) = export_picture(&p, &sized(long, false)).unwrap();
            assert_eq!((rgb.width, rgb.height), size, "{long:?}");
            assert!(all(&rgb, BLUE));
            // Asking for the RAF changes nothing on a photo without one.
            assert_eq!(source, Source::Jpeg);
            let (raf, _) = export_picture(&p, &sized(long, true)).unwrap();
            assert_eq!(raf.pixels, rgb.pixels);
        }
    }

    #[test]
    fn a_pair_starts_from_its_camera_jpeg_or_from_its_raf_when_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, RED))),
                ("a.jpg", solid_jpeg(900, 600, BLUE)),
            ],
        );
        // The camera JPEG, even at a size the RAF's preview could fill.
        for long in [Some(300), Some(600), None] {
            let (rgb, source) = export_picture(&p, &sized(long, false)).unwrap();
            assert!(all(&rgb, BLUE), "{long:?}");
            assert_eq!(source, Source::Jpeg);
        }
        let (rgb, source) = export_picture(&p, &sized(Some(300), true)).unwrap();
        assert_eq!((rgb.width, rgb.height), (300, 200));
        assert!(all(&rgb, RED));
        assert_eq!(source, Source::RafPreview);
        // The RAF's header doesn't give the raw's size, so its preview is the most it has.
        let (whole, source) = export_picture(&p, &sized(None, true)).unwrap();
        assert_eq!((whole.width, whole.height), (600, 400));
        assert_eq!(source, Source::RafPreview);
    }

    #[test]
    fn a_raf_past_its_preview_develops_its_raw() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = solid_jpeg(300, 200, RED);
        let raf = photo(tmp.path(), &[("a.raf", raf_claiming(&preview, 900, 600))]);
        let pair = photo(
            tmp.path(),
            &[
                ("b.raf", raf_claiming(&preview, 900, 600)),
                ("b.jpg", solid_jpeg(900, 600, BLUE)),
            ],
        );
        for p in [raf, pair] {
            let (rgb, source) = export_picture(&p, &sized(Some(300), true)).unwrap();
            assert_eq!((rgb.width, rgb.height), (300, 200));
            assert_eq!(source, Source::RafPreview);
            // These RAFs have no raw data, so it's the develop that fails.
            for long in [Some(301), None] {
                let e = export_picture(&p, &sized(long, true)).unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
            }
        }
    }

    #[test]
    fn a_portrait_photo_comes_out_upright() {
        let tmp = tempfile::tempdir().unwrap();
        // Red on the left and blue on the right, as stored. Its EXIF turns it 90° to the right.
        let halves = jpeg(600, 400, |x, _| if x < 300 { RED } else { BLUE });
        let turned = camera_jpeg(&halves, Some(6), None, 0);
        let kinds: [(Files, bool); 4] = [
            (&[("a.jpg", turned.clone())], false),
            (&[("a.raf", raf_with(&turned))], false),
            (
                &[("a.raf", raf_with(&turned)), ("a.jpg", turned.clone())],
                false,
            ),
            (
                &[("a.raf", raf_with(&turned)), ("a.jpg", turned.clone())],
                true,
            ),
        ];
        for (files, from_raf) in kinds {
            let dir = tempfile::tempdir_in(tmp.path()).unwrap();
            let p = photo(dir.path(), files);
            // Red is now at the top.
            let top = |rgb: &Rgb| (rgb.width, rgb.height, rgb.pixels[0] > 100);
            let export = sized(Some(300), from_raf);
            let (rgb, _) = export_picture(&p, &export).unwrap();
            assert_eq!(top(&rgb), (200, 300, true), "{files:?}");
            // A turn in the sidecar wins over the files' orientation.
            crate::turn_photo(&p, Turn::Right).unwrap();
            let (rgb, _) = export_picture(&p, &export).unwrap();
            assert_eq!(top(&rgb), (300, 200, false), "{files:?}");
        }
    }

    #[test]
    fn a_pair_whose_jpeg_has_no_orientation_takes_its_rafs() {
        let tmp = tempfile::tempdir().unwrap();
        let turned = camera_jpeg(&solid_jpeg(600, 400, RED), Some(8), None, 0);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&turned)),
                ("a.jpg", solid_jpeg(600, 400, BLUE)),
            ],
        );
        for from_raf in [false, true] {
            let (rgb, _) = export_picture(&p, &sized(None, from_raf)).unwrap();
            assert_eq!((rgb.width, rgb.height), (400, 600));
        }
    }

    #[test]
    fn a_jpeg_or_preview_in_adobe_rgb_comes_out_in_srgb() {
        let tmp = tempfile::tempdir().unwrap();
        let adobe = jpeg_with(
            &solid_jpeg(60, 40, [100, 150, 50]),
            &[
                (Tag::ColorSpace, Value::Short(vec![0xFFFF])),
                (
                    Tag::InteroperabilityIndex,
                    Value::Ascii(vec![b"R03".to_vec()]),
                ),
            ],
        );
        let jpg = photo(tmp.path(), &[("a.jpg", adobe.clone())]);
        let raf = photo(tmp.path(), &[("b.raf", raf_with(&adobe))]);
        for p in [jpg, raf] {
            let (rgb, _) = export_picture(&p, &sized(None, false)).unwrap();
            // In sRGB's terms, red and blue are weaker and green stays.
            let [r, g, b] = [0, 1, 2].map(|i| rgb.pixels[i]);
            assert!(r < 80 && g.abs_diff(150) < 8 && b < 45, "{r} {g} {b}");
        }
    }

    /// A picture with detail in it, so the quality changes the file's size.
    fn noisy(width: u32, height: u32) -> Rgb {
        let mut seed = 1u32;
        let pixels = (0..width * height * 3)
            .map(|_| {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                (seed >> 16) as u8
            })
            .collect();
        Rgb {
            width,
            height,
            pixels,
        }
    }

    fn decoded_size(jpeg: &[u8]) -> (usize, usize) {
        let header = turbojpeg::read_header(jpeg).unwrap();
        (header.width, header.height)
    }

    #[test]
    fn a_picture_is_encoded_at_its_quality() {
        let rgb = noisy(120, 80);
        let export = |quality| Export {
            quality,
            ..sized(None, false)
        };
        let (high, q) = encode(&rgb, &export(95), &[]).unwrap();
        assert_eq!(q, 95);
        assert_eq!(decoded_size(&high), (120, 80));
        let (low, _) = encode(&rgb, &export(60), &[]).unwrap();
        assert!(low.len() < high.len());
        // Qualities outside 50 to 100 count as the nearest one.
        assert_eq!(encode(&rgb, &export(10), &[]).unwrap().1, 50);
        assert_eq!(encode(&rgb, &export(150), &[]).unwrap().1, 100);
    }

    #[test]
    fn a_size_limit_lowers_the_quality_until_the_file_fits() {
        let rgb = noisy(120, 80);
        let sizes: Vec<u64> = (50..=95)
            .map(|q| jpeg_at(&rgb, q).unwrap().len() as u64)
            .collect();
        let header = vec![0xFF, 0xFE, 0, 10, 1, 2, 3, 4, 5, 6, 7, 8];
        for most in [sizes[45], sizes[45] - 1, sizes[20] + 5, sizes[0]] {
            let export = Export {
                quality: 95,
                most_bytes: Some(most + header.len() as u64),
                ..sized(None, false)
            };
            let (file, quality) = encode(&rgb, &export, &header).unwrap();
            assert!(file.len() as u64 <= most + header.len() as u64);
            // The highest quality that fits.
            let fitting = (50..=95u8).filter(|&q| sizes[usize::from(q - 50)] <= most);
            assert_eq!(Some(quality), fitting.max(), "{most}");
            assert_eq!(&file[2..2 + header.len()], header);
            assert_eq!(decoded_size(&file), (120, 80));
        }
        let export = Export {
            quality: 95,
            most_bytes: Some(sizes[0] - 1),
            ..sized(None, false)
        };
        let e = encode(&rgb, &export, &[]).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
        assert!(e.to_string().contains("at quality 50"), "{e}");
        // A file a byte over the limit doesn't read as the same size.
        let over = Export {
            most_bytes: Some(sizes[0] - 1),
            ..export
        };
        let close = encode(&rgb, &over, &[]).unwrap_err().to_string();
        let mb = |n: u64| format!("{}.{:02} MB", n / 1_000_000, n % 1_000_000 / 10_000);
        assert!(close.contains(&mb(sizes[0] + 9_999)), "{close}");
        assert!(close.contains(&mb(sizes[0] - 1)), "{close}");
    }

    /// A RAF exported past its preview develops its raw at the size asked for, sharpened only when
    /// asked (D-108). Needs `test-photos/`, which isn't in git.
    #[test]
    #[ignore]
    fn a_sample_raf_past_its_preview_exports_its_developed_raw() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos");
        let p = crate::pairing::pair([dir.join("2026-12-20_0001.raf")]).remove(0);
        let export = |long, sharpen| Export {
            long: Some(long),
            sharpen,
            ..sized(None, true)
        };
        let long_side = |rgb: &Rgb| rgb.width.max(rgb.height);
        let (preview, source) = export_picture(&p, &export(4416, true)).unwrap();
        assert_eq!((long_side(&preview), source), (4416, Source::RafPreview));
        let (sharp, source) = export_picture(&p, &export(6000, true)).unwrap();
        assert_eq!((long_side(&sharp), source), (6000, Source::Raw));
        let (soft, _) = export_picture(&p, &export(6000, false)).unwrap();
        assert_eq!((soft.width, soft.height), (sharp.width, sharp.height));
        assert!(soft.pixels != sharp.pixels);
    }

    #[test]
    fn a_file_that_wont_read_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, RED))),
                ("a.jpg", b"not a jpeg".to_vec()),
            ],
        );
        // The export doesn't swap in the other file.
        assert!(export_picture(&p, &sized(None, false)).is_err());
        assert!(export_picture(&p, &sized(None, true)).is_ok());
    }
}
