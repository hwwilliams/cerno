//! Saves a photo as a resized sRGB JPEG in another folder (D-51). The photo's own files never
//! change.

use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::apply::{make_folder, missing_folder};
use crate::border::{BorderFrame, BorderWords, WordChoices};
use crate::crop::{Crop, Cut, SavedCrop};
use crate::develop::develop_raw;
use crate::file::{Id, exists, folder_of, place_new, replace_unless_saved};
use crate::metadata::{MetadataChoices, Shape, header};
use crate::mounts::missing_disk;
use crate::pairing::{Photo, file_type};
use crate::picture::{
    MOST_CAMERA_PIXELS, RafSizes, invalid, is_bigger, raf_sizes, raw_size, size, srgb_picture,
    upright,
};
use crate::preview::{exif_block, jpeg_header, raf_preview_header, turned_already, whole_jpeg};
use crate::settings::{MB, export_folder_shape, full_folder};
use crate::sidecar::{sidecar_path, turn_and_fields};
use crate::thumb::{Rgb, fit, rest_of_turn};
use crate::xmp::Fields;

/// The lowest JPEG quality an export uses, also to fit a size limit (D-49).
pub const LOWEST_QUALITY: u8 = 50;

/// How to export a photo.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    /// The long side in pixels, or None for full size. It includes the border (D-185). A smaller photo
    /// keeps its own size.
    pub long: Option<u32>,
    /// The JPEG quality, from 50 to 100. A quality outside that counts as the nearest one in it.
    pub quality: u8,
    /// The most bytes the file may hold, when there's a limit (D-49).
    pub most_bytes: Option<u64>,
    /// Whether a RAF+JPEG pair starts from its RAF in place of its camera JPEG (D-23).
    pub from_raf: bool,
    /// Whether a developed raw is sharpened (D-108).
    pub sharpen: bool,
    /// Whether the crop in the photo's sidecar is applied (D-04).
    pub crop: bool,
    /// Whether the border in the photo's sidecar is added (D-56), and what its text takes from Settings.
    pub border: Option<WordChoices>,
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
/// JPEG, or from its RAF when `export.from_raf` says so (D-23). A RAF gives its preview when that is
/// big enough for the size asked for, and its developed raw when it isn't (D-67). The picture is turned
/// by the orientation in the sidecar, or else by the camera's (D-105). A sidecar that can't be read is
/// an error. With `export.crop`, the picture is then cut to the sidecar's crop (D-04). It's cut out
/// before the picture is shrunk, so nothing outside the crop shows at its edges, and the size asked for
/// is that of the cropped picture. So a crop of a RAF can need the raw where the whole photo wouldn't.
/// With `export.border`, the sidecar's border goes around what's left (D-56), and the size asked for
/// is that of both together (D-185).
pub fn export_picture(photo: &Photo, export: &Export) -> io::Result<(Rgb, Source)> {
    made_picture(photo, export).map(|made| (made.rgb, made.source))
}

/// The picture that an export of a photo starts from.
#[derive(Clone, Debug, PartialEq)]
pub struct FullSize {
    /// Its width and height, upright, cropped and at full size.
    pub picture: (u32, u32),
    /// The border that goes around it.
    pub frame: Option<BorderFrame>,
}

impl FullSize {
    /// The width and height of an export at most `long` px on its long side, with the border. None is
    /// full size. A smaller picture keeps its own size.
    pub fn exported(&self, long: Option<u32>) -> (u32, u32) {
        match &self.frame {
            Some(frame) => frame.placed(long).size,
            None => fit(self.picture.0, self.picture.1, long.unwrap_or(u32::MAX)),
        }
    }
}

/// The picture an export of `photo` starts from, upright and at full size, with its border.
/// That's its camera JPEG, or its RAF when `from_raf` says so or it has no JPEG. A RAF gives its raw's
/// size, or its preview's when the header doesn't give the raw's. With `crop`, it's the size of the part
/// that the sidecar's crop keeps. With `border`, the sidecar's border goes around that. Only the files'
/// headers, the photo's shot details and the sidecar are read.
pub fn full_size(
    photo: &Photo,
    from_raf: bool,
    crop: bool,
    border: Option<&WordChoices>,
) -> io::Result<FullSize> {
    refuse_view_only(photo)?;
    let (turned, saved) = saved_for(photo, crop, border.is_some())?;
    let (header, raf) = match start_raf(photo, from_raf) {
        Some(raf) => (raf_preview_header(raf)?, Some(raf)),
        None => {
            let jpg = photo.jpg().ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a photo has no JPEG to export",
                )
            })?;
            (jpeg_header(jpg)?, None)
        }
    };
    let size = (header.size)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "the JPEG gives no size"))?;
    let bigger = raf.and_then(|raf| raw_size(raf, size).filter(|&raw| is_bigger(raw, size)));
    let orientation = turned.or(header.orientation).unwrap_or(1);
    let stored = bigger.unwrap_or(size);
    // 1 for a RAF. A camera JPEG may be turned already, and the crop counts on it as it was.
    let already = turned_already(photo, &header);
    let crop = saved.crop.and_then(SavedCrop::applied);
    let picture = kept(
        stored,
        crop.map(|crop| crop.upright(already)),
        rest_of_turn(already, orientation),
    );
    Ok(FullSize {
        picture,
        frame: frame(photo, &saved, picture, border).map(|(frame, _)| frame),
    })
}

/// The size of what `crop` keeps of a picture `stored` in size, turned upright.
fn kept(stored: (u32, u32), crop: Option<Crop>, orientation: u16) -> (u32, u32) {
    let kept = crop.map(|crop| {
        let [_, _, width, height] = crop.pixels(stored);
        (width, height)
    });
    upright(kept.unwrap_or(stored), orientation)
}

/// The frame that the border in `saved` puts around a picture of `photo` with this size, and whether
/// its text lacks a detail that couldn't be read.
fn frame(
    photo: &Photo,
    saved: &Fields,
    picture: (u32, u32),
    choices: Option<&WordChoices>,
) -> Option<(BorderFrame, bool)> {
    let (border, choices) = (saved.border?, choices?);
    let (words, lacks) = BorderWords::of_border(photo, &border, choices);
    Some((BorderFrame::new(&border, &words, picture), lacks))
}

/// The orientation to turn the photo's files by, and what its sidecar holds: its turn, the crop when
/// `crop` asks for it, and the border when `border` does. A sidecar that can't be read is an error, so that no photo
/// is exported without its turn, its crop or its border by mistake.
fn saved_for(photo: &Photo, crop: bool, border: bool) -> io::Result<(Option<u16>, Fields)> {
    let (turned, saved) = turn_and_fields(photo)?;
    let asked = Fields {
        orientation: saved.orientation,
        crop: saved.crop.filter(|_| crop),
        border: saved.border.filter(|_| border),
        ..Fields::default()
    };
    Ok((turned, asked))
}

/// An error for a view-only file, such as a GIF (D-180).
fn refuse_view_only(photo: &Photo) -> io::Result<()> {
    if let Some((format, _)) = photo.view_only() {
        let why = format!("{} files can't be exported", format.name());
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    Ok(())
}

/// The RAF an export of `photo` starts from, when it starts from one: when `from_raf` says so, or when
/// the photo has no JPEG (D-23).
fn start_raf(photo: &Photo, from_raf: bool) -> Option<&Path> {
    photo.raf().filter(|_| from_raf || photo.jpg().is_none())
}

/// Where the output folder set in Settings puts exports (D-45).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputFolder {
    /// The folder at this path inside each photo's own folder. An empty path is that folder.
    Inside(PathBuf),
    /// The folder at this full path, for every photo.
    At(PathBuf),
}

impl OutputFolder {
    /// The output folder `folder` as Settings writes it. One that starts with `./` is inside each
    /// photo's folder, and `./` alone is that folder. `home` is the user's home folder, for one that
    /// starts with `~/`.
    pub fn new(folder: &str, home: Option<&Path>) -> io::Result<OutputFolder> {
        if export_folder_shape(folder).is_some() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // Without the `.` parts and a `/` at the end, which name no other folder.
        let tidy = |path: &Path| -> PathBuf {
            (path.components())
                .filter(|part| *part != Component::CurDir)
                .collect()
        };
        match folder.strip_prefix("./") {
            // A second `/` would make the path a full one of its own.
            Some(inside) => Ok(OutputFolder::Inside(tidy(Path::new(
                inside.trim_start_matches('/'),
            )))),
            None if folder.starts_with("~/") && home.is_none() => Err(io::ErrorKind::Other.into()),
            None => Ok(OutputFolder::At(tidy(&full_folder(folder, home)))),
        }
    }

    /// The folder that an export of a photo in `photo_folder` goes to.
    pub fn for_photo(&self, photo_folder: &Path) -> PathBuf {
        match self {
            OutputFolder::Inside(inside) => photo_folder.join(inside),
            OutputFolder::At(at) => at.clone(),
        }
    }

    /// Makes the folder at `path`, which `for_photo` gave for a photo in `photo_folder`, when it isn't
    /// there. For one inside the photo's folder, the folders between are made too, once the photo's
    /// folder is there. Nothing is made on a disk that should be connected and isn't, where it would
    /// land on another disk. For a full path, only the last folder is made, so nothing is written where
    /// a disk that isn't connected would be (D-129).
    pub fn make(&self, path: &Path, photo_folder: &Path) -> io::Result<()> {
        let inside = matches!(self, OutputFolder::Inside(_));
        if inside && !photo_folder.is_dir() {
            return Err(missing_folder(photo_folder, "there"));
        }
        if let Some(disk) = missing_disk(path, photo_folder) {
            return Err(missing_folder(&disk, "connected"));
        }
        make_folder(path, inside).map(drop)
    }
}

/// The picture `export_picture` makes, with what the export's metadata needs.
struct Made {
    rgb: Rgb,
    source: Source,
    /// The EXIF block of the JPEG the picture came from: the camera JPEG, or the RAF's preview.
    exif: Option<Vec<u8>>,
    /// Whether the picture was turned from the way the camera stored it, cropped, or given a border.
    moved: bool,
    /// Whether the photo has a crop that wasn't applied, because it's tilted or damaged.
    uncropped: bool,
    /// Whether the border lacks a shot detail it shows, because a file couldn't be read.
    lacks_details: bool,
}

