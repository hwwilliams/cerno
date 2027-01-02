//! Loads a photo's picture for the browser view, at the size of the space it's shown in (D-02,
//! D-97).

use std::io;
use std::path::Path;
use std::time::Instant;

use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};

use crate::colour::to_srgb;
use crate::crop::Cut;
use crate::develop::{cut_to_shape, develop_raw};
use crate::file::refused;
use crate::links;
use crate::pairing::Photo;
use crate::preview::{
    Preview, camera_and_already, jpeg_header, raf_preview, raf_raw_size, whole_jpeg,
};
use crate::sidecar::{shown_orientation, turn_of};
use crate::thumb::{Rgb, decompress, decompressor, scale_for};
use crate::view_only::{self, For};

/// The most pixels a view-only file may decode to. A camera's photo may have `MOST_CAMERA_PIXELS`.
/// More means a damaged file, or one made to use up memory.
pub const MOST_PIXELS: usize = 8192 * 8192;

/// The most pixels a JPEG may have before it's scaled. A JPEG's header can claim up to
/// 65,535 px a side, which even at 1/8 would fill `MOST_PIXELS`, so a small file made to use up
/// memory is refused here instead. The biggest camera JPEGs, about 100 MP, fit with room to spare.
const MOST_JPEG_PIXELS: usize = 16_384 * 16_384;

/// The most pixels of a camera's photo: its JPEG as the view, a copy and an export decode it, or its
/// raw. The biggest cameras, about 100 MP, fit whole. Their photos show at 100% that way, Copy image
/// gives all of a JPEG, and a small crop exports at nearly its own size.
pub const MOST_CAMERA_PIXELS: usize = 16_384 * 8192;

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
    /// Whether one file of a pair stood in for the other, which Cerno isn't allowed to read. The
    /// picture may be another one once that file's permissions are put right.
    pub stood_in: bool,
    /// For a pair whose JPEG wouldn't load, so the RAF's preview stands for it: that preview's long
    /// side. Said when more than the preview holds was asked for, and at any size when the JPEG's
    /// header gives no size Cerno can decode.
    pub jpeg_failed: Option<u32>,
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
    photo.images().for_each(links::wait_for_drive);
    if let Some((format, path)) = photo.view_only() {
        return view_only::picture(format, path, wanted, For::Picture);
    }
    let turned = shown_orientation(photo);
    let Some(raf) = photo.raf() else {
        let jpg = photo.jpg().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "a photo has neither a RAF nor a JPEG",
            )
        })?;
        return whole(photo, jpg, turned, wanted);
    };
    let read = raf_preview(raf).and_then(|p| Ok((size(&p).map_err(invalid)?, p)));
    let ((w, h), preview) = match (read, photo.jpg()) {
        (Ok(read), _) => read,
        (Err(e), Some(jpg)) => {
            let picture = whole(photo, jpg, turned, wanted)?;
            return Ok(Picture {
                stood_in: refused(&e),
                ..picture
            });
        }
        (Err(e), None) => return Err(e),
    };
    // A JPEG whose header can't be read leaves the RAF's preview as it is.
    let header = photo.jpg().map(jpeg_header);
    let stood_in = matches!(&header, Some(Err(e)) if refused(e));
    let header = header.and_then(Result::ok);
    let can_decode =
        |(w, h): (u32, u32)| pixel_count_within(w as usize, h as usize, MOST_JPEG_PIXELS).is_ok();
    let mut jpeg_failed = photo.jpg().is_some()
        && !header
            .and_then(|header| header.size)
            .is_some_and(can_decode);
    let found = header.map(|header| camera_and_already(photo, &header));
    let already = found.map_or(1, |(_, already)| already);
    // The RAF's preview is turned the camera's way up, even for a JPEG that was turned already.
    let preview = preview.turned_by(turned.or(found.map(|(camera, _)| camera)));
    // The bigger picture's size: the camera JPEG's, or for a photo with only a RAF, the raw's.
    // Only when it's bigger than the preview and of a size a picture can have.
    let bigger = match photo.jpg() {
        Some(_) => header.and_then(|header| {
            let size =
                (header.size).filter(|&size| is_bigger_within(size, (w, h), MOST_JPEG_PIXELS))?;
            // The camera's way round, as the preview is.
            Some(upright(size, already))
        }),
        None => raw_size(raf, (w, h)).filter(|&size| is_bigger(size, (w, h))),
    };
    let full = upright(bigger.unwrap_or((w, h)), preview.orientation);
    let long = wanted.long(full);
    // More than the preview holds shows the camera JPEG, or the preview if that won't load. It shows
    // as the preview does, so a JPEG with no orientation doesn't turn the photo on zoom.
    if let Some(jpg) = photo.jpg()
        && bigger.is_some()
        && long > w.max(h)
    {
        match whole(photo, jpg, Some(preview.orientation), wanted) {
            Ok(picture) => return Ok(picture),
            Err(_) => jpeg_failed = true,
        }
    }
    let rgb = match (picture(&preview, long), photo.jpg()) {
        (Ok(rgb), _) => rgb,
        (Err(_), Some(jpg)) => return whole(photo, jpg, Some(preview.orientation), wanted),
        (Err(e), None) => return Err(invalid(e)),
    };
    let raw_only = photo.jpg().is_none() && bigger.is_some();
    Ok(Picture {
        rgb,
        full,
        preview: raw_only.then_some(w.max(h)),
        orientation: preview.orientation,
        stood_in,
        jpeg_failed: jpeg_failed.then_some(w.max(h)),
    })
}

