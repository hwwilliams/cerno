//! Loads a photo's picture for the browser view, at the size of the space it's shown in (D-02,
//! D-97).

use std::io;
use std::path::Path;
use std::time::Instant;

use turbojpeg::{Image, PixelFormat, ScalingFactor};

use crate::colour::to_srgb;
use crate::crop::Cut;
use crate::develop::{cut_to_shape, develop_raw};
use crate::pairing::Photo;
use crate::preview::{
    Preview, camera_orientation, jpeg_header, raf_preview, raf_raw_size, whole_jpeg,
};
use crate::sidecar::{shown_orientation, turn_of};
use crate::thumb::{Rgb, decompressor, scale_for};
use crate::view_only::{self, For};

/// The most pixels a picture may decode to: a 7728 × 5152 camera JPEG at full size, with room
/// to spare. More means a damaged file, or one made to use up memory.
pub const MOST_PIXELS: usize = 8192 * 8192;

/// The most pixels a JPEG may have before it's scaled. A JPEG's header can claim up to
/// 65,535 px a side, which even at 1/8 would fill `MOST_PIXELS`, so a small file made to use up
/// memory is refused here instead. The biggest camera JPEGs, about 100 MP, fit with room to spare.
const MOST_JPEG_PIXELS: usize = 16_384 * 16_384;

/// The most pixels an export may decode a JPEG to. The biggest camera JPEGs fit whole, since a small
/// crop of one needs the photo at nearly its own size.
pub(crate) const MOST_EXPORT_PIXELS: usize = 16_384 * 8192;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// How big a picture to make: as big as fits in `within`, a width and height in pixels, and at most
/// `scale` times the photo's size at 100%. Never bigger than that size itself. The view asks by the
/// space and the zoom, since a photo's shape isn't known until its file is read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Size {
    pub within: [u32; 2],
    pub scale: f32,
}

impl Size {
    /// At most `long` px on its long side, whichever way the photo is turned.
    pub fn long_side(long: u32) -> Size {
        Size {
            within: [long; 2],
            scale: 1.0,
        }
    }

    /// The long side of the picture, for a photo `full` in size at 100%. At least 1.
    pub fn long(&self, (width, height): (u32, u32)) -> u32 {
        let [within_width, within_height] = self.within.map(f64::from);
        let (width, height) = (f64::from(width.max(1)), f64::from(height.max(1)));
        let scale = f64::from(self.scale)
            .min(within_width / width)
            .min(within_height / height)
            .min(1.0);
        // Rounded up, so it's never short of the space, but not for a rounding error.
        ((width.max(height) * scale - 0.001).ceil() as u32).max(1)
    }
}

/// A photo's picture, and how big a picture of it Cerno can show.
#[derive(Debug)]
pub struct Picture {
    pub rgb: Rgb,
    /// The biggest picture's width and height, upright: the size at 100%. It stays the same when
    /// that picture won't load, so the zoom doesn't jump.
    pub full: (u32, u32),
    /// The long side of the RAF's preview, for a photo with only a RAF whose raw is bigger than
    /// that. More than this comes from `develop_picture`.
    pub preview: Option<u32>,
    /// The EXIF orientation the picture was turned by, from 1 to 8, for turning a point on the photo
    /// the same way (`orient_point`).
    pub orientation: u16,
}

/// The photo's picture at the `wanted` size, turned by the orientation in its sidecar (D-105), or
/// else upright by its files' own. A smaller picture stays its own size, except an SVG. A RAF+JPG
/// pair shows the RAF's 4416 px preview, turned by the JPEG's orientation (D-97). It shows the
/// camera JPEG when more is asked for than the preview holds, as at 100%, and when the preview
/// won't load. A photo with only a RAF shows no more than its preview here, since the raw is slow
/// to develop (D-22). A JPEG is decoded at the smallest scale that still fills that size, then
/// shrunk to it with a proper filter. A view-only file, such as a GIF, shows its whole picture
/// (D-180).
pub fn load_picture(photo: &Photo, wanted: Size) -> io::Result<Picture> {
    timed(photo, "load", || load(photo, wanted))
}