/// What `export_picture` does, keeping the EXIF and the turn of the JPEG it starts from.
fn made_picture(photo: &Photo, export: &Export) -> io::Result<Made> {
    refuse_view_only(photo)?;
    let (turned, saved) = saved_for(photo, export.crop, export.border.is_some())?;
    let crop = saved.crop.and_then(SavedCrop::applied);
    // The part to keep of a picture stored in this size, and the border around it. The photo is made as
    // much smaller as its border needs.
    let mut lacks_details = false;
    let mut cut_for = |stored, crop: Option<Crop>, orientation| {
        let picture = kept(stored, crop, orientation);
        let framed = frame(photo, &saved, picture, export.border.as_ref()).map(|(frame, lacks)| {
            lacks_details = lacks;
            let placed = frame.placed(export.long);
            (frame, placed)
        });
        let long = match &framed {
            Some((_, placed)) => placed.photo[2].max(placed.photo[3]),
            None => export.long.unwrap_or(u32::MAX),
        };
        (Cut::new(stored, crop, long), framed)
    };
    let raf = start_raf(photo, export.from_raf);
    let (rgb, source, jpeg, cropped, framed, shown) = match (raf, photo.jpg()) {
        (None, Some(jpg)) => {
            let jpeg = whole_jpeg(jpg)?;
            // The sidecar's turn and crop count on the picture as the camera stored it.
            let (jpeg, shown, already) = jpeg.shown_as(photo, saved.orientation);
            let crop = crop.map(|crop| crop.upright(already));
            let (cut, framed) = cut_for(size(&jpeg).map_err(invalid)?, crop, jpeg.orientation);
            let rgb = srgb_picture(&jpeg, &cut, MOST_CAMERA_PIXELS)?;
            (rgb, Source::Jpeg, jpeg, cut.crops(), framed, shown)
        }
        (Some(raf), _) => {
            let RafSizes {
                preview,
                size,
                bigger,
                ..
            } = raf_sizes(raf, turned)?;
            let (cut, framed) = cut_for(bigger.unwrap_or(size), crop, preview.orientation);
            let (rgb, source) = if cut.fits_in(size) {
                let rgb = srgb_picture(&preview, &cut, MOST_CAMERA_PIXELS)?;
                (rgb, Source::RafPreview)
            } else {
                let rgb = develop_raw(raf, &preview, size, &cut, export.sharpen)?;
                (rgb, Source::Raw)
            };
            let shown = preview.orientation;
            (rgb, source, preview, cut.crops(), framed, shown)
        }
        (None, None) => unreachable!("a photo has a RAF or a JPEG"),
    };
    // A border of no width and without text has nothing to draw.
    let framed = framed.filter(|(_, placed)| placed.size != (rgb.width, rgb.height));
    let bordered = framed.is_some();
    let rgb = match framed {
        Some((frame, placed)) => frame.draw(&rgb, &placed),
        None => rgb,
    };
    Ok(Made {
        rgb,
        source,
        exif: exif_block(&jpeg.jpeg),
        // A JPEG that was turned already is moved though nothing turns it here.
        moved: shown != 1 || cropped || bordered,
        uncropped: saved.crop.is_some() && crop.is_none(),
        lacks_details,
    })
}

/// `rgb` as a JPEG file at `export`'s quality, with `header` after the JPEG's first blocks. The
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

/// `jpeg` with `header` after its start marker and the JFIF block that turbojpeg puts there. Some
/// readers expect the JFIF block first.
fn with_header(jpeg: &[u8], header: &[u8]) -> Vec<u8> {
    let at = match jpeg.get(2..6) {
        Some([0xFF, 0xE0, high, low]) => 4 + usize::from(u16::from_be_bytes([*high, *low])),
        _ => 2,
    };
    let at = at.min(jpeg.len());
    [&jpeg[..at], header, &jpeg[at..]].concat()
}

/// What to do when the export's file name is taken. Either way, a name of the photo's own files is
/// an error of the kind `AlreadyExists`, so another name can be tried.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IfTaken {
    /// Leave the file that's there. The export is an error of the kind `AlreadyExists`.
    Keep,
    /// Put the export in its place. A photo's own files are never replaced (D-45).
    Replace,
    /// Put the export in its place, as long as it's still this file, unchanged. Otherwise the export is an
    /// error of the kind `AlreadyExists`.
    ReplaceThis(Found),
}

/// What tells a file from any that takes its name later, and from itself once it changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Found {
    bytes: u64,
    modified: (i64, i64),
    /// When anything about it last changed, its name too. An app can't set this time back. Some disks,
    /// such as exFAT ones, don't keep it.
    touched: (i64, i64),
}

impl Found {
    /// The file with this `meta`, which is a link's own when the file is one.
    pub fn new(meta: &fs::Metadata) -> Found {
        Found {
            bytes: meta.len(),
            modified: (meta.mtime(), meta.mtime_nsec()),
            touched: (meta.ctime(), meta.ctime_nsec()),
        }
    }

    /// The file at `path` now. None when there's none.
    pub fn at(path: &Path) -> io::Result<Option<Found>> {
        match fs::symlink_metadata(path) {
            Ok(meta) => Ok(Some(Found::new(&meta))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Whether it changed, or got its name, after `time`, or so shortly before that its time can't
    /// tell.
    pub fn is_since(&self, time: SystemTime) -> bool {
        // A file's time can be earlier than the clock that `time` is read from. Linux stamps files
        // from a clock that's up to a tick behind, 10 ms at most. A disk also rounds the time down:
        // exFAT to 10 ms, HFS+ to a second and FAT to two. A time in whole seconds is taken to be
        // from one of the last two.
        let behind = Duration::from_millis(if self.touched.1 == 0 { 2100 } else { 100 });
        let time = time.duration_since(UNIX_EPOCH).unwrap_or_default();
        let time = time.saturating_sub(behind);
        self.touched > (time.as_secs() as i64, i64::from(time.subsec_nanos()))
    }
}

/// What an export saved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exported {
    pub width: u32,
    pub height: u32,
    /// The file's size in bytes.
    pub bytes: u64,
    /// The JPEG quality it was saved at, lower than asked when it had to fit a size limit.
    pub quality: u8,
    pub source: Source,
    /// Whether the file lacks some of the photo's metadata, since Cerno couldn't read it well
    /// enough to remove what was chosen.
    pub left_out: bool,
    /// Whether the photo was exported whole, since its crop is tilted (D-184) or damaged.
    pub uncropped: bool,
    /// Whether the border lacks a shot detail it shows, since a file couldn't be read.
    pub lacks_details: bool,
}

/// Saves `photo` as a JPEG at `to`, as `export` says, in a folder that's there already. The file
/// gets its name only once it's whole, so a failure leaves nothing behind (`file::place_new` has
/// the one exception). The photo's own files never change.
///
/// The file carries the EXIF of the file the picture came from, as `metadata` chooses. Both RAF
/// sources take the RAF's. An artist or copyright that won't do is an error of the kind
/// `InvalidInput`, given before any picture is made.
pub fn export_photo(
    photo: &Photo,
    export: &Export,
    metadata: &MetadataChoices,
    to: &Path,
    if_taken: IfTaken,
) -> io::Result<Exported> {
    // Checked first too, so a name that won't do costs no picture. `save` checks again.
    if is_own_file(photo, to)? {
        return Err(own_file());
    }
    if if_taken == IfTaken::Keep && exists(to)? {
        let why = "a file with that name is already there";
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, why));
    }
    let credits = metadata.credits()?;
    let Made {
        rgb,
        source,
        exif,
        moved,
        uncropped,
        lacks_details,
    } = made_picture(photo, export)?;
    let (width, height) = (rgb.width, rgb.height);
    let shape = Shape {
        width,
        height,
        moved,
    };
    let (header, left_out) = header(exif, shape, &metadata.remove, &credits);
    let (file, quality) = encode(&rgb, export, &header)?;
    drop(rgb);
    save(photo, &file, to, if_taken)?;
    Ok(Exported {
        width,
        height,
        bytes: file.len() as u64,
        quality,
        source,
        left_out,
        uncropped,
        lacks_details,
    })
}

/// Writes `file` at `to`, whole or not at all, so a full disk or a failed write leaves nothing.
/// `to` is never one of `photo`'s own files, which is checked again just before a replace.
fn save(photo: &Photo, file: &[u8], to: &Path, if_taken: IfTaken) -> io::Result<()> {
    if is_own_file(photo, to)? {
        return Err(own_file());
    }
    match if_taken {
        IfTaken::Keep => place_new(to, file),
        IfTaken::Replace | IfTaken::ReplaceThis(_) => {
            // The new file keeps the old one's permissions, as a sidecar does.
            let permissions = fs::metadata(to).ok().map(|meta| meta.permissions());
            let mut own = false;
            let still_wanted = || {
                if let IfTaken::ReplaceThis(found) = if_taken
                    && Found::at(to)? != Some(found)
                {
                    return Ok(false);
                }
                own = is_own_file(photo, to)?;
                Ok(!own)
            };
            match replace_unless_saved(to, permissions.as_ref(), file, still_wanted)? {
                true => Ok(()),
                false if own => Err(own_file()),
                false => {
                    let why = "the file with that name has changed";
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, why))
                }
            }
        }
    }
}

/// Why an export's name won't do when it's one of the photo's own files.
#[derive(Debug)]
struct OwnFile;

impl fmt::Display for OwnFile {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str("that's the name of one of the photo's own files")
    }
}

impl std::error::Error for OwnFile {}

fn own_file() -> io::Error {
    io::Error::new(io::ErrorKind::AlreadyExists, OwnFile)
}

/// Whether `error` says that an export's name is one of the photo's own files. That's of the kind
/// `AlreadyExists`, as a name that any other file has is.
pub fn is_own_file_error(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|inner| inner.is::<OwnFile>())
}

