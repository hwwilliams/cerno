//! Makes a photo's thumbnail: 512 px on its long side, upright, as a JPEG (D-55).

use std::fs::File;
use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard};

use fast_image_resize::images::{CroppedImage, Image as Pixels};
use fast_image_resize::{PixelType, Resizer};
use turbojpeg::{
    Compressor, DecompressHeader, Decompressor, Image, PixelFormat, ScalingFactor, Subsamp,
};

use crate::crop::Cut;
use crate::file;
use crate::pairing::Photo;
use crate::picture::{MOST_CAMERA_PIXELS, Size, invalid};
use crate::preview::{Preview, camera_orientation, preview, whole_jpeg};
use crate::sidecar::shown_orientation;
use crate::view_only::{self, For, Format};

/// A thumbnail's long side, in pixels (D-55).
pub const THUMBNAIL_SIZE: u32 = 512;

/// The JPEG quality thumbnails are saved at.
const QUALITY: i32 = 80;

/// The most pixels a preview may decode to. More means a damaged file, or one made to use up
/// memory.
const MOST_PIXELS: usize = 4096 * 4096;

/// The most memory libjpeg-turbo may use for one decode, on top of the pixels. A progressive JPEG
/// needs all its coefficients at once at any scale, which is up to 6 bytes for each pixel of a
/// colour one. So this takes a progressive JPEG of `MOST_CAMERA_PIXELS`, with 32 MiB to spare.
const MOST_DECODER_BYTES: usize = 6 * MOST_CAMERA_PIXELS + (32 << 20);

/// A progressive JPEG of more pixels than this may need over 256 MiB, so it decodes alone.
const MOST_PIXELS_TOGETHER: usize = (256 << 20) / 6;

static BIG_DECODES: BigDecodes = BigDecodes::new();

/// The most passes a progressive JPEG may take. A damaged file can claim thousands, and each
/// takes time. libjpeg-turbo suggests 500 for files from elsewhere.
const MOST_SCANS: u32 = 500;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// A photo's thumbnail, as a JPEG.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thumbnail {
    pub width: u32,
    pub height: u32,
    pub jpeg: Vec<u8>,
}

/// A thumbnail's pixels, three bytes each, row by row from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rgb {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

impl Thumbnail {
    /// The thumbnail's pixels, shrunk to `long` px on the long side if it's bigger. A GPU draws
    /// a picture much bigger than its space jagged, so it's shrunk here with a proper filter.
    /// A JPEG that doesn't decode to the thumbnail's own size is an error, so a damaged one
    /// can't ask for a huge picture.
    pub fn rgb(&self, long: u32) -> io::Result<Rgb> {
        let (w, h) = (self.width, self.height);
        let mut d = decompressor().map_err(|e| invalid(e.into()))?;
        let header = d.read_header(&self.jpeg).map_err(|e| invalid(e.into()))?;
        if (header.width, header.height) != (w as usize, h as usize) || w.max(h) > THUMBNAIL_SIZE {
            return Err(invalid("the thumbnail isn't the size it says".into()));
        }
        let mut pixels = vec![0u8; w as usize * h as usize * 3];
        d.decompress(
            &self.jpeg,
            Image {
                pixels: pixels.as_mut_slice(),
                width: w as usize,
                pitch: w as usize * 3,
                height: h as usize,
                format: PixelFormat::RGB,
            },
        )
        .map_err(|e| invalid(e.into()))?;
        let whole = Rgb {
            width: w,
            height: h,
            pixels,
        };
        whole.shrunk(long).map_err(invalid)
    }
}

impl Rgb {
    /// The picture at most `long` px on its long side, shrunk with a proper filter if it's bigger.
    pub(crate) fn shrunk(self, long: u32) -> Result<Rgb, Error> {
        let size = fit(self.width, self.height, long.max(1));
        self.resized(size)
    }

    /// The picture made this wide and high with a proper filter.
    fn resized(self, (width, height): (u32, u32)) -> Result<Rgb, Error> {
        if (width, height) == (self.width, self.height) {
            return Ok(self);
        }
        let big = Pixels::from_vec_u8(self.width, self.height, self.pixels, PixelType::U8x3)?;
        let mut small = Pixels::new(width, height, PixelType::U8x3);
        Resizer::new().resize(&big, &mut small, None)?;
        Ok(Rgb {
            width,
            height,
            pixels: small.into_vec(),
        })
    }