fn load(photo: &Photo, wanted: Size) -> io::Result<Picture> {
    if let Some((format, path)) = photo.view_only() {
        return view_only::picture(format, path, wanted, For::Picture);
    }
    let turned = shown_orientation(photo);
    let Some(raf) = photo.raf() else {
        return whole(
            photo.jpg().expect("a photo has a RAF or a JPEG"),
            turned,
            wanted,
        );
    };
    let read = raf_preview(raf).and_then(|p| Ok((size(&p).map_err(invalid)?, p)));
    let ((w, h), preview) = match (read, photo.jpg()) {
        (Ok(read), _) => read,
        (Err(_), Some(jpg)) => {
            // The RAF may still say which way up it is, for a JPEG that doesn't.
            let turned = turned.or_else(|| camera_orientation(photo).ok());
            return whole(jpg, turned, wanted);
        }
        (Err(e), None) => return Err(e),
    };
    // A JPEG whose header can't be read leaves the RAF's preview as it is.
    let header = photo.jpg().and_then(|jpg| jpeg_header(jpg).ok());
    let preview = preview.turned_by(turned.or(header.as_ref().and_then(|h| h.orientation)));
    // The bigger picture's size: the camera JPEG's, or for a photo with only a RAF, the raw's.
    // Only when it's bigger than the preview and of a size a picture can have.
    let bigger = match photo.jpg() {
        Some(_) => header.and_then(|h| h.size),
        None => raw_size(raf, (w, h)),
    }
    .filter(|&size| is_bigger(size, (w, h)));
    let full = upright(bigger.unwrap_or((w, h)), preview.orientation);
    let long = wanted.long(full);
    // More than the preview holds shows the camera JPEG, or the preview if that won't load. It's
    // turned as the preview is, so a JPEG with no orientation doesn't turn the photo on zoom.
    if let Some(jpg) = photo.jpg()
        && bigger.is_some()
        && long > w.max(h)
        && let Ok(picture) = whole(jpg, Some(preview.orientation), wanted)
    {
        return Ok(picture);
    }
    let rgb = match (picture(&preview, long), photo.jpg()) {
        (Ok(rgb), _) => rgb,
        (Err(_), Some(jpg)) => return whole(jpg, Some(preview.orientation), wanted),
        (Err(e), None) => return Err(invalid(e)),
    };
    let raw_only = photo.jpg().is_none() && bigger.is_some();
    Ok(Picture {
        rgb,
        full,
        preview: raw_only.then_some(w.max(h)),
        orientation: preview.orientation,
    })
}

/// The developed raw of a photo with only a RAF, at the `wanted` size (D-106), turned as
/// `load_picture` turns its preview, and `sharpened` or not (D-108). It takes about a second, and is
/// for more than the preview holds (`Picture::preview`).
pub fn develop_picture(photo: &Photo, wanted: Size, sharpened: bool) -> io::Result<Picture> {
    timed(photo, "develop", || develop(photo, wanted, sharpened))
}

/// Gives what `work` gives, and logs how long it took at `debug` (D-150). `doing` is what it does
/// to `photo`, as a verb. The clock is read only when the log keeps `debug` lines (D-152).
fn timed(
    photo: &Photo,
    doing: &str,
    work: impl FnOnce() -> io::Result<Picture>,
) -> io::Result<Picture> {
    let started = log::log_enabled!(log::Level::Debug).then(Instant::now);
    let picture = work();
    if let Some(started) = started {
        let name = photo.key().unwrap_or(Path::new("")).display();
        let ms = started.elapsed().as_secs_f64() * 1000.0;
        match &picture {
            Ok(p) => log::debug!(
                "Took {ms:.1} ms to {doing} {name} at {} px",
                p.rgb.width.max(p.rgb.height)
            ),
            Err(e) => log::debug!("Took {ms:.1} ms to fail to {doing} {name}: {e}"),
        }
    }
    picture
}

fn develop(photo: &Photo, wanted: Size, sharpened: bool) -> io::Result<Picture> {
    let raf = (photo.raf()).ok_or_else(|| invalid("the photo has no RAF".into()))?;
    let RafSizes {
        preview,
        size: (w, h),
        bigger,
        full,
    } = raf_sizes(raf, shown_orientation(photo))?;
    let rgb = develop_raw(
        raf,
        &preview,
        (w, h),
        &Cut::whole(wanted.long(full)),
        sharpened,
    )?;
    Ok(Picture {
        rgb,
        full,
        preview: bigger.map(|_| w.max(h)),
        orientation: preview.orientation,
    })
}

/// A RAF's preview, and the sizes a picture of it can have.
pub(crate) struct RafSizes {
    /// The preview, turned by the orientation asked for or by its own.
    pub preview: Preview,
    /// The preview's width and height, as stored.
    pub size: (u32, u32),
    /// The raw's width and height as stored, when it's bigger than the preview and of a size a
    /// picture can have.
    pub bigger: Option<(u32, u32)>,
    /// The biggest picture's width and height, upright: the raw's, or else the preview's.
    pub full: (u32, u32),
}