/// Whether `to` is one of `photo`'s files, or a name the next scan would give to the photo: its
/// base name in its folder, with a RAF, JPEG or sidecar extension in any letter case. A file
/// counts by what it is as well as by its name, so a link to one or another name for it counts.
fn is_own_file(photo: &Photo, to: &Path) -> io::Result<bool> {
    let sidecar = sidecar_path(photo);
    let file = Id::of(to);
    if file.is_some() && (photo.files().chain(sidecar.as_deref())).any(|path| Id::of(path) == file)
    {
        return Ok(true);
    }
    if to.file_stem() != Some(photo.base()) || file_type(to).is_none() {
        return Ok(false);
    }
    let key = photo.key().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a photo has no file to compare",
        )
    })?;
    Ok(fs::canonicalize(folder_of(to))? == fs::canonicalize(folder_of(key))?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::border::{bounds, choices};
    use crate::capture::text;
    use crate::colour::tests::{ADOBE, adobe_jpeg};
    use crate::details::tests::ascii;
    use crate::file::hooks;
    use crate::file::tests::set_mode;
    use crate::picture::picture;
    use crate::preview::Preview;
    use crate::preview::tests::{
        all, camera_jpeg, holds, jpeg, jpeg_with, photo, raf_claiming, raf_with, red_quarters,
        solid_jpeg, tagged_upright_pair, upright_pair,
    };
    use crate::recipe::tests::notes;
    use crate::settings::ShutterUnit;
    use crate::sidecar::tests::names;
    use crate::thumb::Turn;
    use crate::{Border, BorderLayout, BorderShape, BorderText};
    use crate::{Crop, Size};
    use cerno_test_files::sample_folder;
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
            crop: true,
            border: None,
        }
    }

    /// The width and height of the picture that an export without its border starts from.
    fn full_size(photo: &Photo, from_raf: bool, crop: bool) -> io::Result<(u32, u32)> {
        super::full_size(photo, from_raf, crop, None).map(|full| full.picture)
    }

    #[test]
    fn a_gif_cant_be_exported() {
        let tmp = tempfile::tempdir().unwrap();
        let gif = cerno_test_files::gif(6, 4, &[[0; 3]]);
        let p = photo(tmp.path(), &[("a.gif", gif)]);
        for from_raf in [false, true] {
            let error = export_picture(&p, &sized(None, from_raf)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
            let error = full_size(&p, from_raf, true).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        }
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
    fn the_full_size_is_that_of_the_file_the_export_starts_from() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = solid_jpeg(300, 200, RED);
        let turned = camera_jpeg(&solid_jpeg(600, 400, BLUE), Some(6), None, 0);
        let kinds: [(Files, bool, (u32, u32)); 5] = [
            (&[("a.jpg", solid_jpeg(600, 400, BLUE))], false, (600, 400)),
            (&[("a.jpg", turned.clone())], true, (400, 600)),
            (
                &[("a.raf", raf_claiming(&preview, 900, 600))],
                false,
                (900, 600),
            ),
            (
                &[("a.raf", raf_with(&preview)), ("a.jpg", turned.clone())],
                false,
                (400, 600),
            ),
            // The header doesn't give the raw's size, so the preview is the most there is. It's
            // turned as the camera JPEG is.
            (
                &[("a.raf", raf_with(&preview)), ("a.jpg", turned)],
                true,
                (200, 300),
            ),
        ];
        for (i, (files, from_raf, size)) in kinds.into_iter().enumerate() {
            let dir = tempfile::tempdir_in(tmp.path()).unwrap();
            let p = photo(dir.path(), files);
            assert_eq!(full_size(&p, from_raf, true).unwrap(), size, "kind {i}");
            // A RAF that claims a raw it doesn't have can't be developed.
            if let Ok((rgb, _)) = export_picture(&p, &sized(None, from_raf)) {
                assert_eq!((rgb.width, rgb.height), size, "kind {i}");
            }
        }
        // A turn in the sidecar wins over the file's orientation.
        let dir = tempfile::tempdir_in(tmp.path()).unwrap();
        let p = photo(dir.path(), &[("a.jpg", solid_jpeg(600, 400, BLUE))]);
        crate::turn_photo(&p, Turn::Right).unwrap();
        assert_eq!(full_size(&p, false, true).unwrap(), (400, 600));
    }

    #[test]
    fn the_output_folder_is_inside_the_photos_folder_or_one_for_all() {
        let shoot = Path::new("/photos/shoot");
        let home = Some(Path::new("/home/u"));
        let at = |folder: &str| {
            let output = OutputFolder::new(folder, home).map_err(|e| e.kind())?;
            Ok(output.for_photo(shoot))
        };
        assert_eq!(at("./export"), Ok(PathBuf::from("/photos/shoot/export")));
        assert_eq!(at("./a/./b/"), Ok(PathBuf::from("/photos/shoot/a/b")));
        assert_eq!(at(".//a"), Ok(PathBuf::from("/photos/shoot/a")));
        assert_eq!(at("./"), Ok(PathBuf::from("/photos/shoot")));
        assert_eq!(at("./."), Ok(PathBuf::from("/photos/shoot")));
        assert_eq!(at("~/out"), Ok(PathBuf::from("/home/u/out")));
        assert_eq!(at("/srv/./out/"), Ok(PathBuf::from("/srv/out")));
        for wrong in ["export", "./../out", "", "/a\0b"] {
            assert_eq!(at(wrong), Err(io::ErrorKind::InvalidInput), "{wrong:?}");
        }
        assert!(OutputFolder::new("~/out", None).is_err());
    }

    #[test]
    fn an_output_folder_is_made_as_a_move_target_is() {
        let tmp = tempfile::tempdir().unwrap();
        // Inside the photo's folder, with the folders between.
        let inside = OutputFolder::new("./a/b", None).unwrap();
        let path = inside.for_photo(tmp.path());
        inside.make(&path, tmp.path()).unwrap();
        assert!(path.is_dir());
        inside.make(&path, tmp.path()).unwrap();
        // Never once the photo's own folder has gone.
        let gone = tmp.path().join("gone");
        let e = inside.make(&inside.for_photo(&gone), &gone).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
        assert!(!gone.exists());
        // Any other only has its last folder made.
        let far = tmp.path().join("gone").join("out");
        let output = OutputFolder::new(far.to_str().unwrap(), None).unwrap();
        let e = (output.make(&output.for_photo(tmp.path()), tmp.path())).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound, "{e}");
        assert!(!tmp.path().join("gone").exists());
        let near = tmp.path().join("out");
        let output = OutputFolder::new(near.to_str().unwrap(), None).unwrap();
        output
            .make(&output.for_photo(tmp.path()), tmp.path())
            .unwrap();
        assert!(near.is_dir());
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
    fn an_export_doesnt_turn_an_upright_jpeg_again() {
        for files in [upright_pair(8), tagged_upright_pair(8)] {
            exports_upright(&files);
        }
    }

    fn exports_upright(files: &[(&str, Vec<u8>)]) {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), files);
        let upright = [false, false, true, true];
        for (from_raf, size) in [(false, (800, 1200)), (true, (400, 600))] {
            assert_eq!(full_size(&p, from_raf, true).unwrap(), size);
            let (rgb, _) = export_picture(&p, &sized(None, from_raf)).unwrap();
            assert_eq!((rgb.width, rgb.height), size);
            assert_eq!(red_quarters(&rgb), upright, "{from_raf}");
            // The camera's focus and face positions don't fit it.
            let made = made_picture(&p, &sized(None, from_raf)).unwrap();
            assert!(made.moved, "{from_raf}");
        }
        // A turn in the sidecar back to the camera's layout, where the red half is on the left.
        crate::turn_photo(&p, Turn::Right).unwrap();
        for (from_raf, size) in [(false, (1200, 800)), (true, (600, 400))] {
            let made = made_picture(&p, &sized(None, from_raf)).unwrap();
            assert_eq!((made.rgb.width, made.rgb.height), size);
            assert_eq!(red_quarters(&made.rgb), [true, false, true, false]);
            assert!(!made.moved, "{from_raf}");
        }
        crate::turn_photo(&p, Turn::Left).unwrap();
        // A crop counts on the picture as the camera stored it. Its left half is the red one.
        crate::write_crop(&p, Crop::new([0.0, 0.0, 0.5, 1.0])).unwrap();
        for (from_raf, size) in [(false, (800, 600)), (true, (400, 300))] {
            assert_eq!(full_size(&p, from_raf, true).unwrap(), size);
            let (rgb, _) = export_picture(&p, &sized(None, from_raf)).unwrap();
            assert_eq!((rgb.width, rgb.height), size);
            assert!(all(&rgb, RED), "{from_raf}");
        }
    }

    const GREEN: [u8; 3] = [0, 200, 0];

    /// A `width` × `height` JPEG that is blue but for its top right quarter, which is green.
    fn corner(width: usize, height: usize) -> Vec<u8> {
        jpeg(width, height, |x, y| {
            if x >= width / 2 && y < height / 2 {
                GREEN
            } else {
                BLUE
            }
        })
    }

    /// Saves the crop that keeps the top right quarter of the photo as its files store it.
    fn crop_to_corner(photo: &Photo) {
        let crop = Crop::new([0.5, 0.0, 1.0, 0.5]).unwrap();
        crate::write_crop(photo, Some(crop)).unwrap();
    }

    #[test]
    fn a_crop_is_cut_out_and_the_size_is_that_of_the_part_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let turned = camera_jpeg(&corner(600, 400), Some(6), None, 0);
        let kinds: [(Files, bool, bool); 5] = [
            (&[("a.jpg", corner(600, 400))], false, false),
            (&[("a.jpg", turned.clone())], false, true),
            (&[("a.raf", raf_with(&corner(600, 400)))], false, false),
            (&[("a.raf", raf_with(&turned))], false, true),
            (
                &[("a.raf", raf_with(&turned)), ("a.jpg", turned.clone())],
                true,
                true,
            ),
        ];
        for (files, from_raf, portrait) in kinds {
            let dir = tempfile::tempdir_in(tmp.path()).unwrap();
            let p = photo(dir.path(), files);
            crop_to_corner(&p);
            // Once as the camera has it, and once turned further, which the crop follows (D-105).
            for portrait in [portrait, !portrait] {
                let way = |(w, h)| if portrait { (h, w) } else { (w, h) };
                assert_eq!(full_size(&p, from_raf, true).unwrap(), way((300, 200)));
                assert_eq!(full_size(&p, from_raf, false).unwrap(), way((600, 400)));
                for (long, size) in [
                    (None, (300, 200)),
                    (Some(1000), (300, 200)),
                    (Some(150), (150, 100)),
                    (Some(97), (97, 65)),
                    (Some(1), (1, 1)),
                ] {
                    let (rgb, _) = export_picture(&p, &sized(long, from_raf)).unwrap();
                    assert_eq!((rgb.width, rgb.height), way(size), "{long:?}");
                    // Nothing outside the crop shows at its edges.
                    assert!(all(&rgb, GREEN), "{long:?}");
                }
                let whole = Export {
                    crop: false,
                    ..sized(None, from_raf)
                };
                let (rgb, _) = export_picture(&p, &whole).unwrap();
                assert_eq!((rgb.width, rgb.height), way((600, 400)));
                crate::turn_photo(&p, Turn::Right).unwrap();
            }
        }
    }

    /// Adobe's exports of cropped photos show the part that the edges keep of the stored picture, turned
    /// afterwards. The numbers here are from a square crop in one of its sidecars.
    #[test]
    fn a_crop_from_adobe_is_measured_before_the_photo_is_turned_or_mirrored() {
        // Green where the crop is, with its right part red, and blue outside it.
        let stored = jpeg(600, 400, |x, y| match (x, y) {
            (408.., ..384) => RED,
            (216.., ..384) => GREEN,
            _ => BLUE,
        });
        // The right of the stored picture is the left of a mirrored one, and the top of one turned to the left.
        for (orientation, red, green) in [(2, (96, 192), (288, 192)), (8, (192, 96), (192, 288))] {
            let tmp = tempfile::tempdir().unwrap();
            let file = camera_jpeg(&stored, Some(orientation), None, 0);
            let p = photo(tmp.path(), &[("a.jpg", file)]);
            let sidecar = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   tiff:Orientation="{orientation}"
   crs:CropTop="0"
   crs:CropLeft="0.359556"
   crs:CropBottom="0.960666"
   crs:CropRight="1"
   crs:CropAngle="0"
   crs:HasCrop="True"/>
 </rdf:RDF>
</x:xmpmeta>"#
            );
            std::fs::write(tmp.path().join("a.xmp"), sidecar).unwrap();
            let (rgb, _) = export_picture(&p, &sized(None, false)).unwrap();
            assert_eq!((rgb.width, rgb.height), (384, 384), "{orientation}");
            let at = |(x, y): (usize, usize)| {
                let start = (y * rgb.width as usize + x) * 3;
                [0, 1, 2].map(|i| rgb.pixels[start + i])
            };
            for (place, colour) in [(red, RED), (green, GREEN)] {
                let near = at(place)
                    .iter()
                    .zip(colour)
                    .all(|(a, b)| a.abs_diff(b) < 20);
                assert!(near, "{orientation}: {:?} for {colour:?}", at(place));
            }
            // None of what's outside the crop, away from the blur at its edges.
            for place in [(8, 8), (375, 8), (8, 375), (375, 375)] {
                assert!(
                    at(place)[2] < 60,
                    "{orientation}: {:?} at {place:?}",
                    at(place)
                );
            }
        }
    }

    #[test]
    fn a_turn_keeps_every_pixel_of_a_crop_between_two_of_them() {
        let tmp = tempfile::tempdir().unwrap();
        // The crop's left edge is in the middle of a pixel.
        let p = photo(tmp.path(), &[("a.jpg", corner(601, 400))]);
        crop_to_corner(&p);
        for size in [(300, 200), (200, 300), (300, 200), (200, 300)] {
            assert_eq!(full_size(&p, false, true).unwrap(), size);
            let (rgb, _) = export_picture(&p, &sized(None, false)).unwrap();
            assert_eq!((rgb.width, rgb.height), size);
            crate::turn_photo(&p, Turn::Right).unwrap();
        }
    }

    #[test]
    fn a_crop_of_a_raf_develops_its_raw_once_the_preview_is_too_small_for_it() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[("a.raf", raf_claiming(&corner(300, 200), 900, 600))],
        );
        crop_to_corner(&p);
        assert_eq!(full_size(&p, true, true).unwrap(), (450, 300));
        // Half of the preview's 300 px.
        let (rgb, source) = export_picture(&p, &sized(Some(150), true)).unwrap();
        assert_eq!((rgb.width, rgb.height), (150, 100));
        assert_eq!(source, Source::RafPreview);
        // This RAF has no raw data, so it's the develop that fails.
        let e = export_picture(&p, &sized(Some(151), true)).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidData, "{e}");
    }

    #[test]
    fn a_sidecar_that_cant_be_read_is_an_error_whatever_is_wanted() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", corner(600, 400))]);
        crop_to_corner(&p);
        fs::write(tmp.path().join("a.xmp"), "<not a sidecar").unwrap();
        for crop in [true, false] {
            let export = Export {
                crop,
                ..sized(None, false)
            };
            let e = export_picture(&p, &export).unwrap_err().to_string();
            assert!(e.starts_with("its sidecar can't be read: "), "{e}");
            assert!(full_size(&p, false, crop).is_err());
        }
    }

    #[test]
    fn a_small_crop_of_the_biggest_camera_jpeg_can_be_exported() {
        // More than the window shows at 100%, in one colour channel so it's quick to make.
        let side = 8200;
        let grey = turbojpeg::Image {
            pixels: vec![128; side * side],
            width: side,
            pitch: side,
            height: side,
            format: turbojpeg::PixelFormat::GRAY,
        };
        let jpeg = turbojpeg::compress(grey.as_deref(), 50, turbojpeg::Subsamp::Gray).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", jpeg.to_vec())]);
        crate::write_crop(&p, Crop::new([0.4, 0.4, 0.6, 0.5])).unwrap();
        let (rgb, _) = export_picture(&p, &sized(Some(1640), false)).unwrap();
        assert_eq!((rgb.width, rgb.height), (1640, 820));
    }

    #[test]
    fn a_crop_that_keeps_the_whole_photo_moves_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", corner(600, 400))]);
        for (edges, moved) in [([0.0, 0.0, 1.0, 1.0], false), ([0.0, 0.0, 1.0, 0.9], true)] {
            crate::write_crop(&p, Crop::new(edges)).unwrap();
            let made = made_picture(&p, &sized(None, false)).unwrap();
            assert_eq!(made.moved, moved, "{edges:?}");
        }
    }

    #[test]
    fn a_tilted_crop_exports_the_whole_photo_and_is_told() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", corner(600, 400))]);
        crop_to_corner(&p);
        let sidecar = tmp.path().join("a.xmp");
        let straight = fs::read_to_string(&sidecar).unwrap();
        let to = tmp.path().join("out.jpg");
        let export = |crop| {
            let export = Export {
                crop,
                ..sized(None, false)
            };
            let done = export_to(&p, &export, &to, IfTaken::Replace).unwrap();
            (done.width, done.height, done.uncropped)
        };
        assert_eq!(export(true), (300, 200, false));
        let tilted = straight.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="1.5""#);
        assert_ne!(tilted, straight);
        fs::write(&sidecar, &tilted).unwrap();
        assert_eq!(full_size(&p, false, true).unwrap(), (600, 400));
        assert_eq!(export(true), (600, 400, true));
        // Left out on purpose, so there's nothing to tell.
        assert_eq!(export(false), (600, 400, false));
        assert_eq!(fs::read_to_string(&sidecar).unwrap(), tilted);
    }

    /// A cropped export of a sample looks the same as that part of the whole export at that scale.
    #[test]
    #[ignore]
    fn sample_crops_are_cut_from_the_whole_photo() {
        for (name, extensions, from_raf, long, source) in [
            ("2026-12-20_0003", &["jpg"][..], false, None, Source::Jpeg),
            (
                "2026-12-20_0003",
                &["raf"],
                true,
                Some(1024),
                Source::RafPreview,
            ),
            ("2026-12-20_0003", &["raf"], true, None, Source::Raw),
        ] {
            let sample = sample(name, extensions);
            let dir = on_disk();
            let files: Vec<_> = (sample.files())
                .map(|file| {
                    (
                        file.file_name().unwrap().to_str().unwrap(),
                        fs::read(file).unwrap(),
                    )
                })
                .collect();
            let p = photo(dir.path(), &files);
            crate::write_crop(&p, Crop::new([0.25, 0.25, 0.75, 0.75])).unwrap();
            let whole = Export {
                crop: false,
                ..sized(long.map(|long| 2 * long), from_raf)
            };
            let (whole, _) = export_picture(&p, &whole).unwrap();
            let (cut, from) = export_picture(&p, &sized(long, from_raf)).unwrap();
            assert_eq!(from, source, "{name}, {long:?}");
            let quarter = |side: u32| (f64::from(side) / 4.0).round() as u32;
            let (left, top) = (quarter(whole.width), quarter(whole.height));
            assert!(cut.width.abs_diff(whole.width / 2) <= 1, "{name}");
            assert!(cut.height.abs_diff(whole.height / 2) <= 1, "{name}");
            // The part of the whole export that the crop keeps.
            let row = cut.width as usize * 3;
            let pixels = (0..cut.height as usize)
                .flat_map(|y| {
                    let start = ((top as usize + y) * whole.width as usize + left as usize) * 3;
                    &whole.pixels[start..start + row]
                })
                .copied()
                .collect();
            let part = Rgb {
                pixels,
                ..cut.clone()
            };
            let off = difference(&part, &cut);
            assert!(off < 1.0, "{source:?}: {off}");
        }
    }

    #[test]
    fn a_jpeg_or_preview_in_adobe_rgb_comes_out_in_srgb() {
        let tmp = tempfile::tempdir().unwrap();
        let adobe = adobe_jpeg(&solid_jpeg(60, 40, ADOBE));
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

    /// A made-up camera JPEG, `corner` turned by `orientation`, with the shot details that a border can
    /// show.
    fn shot(width: usize, height: usize, orientation: u16) -> Vec<u8> {
        let rational = |num, denom| Value::Rational(vec![exif::Rational { num, denom }]);
        jpeg_with(
            &corner(width, height),
            &[
                (Tag::Make, ascii("FUJIFILM")),
                (Tag::Model, ascii("X100VI")),
                (Tag::Orientation, Value::Short(vec![orientation])),
                (Tag::ExposureTime, rational(1, 250)),
                (Tag::FNumber, rational(56, 10)),
                (Tag::PhotographicSensitivity, Value::Short(vec![400])),
                (Tag::DateTimeOriginal, ascii("2026:12:20 13:25:48")),
                (Tag::FocalLength, rational(23, 1)),
                (Tag::MakerNote, Value::Undefined(notes(&[], &[]), 0)),
            ],
        )
    }

    fn border(width: f64, shape: BorderShape, layout: BorderLayout, text: BorderText) -> Border {
        Border::new([255; 3], width, shape, layout, text).unwrap()
    }

    fn with_border(long: Option<u32>) -> Export {
        Export {
            border: Some(choices(ShutterUnit::S)),
            ..sized(long, false)
        }
    }

    /// Whether a pixel is as dark as the letters on white, which the photo's own colours aren't.
    fn is_ink([red, green, blue]: [u8; 3]) -> bool {
        red < 150 && red.abs_diff(green) < 8 && red.abs_diff(blue) < 8
    }

    #[test]
    fn a_border_goes_around_the_photo_or_its_crop_with_the_same_text_at_every_size() {
        let tmp = tempfile::tempdir().unwrap();
        // A landscape, a portrait that's stored on its side, and a crop of that one.
        for (orientation, crop, shape) in [
            (1, None, (900, 600)),
            (6, None, (600, 900)),
            (6, Crop::new([0.2, 0.0, 0.8, 1.0]), (600, 540)),
        ] {
            let dir = tempfile::tempdir_in(tmp.path()).unwrap();
            let p = photo(dir.path(), &[("a.jpg", shot(900, 600, orientation))]);
            crate::write_crop(&p, crop).unwrap();
            for layout in BorderLayout::ALL {
                let border = border(0.04, BorderShape::Even, layout, BorderText::ALL);
                crate::write_border(&p, Some(border)).unwrap();
                let case = format!("{layout:?} {shape:?}");
                let full =
                    super::full_size(&p, false, true, Some(&choices(ShutterUnit::S))).unwrap();
                assert_eq!(full.picture, shape, "{case}");

                let mut texts = Vec::new();
                for long in [None, Some(600)] {
                    let made = made_picture(&p, &with_border(long)).unwrap();
                    assert!(made.moved, "{case}");
                    let rgb = made.rgb;
                    assert_eq!((rgb.width, rgb.height), full.exported(long), "{case}");
                    let height = f64::from(rgb.height);
                    if let Some(long) = long {
                        assert_eq!(rgb.width.max(rgb.height), long, "{case}");
                    }
                    let picture = bounds(&rgb, |[red, _, blue]| blue > 150 && red < 60);
                    let ink = bounds(&rgb, is_ink);
                    assert!(ink[1] > picture[3], "the text is below the photo, {case}");
                    assert!(ink[0] > picture[0] && ink[2] < picture[2], "{case}");
                    assert!(ink[3] < rgb.height - 1, "{case}");
                    let width = f64::from(rgb.width);
                    texts.push([
                        f64::from(ink[0]) / width,
                        f64::from(ink[1]) / height,
                        f64::from(ink[2]) / width,
                        f64::from(ink[3]) / height,
                    ]);
                }
                for (full, small) in texts[0].iter().zip(texts[1]) {
                    assert!((full - small).abs() < 0.006, "{case} {texts:?}");
                }
            }
        }
    }

    #[test]
    fn a_border_is_added_only_when_asked_and_its_size_is_part_of_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", shot(600, 400, 1))]);
        let none = BorderText::default();
        let layout = BorderLayout::Tiers;
        let set = |width, shape| {
            let border = border(width, shape, layout, none);
            crate::write_border(&p, Some(border)).unwrap();
        };
        let size = |export: &Export| {
            let (rgb, _) = export_picture(&p, export).unwrap();
            (rgb.width, rgb.height)
        };
        set(0.1, BorderShape::Even);
        assert_eq!(size(&with_border(None)), (720, 520));
        assert_eq!(size(&with_border(Some(360))), (360, 260));
        // A photo smaller than the size asked for keeps its own.
        assert_eq!(size(&with_border(Some(6000))), (720, 520));
        assert_eq!(size(&sized(None, false)), (600, 400));
        set(0.1, BorderShape::FourByFive);
        assert_eq!(size(&with_border(None)), (720, 900));
        // Nothing to draw, so the photo's own points still hold.
        set(0.0, BorderShape::Even);
        let made = made_picture(&p, &with_border(None)).unwrap();
        assert_eq!((made.rgb.width, made.moved), (600, false));

        // The file limit counts the border, and the EXIF has the size with it.
        set(0.1, BorderShape::Square);
        let to = tmp.path().join("out.jpg");
        let export = Export {
            most_bytes: Some(20_000),
            quality: 100,
            ..with_border(None)
        };
        let saved = export_to(&p, &export, &to, IfTaken::Keep).unwrap();
        assert!(saved.bytes <= 20_000);
        assert_eq!((saved.width, saved.height), (720, 720));
        let width = exif_of(&to)
            .get_field(Tag::PixelXDimension, exif::In::PRIMARY)
            .and_then(|field| field.value.get_uint(0));
        assert_eq!(width, Some(720));
    }

    #[test]
    fn a_border_that_cant_be_read_is_left_out_and_a_sidecar_that_cant_be_stops_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", shot(600, 400, 1))]);
        crop_to_corner(&p);
        crate::write_border(&p, Some(Border::default())).unwrap();
        let sidecar = tmp.path().join("a.xmp");
        let text = fs::read_to_string(&sidecar).unwrap();
        let damaged = text.replace("\"tiers\"", "\"stairs\"");
        assert_ne!(damaged, text);
        fs::write(&sidecar, damaged).unwrap();
        let (rgb, _) = export_picture(&p, &with_border(None)).unwrap();
        assert_eq!((rgb.width, rgb.height), (300, 200));

        fs::write(&sidecar, "<not a sidecar").unwrap();
        let only_border = Export {
            crop: false,
            ..with_border(None)
        };
        let e = export_picture(&p, &only_border).unwrap_err();
        assert!(e.to_string().contains("sidecar can't be read"), "{e}");
        assert!(super::full_size(&p, false, false, Some(&choices(ShutterUnit::S))).is_err());
    }

    #[test]
    fn a_sidecar_that_links_to_nothing_stops_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", shot(600, 400, 1))]);
        // With no sidecar at all, the photo is exported whole.
        let (rgb, _) = export_picture(&p, &with_border(None)).unwrap();
        assert_eq!((rgb.width, rgb.height), (600, 400));
        crop_to_corner(&p);
        let (sidecar, real) = (tmp.path().join("a.xmp"), tmp.path().join("real"));
        fs::rename(&sidecar, &real).unwrap();
        std::os::unix::fs::symlink("real", &sidecar).unwrap();
        let (rgb, _) = export_picture(&p, &with_border(None)).unwrap();
        assert_eq!((rgb.width, rgb.height), (300, 200));
        fs::remove_file(&real).unwrap();
        let e = export_picture(&p, &with_border(None)).unwrap_err();
        assert!(
            e.to_string().contains("a link to a file that isn't there"),
            "{e}"
        );
    }

    #[test]
    fn a_border_makes_the_photo_smaller_so_a_raf_can_still_use_its_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let preview = solid_jpeg(300, 200, RED);
        let p = photo(tmp.path(), &[("a.raf", raf_claiming(&preview, 600, 400))]);
        let wide = border(
            0.12,
            BorderShape::Even,
            BorderLayout::Tiers,
            BorderText::default(),
        );
        crate::write_border(&p, Some(wide)).unwrap();
        // 1.24 times 300, which leaves 300 px for the photo.
        let (rgb, source) = export_picture(&p, &with_border(Some(372))).unwrap();
        assert_eq!((rgb.width, source), (372, Source::RafPreview));
        // One more pixel needs the raw, which this RAF doesn't have.
        assert!(export_picture(&p, &with_border(Some(374))).is_err());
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
            // After the JFIF block.
            assert_eq!(&file[2..4], [0xFF, 0xE0]);
            let at = 4 + usize::from(u16::from_be_bytes([file[4], file[5]]));
            assert_eq!(&file[at..at + header.len()], header);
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
    /// asked (D-108). Needs the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn a_sample_raf_past_its_preview_exports_its_developed_raw() {
        let dir = sample_folder();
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

    /// Each file in `folder`, with its size and a sum of its bytes.
    fn contents(folder: &Path) -> Vec<(String, usize, u64)> {
        let files = names(folder)
            .into_iter()
            .filter(|n| folder.join(n).is_file());
        files
            .map(|n| {
                let bytes = fs::read(folder.join(&n)).unwrap();
                let mut sum = std::hash::DefaultHasher::new();
                std::hash::Hasher::write(&mut sum, &bytes);
                (n, bytes.len(), std::hash::Hasher::finish(&sum))
            })
            .collect()
    }

    /// The photo made of the files in `folder`, its sidecar included.
    fn all_of(folder: &Path) -> Photo {
        crate::pairing::pair(names(folder).iter().map(|n| folder.join(n))).remove(0)
    }

    #[test]
    fn an_export_saves_a_whole_jpeg_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(600, 400, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("a_share.jpg");
        let export = Export {
            quality: 85,
            ..sized(Some(300), false)
        };
        let saved = export_to(&p, &export, &to, IfTaken::Keep).unwrap();
        let file = fs::read(&to).unwrap();
        assert_eq!(
            saved,
            Exported {
                width: 300,
                height: 200,
                bytes: file.len() as u64,
                quality: 85,
                source: Source::Jpeg,
                left_out: false,
                uncropped: false,
                lacks_details: false,
            }
        );
        assert_eq!(decoded_size(&file), (300, 200));
        assert_eq!(names(out.path()), ["a_share.jpg"]);
    }

    #[test]
    fn a_taken_name_is_kept_or_replaced_as_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "someone's file").unwrap();
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Keep).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert!(e.to_string().contains("already there"), "{e}");
        assert!(!is_own_file_error(&e), "{e}");
        assert_eq!(fs::read(&to).unwrap(), b"someone's file");
        assert_eq!(names(out.path()), ["taken.jpg"], "no hidden file is left");
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
        assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_that_changed_since_it_was_found_is_never_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, RED))]);
        let to = tmp.path().join("out.jpg");
        fs::write(&to, "old").unwrap();
        let found = Found::at(&to).unwrap().unwrap();
        let export = || export_to(&p, &sized(None, false), &to, IfTaken::ReplaceThis(found));
        // Another file takes the name, with the same size and time saved.
        let other = tmp.path().join("new.jpg");
        fs::write(&other, "new").unwrap();
        let saved = fs::metadata(&to).unwrap().modified().unwrap();
        let file = fs::File::options().write(true).open(&other).unwrap();
        file.set_modified(saved).unwrap();
        // The system's clock for the time a file was touched can stand still for up to 10 ms.
        std::thread::sleep(std::time::Duration::from_millis(50));
        fs::rename(&other, &to).unwrap();
        assert_eq!(export().unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"new");
        let found = Found::at(&to).unwrap().unwrap();
        assert!(!found.is_since(SystemTime::now() + Duration::from_secs(3)));
        assert!(found.is_since(UNIX_EPOCH));
        export_to(&p, &sized(None, false), &to, IfTaken::ReplaceThis(found)).unwrap();
        assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
    }

    /// Another app saves `text` at `to` as many apps do, in a new file that takes the name.
    fn saved_by_another_app(to: &Path, text: &str) {
        let new = to.with_extension("saving");
        fs::write(&new, text).unwrap();
        fs::rename(new, to).unwrap();
    }

    #[test]
    fn a_file_saved_as_replace_is_about_to_write_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        // A new file takes the name, or an app writes into the old one.
        let saves: [fn(&Path); 2] = [
            |to| saved_by_another_app(to, "theirs"),
            |to| fs::write(to, "theirs").unwrap(),
        ];
        for (this, save, links) in [true, false]
            .map(|this| saves.map(|save| [false, true].map(|links| (this, save, links))))
            .into_iter()
            .flatten()
            .flatten()
        {
            hooks::ONLY_LINKS.set(links);
            fs::write(&to, "old").unwrap();
            let if_taken = match this {
                true => IfTaken::ReplaceThis(Found::at(&to).unwrap().unwrap()),
                false => IfTaken::Replace,
            };
            hooks::on_replace(save);
            let e = export_to(&p, &sized(None, false), &to, if_taken).unwrap_err();
            hooks::BEFORE_REPLACE.take();
            hooks::ONLY_LINKS.set(false);
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{this}: {e}");
            assert!(!is_own_file_error(&e), "{this}: {e}");
            assert_eq!(fs::read(&to).unwrap(), b"theirs", "{this}");
            assert_eq!(names(out.path()), ["taken.jpg"], "{this}");
        }
    }

    /// Writes `new` into `file`, which another app has open, and sets its time saved back.
    fn written_in_place(file: &fs::File) {
        use std::os::unix::fs::FileExt as _;
        let saved = file.metadata().unwrap().modified().unwrap();
        file.write_all_at(b"new", 0).unwrap();
        file.set_modified(saved).unwrap();
    }

    #[test]
    fn what_an_app_writes_into_the_old_file_as_replace_is_about_to_write_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        for set in [None, Some(&hooks::ONLY_LINKS), Some(&hooks::NO_SAFE_RENAME)] {
            fs::write(&to, "old").unwrap();
            let theirs = fs::File::options().write(true).open(&to).unwrap();
            if let Some(set) = set {
                set.set(true);
            }
            hooks::on_replace(move |_| written_in_place(&theirs));
            let found = Found::at(&to).unwrap().unwrap();
            let e = export_to(&p, &sized(None, false), &to, IfTaken::ReplaceThis(found));
            hooks::BEFORE_REPLACE.take();
            if let Some(set) = set {
                set.set(false);
            }
            assert_eq!(e.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&to).unwrap(), b"new");
            assert_eq!(names(out.path()), ["taken.jpg"]);
        }
    }

    #[test]
    fn what_an_app_writes_into_the_old_file_as_the_export_takes_its_name_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        // On a disk that can't swap two files. One with hard links links the export under the name,
        // and one without them claims the name.
        for links in [true, false] {
            let set = match links {
                true => &hooks::ONLY_LINKS,
                false => &hooks::NO_SAFE_RENAME,
            };
            set.set(true);
            fs::write(&to, "old").unwrap();
            let mut theirs = Some(fs::File::options().write(true).open(&to).unwrap());
            // Only the first time. The old file takes a name too, to get its own back.
            let write = move |_: &Path| {
                if let Some(theirs) = theirs.take() {
                    written_in_place(&theirs);
                }
            };
            match links {
                true => hooks::on_copy(write),
                false => hooks::on_claim(write),
            }
            let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace);
            hooks::AFTER_COPY.take();
            hooks::AFTER_CLAIM.take();
            set.set(false);
            assert_eq!(
                e.unwrap_err().kind(),
                io::ErrorKind::AlreadyExists,
                "{links}"
            );
            assert_eq!(fs::read(&to).unwrap(), b"new", "{links}");
            assert_eq!(names(out.path()), ["taken.jpg"], "{links}");
        }
    }

    #[test]
    fn what_an_app_writes_into_the_old_file_while_it_is_compared_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        let mut theirs = Some(fs::File::options().write(true).open(&to).unwrap());
        hooks::on_sum(move |_| {
            if let Some(theirs) = theirs.take() {
                // The system's clock for the time a file was touched can stand still for up to
                // 10 ms.
                std::thread::sleep(Duration::from_millis(50));
                written_in_place(&theirs);
            }
        });
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace);
        hooks::AFTER_SUM.take();
        assert_eq!(e.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn an_old_file_that_cerno_cant_read_is_still_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        set_mode(&to, 0o200);
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
        // The export keeps the old file's permissions.
        set_mode(&to, 0o600);
        assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_named_pipe_under_the_exports_name_is_replaced_without_waiting() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        let made = std::process::Command::new("mkfifo").arg(&to).status();
        assert!(made.unwrap().success());
        // On a thread of its own, so that a wait for the pipe fails the test.
        let (done, exported) = std::sync::mpsc::channel();
        let export = to.clone();
        std::thread::spawn(move || {
            done.send(export_to(
                &p,
                &sized(None, false),
                &export,
                IfTaken::Replace,
            ))
        });
        let exported = exported.recv_timeout(Duration::from_secs(60));
        exported.expect("it waits for the pipe").unwrap();
        assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    /// Writes into the file at `to` as `written_in_place` does.
    fn written_into(to: &Path) {
        written_in_place(&fs::File::options().write(true).open(to).unwrap());
    }

    #[test]
    fn both_files_are_kept_when_an_app_writes_into_the_export_too() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        // Before the files swap back, and just as they do.
        for at_the_swap_back in [false, true] {
            let out = tempfile::tempdir().unwrap();
            let to = out.path().join("taken.jpg");
            fs::write(&to, "old").unwrap();
            let theirs = fs::File::options().write(true).open(&to).unwrap();
            let export = to.clone();
            if at_the_swap_back {
                let mut theirs = Some(theirs);
                hooks::on_replace(move |_| match theirs.take() {
                    Some(old) => written_in_place(&old),
                    None => written_into(&export),
                });
            } else {
                let mut theirs = Some(theirs);
                hooks::on_sum(move |_| {
                    if let Some(old) = theirs.take() {
                        // As in `what_an_app_writes_into_the_old_file_while_it_is_compared_is_kept`.
                        std::thread::sleep(Duration::from_millis(50));
                        written_in_place(&old);
                        written_into(&export);
                    }
                });
            }
            let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
            hooks::BEFORE_REPLACE.take();
            hooks::AFTER_SUM.take();
            assert!(e.to_string().contains("both files"), "{e}");
            let mut files = names(out.path());
            files.retain(|name| name != "taken.jpg");
            assert_eq!(files.len(), 1, "{files:?}");
            let hidden = out.path().join(&files[0]);
            assert!(e.to_string().contains(&files[0]), "{e}");
            // The old file is "new" now, and the export starts with it.
            let (old, export) = match at_the_swap_back {
                false => (hidden, to),
                true => (to, hidden),
            };
            assert_eq!(fs::read(old).unwrap(), b"new");
            let export = fs::read(export).unwrap();
            assert!(export.len() > 3 && export.starts_with(b"new"));
        }
    }

    #[test]
    fn an_old_file_that_cerno_cant_read_gets_its_name_back_when_saved_into() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        let theirs = fs::File::options().write(true).open(&to).unwrap();
        set_mode(&to, 0o200);
        // Only the first time. The swap back asks too.
        let mut theirs = Some(theirs);
        hooks::on_replace(move |_| {
            if let Some(theirs) = theirs.take() {
                std::os::unix::fs::FileExt::write_all_at(&theirs, b"theirs", 0).unwrap();
            }
        });
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        hooks::BEFORE_REPLACE.take();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        set_mode(&to, 0o600);
        assert_eq!(fs::read(&to).unwrap(), b"theirs");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn what_an_app_writes_into_the_old_file_is_kept_when_the_export_goes() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        let theirs = fs::File::options().write(true).open(&to).unwrap();
        hooks::NO_SAFE_RENAME.set(true);
        // The second look at the old file is the one after the export has the name.
        let export = to.clone();
        let mut looks = 0;
        hooks::on_sum(move |_| {
            looks += 1;
            if looks == 2 {
                std::thread::sleep(Duration::from_millis(50));
                written_in_place(&theirs);
                fs::remove_file(&export).unwrap();
            }
        });
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        hooks::AFTER_SUM.take();
        hooks::NO_SAFE_RENAME.set(false);
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_saved_while_replace_has_the_old_one_aside_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        let found = Found::at(&to).unwrap().unwrap();
        hooks::ONLY_LINKS.set(true);
        hooks::on_hide(|to| fs::write(to, "theirs").unwrap());
        let e = export_to(&p, &sized(None, false), &to, IfTaken::ReplaceThis(found)).unwrap_err();
        hooks::AFTER_HIDE.take();
        hooks::ONLY_LINKS.set(false);
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(&to).unwrap(), b"theirs");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_is_replaced_or_kept_on_a_disk_with_no_safe_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        for set in [&hooks::NO_SAFE_RENAME, &hooks::ONLY_LINKS] {
            set.set(true);
            fs::write(&to, "old").unwrap();
            export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
            assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
            hooks::on_replace(|to| saved_by_another_app(to, "theirs"));
            let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
            hooks::BEFORE_REPLACE.take();
            set.set(false);
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
            assert_eq!(fs::read(&to).unwrap(), b"theirs");
            assert_eq!(names(out.path()), ["taken.jpg"]);
        }
    }

    #[test]
    fn replace_never_moves_the_old_file_aside_on_a_disk_that_swaps_names() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        // A kill while it was aside would leave its name with no file.
        hooks::on_hide(|to| panic!("{} was moved aside", to.display()));
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
        hooks::AFTER_HIDE.take();
        assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40));
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_saved_as_the_export_takes_its_name_is_kept_on_a_disk_with_no_safe_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        // A disk with hard links links the export under the name. One without them claims the name.
        for links in [true, false] {
            let set = match links {
                true => &hooks::ONLY_LINKS,
                false => &hooks::NO_SAFE_RENAME,
            };
            set.set(true);
            fs::write(&to, "old").unwrap();
            let save = |to: &Path| saved_by_another_app(to, "theirs");
            match links {
                true => hooks::on_copy(save),
                false => hooks::on_claim(save),
            }
            let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
            hooks::AFTER_COPY.take();
            hooks::AFTER_CLAIM.take();
            set.set(false);
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{links}: {e}");
            assert_eq!(fs::read(&to).unwrap(), b"theirs", "{links}");
            assert_eq!(names(out.path()), ["taken.jpg"], "{links}");
        }
    }

    #[test]
    fn another_file_with_the_old_ones_size_and_time_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        // As a copy that keeps the file's time does.
        hooks::on_replace(|to| {
            let modified = fs::metadata(to).unwrap().modified().unwrap();
            saved_by_another_app(to, "new");
            let file = fs::File::options().write(true).open(to).unwrap();
            file.set_modified(modified).unwrap();
        });
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        hooks::BEFORE_REPLACE.take();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_saved_while_replace_puts_one_back_is_kept() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        // One save before the names are swapped, and one before they're swapped back.
        let mut saves = ["theirs", "later"].into_iter();
        hooks::on_replace(move |to| saved_by_another_app(to, saves.next().unwrap()));
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        hooks::BEFORE_REPLACE.take();
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{e}");
        assert_eq!(fs::read(&to).unwrap(), b"later");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn the_old_file_stays_when_the_name_claimed_for_the_export_is_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::write(&to, "old").unwrap();
        hooks::NO_SAFE_RENAME.set(true);
        // Only the first claim. The old file needs one too, to get its name back.
        let mut deleted = false;
        hooks::on_claim(move |to| {
            if !std::mem::replace(&mut deleted, true) {
                fs::remove_file(to).unwrap();
            }
        });
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        hooks::AFTER_CLAIM.take();
        hooks::NO_SAFE_RENAME.set(false);
        assert_eq!(fs::read(&to).unwrap(), b"old");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_name_with_no_file_any_more_gets_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        // Gone from the start, and gone just before it's moved aside.
        for there in [false, true] {
            if there {
                fs::write(&to, "old").unwrap();
                hooks::on_replace(|to| fs::remove_file(to).unwrap());
            }
            export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
            hooks::BEFORE_REPLACE.take();
            assert_eq!(decoded_size(&fs::read(&to).unwrap()), (60, 40), "{there}");
            assert_eq!(names(out.path()), ["taken.jpg"], "{there}");
            fs::remove_file(&to).unwrap();
        }
    }

    #[test]
    fn a_folder_under_the_exports_name_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("taken.jpg");
        fs::create_dir(&to).unwrap();
        fs::write(to.join("kept"), "kept").unwrap();
        let e = export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::IsADirectory, "{e}");
        assert_eq!(fs::read(to.join("kept")).unwrap(), b"kept");
        assert_eq!(names(out.path()), ["taken.jpg"]);
    }

    #[test]
    fn a_file_saved_right_after_a_time_counts_as_since_it_though_its_stamp_is_earlier() {
        let is_since = |touched: (i64, i64), millis| {
            let found = Found {
                bytes: 1,
                modified: touched,
                touched,
            };
            found.is_since(UNIX_EPOCH + Duration::from_millis(millis))
        };
        // Linux stamps a file from a clock that's up to a tick behind.
        assert!(is_since((1000, 1_000_000), 1_000_005));
        // exFAT keeps 10 ms, and rounds down.
        assert!(is_since((1000, 10_000_000), 1_000_019));
        // HFS+ keeps whole seconds, and FAT every other one.
        assert!(is_since((1000, 0), 1_000_900));
        assert!(is_since((1000, 0), 1_002_000));
        // Older than any of those can make it.
        assert!(!is_since((1000, 500_000_000), 1_001_000));
        assert!(!is_since((1000, 0), 1_003_000));
    }

    #[test]
    fn the_photos_own_files_are_never_written_over() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&solid_jpeg(60, 40, RED))),
                ("a.jpg", solid_jpeg(60, 40, BLUE)),
            ],
        );
        crate::turn_photo(&p, Turn::Right).unwrap();
        let p = all_of(tmp.path());
        fs::create_dir(tmp.path().join("sub")).unwrap();
        std::os::unix::fs::symlink(tmp.path().join("a.jpg"), tmp.path().join("link.jpg")).unwrap();
        fs::hard_link(tmp.path().join("a.raf"), tmp.path().join("hard.raf")).unwrap();
        let before = contents(tmp.path());
        let own = [
            "a.jpg",
            "a.raf",
            "a.xmp",
            "sub/../a.jpg",
            "link.jpg",
            "hard.raf",
        ];
        for (name, if_taken) in own
            .iter()
            .flat_map(|n| [(n, IfTaken::Keep), (n, IfTaken::Replace)])
        {
            let to = tmp.path().join(name);
            let e = export_to(&p, &sized(None, false), &to, if_taken).unwrap_err();
            assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{name}");
            assert!(e.to_string().contains("own files"), "{name}: {e}");
            assert!(is_own_file_error(&e), "{name}");
            assert_eq!(contents(tmp.path()), before, "{name}");
        }
        // `save` refuses them too, when it's called on its own.
        let e = save(&p, b"x", &tmp.path().join("a.jpg"), IfTaken::Replace).unwrap_err();
        assert!(e.to_string().contains("own files"), "{e}");
        assert_eq!(contents(tmp.path()), before);
        // Another name in the same folder is fine, and the photo's files stay as they were.
        export_to(
            &p,
            &sized(None, false),
            &tmp.path().join("a_export.jpg"),
            IfTaken::Keep,
        )
        .unwrap();
        let mut after = contents(tmp.path());
        after.retain(|(name, _, _)| name != "a_export.jpg");
        assert_eq!(after, before);
    }

    #[test]
    fn a_name_the_next_scan_would_give_the_photo_isnt_taken() {
        let tmp = tempfile::tempdir().unwrap();
        // A RAF with no JPEG or sidecar yet.
        let p = photo(tmp.path(), &[("a.raf", raf_with(&solid_jpeg(60, 40, RED)))]);
        for name in [
            "a.jpg", "a.JPG", "a.jpeg", "a.jfif", "a.xmp", "a.XMP", "a.RAF",
        ] {
            for if_taken in [IfTaken::Keep, IfTaken::Replace] {
                let to = tmp.path().join(name);
                let e = export_to(&p, &sized(None, false), &to, if_taken).unwrap_err();
                assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{name}");
                assert!(e.to_string().contains("own files"), "{name}: {e}");
                assert_eq!(names(tmp.path()), ["a.raf"], "{name}");
            }
        }
        // Another base name, or the same one in another folder, is fine.
        fs::create_dir(tmp.path().join("out")).unwrap();
        for name in ["b.jpg", "a_2.jpg", "A.jpg", "out/a.jpg"] {
            let to = tmp.path().join(name);
            export_to(&p, &sized(None, false), &to, IfTaken::Keep).unwrap();
        }
    }

    #[test]
    fn a_replaced_file_keeps_its_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("shared.jpg");
        fs::write(&to, "old").unwrap();
        fs::set_permissions(&to, fs::Permissions::from_mode(0o664)).unwrap();
        export_to(&p, &sized(None, false), &to, IfTaken::Replace).unwrap();
        assert_eq!(
            fs::metadata(&to).unwrap().permissions().mode() & 0o777,
            0o664
        );
    }

    #[test]
    fn an_export_that_fails_leaves_no_file() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("a.jpg");
        assert!(export_to(&p, &sized(None, false), &to, IfTaken::Keep).is_err());
        // Too big at quality 50.
        let p = photo(tmp.path(), &[("b.jpg", solid_jpeg(60, 40, BLUE))]);
        let tiny = Export {
            most_bytes: Some(10),
            ..sized(None, false)
        };
        let e = export_to(&p, &tiny, &to, IfTaken::Keep).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::FileTooLarge);
        // A folder that isn't there.
        let gone = out.path().join("gone/a.jpg");
        let e = export_to(&p, &sized(None, false), &gone, IfTaken::Keep).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
        assert!(names(out.path()).is_empty());
    }

    /// The EXIF of the exported file at `path`.
    fn exif_of(path: &Path) -> exif::Exif {
        let block = crate::preview::exif_block(&fs::read(path).unwrap()).unwrap();
        exif::Reader::new().read_raw(block).unwrap()
    }

    #[test]
    fn an_export_carries_the_photos_exif_as_chosen() {
        let tmp = tempfile::tempdir().unwrap();
        let file = jpeg_with(
            &solid_jpeg(600, 400, BLUE),
            &[
                (Tag::Model, ascii("X100VI")),
                (Tag::Orientation, Value::Short(vec![6])),
                (Tag::BodySerialNumber, ascii("BODY-SERIAL-0001")),
                (Tag::GPSLatitudeRef, ascii("N")),
                (Tag::ColorSpace, Value::Short(vec![0xFFFF])),
            ],
        );
        let p = photo(tmp.path(), &[("a.jpg", file)]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("a.jpg");
        let export = sized(Some(300), false);
        let saved = export_to(&p, &export, &to, IfTaken::Keep);
        assert!(!saved.unwrap().left_out);
        let exif = exif_of(&to);
        let number = |tag| exif.get_field(tag, exif::In::PRIMARY)?.value.get_uint(0);
        assert_eq!(text(&exif, Tag::Model).unwrap(), "X100VI");
        assert_eq!(number(Tag::Orientation), Some(1));
        assert_eq!(number(Tag::ColorSpace), Some(1));
        // Turned upright, the picture is 200 × 300.
        assert_eq!(
            (number(Tag::PixelXDimension), number(Tag::PixelYDimension)),
            (Some(200), Some(300))
        );
        assert!(text(&exif, Tag::BodySerialNumber).is_none());
        assert!(exif.fields().all(|f| f.tag.context() != exif::Context::Gps));
        assert!(!holds(&fs::read(&to).unwrap(), b"BODY-SERIAL"));
        let no_camera = MetadataChoices {
            remove: [crate::Metadata::Camera].into(),
            ..MetadataChoices::default()
        };
        export_photo(&p, &export, &no_camera, &to, IfTaken::Replace).unwrap();
        let exif = exif_of(&to);
        assert!(text(&exif, Tag::Model).is_none());
        assert!(text(&exif, Tag::BodySerialNumber).is_some());
    }

    #[test]
    fn a_pair_exported_from_its_raf_takes_the_rafs_exif() {
        let tmp = tempfile::tempdir().unwrap();
        let model = |name| jpeg_with(&solid_jpeg(600, 400, BLUE), &[(Tag::Model, ascii(name))]);
        let p = photo(
            tmp.path(),
            &[
                ("a.raf", raf_with(&model("FROM-RAF"))),
                ("a.jpg", model("FROM-JPEG")),
            ],
        );
        let out = tempfile::tempdir().unwrap();
        for (from_raf, expected) in [(false, "FROM-JPEG"), (true, "FROM-RAF")] {
            let to = out.path().join(format!("{from_raf}.jpg"));
            let export = sized(Some(300), from_raf);
            export_to(&p, &export, &to, IfTaken::Keep).unwrap();
            assert_eq!(text(&exif_of(&to), Tag::Model).unwrap(), expected);
        }
    }

    #[test]
    fn an_exif_block_that_wont_read_is_left_out_and_said() {
        let tmp = tempfile::tempdir().unwrap();
        let picture = solid_jpeg(60, 40, BLUE);
        let mut file = picture[..2].to_vec();
        let damaged = b"Exif\0\0II*\0\xFF\xFF\xFF\x7FSERIAL-IN-HERE";
        crate::preview::tests::segment(&mut file, 0xE1, damaged);
        file.extend(&picture[2..]);
        let p = photo(tmp.path(), &[("a.jpg", file)]);
        let out = tempfile::tempdir().unwrap();
        let to = out.path().join("a.jpg");
        let saved = export_to(&p, &sized(None, false), &to, IfTaken::Keep);
        assert!(saved.unwrap().left_out);
        assert!(!holds(&fs::read(&to).unwrap(), b"SERIAL-IN-HERE"));
        assert!(text(&exif_of(&to), Tag::Model).is_none());
    }

    #[test]
    fn credits_that_wont_do_fail_before_any_picture() {
        let tmp = tempfile::tempdir().unwrap();
        // A picture that won't read would be an error of another kind.
        let p = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        let out = tempfile::tempdir().unwrap();
        let long = MetadataChoices {
            artist: "x".repeat(crate::metadata::MOST_CREDIT_CHARS + 1),
            ..MetadataChoices::default()
        };
        let to = out.path().join("a.jpg");
        let e = export_photo(&p, &sized(None, false), &long, &to, IfTaken::Keep).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::InvalidInput, "{e}");
        assert!(names(out.path()).is_empty());
    }

    /// `export_photo` with the default metadata choices.
    fn export_to(
        photo: &Photo,
        export: &Export,
        to: &Path,
        if_taken: IfTaken,
    ) -> io::Result<Exported> {
        export_photo(photo, export, &MetadataChoices::default(), to, if_taken)
    }

    /// Runs `on_a_full_disk` with a disk of its own, which takes a user namespace. Some systems
    /// don't allow one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_disk_that_fills_up_leaves_no_half_file() {
        crate::file::tests::on_small_disk("export::tests::on_a_full_disk");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by a_disk_that_fills_up_leaves_no_half_file"]
    fn on_a_full_disk() {
        let Some(disk) = crate::file::tests::small_disk() else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let file = vec![0xAB; 2_000_000];
        let e = save(&p, &file, &disk.join("a.jpg"), IfTaken::Keep).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull, "{e}");
        assert!(names(&disk).is_empty());
        // A file being replaced stays as it was.
        fs::write(disk.join("a.jpg"), "old").unwrap();
        let e = save(&p, &file, &disk.join("a.jpg"), IfTaken::Replace).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::StorageFull, "{e}");
        assert_eq!(names(&disk), ["a.jpg"]);
        assert_eq!(fs::read(disk.join("a.jpg")).unwrap(), b"old");
    }

    /// A folder for files made from the samples, under `target/` on the disk, since the temp folder
    /// may be held in memory.
    fn on_disk() -> tempfile::TempDir {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        tempfile::tempdir_in(target).unwrap()
    }

    /// The sample photo `name` made of the files with these extensions.
    fn sample(name: &str, extensions: &[&str]) -> Photo {
        let files = extensions
            .iter()
            .map(|ext| sample_folder().join(format!("{name}.{ext}")));
        crate::pairing::pair(files).remove(0)
    }

    /// The JPEG at `path`, decoded whole.
    fn decoded(path: &Path) -> Rgb {
        let jpeg = fs::read(path).unwrap();
        let preview = Preview::new(jpeg, None, jpeg_header(path).unwrap()).turned_by(Some(1));
        picture(&preview, u32::MAX).unwrap()
    }

    /// `rgb` turned by an EXIF orientation.
    fn turned(rgb: &Rgb, orientation: u16) -> Rgb {
        let (width, height, pixels) =
            crate::thumb::orient(rgb.width, rgb.height, rgb.pixels.clone(), orientation);
        Rgb {
            width,
            height,
            pixels,
        }
    }

    /// How far apart two pictures of the same size are, as the mean difference of each colour.
    fn difference(a: &Rgb, b: &Rgb) -> f64 {
        assert_eq!((a.width, a.height), (b.width, b.height));
        let sum: u64 = (a.pixels.iter().zip(&b.pixels))
            .map(|(x, y)| u64::from(x.abs_diff(*y)))
            .sum();
        sum as f64 / a.pixels.len() as f64
    }

    #[test]
    #[ignore]
    fn each_sample_kind_exports_at_a_preset_and_at_full_size() {
        let out = on_disk();
        let kinds: [(&[&str], bool, [Source; 2]); 4] = [
            (&["jpg"], false, [Source::Jpeg; 2]),
            (&["raf"], false, [Source::RafPreview, Source::Raw]),
            (&["raf", "jpg"], false, [Source::Jpeg; 2]),
            (&["raf", "jpg"], true, [Source::RafPreview, Source::Raw]),
        ];
        for (n, (extensions, from_raf, sources)) in kinds.into_iter().enumerate() {
            let p = sample("2026-12-20_0003", extensions);
            for (long, size, source) in [(Some(2048), 2048, sources[0]), (None, 7728, sources[1])] {
                let to = out.path().join(format!("{n}-{size}.jpg"));
                let export = sized(long, from_raf);
                let saved = export_to(&p, &export, &to, IfTaken::Keep).unwrap();
                let size_saved = decoded_size(&fs::read(&to).unwrap());
                let what = format!("{extensions:?} from_raf {from_raf} at {long:?}");
                let (w, h) = crate::thumb::fit(7728, 5152, size);
                let expected = (w as usize, h as usize);
                assert_eq!(size_saved, expected, "{what}");
                assert_eq!(saved.source, source, "{what}");
                assert_eq!(saved.bytes, fs::metadata(&to).unwrap().len());
            }
        }
    }

    #[test]
    #[ignore]
    fn a_sample_portrait_exports_upright() {
        let out = on_disk();
        // The camera turned this one 90° to the left.
        let pair = sample("2026-12-20_0001", &["raf", "jpg"]);
        // As the browser shows it, upright: the camera JPEG, or the RAF's preview.
        let jpg = sample("2026-12-20_0001", &["jpg"]);
        let raf = sample("2026-12-20_0001", &["raf"]);
        for (from_raf, shown) in [(false, jpg), (true, raf)] {
            let to = out.path().join(format!("portrait-{from_raf}.jpg"));
            export_to(&pair, &sized(Some(2048), from_raf), &to, IfTaken::Keep).unwrap();
            let exported = decoded(&to);
            assert_eq!((exported.width, exported.height), (1365, 2048));
            // Another app doesn't turn it again.
            assert_eq!(
                exiftool_value(&to, "Orientation"),
                "1",
                "from_raf {from_raf}"
            );
            let shown = crate::load_picture(&shown, Size::long_side(2048))
                .unwrap()
                .rgb;
            let d = difference(&exported, &shown);
            // Saving it again as a JPEG changes it a little. Upside down would change it far more.
            let upside_down = difference(&exported, &turned(&shown, 3));
            assert!(
                d < 4.0 && upside_down > 4.0 * d,
                "from_raf {from_raf}: {d:.2}, {upside_down:.2}"
            );
        }
    }

    /// What exiftool reads for `tag` in `path`, as a number where it has one. Empty when the file
    /// doesn't have it.
    fn exiftool_value(path: &Path, tag: &str) -> String {
        let output = std::process::Command::new("exiftool")
            .args(["-s3", "-n", &format!("-{tag}")])
            .arg(path)
            .output()
            .expect("exiftool is installed");
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }

    /// The group and name of each tag exiftool finds in `path`, and never its value. A failed
    /// check then shows no serial number.
    fn exiftool_tags(path: &Path) -> Vec<(String, String)> {
        let output = std::process::Command::new("exiftool")
            .args(["-a", "-G1", "-s"])
            .arg(path)
            .output()
            .expect("exiftool is installed");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        text.lines()
            .filter_map(|line| {
                let mut words = line.split_whitespace();
                Some((words.next()?.to_owned(), words.next()?.to_owned()))
            })
            .collect()
    }

    /// Whether exiftool found a tag named `name`, in any group.
    fn shows(tags: &[(String, String)], name: &str) -> bool {
        tags.iter().any(|(_, tag)| tag == name)
    }

    /// Copies of the sample photo `name`'s RAF and JPEG in `dir`, each given a GPS location and
    /// time by exiftool, since none of the samples has one.
    fn with_location(dir: &Path, name: &str) -> [std::path::PathBuf; 2] {
        let copies = ["raf", "jpg"].map(|ext| {
            let to = dir.join(format!("a.{ext}"));
            fs::copy(sample_folder().join(format!("{name}.{ext}")), &to).unwrap();
            to
        });
        let status = std::process::Command::new("exiftool")
            .args(["-q", "-q", "-overwrite_original"])
            .args(["-GPSLatitude=48.8584", "-GPSLatitudeRef=N"])
            .args(["-GPSLongitude=2.2945", "-GPSLongitudeRef=E"])
            .args(["-GPSDateStamp=2026:12:20", "-GPSTimeStamp=10:00:00"])
            .args(&copies)
            .status()
            .expect("exiftool is installed");
        assert!(status.success());
        for copy in &copies {
            assert_ne!(exiftool_value(copy, "GPSLatitude"), "", "{copy:?}");
        }
        // Cerno reads the location in the RAF's preview too.
        let preview = crate::preview::raf_preview(&copies[0]).unwrap().jpeg;
        let exif = exif::Reader::new()
            .read_raw(exif_block(&preview).unwrap())
            .unwrap();
        assert!(
            exif.get_field(Tag::GPSLatitude, exif::In::PRIMARY)
                .is_some()
        );
        copies
    }

    /// The serial numbers exiftool reads in `files`.
    fn serial_numbers(files: &[std::path::PathBuf]) -> Vec<String> {
        let output = std::process::Command::new("exiftool")
            .args(["-q", "-s3", "-n", "-SerialNumber", "-InternalSerialNumber"])
            .arg("-LensSerialNumber")
            .args(files)
            .output()
            .expect("exiftool is installed");
        let text = String::from_utf8(output.stdout).unwrap();
        // Each file's values follow a line of its own that names it.
        text.lines()
            .map(|l| l.trim().to_owned())
            .filter(|l| !l.is_empty() && !l.starts_with("========"))
            .collect()
    }

    #[test]
    #[ignore]
    fn sample_exports_keep_no_location_or_serial_number_by_default() {
        let dir = on_disk();
        let [raf, jpg] = with_location(dir.path(), "2026-12-20_0003");
        let serials = serial_numbers(&[raf.clone(), jpg.clone()]);
        assert!(serials.len() >= 2 && serials.iter().all(|s| s.len() > 4));
        // The search below finds each one in the photo's own files.
        let sources = [fs::read(&raf).unwrap(), fs::read(&jpg).unwrap()];
        for serial in &serials {
            assert!(sources.iter().any(|f| holds(f, serial.as_bytes())));
        }
        let photo = |files: &[&std::path::PathBuf]| {
            crate::pairing::pair(files.iter().copied().cloned()).remove(0)
        };
        let kinds = [
            (photo(&[&jpg]), false, Some(2048), Source::Jpeg),
            (photo(&[&raf]), false, Some(2048), Source::RafPreview),
            (photo(&[&raf]), false, None, Source::Raw),
            (photo(&[&raf, &jpg]), false, None, Source::Jpeg),
            (photo(&[&raf, &jpg]), true, Some(2048), Source::RafPreview),
        ];
        let out = on_disk();
        for (n, (p, from_raf, long, source)) in kinds.into_iter().enumerate() {
            let to = out.path().join(format!("{n}.jpg"));
            let saved = export_to(&p, &sized(long, from_raf), &to, IfTaken::Keep).unwrap();
            assert_eq!((saved.source, saved.left_out), (source, false), "{n}");
            let tags = exiftool_tags(&to);
            assert!(!tags.iter().any(|(_, t)| t.contains("GPS")), "{n}");
            assert!(!tags.iter().any(|(_, t)| t.contains("Serial")), "{n}");
            let file = fs::read(&to).unwrap();
            assert!(!serials.iter().any(|s| holds(&file, s.as_bytes())), "{n}");
            // The rest stays, the maker notes among them.
            for kept in ["Model", "ExposureTime", "DateTimeOriginal", "FilmMode"] {
                assert!(shows(&tags, kept), "{n}: {kept}");
            }
            assert!(!shows(&tags, "Warning"), "{n}");
        }
    }

    #[test]
    #[ignore]
    fn each_choice_removes_its_own_details_from_a_sample_export() {
        use crate::Metadata as M;
        let dir = on_disk();
        let [_, jpg] = with_location(dir.path(), "2026-12-20_0003");
        let p = crate::pairing::pair([jpg]).remove(0);
        // For each choice: a tag only it removes, then every tag it removes.
        let tags_of = |m: M| -> (&str, &[&str]) {
            match m {
                M::Gps => (
                    "GPSLatitude",
                    &["GPSLatitude", "GPSLongitude", "GPSDateStamp"],
                ),
                M::SerialNumbers => ("SerialNumber", &["SerialNumber", "InternalSerialNumber"]),
                M::Camera => ("Model", &["Make", "Model", "FujiModel"]),
                M::Lens => ("FocalLength", &["FocalLength", "MaxApertureValue"]),
                M::Exposure => ("ExposureTime", &["ExposureTime", "FNumber", "ISO"]),
                M::CaptureTime => (
                    "DateTimeOriginal",
                    &[
                        "DateTimeOriginal",
                        "CreateDate",
                        "ModifyDate",
                        "GPSDateStamp",
                    ],
                ),
                M::MakerNotes => (
                    "FilmMode",
                    &["FilmMode", "InternalSerialNumber", "FujiModel"],
                ),
            }
        };
        let out = on_disk();
        for m in M::ALL {
            let to = out.path().join(format!("{m:?}.jpg"));
            let choices = MetadataChoices {
                remove: [m].into(),
                ..MetadataChoices::default()
            };
            export_photo(&p, &sized(Some(2048), false), &choices, &to, IfTaken::Keep).unwrap();
            let tags = exiftool_tags(&to);
            for gone in tags_of(m).1 {
                assert!(!shows(&tags, gone), "removing {m:?}: {gone}");
            }
            for other in M::ALL.into_iter().filter(|&o| o != m) {
                let kept = tags_of(other).0;
                assert!(shows(&tags, kept), "removing {m:?}: {kept}");
            }
        }
    }

    #[test]
    #[ignore]
    fn the_film_simulation_still_reads_from_sample_exports() {
        let out = on_disk();
        let mut films = 0;
        for (n, photo) in crate::details::tests::samples().into_iter().enumerate() {
            let to = out.path().join(format!("{n}.jpg"));
            export_to(&photo, &sized(Some(1024), false), &to, IfTaken::Keep).unwrap();
            let exported = crate::pairing::pair([to]).remove(0);
            let film = crate::shot_details(&exported).unwrap().film_simulation;
            assert_eq!(
                film,
                crate::shot_details(&photo).unwrap().film_simulation,
                "{photo:?}"
            );
            films += usize::from(film.is_some());
        }
        assert!(films > 0);
    }

    #[test]
    #[ignore]
    fn the_artist_and_copyright_show_in_other_apps() {
        let p = sample("2026-12-20_0003", &["jpg"]);
        let out = on_disk();
        let to = out.path().join("a.jpg");
        let choices = MetadataChoices {
            artist: "Ana Lima".into(),
            copyright: "© 2026 Studio Lima".into(),
            ..MetadataChoices::default()
        };
        export_photo(&p, &sized(Some(1024), false), &choices, &to, IfTaken::Keep).unwrap();
        for (tag, expected) in [
            ("EXIF:Artist", "Ana Lima"),
            ("EXIF:Copyright", "© 2026 Studio Lima"),
            ("XMP-dc:Creator", "Ana Lima"),
            ("XMP-dc:Rights", "© 2026 Studio Lima"),
        ] {
            assert_eq!(exiftool_value(&to, tag), expected, "{tag}");
        }
        // And in exiv2, which reads the files another way.
        let output = std::process::Command::new("exiv2")
            .args([
                "-q",
                "-K",
                "Exif.Image.Artist",
                "-K",
                "Exif.Image.Copyright",
                "-K",
                "Xmp.dc.creator",
                "-K",
                "Xmp.dc.rights",
                "-Pkv",
            ])
            .arg(&to)
            .output()
            .expect("exiv2 is installed");
        let text = String::from_utf8(output.stdout).unwrap();
        // Each line is the key, then its value.
        let lines: Vec<Vec<&str>> = text
            .lines()
            .map(|l| l.split_whitespace().collect())
            .collect();
        let value = |key: &str| {
            let line = lines.iter().find(|words| words.first() == Some(&key));
            line.map(|words| words[1..].join(" "))
        };
        assert_eq!(
            value("Exif.Image.Artist").as_deref(),
            Some("Ana Lima"),
            "{text}"
        );
        assert_eq!(
            value("Exif.Image.Copyright").as_deref(),
            Some("© 2026 Studio Lima"),
            "{text}"
        );
        assert_eq!(
            value("Xmp.dc.creator").as_deref(),
            Some("Ana Lima"),
            "{text}"
        );
        // exiv2 starts a language alternative with its language.
        let rights = value("Xmp.dc.rights").unwrap_or_default();
        assert!(rights.ends_with("© 2026 Studio Lima"), "{text}");
    }

    #[test]
    #[ignore]
    fn the_focus_point_stays_only_at_the_cameras_own_size() {
        // Taken upright, so only the size changes.
        let p = sample("2026-12-20_0003", &["jpg"]);
        let out = on_disk();
        for (long, kept) in [(None, true), (Some(2048), false)] {
            let to = out.path().join(format!("{long:?}.jpg"));
            export_to(&p, &sized(long, false), &to, IfTaken::Keep).unwrap();
            let tags = exiftool_tags(&to);
            assert_eq!(shows(&tags, "FocusPixel"), kept, "{long:?}");
            assert!(shows(&tags, "FilmMode"), "{long:?}");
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

    #[test]
    fn a_damaged_crop_or_turn_isnt_applied_and_an_unreadable_sidecar_stops_the_export() {
        let tmp = tempfile::tempdir().unwrap();
        let out = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(60, 40, BLUE))]);
        let sidecar = |field: &str| {
            let xml = format!(
                r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
                <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
                <rdf:Description xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
                xmlns:tiff="http://ns.adobe.com/tiff/1.0/" {field}/></rdf:RDF></x:xmpmeta>"#
            );
            fs::write(tmp.path().join("a.xmp"), xml).unwrap();
        };
        let with_crop = Export {
            crop: true,
            ..sized(None, false)
        };
        let plain = Export {
            crop: false,
            border: None,
            ..sized(None, false)
        };
        let export = |export| export_to(&p, export, &out.path().join("a.jpg"), IfTaken::Replace);
        sidecar(r#"crs:HasCrop="True" crs:CropLeft="0.1""#);
        for (settings, uncropped) in [(&with_crop, true), (&plain, false)] {
            let saved = export(settings).unwrap();
            assert_eq!((saved.width, saved.height), (60, 40));
            assert_eq!(saved.uncropped, uncropped);
        }
        sidecar(r#"tiff:Orientation="9""#);
        for settings in [&with_crop, &plain] {
            let saved = export(settings).unwrap();
            assert_eq!((saved.width, saved.height), (60, 40));
            assert!(!saved.uncropped);
        }
        fs::write(tmp.path().join("a.xmp"), "<not a sidecar").unwrap();
        for settings in [&with_crop, &plain] {
            let error = export(settings).unwrap_err().to_string();
            assert!(error.starts_with("its sidecar can't be read: "), "{error}");
        }
    }
}