    /// The part of the picture that `cut` keeps, at the size it asks for, turned by the EXIF
    /// `orientation`. This is the whole stored photo, at `cut.long()` px or more.
    pub(crate) fn cut_and_turned(self, cut: &Cut, orientation: u16) -> Result<Rgb, Error> {
        match cut.part((self.width, self.height)) {
            Some((part, size)) => {
                (self.only(part).resized(size)?).shrunk_and_turned(u32::MAX, orientation)
            }
            None => self.shrunk_and_turned(cut.long(), orientation),
        }
    }

    /// The part of the picture at this left and top, of this width and height, which lies within it. The
    /// pixels are moved in place, since a picture can take over 100 MB.
    fn only(mut self, [left, top, width, height]: [u32; 4]) -> Rgb {
        let (row, whole_row) = (width as usize * 3, self.width as usize * 3);
        for y in 0..height as usize {
            let from = (top as usize + y) * whole_row + left as usize * 3;
            self.pixels.copy_within(from..from + row, y * row);
        }
        self.pixels.truncate(row * height as usize);
        Rgb {
            width,
            height,
            pixels: self.pixels,
        }
    }

    /// The picture `shrunk` to `long` px and turned by the EXIF `orientation`.
    pub(crate) fn shrunk_and_turned(self, long: u32, orientation: u16) -> Result<Rgb, Error> {
        let small = self.shrunk(long)?;
        let (width, height, pixels) = orient(small.width, small.height, small.pixels, orientation);
        Ok(Rgb {
            width,
            height,
            pixels,
        })
    }
}

/// Whether the photo is a pair whose RAF can't be opened for lack of permission. A thumbnail of the
/// JPEG made then lacks what the RAF says of the camera's turn (D-97), so it may show on its side.
pub fn raf_refused(photo: &Photo) -> bool {
    let raf = photo.jpg().and(photo.raf());
    raf.is_some_and(|raf| File::open(raf).is_err_and(|e| file::refused(&e)))
}

/// Makes the photo's thumbnail from the preview inside its files (D-02). The preview's black bars
/// are cut off, and the thumbnail is turned by the orientation in the photo's sidecar (D-105), or
/// else by the camera's, as the picture is. A picture smaller than 512 px stays its own size, except
/// an SVG. A view-only file's thumbnail is made from its whole picture (D-180).
pub fn make_thumbnail(photo: &Photo) -> io::Result<Thumbnail> {
    make_turned(photo, shown_orientation(photo))
}

/// Makes the photo's thumbnail as `make_thumbnail` does, turned by the orientation `turned`, or by
/// the camera's when that's None.
pub(crate) fn make_turned(photo: &Photo, turned: Option<u16>) -> io::Result<Thumbnail> {
    photo.images().for_each(crate::links::wait_for_drive);
    if let Some((format, path)) = photo.view_only() {
        return view_only_thumbnail(format, path);
    }
    let turned = turned.or_else(|| camera_orientation(photo).ok());
    let preview = preview(photo)?.turned_for(photo, turned);
    let made = match (thumbnail(&preview), photo.jpg()) {
        // A FlashPix preview that won't decode. The whole JPEG may still.
        (Err(_), Some(jpg)) if preview.shape.is_some() => {
            // Only a JPEG that nobody turned gives its FlashPix preview, so `turned` fits it.
            thumbnail(&whole_jpeg(jpg)?.turned_by(turned))
        }
        (made, _) => made,
    };
    made.map_err(invalid)
}

fn view_only_thumbnail(format: Format, path: &Path) -> io::Result<Thumbnail> {
    let small = view_only::picture(
        format,
        path,
        Size::long_side(THUMBNAIL_SIZE),
        For::Thumbnail(path),
    )?
    .rgb;
    encoded(small.width, small.height, &small.pixels).map_err(invalid)
}