/// The RAF's preview turned by `turned`, or by its own orientation, and its sizes.
pub(crate) fn raf_sizes(raf: &Path, turned: Option<u16>) -> io::Result<RafSizes> {
    let preview = raf_preview(raf)?.turned_by(turned);
    let (w, h) = size(&preview).map_err(invalid)?;
    let bigger = raw_size(raf, (w, h)).filter(|&size| is_bigger(size, (w, h)));
    let full = upright(bigger.unwrap_or((w, h)), preview.orientation);
    Ok(RafSizes {
        preview,
        size: (w, h),
        bigger,
        full,
    })
}

/// The JPEG's picture, turned by its own orientation, or by `turned` when it's given.
fn whole(jpg: &Path, turned: Option<u16>, wanted: Size) -> io::Result<Picture> {
    let jpeg = whole_jpeg(jpg)?.turned_by(turned);
    let full = upright(size(&jpeg).map_err(invalid)?, jpeg.orientation);
    let rgb = picture(&jpeg, wanted.long(full)).map_err(invalid)?;
    Ok(Picture {
        rgb,
        full,
        preview: None,
        orientation: jpeg.orientation,
    })
}

/// The picture to copy from `file`, which is one of the photo's (D-183): the whole of it, in sRGB and
/// turned the way the photo shows. A RAF gives its preview, which keeps the film simulation.
pub fn picture_to_copy(photo: &Photo, file: &Path) -> io::Result<Rgb> {
    if let Some((format, path)) = photo.view_only() {
        return view_only::picture(format, path, Size::long_side(u32::MAX), For::Picture)
            .map(|picture| picture.rgb);
    }
    let jpeg = if photo.raf() == Some(file) {
        raf_preview(file)?
    } else {
        whole_jpeg(file)?
    };
    srgb_picture(
        &jpeg.turned_by(turn_of(photo)),
        &Cut::whole(u32::MAX),
        MOST_PIXELS,
    )
}

/// The JPEG's picture as `cut` says, upright and in sRGB. It may decode to at most `most` pixels.
pub(crate) fn srgb_picture(jpeg: &Preview, cut: &Cut, most: usize) -> io::Result<Rgb> {
    let mut rgb = picture_within(jpeg, cut, most).map_err(invalid)?;
    to_srgb(&mut rgb, &jpeg.jpeg);
    Ok(rgb)
}

/// The number of pixels in a `width` × `height` picture. An error when it has none, or more than
/// `MOST_PIXELS`.
pub(crate) fn pixel_count(width: usize, height: usize) -> Result<usize, Error> {
    pixel_count_within(width, height, MOST_PIXELS)
}

/// What `pixel_count` gives, with `most` in place of `MOST_PIXELS`.
fn pixel_count_within(width: usize, height: usize, most: usize) -> Result<usize, Error> {
    (width.checked_mul(height))
        .filter(|&n| n > 0 && n <= most)
        .ok_or_else(|| "the picture is empty, or too big to load whole".into())
}

/// The size the RAF's raw develops to, as stored, cut to the shape of its `preview`. None when
/// the RAF's header doesn't say.
pub(crate) fn raw_size(raf: &Path, preview: (u32, u32)) -> Option<(u32, u32)> {
    let size = raf_raw_size(raf).ok().flatten()?;
    Some(cut_to_shape(size, preview))
}

/// Whether a picture this size has more to show than the `preview`, and is of a size a picture can
/// have.
pub(crate) fn is_bigger((width, height): (u32, u32), preview: (u32, u32)) -> bool {
    width.max(height) > preview.0.max(preview.1)
        && (width as usize).saturating_mul(height as usize) <= MOST_PIXELS
}

pub(crate) fn invalid(e: Error) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e)
}

/// A width and height as stored, turned by an EXIF orientation.
pub(crate) fn upright((w, h): (u32, u32), orientation: u16) -> (u32, u32) {
    if (5..=8).contains(&orientation) {
        (h, w)
    } else {
        (w, h)
    }
}

/// A JPEG's width and height, as stored.
pub(crate) fn size(preview: &Preview) -> Result<(u32, u32), Error> {
    let header = decompressor()?.read_header(&preview.jpeg)?;
    Ok((u32::try_from(header.width)?, u32::try_from(header.height)?))
}

/// The JPEG's picture, `long` px on its long side or its own size when smaller, turned upright by
/// its orientation.
pub(crate) fn picture(preview: &Preview, long: u32) -> Result<Rgb, Error> {
    picture_within(preview, &Cut::whole(long), MOST_PIXELS)
}

