//! Saves a photo as a resized sRGB JPEG in another folder (D-51). The photo's own files never
//! change.

use std::io;

use crate::colour::to_srgb;
use crate::develop::develop_raw;
use crate::pairing::Photo;
use crate::picture::{Size, invalid, is_bigger, picture, raw_size, size, upright};
use crate::preview::{Preview, camera_orientation, raf_preview, whole_jpeg};
use crate::sidecar::shown_orientation;
use crate::thumb::Rgb;

/// How to export a photo.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Export {
    /// The long side in pixels, or None for full size. A smaller photo keeps its own size.
    pub long: Option<u32>,
    /// The JPEG quality, from 50 to 100.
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
            let preview = raf_preview(raf)?.turned_by(turned);
            let (w, h) = size(&preview).map_err(invalid)?;
            let bigger = raw_size(raf, (w, h)).filter(|&size| is_bigger(size, (w, h)));
            let full = upright(bigger.unwrap_or((w, h)), preview.orientation);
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
        picture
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