fn thumbnail(preview: &Preview) -> Result<Thumbnail, Error> {
    let mut d = decompressor()?;
    let header = d.read_header(&preview.jpeg)?;
    let whole = header;
    let (width, height) = (u32::try_from(header.width)?, u32::try_from(header.height)?);
    let (left, top, w, h) = without_bars(width, height, preview.shape);
    let barred = (w, h) != (width, height);
    // A preview with bars decodes at full size. A smaller decode would blend the bar's edge into
    // the photo, since libjpeg-turbo scales whole 8 × 8 blocks.
    let factor = if barred || header.is_lossless {
        ScalingFactor::ONE
    } else {
        scale_for(header.width.max(header.height), THUMBNAIL_SIZE)
    };
    let header = header.scaled(factor);
    let count = (header.width)
        .checked_mul(header.height)
        .filter(|&n| n > 0 && n <= MOST_PIXELS)
        .ok_or("the preview is empty, or too big for a thumbnail")?;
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
        true,
    )?;
    let (dw, dh) = (u32::try_from(header.width)?, u32::try_from(header.height)?);
    let (left, top, w, h) = if barred {
        (left, top, w, h)
    } else {
        (0, 0, dw, dh)
    };
    let decoded = Pixels::from_vec_u8(dw, dh, pixels, PixelType::U8x3)?;
    // Resizing the cropped picture keeps the filter from reaching into the bars.
    let photo = CroppedImage::new(&decoded, left, top, w, h)?;
    let (out_w, out_h) = fit(w, h, THUMBNAIL_SIZE);
    let mut small = Pixels::new(out_w, out_h, PixelType::U8x3);
    Resizer::new().resize(&photo, &mut small, None)?;
    let (width, height, pixels) = orient(out_w, out_h, small.into_vec(), preview.orientation);
    encoded(width, height, &pixels)
}

fn encoded(width: u32, height: u32, pixels: &[u8]) -> Result<Thumbnail, Error> {
    Ok(Thumbnail {
        width,
        height,
        jpeg: encode(width, height, pixels)?,
    })
}

/// A JPEG decoder with limits on passes and memory, for files from anywhere.
pub(crate) fn decompressor() -> Result<Decompressor, turbojpeg::Error> {
    let mut d = Decompressor::new()?;
    d.set_scan_limit(MOST_SCANS)?;
    d.set_max_memory(Some(MOST_DECODER_BYTES))?;
    Ok(d)
}

/// Decodes `jpeg` into `image` with `d`, which has read its header, `whole`. A big progressive JPEG
/// waits until no other one decodes, so the threads that make pictures and thumbnails can't all
/// take that memory at once. `thumbnail` says that it's for one, which `stop_big_thumbnails` then
/// refuses.
pub(crate) fn decompress(
    d: &mut Decompressor,
    whole: &DecompressHeader,
    jpeg: &[u8],
    image: Image<&mut [u8]>,
    thumbnail: bool,
) -> Result<(), Error> {
    let _turn = if is_big(whole.is_progressive, whole.width, whole.height) {
        Some(BIG_DECODES.turn(thumbnail).ok_or("Cerno is closing")?)
    } else {
        None
    };
    Ok(d.decompress(jpeg, image)?)
}

/// Makes the thumbnails that wait to decode a big progressive JPEG fail, as Cerno closes. Closing
/// waits for every thread, and there's one of these for each core.
pub fn stop_big_thumbnails() {
    BIG_DECODES.stop_thumbnails();
}

/// Lets one big progressive JPEG decode at a time. Thumbnails queue among themselves first, so a
/// photo's picture waits behind one of them at most.
struct BigDecodes {
    decoding: Mutex<()>,
    thumbnails: Mutex<()>,
    stopped: AtomicBool,
}

impl BigDecodes {
    const fn new() -> Self {
        BigDecodes {
            decoding: Mutex::new(()),
            thumbnails: Mutex::new(()),
            stopped: AtomicBool::new(false),
        }
    }

    /// Waits for the turn to decode, which lasts as long as what it gives. None for a thumbnail
    /// once they're stopped.
    fn turn(&self, thumbnail: bool) -> Option<(Option<MutexGuard<'_, ()>>, MutexGuard<'_, ()>)> {
        fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
            mutex.lock().unwrap_or_else(|e| e.into_inner())
        }
        let queued = thumbnail.then(|| lock(&self.thumbnails));
        let decoding = lock(&self.decoding);
        let stopped = thumbnail && self.stopped.load(Ordering::Relaxed);
        (!stopped).then_some((queued, decoding))
    }

    fn stop_thumbnails(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }
}

fn is_big(is_progressive: bool, width: usize, height: usize) -> bool {
    is_progressive && width.saturating_mul(height) > MOST_PIXELS_TOGETHER
}