/// What `picture` gives, of the part that `cut` keeps, for a JPEG that may decode to at most `most`
/// pixels.
fn picture_within(preview: &Preview, cut: &Cut, most: usize) -> Result<Rgb, Error> {
    let mut d = decompressor()?;
    let header = d.read_header(&preview.jpeg)?;
    if header.width.saturating_mul(header.height) > MOST_JPEG_PIXELS {
        return Err("the picture is too big to show".into());
    }
    // libjpeg-turbo can't scale a lossless JPEG.
    let factor = if header.is_lossless {
        ScalingFactor::ONE
    } else {
        scale_for(header.width.max(header.height), cut.long())
    };
    let header = header.scaled(factor);
    let count = pixel_count_within(header.width, header.height, most)?;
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
    let decoded = Rgb {
        width: u32::try_from(header.width)?,
        height: u32::try_from(header.height)?,
        pixels,
    };
    decoded.cut_and_turned(cut, preview.orientation)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::tests::{ADOBE, adobe_in_srgb, adobe_jpeg, near};
    use crate::preview::tests::{camera_jpeg, jpeg, photo, raf_claiming, raf_with, solid_jpeg};
    use crate::thumb::{Turn, orient};

    fn px(long: u32) -> Size {
        Size::long_side(long)
    }

    #[test]
    fn a_size_is_worked_out_from_the_photos_shape() {
        let fit = Size {
            within: [3000, 1000],
            scale: 1.0,
        };
        // A wide space is filled by its height, whichever way the photo is turned.
        assert_eq!(fit.long((7728, 5152)), 1500);
        assert_eq!(fit.long((5152, 7728)), 1000);
        assert_eq!(fit.long((9000, 1000)), 3000);
        assert_eq!(fit.long((600, 400)), 600, "never bigger than 100%");
        // Rounded up to whole pixels.
        assert_eq!(fit.long((4416, 2945)), 1500);
        let zoomed = Size {
            within: [8192; 2],
            scale: 0.5,
        };
        assert_eq!(zoomed.long((7728, 5152)), 3864);
        assert_eq!(zoomed.long((4000, 6000)), 3000, "by each photo's own size");
        assert_eq!(zoomed.long((20_000, 100)), 8192);
        // The long side asked for comes back exactly.
        for long in 1..=7728 {
            assert_eq!(px(long).long((7728, 5152)), long);
        }
        assert_eq!(px(0).long((7728, 5152)), 1);
        assert_eq!(px(100).long((0, 0)), 1);
    }

    #[test]
    fn a_copy_is_the_whole_picture_of_its_own_file_as_the_photo_shows() {
        let tmp = tempfile::tempdir().unwrap();
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        let turned = camera_jpeg(&solid_jpeg(600, 400, red), Some(6), None, 0);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_claiming(&turned, 1200, 800)),
                // With no orientation of its own, so it takes the RAF's.
                ("a.jpg", solid_jpeg(1200, 800, blue)),
            ],
        );
        let check = |raf, jpg| {
            for (file, size, colour) in [(p.raf(), raf, red), (p.jpg(), jpg, blue)] {
                let rgb = picture_to_copy(&p, file.unwrap()).unwrap();
                assert_eq!((rgb.width, rgb.height), size);
                assert!(near(rgb.pixels[..3].try_into().unwrap(), colour));
            }
        };
        check((400, 600), (800, 1200));
        crate::turn_photo(&p, Turn::Right).unwrap();
        check((600, 400), (1200, 800));
        // A file that can't be read isn't replaced by the other one.
        std::fs::write(p.raf().unwrap(), "").unwrap();
        assert!(picture_to_copy(&p, p.raf().unwrap()).is_err());
    }

    #[test]
    fn a_copy_is_in_srgb() {
        let tmp = tempfile::tempdir().unwrap();
        let adobe = adobe_jpeg(&solid_jpeg(60, 40, ADOBE));
        let p = photo(
            tmp.path(),
            &[("a.raf", raf_with(&adobe)), ("a.jpg", adobe.clone())],
        );
        for file in p.images() {
            let rgb = picture_to_copy(&p, file).unwrap();
            assert!(near(rgb.pixels[..3].try_into().unwrap(), adobe_in_srgb()));
        }
    }

    #[test]
    fn a_copy_of_a_view_only_file_is_its_still_picture() {
        let tmp = tempfile::tempdir().unwrap();
        let gif = cerno_test_files::gif(6, 4, &[[200, 0, 0], [0, 0, 200]]);
        let p = photo(tmp.path(), &[("a.gif", gif)]);
        let rgb = picture_to_copy(&p, p.key().unwrap()).unwrap();
        assert_eq!((rgb.width, rgb.height), (6, 4));
        assert_eq!(rgb.pixels[..3], [200, 0, 0]);
    }

    #[test]
    fn a_portrait_photo_loads_at_the_size_its_space_shows_it() {
        let tmp = tempfile::tempdir().unwrap();
        let turned = camera_jpeg(&solid_jpeg(600, 400, [0; 3]), Some(6), None, 400);
        let wide = Size {
            within: [500, 150],
            scale: 1.0,
        };
        let jpg = photo(tmp.path(), &[("a.jpg", turned.clone())]);
        let raf = photo(tmp.path(), &[("b.raf", raf_with(&turned))]);
        for p in [jpg, raf] {
            let rgb = load_picture(&p, wide).unwrap().rgb;
            assert_eq!((rgb.width, rgb.height), (100, 150));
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
    fn a_pair_shows_its_rafs_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0]))),
                ("a.jpg", solid_jpeg(300, 200, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, px(300)).unwrap().rgb;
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
        let picture = load_picture(&p, px(600)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (400, 600));
        assert_eq!(picture.orientation, 8);
    }

    #[test]
    fn a_jpeg_standing_in_for_a_damaged_preview_keeps_the_rafs_orientation() {
        let tmp = tempfile::tempdir().unwrap();
        let mut damaged = camera_jpeg(&solid_jpeg(60, 40, [0; 3]), Some(8), None, 0);
        // Its header says it's far too big, so it won't decode.
        let sof = damaged.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        damaged[sof + 5..sof + 9].copy_from_slice(&[0xEA, 0x60, 0xEA, 0x60]);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&damaged)),
                ("a.jpg", solid_jpeg(60, 40, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, px(60)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (40, 60));

        // It doesn't even say its size.
        damaged[sof + 1] = 0xFE;
        std::fs::write(p.raf().unwrap(), raf_with(&damaged)).unwrap();
        let picture = load_picture(&p, px(60)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (40, 60));
        assert_eq!(crate::make_thumbnail(&p).unwrap().width, 40);
    }

    #[test]
    fn a_turn_in_the_sidecar_wins_over_the_files_orientation() {
        // Red on the left and blue on the right, as stored. Its EXIF turns it 90° to the right.
        let halves = jpeg(
            600,
            400,
            |x, _| if x < 300 { [200, 0, 0] } else { [0, 0, 200] },
        );
        let turned = camera_jpeg(&halves, Some(6), None, 0);
        let raf = raf_with(&turned);
        let small = raf_with(&camera_jpeg(&solid_jpeg(60, 40, [0; 3]), Some(6), None, 0));
        let broken = b"FUJIFILM".to_vec();
        let kinds: [&[(&str, Vec<u8>)]; 5] = [
            &[("a.jpg", turned.clone())],
            &[("a.raf", raf.clone())],
            &[("a.raf", raf), ("a.jpg", turned.clone())],
            // The camera JPEG shows, since the RAF's preview is smaller, or won't load.
            &[("a.raf", small), ("a.jpg", turned.clone())],
            &[("a.raf", broken), ("a.jpg", turned)],
        ];
        for files in kinds {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), files);
            let corner = |picture: &Picture| {
                let red = picture.rgb.pixels[0] > 100;
                (picture.full, red, picture.orientation)
            };
            let load = || load_picture(&p, px(600)).unwrap();
            assert_eq!(corner(&load()), ((400, 600), true, 6));
            crate::turn_photo(&p, Turn::Right).unwrap();
            assert_eq!(corner(&load()), ((600, 400), false, 3));

            // A sidecar that can't be read leaves the photo as its files have it.
            std::fs::write(tmp.path().join("a.xmp"), "not a sidecar").unwrap();
            assert_eq!(corner(&load()), ((400, 600), true, 6));
        }
    }

    #[test]
    fn a_pair_whose_jpeg_has_no_orientation_keeps_the_rafs() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = camera_jpeg(&solid_jpeg(600, 400, [200, 0, 0]), Some(8), None, 400);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&preview)),
                ("a.jpg", solid_jpeg(60, 40, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, px(600)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (400, 600));
        assert_eq!(picture.orientation, 8);
        // The JPEG is smaller than the preview, so 100% is the preview's size, turned.
        assert_eq!(load_picture(&p, px(600)).unwrap().full, (400, 600));
    }

    #[test]
    fn a_pair_whose_jpeg_wont_read_shows_its_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0]))),
                ("a.jpg", b"not a jpeg".to_vec()),
            ],
        );
        let picture = load_picture(&p, px(600)).unwrap().rgb;
        assert!(all(&picture, [200, 0, 0]));
        // Asked for more than the preview holds, too.
        let big = load_picture(&p, px(1200)).unwrap();
        assert!(all(&big.rgb, [200, 0, 0]));
        assert_eq!(big.full, (600, 400));
        std::fs::remove_file(p.jpg().unwrap()).unwrap();
        assert!(all(&load_picture(&p, px(600)).unwrap().rgb, [200, 0, 0]));
    }

    #[test]
    fn a_bigger_jpeg_that_wont_decode_leaves_the_preview() {
        let tmp = tempfile::tempdir().unwrap();
        // Its header says 600 × 400, but its picture is cut off.
        let mut cut = solid_jpeg(600, 400, [0, 0, 200]);
        let scan = cut.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        cut.truncate(scan + 20);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(300, 200, [200, 0, 0]))),
                ("a.jpg", cut),
            ],
        );
        let picture = load_picture(&p, px(600)).unwrap();
        assert!(all(&picture.rgb, [200, 0, 0]));
        // 100% stays the same size at every zoom, so the photo doesn't jump.
        assert_eq!(picture.full, (600, 400));
        assert_eq!(load_picture(&p, px(300)).unwrap().full, (600, 400));
    }

    #[test]
    fn a_jpeg_no_bigger_than_the_preview_leaves_the_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(300, 200, [200, 0, 0]))),
                ("a.jpg", solid_jpeg(300, 200, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, px(600)).unwrap();
        assert!(all(&picture.rgb, [200, 0, 0]));
        assert_eq!(picture.full, (300, 200));
    }

    #[test]
    fn a_jpeg_claiming_no_size_or_too_big_a_size_leaves_the_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let mut no_height = solid_jpeg(600, 400, [0, 0, 200]);
        let sof = no_height
            .windows(2)
            .position(|w| w == [0xFF, 0xC0])
            .unwrap();
        no_height[sof + 5..sof + 7].copy_from_slice(&[0, 0]);
        for (name, jpg) in [("a", no_height), ("b", claims_size(60_000))] {
            let p = photo(
                tmp.path(),
                &[
                    (
                        &format!("{name}.raf"),
                        raf_with(&solid_jpeg(300, 200, [200, 0, 0])),
                    ),
                    (&format!("{name}.jpg"), jpg),
                ],
            );
            assert_eq!(
                load_picture(&p, px(300)).unwrap().full,
                (300, 200),
                "{name}"
            );
            assert!(
                all(&load_picture(&p, px(600)).unwrap().rgb, [200, 0, 0]),
                "{name}"
            );
        }
    }

    #[test]
    fn the_full_size_is_turned_as_the_picture_is() {
        let tmp = tempfile::tempdir().unwrap();
        // The preview is turned by its own orientation, since the JPEG has none.
        let turned = camera_jpeg(&solid_jpeg(300, 200, [200, 0, 0]), Some(6), None, 400);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&turned)),
                ("a.jpg", solid_jpeg(600, 400, [0, 0, 200])),
            ],
        );
        let picture = load_picture(&p, px(300)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (200, 300));
        assert_eq!(picture.orientation, 6);
        assert_eq!(picture.full, (400, 600));
        // The JPEG, shown at 100%, is turned as the preview was.
        let whole = load_picture(&p, px(600)).unwrap();
        assert!(all(&whole.rgb, [0, 0, 200]));
        assert_eq!((whole.rgb.width, whole.rgb.height), (400, 600));
        assert_eq!(whole.full, (400, 600));
    }

    #[test]
    fn a_lossless_jpeg_decodes_whole_then_shrinks() {
        let tmp = tempfile::tempdir().unwrap();
        let rgb = [0u8, 0, 200].repeat(400 * 200);
        let mut c = turbojpeg::Compressor::new().unwrap();
        c.set_lossless(true).unwrap();
        let image = Image {
            pixels: rgb.as_slice(),
            width: 400,
            pitch: 400 * 3,
            height: 200,
            format: PixelFormat::RGB,
        };
        let jpeg = c.compress_to_vec(image).unwrap();
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        let picture = load_picture(&p, px(100)).unwrap().rgb;
        assert_eq!((picture.width, picture.height), (100, 50));
        assert!(all(&picture, [0, 0, 200]));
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
        let picture = load_picture(&p, px(300)).unwrap().rgb;
        assert!(all(&picture, [0, 0, 200]));
    }

    #[test]
    fn a_photo_with_one_file_shows_that_file() {
        let tmp = tempfile::tempdir().unwrap();
        let raf = photo(
            tmp.path(),
            &[("a.raf", raf_with(&solid_jpeg(600, 400, [200, 0, 0])))],
        );
        assert!(all(&load_picture(&raf, px(600)).unwrap().rgb, [200, 0, 0]));
        let jpg = photo(tmp.path(), &[("b.jpg", solid_jpeg(600, 400, [0, 0, 200]))]);
        assert!(all(&load_picture(&jpg, px(600)).unwrap().rgb, [0, 0, 200]));
    }

    #[test]
    fn a_picture_is_shrunk_to_its_space_but_never_grown() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[("a.jpg", solid_jpeg(2000, 1000, [0, 0, 200]))],
        );
        // Decoded at 1/4, 500 × 250, then shrunk to fit.
        let small = load_picture(&p, px(300)).unwrap().rgb;
        assert_eq!((small.width, small.height), (300, 150));
        assert!(all(&small, [0, 0, 200]));
        let whole = load_picture(&p, px(5000)).unwrap().rgb;
        assert_eq!((whole.width, whole.height), (2000, 1000));
    }

    #[test]
    fn a_damaged_picture_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let junk = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        assert_eq!(
            load_picture(&junk, px(300)).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // A header that claims 60,000 × 60,000 pixels.
        let huge = photo(tmp.path(), &[("b.jpg", claims_size(60_000))]);
        // Refused at a screen's size too, where 1/8 would still be 7,500 px a side.
        for long in [1600, 60_000] {
            let e = load_picture(&huge, px(long)).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            assert!(e.to_string().contains("too big"), "{e}");
        }
    }

    #[test]
    fn a_picture_is_decoded_at_the_scale_of_its_space() {
        // 16,384 px square is too many pixels at full size, but 2,048 px at 1/8 fits.
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", claims_size(16_384))]);
        // The 8 px of data run out either way, but only the full size is refused for its size.
        let scaled = load_picture(&p, px(300)).unwrap_err();
        assert!(!scaled.to_string().contains("too big"), "{scaled}");
        let whole = load_picture(&p, px(16_384)).unwrap_err();
        assert!(whole.to_string().contains("too big"), "{whole}");
    }

    #[test]
    fn a_pair_shows_its_jpeg_when_more_is_asked_for_than_the_preview_holds() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(300, 200, [200, 0, 0]))),
                ("a.jpg", solid_jpeg(600, 400, [0, 0, 200])),
            ],
        );
        let fit = load_picture(&p, px(300)).unwrap();
        assert!(all(&fit.rgb, [200, 0, 0]), "the preview, while it's enough");
        assert_eq!(fit.full, (600, 400), "the JPEG's size, at 100%");
        let whole = load_picture(&p, px(600)).unwrap();
        assert_eq!((whole.rgb.width, whole.rgb.height), (600, 400));
        assert!(all(&whole.rgb, [0, 0, 200]));
    }

    #[test]
    fn the_full_size_is_upright() {
        let tmp = tempfile::tempdir().unwrap();
        let turned = camera_jpeg(&solid_jpeg(60, 40, [0; 3]), Some(6), None, 400);
        let jpg = photo(tmp.path(), &[("a.jpg", turned.clone())]);
        assert_eq!(load_picture(&jpg, px(10)).unwrap().full, (40, 60));
        let raf = photo(tmp.path(), &[("b.raf", raf_with(&turned))]);
        assert_eq!(load_picture(&raf, px(10)).unwrap().full, (40, 60));
        // A pair turned by its JPEG, which is bigger than its preview.
        let big = camera_jpeg(&solid_jpeg(120, 80, [0; 3]), Some(6), None, 400);
        let pair = photo(
            tmp.path(),
            &[
                ("c.raf", raf_with(&solid_jpeg(60, 40, [0; 3]))),
                ("c.jpg", big),
            ],
        );
        let picture = load_picture(&pair, px(60)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (40, 60));
        assert_eq!(picture.full, (80, 120));
    }

    /// 100% of a RAF+JPG photo from the owner's camera is its whole 7728 × 5152 JPEG. Needs
    /// the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn the_sample_pairs_show_their_whole_jpeg_at_full_size() {
        let dir = cerno_test_files::sample_folder();
        let files = ["jpg", "raf"].map(|ext| dir.join(format!("2026-12-20_0001.{ext}")));
        let p = crate::pairing::pair(files).remove(0);
        let fit = load_picture(&p, px(1600)).unwrap();
        let full = fit.full.0.max(fit.full.1);
        assert_eq!(full, 7728);
        let whole = load_picture(&p, px(full)).unwrap();
        assert_eq!(whole.rgb.width.max(whole.rgb.height), 7728);
        assert_eq!((whole.rgb.width, whole.rgb.height), whole.full);
    }

    #[test]
    fn a_raf_only_photo_shows_its_preview_and_knows_its_raws_size() {
        let tmp = tempfile::tempdir().unwrap();
        let turned = camera_jpeg(&solid_jpeg(300, 200, [200, 0, 0]), Some(6), None, 400);
        let p = photo(tmp.path(), &[("a.raf", raf_claiming(&turned, 900, 600))]);
        let fit = load_picture(&p, px(300)).unwrap();
        assert_eq!((fit.rgb.width, fit.rgb.height), (200, 300));
        assert_eq!(fit.full, (600, 900), "the raw's size, turned");
        assert_eq!(fit.preview, Some(300), "more comes from the raw");
        // Asked for more, the preview shows at its own size.
        let more = load_picture(&p, px(900)).unwrap();
        assert!(all(&more.rgb, [200, 0, 0]));
        assert_eq!((more.rgb.width, more.rgb.height), (200, 300));
        assert_eq!(more.full, (600, 900), "100% stays the same size");
        // It has no raw data.
        assert!(develop_picture(&p, px(900), true).is_err());
    }

    #[test]
    fn only_a_raw_bigger_than_its_preview_is_worth_developing() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(300, 200, [200, 0, 0]);
        let jpg = solid_jpeg(900, 600, [0, 0, 200]);
        for (name, files) in [
            ("same", vec![("a.raf", raf_claiming(&small, 300, 200))]),
            ("unknown", vec![("b.raf", raf_with(&small))]),
            (
                "pair",
                vec![("c.raf", raf_claiming(&small, 900, 600)), ("c.jpg", jpg)],
            ),
        ] {
            let p = photo(tmp.path(), &files);
            assert_eq!(load_picture(&p, px(300)).unwrap().preview, None, "{name}");
        }
    }

    #[test]
    fn a_raf_shot_square_has_a_square_size_at_100_percent() {
        let tmp = tempfile::tempdir().unwrap();
        let square = solid_jpeg(200, 200, [200, 0, 0]);
        let p = photo(tmp.path(), &[("a.raf", raf_claiming(&square, 900, 600))]);
        assert_eq!(load_picture(&p, px(200)).unwrap().full, (600, 600));
    }

    /// Needs the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn a_sample_raf_alone_shows_its_developed_raw_past_the_preview() {
        let dir = cerno_test_files::sample_folder();
        // The RAF alone, as if it had no JPEG.
        let p = crate::pairing::pair([dir.join("2026-12-20_0001.raf")]).remove(0);
        let fit = load_picture(&p, px(1600)).unwrap();
        assert_eq!(fit.rgb.width.max(fit.rgb.height), 1600);
        assert_eq!(fit.full.0.max(fit.full.1), 7728);
        assert_eq!(fit.preview, Some(4416));
        let most = load_picture(&p, px(7728)).unwrap().rgb;
        assert_eq!(most.width.max(most.height), 4416);
        let whole = develop_picture(&p, px(7728), true).unwrap();
        assert_eq!((whole.rgb.width, whole.rgb.height), fit.full);
        assert_eq!(whole.full, fit.full);

        // The same raw next to a sidecar, in a copy.
        let tmp = tempfile::tempdir().unwrap();
        let raf = std::fs::read(p.raf().unwrap()).unwrap();
        let p = photo(tmp.path(), &[("a.raf", raf)]);
        crate::turn_photo(&p, Turn::Right).unwrap();
        let turned = develop_picture(&p, px(7728), true).unwrap();
        assert_eq!(turned.full, (fit.full.1, fit.full.0));
        // 6 turns a picture 90° to the right.
        let expected = orient(whole.rgb.width, whole.rgb.height, whole.rgb.pixels, 6);
        assert!((turned.rgb.width, turned.rgb.height, turned.rgb.pixels) == expected);
    }

    /// The weave of a dark cloth, a few pixels wide, shows in the developed raw, and more clearly
    /// once it's sharpened. With rawler's bilinear filter it held 11% of the JPEG's detail. Needs
    /// the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn a_sample_developed_raw_holds_fine_detail() {
        let dir = cerno_test_files::sample_folder();
        let [raf, jpg] = ["raf", "jpg"].map(|ext| {
            let file = dir.join(format!("2026-12-20_0004.{ext}"));
            crate::pairing::pair([file]).remove(0)
        });
        // How much the green of one pixel differs from the next, in a square of the cloth.
        let detail = |rgb: &Rgb| {
            let rows = rgb.pixels.chunks(rgb.width as usize * 3);
            rows.skip(2900)
                .take(200)
                .flat_map(|row| row[5300 * 3 + 1..5500 * 3].windows(4).step_by(3))
                .map(|w| u32::from(w[0].abs_diff(w[3])))
                .sum::<u32>()
        };
        let jpeg = load_picture(&jpg, px(7728)).unwrap();
        let [soft, sharp] = [false, true].map(|on| develop_picture(&raf, px(7728), on).unwrap());
        let [jpeg, soft, sharp] =
            [jpeg, soft, sharp].map(|picture| f64::from(detail(&picture.rgb)));
        assert!(soft > 0.35 * jpeg, "{:.2}", soft / jpeg);
        assert!((1.1 * soft..jpeg).contains(&sharp), "{:.2}", sharp / jpeg);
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