/// The developed raw of a photo with only a RAF, at the `wanted` size (D-106), turned as
/// `load_picture` turns its preview, and `sharpened` or not (D-108). It takes about a second, and is
/// for more than the preview holds (`Picture::preview`).
pub fn develop_picture(photo: &Photo, wanted: Size, sharpened: bool) -> io::Result<Picture> {
    photo.images().for_each(links::wait_for_drive);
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
        stood_in: false,
        jpeg_failed: None,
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

/// The picture of the photo's JPEG, `jpg`, turned by its own orientation, or shown as `turned` says
/// when it's given.
fn whole(photo: &Photo, jpg: &Path, turned: Option<u16>, wanted: Size) -> io::Result<Picture> {
    let jpeg = whole_jpeg(jpg)?;
    let (jpeg, shown, _) = jpeg.shown_as(photo, turned);
    let full = upright(size(&jpeg).map_err(invalid)?, jpeg.orientation);
    let rgb = picture(&jpeg, wanted.long(full)).map_err(invalid)?;
    Ok(Picture {
        rgb,
        full,
        preview: None,
        orientation: shown,
        stood_in: false,
        jpeg_failed: None,
    })
}

/// The picture to copy from `file`, which is one of the photo's (D-183): the whole of it, in sRGB and
/// turned the way the photo shows. A RAF gives its preview, which keeps the film simulation.
pub fn picture_to_copy(photo: &Photo, file: &Path) -> io::Result<Rgb> {
    if let Some((format, path)) = photo.view_only() {
        return view_only::picture(format, path, Size::long_side(u32::MAX), For::Picture)
            .map(|picture| picture.rgb);
    }
    let turned = turn_of(photo);
    let jpeg = if photo.raf() == Some(file) {
        raf_preview(file)?.turned_by(turned)
    } else {
        whole_jpeg(file)?.turned_for(photo, turned)
    };
    srgb_picture(&jpeg, &Cut::whole(u32::MAX), MOST_CAMERA_PIXELS)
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

/// Whether a raw this size has more to show than the `preview`, and is of a size Cerno develops.
pub(crate) fn is_bigger(size: (u32, u32), preview: (u32, u32)) -> bool {
    is_bigger_within(size, preview, MOST_CAMERA_PIXELS)
}

/// What `is_bigger` gives, with `most` in place of `MOST_CAMERA_PIXELS`.
fn is_bigger_within((width, height): (u32, u32), preview: (u32, u32), most: usize) -> bool {
    width.max(height) > preview.0.max(preview.1)
        && (width as usize).saturating_mul(height as usize) <= most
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
/// its orientation. A JPEG too big to decode whole comes as big as it can.
pub(crate) fn picture(preview: &Preview, long: u32) -> Result<Rgb, Error> {
    let long = long.min(longest_within(size(preview)?, MOST_CAMERA_PIXELS));
    picture_within(preview, &Cut::whole(long), MOST_CAMERA_PIXELS)
}

/// The long side of the biggest picture of a JPEG this size that has at most `most` pixels.
fn longest_within((width, height): (u32, u32), most: usize) -> u32 {
    let (width, height) = (width as usize, height as usize);
    Decompressor::supported_scaling_factors()
        .into_iter()
        .filter(|f| f.scale(width).saturating_mul(f.scale(height)) <= most)
        .map(|f| f.scale(width.max(height)) as u32)
        .max()
        // No scale fits, so `picture_within` refuses it.
        .unwrap_or(u32::MAX)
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
    let whole = header;
    let header = header.scaled(factor);
    let count = pixel_count_within(header.width, header.height, most)?;
    d.set_scaling_factor(factor)?;
    let mut pixels = vec![0u8; count * 3];
    decompress(
        &mut d,
        &whole,
        &preview.jpeg,
        Image {
            pixels: pixels.as_mut_slice(),
            width: header.width,
            pitch: header.width * 3,
            height: header.height,
            format: PixelFormat::RGB,
        },
        false,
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
    use crate::preview::tests::{
        all, camera_jpeg, jpeg, jpeg_with_thumbnail, photo, raf_claiming, raf_with, red_quarters,
        solid_jpeg, tagged_upright_pair, upright_pair,
    };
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
    fn a_100_mp_camera_jpeg_shows_whole_at_100_percent() {
        // The size of a Fujifilm GFX100's JPEG.
        let (width, height) = (11_648, 8736);
        let big = cerno_test_files::gray_jpeg(width, height);
        let whole = (width as u32, height as u32);
        // A photo with a JPEG alone, and a pair, whose RAF's preview is smaller.
        let preview = solid_jpeg(600, 450, [200, 0, 0]);
        let files = [
            vec![("a.jpg", big.clone())],
            vec![("a.raf", raf_with(&preview)), ("a.jpg", big)],
        ];
        for files in files {
            let tmp = tempfile::tempdir().unwrap();
            let picture = load_picture(&photo(tmp.path(), &files), px(16_384)).unwrap();
            assert_eq!(picture.full, whole);
            assert_eq!((picture.rgb.width, picture.rgb.height), whole);
        }
    }

    #[test]
    fn a_progressive_jpeg_of_100_mp_shows() {
        // The size of a Fujifilm GFX100's JPEG, as another app might save it again.
        let tmp = tempfile::tempdir().unwrap();
        let files = [("a.jpg", cerno_test_files::progressive_jpeg(11_648, 8736))];
        let photo = photo(tmp.path(), &files);
        let picture = load_picture(&photo, px(16_384)).unwrap();
        assert_eq!(picture.full, (11_648, 8736));
        assert_eq!((picture.rgb.width, picture.rgb.height), (11_648, 8736));
        // The grid's picture needs as much memory, at 1/8 of the size.
        let thumbnail = crate::thumb::make_thumbnail(&photo).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (512, 384));
    }

    #[test]
    fn a_jpeg_too_big_to_decode_whole_comes_as_big_as_it_can() {
        // 140 million pixels, asked for first at 100%.
        let tmp = tempfile::tempdir().unwrap();
        let files = [("a.jpg", cerno_test_files::gray_jpeg(14_000, 10_000))];
        let picture = load_picture(&photo(tmp.path(), &files), px(16_384)).unwrap();
        assert_eq!(picture.full, (14_000, 10_000));
        // At 7/8, the biggest scale that stays within `MOST_CAMERA_PIXELS`.
        assert_eq!((picture.rgb.width, picture.rgb.height), (12_250, 8750));
    }

    #[test]
    fn a_copy_of_a_100_mp_camera_jpeg_is_the_whole_of_it() {
        // The size of a Fujifilm GFX100's JPEG.
        let (width, height) = (11_648, 8736);
        let tmp = tempfile::tempdir().unwrap();
        let files = [("a.jpg", cerno_test_files::gray_jpeg(width, height))];
        let p = photo(tmp.path(), &files);
        let copied = picture_to_copy(&p, p.key().unwrap()).unwrap();
        assert_eq!((copied.width, copied.height), (width as u32, height as u32));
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

    #[cfg(unix)]
    #[test]
    fn only_a_file_of_a_pair_that_cerno_may_not_read_is_stood_in_for() {
        use crate::file::tests::set_mode;
        // Root can read any file.
        if crate::sidecar::tests::is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let jpg = solid_jpeg(600, 400, [0, 0, 200]);
        let raf = raf_with(&solid_jpeg(300, 200, [200, 0, 0]));
        let pair = photo(tmp.path(), &[("a.raf", raf), ("a.jpg", jpg.clone())]);
        let stood_in = |p: &Photo| load_picture(p, px(300)).unwrap().stood_in;
        for file in pair.images() {
            assert!(!stood_in(&pair));
            set_mode(file, 0o000);
            assert!(stood_in(&pair), "{}", file.display());
            set_mode(file, 0o600);
        }
        // A photo of one file has none to stand in.
        let gif = cerno_test_files::gif(6, 4, &[[200, 0, 0]]);
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="6" height="4"/>"#.to_vec();
        for file in [("b.jpg", jpg), ("c.gif", gif), ("d.svg", svg)] {
            let name = file.0;
            assert!(!stood_in(&photo(tmp.path(), &[file])), "{name}");
        }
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

    /// Red at the top, for a photo that orientation 6 turns upright, or at the bottom for 8.
    const UPRIGHT: [(u16, [bool; 4]); 2] = [
        (6, [true, true, false, false]),
        (8, [false, false, true, true]),
    ];

    #[test]
    fn a_pair_whose_jpeg_was_turned_upright_is_not_turned_again() {
        let pairs = UPRIGHT.into_iter().flat_map(|(orientation, upright)| {
            [upright_pair(orientation), tagged_upright_pair(orientation)]
                .map(|files| (orientation, upright, files))
        });
        for (orientation, upright, files) in pairs {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &files);
            // The RAF's preview shows when it holds enough, and the JPEG past that, as at 100%.
            let preview = load_picture(&p, px(600)).unwrap();
            let zoomed = load_picture(&p, px(1200)).unwrap();
            assert_eq!((preview.rgb.width, preview.rgb.height), (400, 600));
            assert_eq!((zoomed.rgb.width, zoomed.rgb.height), (800, 1200));
            for picture in [preview, zoomed] {
                assert_eq!(picture.full, (800, 1200), "{orientation}");
                assert_eq!(picture.orientation, orientation);
                assert_eq!(red_quarters(&picture.rgb), upright, "{orientation}");
            }
            for file in [p.jpg().unwrap(), p.raf().unwrap()] {
                let copied = picture_to_copy(&p, file).unwrap();
                assert!(copied.width < copied.height, "{}", file.display());
                assert_eq!(red_quarters(&copied), upright, "{}", file.display());
            }
        }
    }

    /// `jpg` as an editor saves it again after turning its pixels: it writes orientation 1 and keeps
    /// the camera's thumbnail, which still asks for the `turn`.
    fn saved_keeping_the_thumbnail(jpg: &[u8], turn: u16) -> Vec<u8> {
        let upright = (exif::Tag::Orientation, exif::Value::Short(vec![1]));
        let maker = (exif::Tag::Make, crate::details::tests::ascii("FUJIFILM"));
        let small = solid_jpeg(160, 120, [0; 3]);
        jpeg_with_thumbnail(jpg, &[upright, maker], Some((turn, &small)))
    }

    /// `jpg` as an editor saves it again with neither an orientation nor a thumbnail.
    fn saved_bare(jpg: &[u8]) -> Vec<u8> {
        let model = (exif::Tag::Model, crate::details::tests::ascii("X100VI"));
        jpeg_with_thumbnail(jpg, &[model], None)
    }

    /// `jpg` as an editor saves it again with orientation 1 and no thumbnail.
    fn saved_saying_1(jpg: &[u8]) -> Vec<u8> {
        let upright = (exif::Tag::Orientation, exif::Value::Short(vec![1]));
        jpeg_with_thumbnail(jpg, &[upright], None)
    }

    /// A turn that the JPEG's shape doesn't tell of shows by other signs (#594).
    #[test]
    fn a_turned_jpeg_of_any_shape_is_not_turned_again() {
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        let colour = |is_red| if is_red { red } else { blue };
        let square = jpeg(800, 800, |_, y| colour(y >= 400));
        let cropped = jpeg(1200, 800, |_, y| colour(y >= 400));
        let half_turned = jpeg(1200, 800, |x, _| colour(x >= 600));
        let at_bottom = [false, false, true, true];
        let at_right = [false, true, false, true];
        for (name, raf_says, jpg, shown) in [
            ("square", 8, square.clone(), at_bottom),
            ("square saved", 8, saved_bare(&square), at_bottom),
            ("square saved with 1", 8, saved_saying_1(&square), at_bottom),
            (
                "cropped",
                8,
                saved_keeping_the_thumbnail(&cropped, 8),
                at_bottom,
            ),
            ("cropped bare", 8, saved_bare(&cropped), at_bottom),
            (
                "half",
                3,
                saved_keeping_the_thumbnail(&half_turned, 3),
                at_right,
            ),
            ("half bare", 3, saved_bare(&half_turned), at_right),
        ] {
            let stored = jpeg(600, 400, |x, _| colour(x < 300));
            let raf = raf_with(&camera_jpeg(&stored, Some(raf_says), None, 0));
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &[("a.raf", raf), ("a.jpg", jpg)]);
            for size in [px(400), px(1200)] {
                let picture = load_picture(&p, size).unwrap();
                assert_eq!(red_quarters(&picture.rgb), shown, "{name}");
                assert_eq!(picture.orientation, raf_says, "{name}");
            }
        }
    }

    /// The sidecar's turn counts on the picture as the camera stored it. The turned JPEG's thumbnail
    /// still says how that lay, so the turn stays right without the RAF (#594).
    #[test]
    fn a_turned_jpeg_keeps_its_sidecars_turn_when_the_raf_goes() {
        let [raf, (_, upright)] = upright_pair(8);
        let jpg = saved_keeping_the_thumbnail(&upright, 8);
        let as_the_camera_stored_it = [true, false, true, false];
        for raf_stays_damaged in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &[raf.clone(), ("a.jpg", jpg.clone())]);
            crate::turn_photo(&p, Turn::Right).unwrap();
            let raf_path = p.raf().unwrap().to_path_buf();
            let mut files = vec![p.jpg().unwrap().to_path_buf()];
            files.push(tmp.path().join("a.xmp"));
            if raf_stays_damaged {
                std::fs::write(&raf_path, b"damaged").unwrap();
                files.push(raf_path);
            } else {
                std::fs::remove_file(raf_path).unwrap();
            }
            let left = crate::pairing::pair(files).remove(0);
            let picture = load_picture(&left, px(1200)).unwrap();
            assert_eq!(picture.orientation, 1, "{raf_stays_damaged}");
            assert_eq!(
                red_quarters(&picture.rgb),
                as_the_camera_stored_it,
                "{raf_stays_damaged}"
            );
        }
    }

    /// Another maker's JPEG never had a RAF, so its thumbnail's orientation says nothing here.
    #[test]
    fn another_makers_jpeg_counts_as_it_is_stored() {
        let upright = (exif::Tag::Orientation, exif::Value::Short(vec![1]));
        let small = solid_jpeg(160, 120, [0; 3]);
        let tall = solid_jpeg(60, 80, [0; 3]);
        let jpg = jpeg_with_thumbnail(&tall, &[upright], Some((8, &small)));
        let tmp = tempfile::tempdir().unwrap();
        let picture = load_picture(&photo(tmp.path(), &[("a.jpg", jpg)]), px(80)).unwrap();
        assert_eq!(picture.orientation, 1);
    }

    /// Only a JPEG with no orientation, or 1, counts as turned already, and only with a sign of it. Any
    /// other one is turned as before.
    #[test]
    fn a_jpeg_that_may_not_be_turned_already_is_turned_as_before() {
        let tmp = tempfile::tempdir().unwrap();
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        let top = jpeg(800, 1200, |_, y| if y < 600 { red } else { blue });
        let wide = jpeg(1200, 800, |x, _| if x < 600 { red } else { blue });
        let at_left = [true, false, true, false];
        let at_bottom = [false, false, true, true];
        for (name, raf_says, jpg, shown) in [
            // Its own turn counts, though its shape isn't the RAF's.
            ("tagged", 8, camera_jpeg(&top, Some(3), None, 0), at_bottom),
            // It has the RAF's shape, so its own 1 counts.
            ("upright", 8, camera_jpeg(&wide, Some(1), None, 0), at_left),
            // The camera's own file with only its orientation changed, its preview still in it.
            (
                "retagged",
                8,
                camera_jpeg(&wide, Some(1), Some(&wide), 1000),
                at_left,
            ),
            // A crop of another shape, beside a RAF that a half turn turns.
            ("half", 3, top, at_bottom),
        ] {
            let stored = jpeg(600, 400, |x, _| if x < 300 { red } else { blue });
            let raf = raf_with(&camera_jpeg(&stored, Some(raf_says), None, 0));
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let p = photo(&dir, &[("a.raf", raf), ("a.jpg", jpg)]);
            let picture = load_picture(&p, px(1200)).unwrap();
            assert_eq!(red_quarters(&picture.rgb), shown, "{name}");
        }
    }

    /// A turn in the sidecar counts on the picture as the camera stored it, so it turns the upright
    /// JPEG as far as it turns the RAF's preview.
    #[test]
    fn a_turn_turns_an_upright_jpeg_with_its_raf() {
        for (orientation, _) in UPRIGHT {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &upright_pair(orientation));
            for _ in 0..4 {
                crate::turn_photo(&p, Turn::Right).unwrap();
                let preview = load_picture(&p, px(600)).unwrap();
                let zoomed = load_picture(&p, px(1200)).unwrap();
                assert_eq!(zoomed.full, preview.full, "{orientation}");
                assert_eq!(zoomed.rgb.width.max(zoomed.rgb.height), 1200);
                assert_eq!(
                    zoomed.rgb.width < zoomed.rgb.height,
                    preview.rgb.width < preview.rgb.height,
                    "{orientation}"
                );
                assert_eq!(red_quarters(&zoomed.rgb), red_quarters(&preview.rgb));
            }
        }
    }

    #[test]
    fn an_upright_jpeg_standing_in_for_a_damaged_preview_is_not_turned_again() {
        let tmp = tempfile::tempdir().unwrap();
        let [(raf, mut bytes), jpg] = upright_pair(8);
        // The preview still says its size and orientation, but its picture is cut off. It starts
        // 100 bytes into the RAF.
        let mut preview = bytes.split_off(100);
        let scan = preview.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
        preview.truncate(scan + 20);
        let p = photo(tmp.path(), &[(raf, raf_with(&preview)), jpg]);
        let picture = load_picture(&p, px(600)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (400, 600));
        assert_eq!(red_quarters(&picture.rgb), [false, false, true, true]);
        assert_eq!(picture.orientation, 8);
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
        let picture = load_picture(&p, px(600)).unwrap();
        assert!(all(&picture.rgb, [200, 0, 0]));
        // Its header gives no size, so it's known at any size asked for.
        assert_eq!(picture.jpeg_failed, Some(600));
        // Asked for more than the preview holds, too.
        let big = load_picture(&p, px(1200)).unwrap();
        assert!(all(&big.rgb, [200, 0, 0]));
        assert_eq!(big.full, (600, 400));
        assert!(!big.stood_in, "a damaged file isn't one Cerno may not read");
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
        assert_eq!(picture.jpeg_failed, Some(300));
        // The preview is enough here, so the JPEG isn't tried.
        let fit = load_picture(&p, px(300)).unwrap();
        assert_eq!((fit.full, fit.jpeg_failed), ((600, 400), None));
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
        assert_eq!(picture.jpeg_failed, None, "it's no bigger, not broken");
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
            let big = load_picture(&p, px(600)).unwrap();
            assert!(all(&big.rgb, [200, 0, 0]), "{name}");
            assert_eq!(big.jpeg_failed, Some(300), "{name}");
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
        let picture = load_picture(&p, px(300)).unwrap();
        assert!(all(&picture.rgb, [0, 0, 200]));
        assert!(!picture.stood_in);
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
        // The 8 px of data run out either way. Neither size is refused as too big, since a full-size
        // request comes at the biggest scale that fits.
        for long in [300, 16_384] {
            let e = load_picture(&p, px(long)).unwrap_err();
            assert!(!e.to_string().contains("too big"), "{e}");
        }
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
        assert_eq!((fit.jpeg_failed, whole.jpeg_failed), (None, None));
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
        assert_eq!(more.jpeg_failed, None, "it has no JPEG");
        // It has no raw data.
        assert!(develop_picture(&p, px(900), true).is_err());
    }

    #[test]
    fn a_100_mp_raw_is_developed_past_its_preview() {
        // What a Fujifilm GFX100's raw develops to, beside a preview smaller than that.
        let preview = solid_jpeg(400, 300, [200, 0, 0]);
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[("a.raf", raf_claiming(&preview, 11_648, 8736))],
        );
        let picture = load_picture(&p, px(16_384)).unwrap();
        assert_eq!(picture.full, (11_648, 8736));
        assert_eq!(picture.preview, Some(400), "more comes from the raw");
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
        assert!(!whole.stood_in);
        assert_eq!((whole.rgb.width, whole.rgb.height), fit.full);
        assert_eq!(whole.full, fit.full);
        let soft = develop_picture(&p, px(7728), false).unwrap();
        assert!(
            soft.rgb.pixels != whole.rgb.pixels,
            "sharpened only when asked"
        );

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

    /// An 8 px JPEG whose header claims `side` × `side` pixels.
    fn claims_size(side: u16) -> Vec<u8> {
        let mut jpeg = solid_jpeg(8, 8, [0; 3]);
        let sof = jpeg.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        let [hi, lo] = side.to_be_bytes();
        jpeg[sof + 5..sof + 9].copy_from_slice(&[hi, lo, hi, lo]);
        jpeg
    }
}