/// The smallest scale libjpeg-turbo offers that keeps a `long` px side at `target` px or more.
/// A picture smaller than that decodes at full size. For a 512 px thumbnail, the RAF's 4416 px
/// preview decodes at 1/8.
pub(crate) fn scale_for(long: usize, target: u32) -> ScalingFactor {
    let target = target as usize;
    Decompressor::supported_scaling_factors()
        .into_iter()
        .filter(|f| f.num() <= f.denom() && f.scale(long) >= target)
        .min_by_key(|f| f.scale(long))
        .unwrap_or(ScalingFactor::ONE)
}

/// The size of a `w` × `h` picture shrunk to `long` px on its long side, or its own size when
/// it's smaller.
pub(crate) fn fit(w: u32, h: u32, long: u32) -> (u32, u32) {
    let scale = f64::from(long) / f64::from(w.max(h));
    if scale >= 1.0 {
        return (w, h);
    }
    let side = |n: u32| ((f64::from(n) * scale).round() as u32).max(1);
    (side(w), side(h))
}

/// The part of a `width` × `height` preview that shows the photo, as left, top, width and
/// height. A preview of another shape than the photo has black bars on two sides, which this
/// leaves out. A row or column that is partly bar counts as bar. The 640 × 480 preview of a 3:2
/// photo keeps the 640 × 426 between its bars of 27 rows.
fn without_bars(width: u32, height: u32, shape: Option<(u32, u32)>) -> (u32, u32, u32, u32) {
    let whole = (0, 0, width, height);
    let Some((photo_w, photo_h)) = shape.filter(|&(w, h)| w > 0 && h > 0) else {
        return whole;
    };
    let (pw, ph) = (u64::from(photo_w), u64::from(photo_h));
    let (w, h) = (u64::from(width), u64::from(height));
    // The photo is wider than the preview: bars above and below.
    if h * pw > w * ph {
        let bar = (h * pw - w * ph).div_ceil(2 * pw).min((h - 1) / 2) as u32;
        return (0, bar, width, height - 2 * bar);
    }
    // The photo is taller than the preview: bars on the left and right.
    if w * ph > h * pw {
        let bar = (w * ph - h * pw).div_ceil(2 * ph).min((w - 1) / 2) as u32;
        return (bar, 0, width - 2 * bar, height);
    }
    whole
}

/// Turns RGB pixels upright by an EXIF orientation from 1 to 8. Orientations 5 to 8 swap width
/// and height.
pub(crate) fn orient(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    orientation: u16,
) -> (u32, u32, Vec<u8>) {
    if !(2..=8).contains(&orientation) {
        return (width, height, pixels);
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

/// Which way to turn a photo by 90° (D-105).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Turn {
    Left,
    Right,
}

/// The EXIF orientation, from 1 to 8, that shows a photo turned by `turn` from how `orientation`
/// shows it.
pub(crate) fn turned(orientation: u16, turn: Turn) -> u16 {
    // What each orientation becomes, from 1 to 8. A mirrored photo stays mirrored.
    let next: [u16; 8] = match turn {
        Turn::Left => [8, 5, 6, 7, 4, 1, 2, 3],
        Turn::Right => [6, 7, 8, 5, 2, 3, 4, 1],
    };
    next[usize::from(orientation) - 1]
}

/// Turns a point of a photo upright by an EXIF orientation from 1 to 8, as the photo's pixels are
/// turned. The point is given as parts of the photo's width and height, from (0, 0) at its top left
/// to (1, 1) at its bottom right.
pub fn orient_point([x, y]: [f64; 2], orientation: u16) -> [f64; 2] {
    match orientation {
        2 => [1.0 - x, y],
        3 => [1.0 - x, 1.0 - y],
        4 => [x, 1.0 - y],
        5 => [y, x],
        6 => [1.0 - y, x],
        7 => [1.0 - y, 1.0 - x],
        8 => [y, 1.0 - x],
        _ => [x, y],
    }
}

/// The EXIF orientation that makes pixels already turned by `already` show as `shown` shows the
/// stored ones. Both are from 1 to 8.
pub(crate) fn rest_of_turn(already: u16, shown: u16) -> u16 {
    // A point that each of the eight orientations puts somewhere else.
    let point = [0.125, 0.25];
    let turned = orient_point(point, already);
    (1..=8)
        .find(|&rest| orient_point(turned, rest) == orient_point(point, shown))
        .expect("one of the eight orientations gets from any to any other")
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
    use crate::preview::tests::{
        camera_jpeg, jpeg, photo, raf_with, solid_jpeg, tagged_upright_pair, upright_pair,
    };
    use turbojpeg::{Compressor, Image, PixelFormat};

    const RED: [u8; 3] = [220, 30, 30];
    const BLUE: [u8; 3] = [30, 30, 220];
    const BLACK: [u8; 3] = [0, 0, 0];

    /// The pixel at (x, y) of a thumbnail.
    fn at(t: &Thumbnail, x: u32, y: u32) -> [u8; 3] {
        let pixels = turbojpeg::decompress(&t.jpeg, PixelFormat::RGB)
            .unwrap()
            .pixels;
        let i = ((y * t.width + x) * 3) as usize;
        pixels[i..i + 3].try_into().unwrap()
    }

    /// Whether every channel of the pixel at (x, y) is within 15 of `rgb`.
    fn shows(t: &Thumbnail, x: u32, y: u32, rgb: [u8; 3]) -> bool {
        at(t, x, y)
            .iter()
            .zip(rgb)
            .all(|(&a, b)| a.abs_diff(b) < 15)
    }

    /// A camera JPEG of a 3:2 photo. Its 640 × 480 preview has black bars of 27 rows, as an
    /// X100VI's has, and is red on the left and blue on the right between them.
    fn camera_photo(dir: &Path, orientation: u16) -> Photo {
        let bars = |x: usize, y: usize| match (y, x) {
            (0..27 | 453.., _) => BLACK,
            (_, 0..320) => RED,
            _ => BLUE,
        };
        let main = solid_jpeg(96, 64, [0, 200, 0]);
        let file = camera_jpeg(
            &main,
            Some(orientation),
            Some(&jpeg(640, 480, bars)),
            30_000,
        );
        photo(dir, &[("a.jpg", file)])
    }

    #[test]
    fn a_camera_jpegs_thumbnail_comes_from_its_preview_without_the_bars() {
        let tmp = tempfile::tempdir().unwrap();
        let t = make_thumbnail(&camera_photo(tmp.path(), 1)).unwrap();
        assert_eq!((t.width, t.height), (512, 341));
        // The colours reach the top and bottom rows, so no bar is left.
        for (x, y, rgb) in [(0, 0, RED), (200, 0, RED), (511, 0, BLUE), (100, 170, RED)] {
            assert!(shows(&t, x, y, rgb), "{x},{y}: {:?}", at(&t, x, y));
        }
        for (x, y, rgb) in [(0, 340, RED), (300, 340, BLUE), (511, 340, BLUE)] {
            assert!(shows(&t, x, y, rgb), "{x},{y}: {:?}", at(&t, x, y));
        }
    }

    #[test]
    fn a_portrait_photo_is_turned_upright() {
        let tmp = tempfile::tempdir().unwrap();
        // Orientation 8 turns the picture a quarter to the left: its right side goes on top.
        let t = make_thumbnail(&camera_photo(tmp.path(), 8)).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        assert!(shows(&t, 170, 10, BLUE) && shows(&t, 170, 500, RED));
        assert!(shows(&t, 0, 0, BLUE) && shows(&t, 340, 511, RED));
    }

    #[test]
    fn a_turn_in_the_sidecar_turns_the_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let p = camera_photo(tmp.path(), 8);
        crate::turn_photo(&p, Turn::Right).unwrap();
        crate::turn_photo(&p, Turn::Right).unwrap();
        // Upside down from the camera's way up, so the picture's left side goes on top.
        let t = make_thumbnail(&p).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        assert!(shows(&t, 170, 10, RED) && shows(&t, 170, 500, BLUE));
    }

    #[test]
    fn a_pair_whose_jpeg_has_no_orientation_is_turned_by_its_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let raf = raf_with(&camera_jpeg(&solid_jpeg(60, 40, RED), Some(8), None, 0));
        let p = photo(
            tmp.path(),
            &[("a.raf", raf), ("a.jpg", solid_jpeg(60, 40, RED))],
        );
        let t = make_thumbnail(&p).unwrap();
        assert_eq!((t.width, t.height), (40, 60));
    }

    #[test]
    fn a_pair_whose_jpeg_was_turned_upright_has_an_upright_thumbnail() {
        for files in [upright_pair(8), tagged_upright_pair(8)] {
            upright_thumbnail_of(&files);
        }
    }

    fn upright_thumbnail_of(files: &[(&str, Vec<u8>)]) {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), files);
        let upright = make_thumbnail(&p).unwrap();
        assert_eq!((upright.width, upright.height), (341, 512));
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        assert!(shows(&upright, 170, 10, blue) && shows(&upright, 170, 500, red));

        crate::turn_photo(&p, Turn::Right).unwrap();
        let turned = make_thumbnail(&p).unwrap();
        assert_eq!((turned.width, turned.height), (512, 341));
        assert!(shows(&turned, 10, 170, red) && shows(&turned, 500, 170, blue));
    }

    /// A lossless turn keeps the camera's small preview as it was (#545).
    #[test]
    fn a_turned_jpegs_flashpix_preview_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let [raf, (name, upright)] = upright_pair(8);
        let small = solid_jpeg(640, 480, [0, 200, 0]);
        let jpg = camera_jpeg(&upright, None, Some(&small), 1000);
        let t = make_thumbnail(&photo(tmp.path(), &[raf, (name, jpg)])).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        assert!(shows(&t, 170, 10, blue) && shows(&t, 170, 500, red));
    }

    /// So it does when the editor writes orientation 1, with a RAF beside the JPEG or without
    /// one (#592).
    #[test]
    fn a_tagged_upright_jpegs_flashpix_preview_is_left_out() {
        let [raf, (name, upright)] = upright_pair(8);
        let small = solid_jpeg(640, 480, [0, 200, 0]);
        let jpg = camera_jpeg(&upright, Some(1), Some(&small), 1000);
        for files in [vec![raf, (name, jpg.clone())], vec![(name, jpg)]] {
            let tmp = tempfile::tempdir().unwrap();
            let t = make_thumbnail(&photo(tmp.path(), &files)).unwrap();
            assert_eq!((t.width, t.height), (341, 512), "{}", files.len());
            let (red, blue) = ([200, 0, 0], [0, 0, 200]);
            assert!(shows(&t, 170, 10, blue) && shows(&t, 170, 500, red));
        }
    }

    /// An orientation from another app's sidecar may mirror the photo.
    #[test]
    fn the_rest_of_a_turn_shows_what_the_whole_one_does() {
        let (width, height) = (3, 2);
        let stored: Vec<u8> = (0..width * height * 3).map(|i| i as u8).collect();
        for already in 1..=8 {
            let (w, h, turned) = orient(width, height, stored.clone(), already);
            for shown in 1..=8 {
                assert_eq!(
                    orient(w, h, turned.clone(), rest_of_turn(already, shown)),
                    orient(width, height, stored.clone(), shown),
                    "{already} then {shown}"
                );
            }
        }
    }

    #[test]
    fn a_square_photos_preview_loses_its_side_bars_and_keeps_its_size() {
        let tmp = tempfile::tempdir().unwrap();
        let bars = |x: usize, _| if (80..560).contains(&x) { RED } else { BLACK };
        let main = solid_jpeg(64, 64, [0, 200, 0]);
        let file = camera_jpeg(&main, None, Some(&jpeg(640, 480, bars)), 30_000);
        let t = make_thumbnail(&photo(tmp.path(), &[("a.jpg", file)])).unwrap();
        assert_eq!((t.width, t.height), (480, 480));
        assert!(shows(&t, 0, 240, RED) && shows(&t, 479, 240, RED));
    }

    #[test]
    fn a_raf_only_photo_uses_the_rafs_preview_at_a_smaller_size() {
        let tmp = tempfile::tempdir().unwrap();
        let inner = camera_jpeg(&solid_jpeg(2208, 1472, [30, 200, 30]), Some(6), None, 0);
        let t = make_thumbnail(&photo(tmp.path(), &[("a.raf", raf_with(&inner))])).unwrap();
        assert_eq!((t.width, t.height), (341, 512));
        assert!(shows(&t, 170, 256, [30, 200, 30]));
    }

    #[test]
    fn a_very_thin_photo_keeps_a_row() {
        assert_eq!(fit(4000, 1, 100), (100, 1));
    }

    #[test]
    fn a_thumbnail_decodes_to_its_pixels() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, [200, 0, 0]))]);
        let t = make_thumbnail(&p).unwrap();
        let red = |rgb: &Rgb| {
            rgb.pixels.len() == (rgb.width * rgb.height * 3) as usize
                && rgb
                    .pixels
                    .chunks(3)
                    .all(|px| px[0] > 185 && px[1] < 15 && px[2] < 15)
        };
        // Smaller than asked for: its own size.
        let whole = t.rgb(512).unwrap();
        assert_eq!((whole.width, whole.height), (60, 40));
        assert!(red(&whole));
        // Bigger: shrunk, the same shape.
        let small = t.rgb(30).unwrap();
        assert_eq!((small.width, small.height), (30, 20));
        assert!(red(&small));

        // A thumbnail whose JPEG is another size than it says, or isn't a JPEG.
        let wrong = Thumbnail {
            width: 40,
            ..t.clone()
        };
        assert_eq!(
            wrong.rgb(512).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let big = Thumbnail {
            jpeg: solid_jpeg(600, 400, [0; 3]),
            width: 600,
            height: 400,
        };
        assert_eq!(big.rgb(512).unwrap_err().kind(), io::ErrorKind::InvalidData);
        let junk = Thumbnail {
            jpeg: vec![1, 2, 3],
            ..t
        };
        assert_eq!(
            junk.rgb(512).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn grey_and_progressive_jpegs_make_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let grey = vec![128u8; 1200 * 800];
        let mut c = Compressor::new().unwrap();
        c.set_subsamp(Subsamp::Gray).unwrap();
        let image = Image {
            pixels: grey.as_slice(),
            width: 1200,
            pitch: 1200,
            height: 800,
            format: PixelFormat::GRAY,
        };
        let grey = c.compress_to_vec(image).unwrap();
        let mut c = Compressor::new().unwrap();
        c.set_progressive(true).unwrap();
        let rgb = vec![200u8; 1200 * 800 * 3];
        let image = Image {
            pixels: rgb.as_slice(),
            width: 1200,
            pitch: 3600,
            height: 800,
            format: PixelFormat::RGB,
        };
        let progressive = c.compress_to_vec(image).unwrap();
        for (name, file) in [("a.jpg", grey), ("b.jpg", progressive)] {
            let dir = tmp.path().join(name);
            std::fs::create_dir(&dir).unwrap();
            let t = make_thumbnail(&photo(&dir, &[(name, file)])).unwrap();
            assert_eq!((t.width, t.height), (512, 341), "{name}");
        }
    }

    #[test]
    fn a_damaged_flashpix_preview_falls_back_to_the_whole_jpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let broken = [[0xFF, 0xD8, 0xFF].as_slice(), &[0x55; 200]].concat();
        let file = camera_jpeg(&solid_jpeg(96, 64, BLUE), None, Some(&broken), 1000);
        let t = make_thumbnail(&photo(tmp.path(), &[("a.jpg", file)])).unwrap();
        assert_eq!((t.width, t.height), (96, 64));
        assert!(shows(&t, 48, 32, BLUE));
    }

    #[test]
    fn damaged_jpegs_are_errors() {
        let tmp = tempfile::tempdir().unwrap();
        // Headers that end at once, with no picture after them.
        let empty = photo(tmp.path(), &[("a.jpg", b"\xFF\xD8\xFF\xDA".to_vec())]);
        assert_eq!(
            make_thumbnail(&empty).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        // A tiny JPEG whose header claims 60,000 × 60,000 pixels is refused before decoding.
        let mut huge = solid_jpeg(8, 8, BLUE);
        let sof = huge.windows(2).position(|w| w == [0xFF, 0xC0]).unwrap();
        huge[sof + 5..sof + 9].copy_from_slice(&[0xEA, 0x60, 0xEA, 0x60]);
        let err = make_thumbnail(&photo(tmp.path(), &[("b.jpg", huge)])).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("too big"), "{err}");
    }

    #[test]
    fn bars_are_found_on_either_side() {
        // A 3:2 photo in a 4:3 preview: 26⅔ rows of bar above and below, so 27 go.
        assert_eq!(
            without_bars(640, 480, Some((7728, 5152))),
            (0, 27, 640, 426)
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
    fn the_decode_scale_is_the_smallest_that_covers_512_px() {
        let scale = |long| {
            let f = scale_for(long, THUMBNAIL_SIZE);
            (f.num(), f.denom())
        };
        assert_eq!(scale(4416), (1, 8));
        assert_eq!(scale(640), (7, 8));
        assert_eq!(scale(512), (1, 1));
        assert_eq!(scale(4), (1, 1));
    }

    #[test]
    fn every_orientation_puts_each_pixel_in_its_place() {
        // A 3 × 2 picture, numbered from the top left:
        // 1 2 3
        // 4 5 6
        let px: Vec<u8> = (1..=6).flat_map(|v| [v; 3]).collect();
        let upright = |o| {
            let (w, h, out) = orient(3, 2, px.clone(), o);
            (w, h, out.iter().step_by(3).copied().collect::<Vec<u8>>())
        };
        assert_eq!(upright(1), (3, 2, vec![1, 2, 3, 4, 5, 6]));
        assert_eq!(upright(2), (3, 2, vec![3, 2, 1, 6, 5, 4]));
        assert_eq!(upright(3), (3, 2, vec![6, 5, 4, 3, 2, 1]));
        assert_eq!(upright(4), (3, 2, vec![4, 5, 6, 1, 2, 3]));
        assert_eq!(upright(5), (2, 3, vec![1, 4, 2, 5, 3, 6]));
        assert_eq!(upright(6), (2, 3, vec![4, 1, 5, 2, 6, 3]));
        assert_eq!(upright(7), (2, 3, vec![6, 3, 5, 2, 4, 1]));
        assert_eq!(upright(8), (2, 3, vec![3, 6, 2, 5, 1, 4]));
    }

    #[test]
    fn a_turned_orientation_shows_the_upright_picture_turned() {
        let px: Vec<u8> = (1..=6).flat_map(|v| [v; 3]).collect();
        for o in 1..=8 {
            let (w, h, upright) = orient(3, 2, px.clone(), o);
            // 6 turns a picture 90° to the right, and 8 to the left.
            for (turn, by) in [(Turn::Right, 6), (Turn::Left, 8)] {
                let expected = orient(w, h, upright.clone(), by);
                assert_eq!(orient(3, 2, px.clone(), turned(o, turn)), expected, "{o}");
            }
        }
    }

    #[test]
    fn a_point_turns_with_the_pixel_its_on() {
        // A 4 × 2 picture, black but for the pixel at (3, 0), its top right.
        let mut px = vec![0; 4 * 2 * 3];
        px[3 * 3] = 255;
        for o in 0..=9 {
            let (w, h, out) = orient(4, 2, px.clone(), o);
            let i = out.iter().position(|&v| v == 255).unwrap() / 3;
            let (x, y) = (i % w as usize, i / w as usize);
            let middle = [
                (x as f64 + 0.5) / f64::from(w),
                (y as f64 + 0.5) / f64::from(h),
            ];
            assert_eq!(orient_point([3.5 / 4.0, 0.5 / 2.0], o), middle, "{o}");
        }
    }

    #[test]
    #[ignore = "reads the owner's sample photos, which git doesn't hold"]
    fn the_sample_portraits_come_out_upright() {
        // The samples whose EXIF says to turn them 90° to the left.
        let portraits =
            ["0001", "0002", "0005", "0032", "0034", "0037"].map(|n| format!("2026-12-20_{n}"));
        for photo in crate::details::tests::samples() {
            let t = make_thumbnail(&photo).unwrap();
            let base = photo.base().to_str().unwrap();
            let portrait = portraits.iter().any(|p| p == base);
            let size = if portrait { (341, 512) } else { (512, 341) };
            assert_eq!((t.width, t.height), size, "{base}");
        }
    }

    #[test]
    fn a_picture_waits_behind_one_big_thumbnail_at_most_and_closing_stops_the_rest() {
        let big = BigDecodes::new();
        let picture = big.turn(false);
        assert!(picture.is_some() && big.decoding.try_lock().is_err());
        assert!(
            big.thumbnails.try_lock().is_ok(),
            "a picture doesn't queue with the thumbnails"
        );
        drop(picture);
        let thumbnail = big.turn(true);
        assert!(thumbnail.is_some() && big.decoding.try_lock().is_err());
        assert!(big.thumbnails.try_lock().is_err());
        drop(thumbnail);
        big.stop_thumbnails();
        assert!(big.turn(true).is_none());
        assert!(big.turn(false).is_some(), "an export still gets its photo");
    }

    #[test]
    fn only_a_big_progressive_jpeg_decodes_alone() {
        // A 100 MP camera's size, and one from an X100VI.
        assert!(is_big(true, 11_648, 8736));
        assert!(!is_big(false, 11_648, 8736), "a baseline one");
        assert!(!is_big(true, 7728, 5152));
    }
}
