//! A photo's shot details: how it was exposed, with what lens and film simulation, and when. Only
//! the start of each file is read.

use std::io;
use std::path::Path;

use exif::{Exif, In, Tag, Value};
use jiff::civil::DateTime;

use crate::capture::{camera_time, jpeg_exif, raf_exif, text};
use crate::maker_notes::{maker_notes, number, pair};
use crate::pairing::Photo;
use crate::preview::{JpegHeader, header_of, jpeg_header, orientation_in, raf_raw_size};
use crate::recipe::RecipeSettings;
use crate::settings::ShutterUnit;

/// The Fujifilm maker notes' tag for a colour film simulation.
pub(crate) const FILM_MODE: u16 = 0x1401;

/// Their tag for the colour setting. A black and white film simulation is kept here instead.
pub(crate) const SATURATION: u16 = 0x1003;

/// Their tag for where the camera focused: `FocusPixel`, as exiftool calls it.
const FOCUS_PIXEL: u16 = 0x1023;

/// Their tag for a frame's number in its burst or bracket: `SequenceNumber`, as exiftool calls it.
const SEQUENCE_NUMBER: u16 = 0x1101;

/// Their tag for how many photos the camera had taken: `ImageCount`, as exiftool calls it.
const IMAGE_COUNT: u16 = 0x1438;

/// What a photo's EXIF says of the shot. Each detail is None when the EXIF doesn't give it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ShotDetails {
    /// The shutter speed, in seconds.
    pub shutter: Option<f64>,
    /// The aperture's f-number.
    pub aperture: Option<f64>,
    pub iso: Option<u32>,
    /// In millimetres, as the lens has it, whatever the size of the sensor.
    pub focal_length: Option<f64>,
    pub lens: Option<String>,
    /// The camera's maker and model, such as "FUJIFILM X100VI".
    pub camera: Option<String>,
    /// The Fujifilm film simulation's name.
    pub film_simulation: Option<String>,
    /// The settings of the Fujifilm film recipe the photo was taken with.
    pub recipe: Option<RecipeSettings>,
    /// When the photo was taken, by the camera's own clock.
    pub taken: Option<DateTime>,
    /// Where a Fujifilm camera focused, as parts of the width and height of the photo as it's stored:
    /// from (0, 0) at its top left to (1, 1) at its bottom right. `orient_point` turns it as the
    /// photo's picture is turned.
    pub focus: Option<[f64; 2]>,
    /// The JPEG has a focus point, and another app may have changed its pixels since the camera
    /// counted it. Only the photo's RAF still has the layout it counts on, so the point is the RAF's
    /// or none.
    pub focus_from_raf: bool,
    /// The width and height of a JPEG that another app may have cropped since the camera stored it.
    /// The RAF's focus point then counts only when they're the whole photo's. Only a JPEG with a focus
    /// point, or with no shot details of its own, has them read.
    pub changed_size: Option<(u32, u32)>,
    /// The frame's place in its burst or bracket, as the camera took it. None for a single shot.
    pub frame: Option<Frame>,
}

/// A frame of a burst or bracket, as a Fujifilm camera numbers it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    /// Its number in the burst, from 1 on.
    pub number: u32,
    /// How many photos the camera had taken by then. It starts over after `IMAGE_COUNT_MAX`.
    pub image_count: Option<u32>,
}

/// The highest `Frame::image_count`. Some cameras set the bit above it, which exiftool leaves out too.
const IMAGE_COUNT_MAX: u32 = 0x7fff;

impl Frame {
    /// How many photos the camera took after `before`, up to this one. None when it doesn't write its
    /// count.
    pub(crate) fn taken_since(self, before: Frame) -> Option<u32> {
        let (count, before) = (self.image_count?, before.image_count?);
        Some(count.wrapping_sub(before) & IMAGE_COUNT_MAX)
    }
}

/// The photo's shot details, from the EXIF of its JPEG. A photo with only a RAF, or whose JPEG gives
/// none but the camera, uses the EXIF in the RAF's built-in preview. So does the focus point of a
/// JPEG that another app may have turned or cropped. A photo with no EXIF gives no details. When a file can't be
/// read and no other gives any, it's an error.
pub fn shot_details(photo: &Photo) -> io::Result<ShotDetails> {
    photo.images().for_each(crate::links::wait_for_drive);
    details_with(photo, |_, read| read())
}

/// The photo's shot details, asking `get` for those of one file at a time. `get` is given the file
/// and what reads them from it, for a cache to put its own in between.
pub(crate) fn details_with(
    photo: &Photo,
    mut get: impl FnMut(&Path, &dyn Fn() -> io::Result<ShotDetails>) -> io::Result<ShotDetails>,
) -> io::Result<ShotDetails> {
    type Read = fn(&Path) -> io::Result<ShotDetails>;
    let files = [
        (photo.jpg(), jpeg_details as Read),
        (photo.raf(), raf_details),
    ];
    let mut none = Ok(ShotDetails::default());
    let mut camera = None;
    let mut changed_size = None;
    for (file, read_file) in files {
        let Some(file) = file else { continue };
        let read = || read_file(file);
        let mut details = match get(file, &read) {
            Ok(details) => details,
            Err(e) => {
                none = none.and(Err(e));
                continue;
            }
        };
        // An app that saves a JPEG again can keep the camera's name and drop the rest.
        let named = details.camera.take();
        // The JPEG's, which also counts for the point that the photo takes from its RAF.
        changed_size = changed_size.or(details.changed_size.take());
        if details != ShotDetails::default() {
            // A cropped JPEG shows only a part of the photo that the RAF's point counts on.
            let cropped = changed_size
                .is_some_and(|size| !photo.raf().is_some_and(|raf| is_whole(raf, size)));
            if cropped {
                details.focus = None;
            } else if details.focus_from_raf
                && let Some(raf) = photo.raf()
            {
                // Without it the photo has no focus point, and the rest of the details still show.
                let from_raf = get(raf, &|| raf_details(raf));
                details.focus = from_raf.ok().and_then(|raf| raf.focus);
            }
            details.camera = named.or(camera);
            return Ok(details);
        }
        camera = camera.or(named);
    }
    if camera.is_some() {
        return Ok(ShotDetails {
            camera,
            ..ShotDetails::default()
        });
    }
    none
}

/// Whether a JPEG of this size can show the whole photo: it's the size that the RAF's raw develops
/// to, either way round. A RAF that doesn't give its size can't tell.
fn is_whole(raf: &Path, (width, height): (u32, u32)) -> bool {
    let raw = raf_raw_size(raf).ok().flatten();
    raw.is_some_and(|raw| raw == (width, height) || raw == (height, width))
}

/// The shot details in the EXIF of a RAF's built-in preview.
fn raf_details(raf: &Path) -> io::Result<ShotDetails> {
    let exif = raf_exif(raf)?;
    Ok((exif.as_ref().map(ShotDetails::from_exif)).unwrap_or_default())
}

/// The shot details in a JPEG's EXIF, with no focus point when its pixels may have been changed.
fn jpeg_details(jpg: &Path) -> io::Result<ShotDetails> {
    let exif = jpeg_exif(jpg)?;
    let mut details = (exif.as_ref().map(ShotDetails::from_exif)).unwrap_or_default();
    // A turn can swap the EXIF's sizes and leave the point outside them, so any point counts here.
    let point = exif
        .as_ref()
        .is_some_and(|exif| focus_pixel(exif).is_some());
    // With no details of its own, the photo takes the RAF's, focus point and all.
    let bare = ShotDetails {
        camera: None,
        ..details.clone()
    } == ShotDetails::default();
    if !(point || bare) {
        return Ok(details);
    }
    let header = match jpeg_header(jpg) {
        // A file too damaged to have a header keeps what it has.
        Err(_) if !point => return Ok(details),
        header => header?,
    };
    // A camera's JPEG always has EXIF.
    let changed = exif
        .as_ref()
        .is_none_or(|exif| may_be_cropped(exif, &header));
    details.changed_size = changed.then(|| header.size.unwrap_or_default());
    if point && (changed || exif.is_some_and(|exif| !as_the_camera_stored(&exif, header.size))) {
        details.focus = None;
        details.focus_from_raf = true;
    }
    Ok(details)
}

/// Whether another app may have cropped the JPEG. It coded the picture data again, or it saved the
/// file without the camera's small preview and put its own name in the EXIF. A Fujifilm camera
/// writes a name there that starts with "Digital Camera".
fn may_be_cropped(exif: &Exif, header: &JpegHeader) -> bool {
    let editor = || {
        let name = text(exif, Tag::Software);
        name.is_some_and(|name| !name.starts_with("Digital Camera "))
    };
    header.coded_again || header.saved_again && editor()
}

/// Whether a JPEG's pixels are still laid out as the camera stored them, by its orientations and its
/// `size`. An editor that turns them upright leaves no orientation or writes 1. The JPEG is then stored
/// tall or square, or its thumbnail still asks for a turn. A camera that stores such a JPEG gives it a
/// thumbnail that's wider than tall and asks for no turn.
fn as_the_camera_stored(exif: &Exif, size: Option<(u32, u32)>) -> bool {
    let turn = |directory| orientation_in(exif, directory);
    if !matches!(turn(In::PRIMARY), None | Some(1)) {
        return true;
    }
    // A thumbnail padded to the camera's shape is wide too, so one that the EXIF calls tall needs
    // the JPEG's own size.
    let side = |tag| exif.get_field(tag, In::PRIMARY)?.value.get_uint(0);
    let called_tall = side(Tag::PixelYDimension) > side(Tag::PixelXDimension);
    match turn(In::THUMBNAIL) {
        Some(1) if !called_tall && has_wide_thumbnail(exif) => return true,
        Some(1) | None => {}
        Some(_) => return false,
    }
    !size.is_some_and(|(width, height)| height >= width)
}

/// Whether the small JPEG inside an EXIF block is wider than tall.
fn has_wide_thumbnail(exif: &Exif) -> bool {
    let number = |tag| {
        let value = exif.get_field(tag, In::THUMBNAIL)?.value.get_uint(0)?;
        usize::try_from(value).ok()
    };
    let thumbnail = || {
        let at = number(Tag::JPEGInterchangeFormat)?;
        let end = at.checked_add(number(Tag::JPEGInterchangeFormatLength)?)?;
        header_of(exif.buf().get(at..end)?).ok()?.size
    };
    thumbnail().is_some_and(|(width, height)| width > height)
}

impl ShotDetails {
    fn from_exif(exif: &Exif) -> ShotDetails {
        ShotDetails {
            shutter: ratio(exif, Tag::ExposureTime),
            aperture: ratio(exif, Tag::FNumber),
            iso: iso(exif),
            focal_length: ratio(exif, Tag::FocalLength),
            lens: text(exif, Tag::LensModel),
            camera: camera(exif),
            film_simulation: maker_notes(exif).and_then(film_simulation).map(Into::into),
            recipe: maker_notes(exif).and_then(RecipeSettings::from_notes),
            taken: camera_time(exif),
            focus: focus(exif),
            focus_from_raf: false,
            changed_size: None,
            frame: maker_notes(exif).and_then(frame),
        }
    }

    /// The shutter speed with its unit, such as "1/250 s" or "2.5 s".
    pub fn shutter_text(&self, unit: ShutterUnit) -> Option<String> {
        self.shutter.map(|seconds| unit.write(seconds))
    }

    /// The aperture, such as "f/2.8" or "f/2".
    pub fn aperture_text(&self) -> Option<String> {
        self.aperture.map(|f| match f {
            ..1.0 => format!("f/{f:.2}"),
            _ => format!("f/{}", one_decimal(f)),
        })
    }

    /// The ISO, such as "ISO 400".
    pub fn iso_text(&self) -> Option<String> {
        self.iso.map(|iso| format!("ISO {iso}"))
    }

    /// The focal length, such as "23 mm" or "18.5 mm".
    pub fn focal_length_text(&self) -> Option<String> {
        self.focal_length
            .map(|mm| format!("{} mm", one_decimal(mm)))
    }

    /// When the photo was taken, such as "2026-12-20 13:25".
    pub fn taken_text(&self) -> Option<String> {
        self.taken
            .map(|at| at.strftime("%Y-%m-%d %H:%M").to_string())
    }
}

impl ShutterUnit {
    /// The shutter speed `seconds` with this unit.
    pub fn write(self, seconds: f64) -> String {
        // From about 1/4 up, a camera shows it as a decimal, as exiftool does.
        let is_fraction = seconds < 0.25001;
        let number = if is_fraction {
            format!("1/{:.0}", 1.0 / seconds)
        } else {
            one_decimal(seconds)
        };
        let unit = match self {
            ShutterUnit::S => " s",
            ShutterUnit::Sec => " sec",
            ShutterUnit::Quote if is_fraction => "",
            ShutterUnit::Quote => "\"",
        };
        number + unit
    }
}

/// The camera's maker and model. Many makers start the model with their own name, which then isn't
/// said twice.
fn camera(exif: &Exif) -> Option<String> {
    let (make, model) = (text(exif, Tag::Make), text(exif, Tag::Model));
    let (Some(make), Some(model)) = (&make, &model) else {
        return model.or(make);
    };
    let first_word = |name: &str| name.split_whitespace().next().map(str::to_lowercase);
    if first_word(make) == first_word(model) {
        return Some(model.clone());
    }
    Some(format!("{make} {model}"))
}

/// The number to one decimal place, or to none when that's a 0.
fn one_decimal(n: f64) -> String {
    let text = format!("{n:.1}");
    text.strip_suffix(".0").unwrap_or(&text).to_owned()
}

/// The fraction in an EXIF field. None for one that isn't above 0, which a camera writes for what
/// it doesn't know, such as the aperture of a lens with no electronics.
fn ratio(exif: &Exif, tag: Tag) -> Option<f64> {
    let Value::Rational(ratios) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    Some(ratios.first()?.to_f64()).filter(|n| n.is_finite() && *n > 0.0)
}

fn iso(exif: &Exif) -> Option<u32> {
    let get = |tag| {
        let iso = exif.get_field(tag, In::PRIMARY)?.value.get_uint(0)?;
        (iso > 0).then_some(iso)
    };
    match get(Tag::PhotographicSensitivity)? {
        // The most this field holds. A higher ISO is in one of the others.
        65535 => get(Tag::StandardOutputSensitivity)
            .or(get(Tag::RecommendedExposureIndex))
            .or(get(Tag::ISOSpeed)),
        iso => Some(iso),
    }
}

/// The pixel that the maker notes say the camera focused on.
fn focus_pixel(exif: &Exif) -> Option<[u16; 2]> {
    // The corner pixel is taken for a point the camera doesn't know, as a 0 is for other details.
    pair(maker_notes(exif)?, FOCUS_PIXEL).filter(|&point| point != [0, 0])
}

/// Where the camera focused. The maker notes give a pixel of the image as it's stored, before it's
/// turned upright. The image is the RAF's preview or the camera JPEG, whichever the EXIF is from,
/// and the EXIF gives its size.
fn focus(exif: &Exif) -> Option<[f64; 2]> {
    let [x, y] = focus_pixel(exif)?;
    let side = |tag| exif.get_field(tag, In::PRIMARY)?.value.get_uint(0);
    let (width, height) = (side(Tag::PixelXDimension)?, side(Tag::PixelYDimension)?);
    if u32::from(x) >= width || u32::from(y) >= height {
        return None;
    }
    // The middle of the pixel.
    let part = |at: u16, side: u32| (f64::from(at) + 0.5) / f64::from(side);
    Some([part(x, width), part(y, height)])
}

/// The frame of a burst or bracket that Fujifilm maker notes are from. None when they're from a single
/// shot, which has a 0.
fn frame(note: &[u8]) -> Option<Frame> {
    let sequence = number(note, SEQUENCE_NUMBER).filter(|n| *n > 0)?;
    Some(Frame {
        number: sequence,
        image_count: number(note, IMAGE_COUNT).map(|count| count & IMAGE_COUNT_MAX),
    })
}

/// The color film simulations, by their numbers in the maker notes. The names are those the camera
/// shows, and the numbers are from exiftool's tables.
const FILMS: [(u32, &str); 12] = [
    (0x000, "Provia"),
    (0x120, "Astia"),
    (0x200, "Velvia"),
    (0x400, "Velvia"),
    (0x500, "Pro Neg. Std"),
    (0x501, "Pro Neg. Hi"),
    (0x600, "Classic Chrome"),
    (0x700, "Eterna"),
    (0x800, "Classic Neg."),
    (0x900, "Eterna Bleach Bypass"),
    (0xa00, "Nostalgic Neg."),
    (0xb00, "Reala Ace"),
];

/// The black and white film simulations, by the numbers that the color setting has for them.
const BLACK_AND_WHITE_FILMS: [(i64, &str); 9] = [
    (0x300, "Monochrome"),
    (0x301, "Monochrome+R"),
    (0x302, "Monochrome+Ye"),
    (0x303, "Monochrome+G"),
    (0x310, "Sepia"),
    (0x500, "Acros"),
    (0x501, "Acros+R"),
    (0x502, "Acros+Ye"),
    (0x503, "Acros+G"),
];

/// The film simulation in Fujifilm maker notes, by the name the camera shows.
pub(crate) fn film_simulation(note: &[u8]) -> Option<&'static str> {
    let saturation = number(note, SATURATION);
    if let Some(film) = saturation.and_then(|n| black_and_white(n.into())) {
        return Some(film);
    }
    let film = number(note, FILM_MODE)?;
    Some(FILMS.iter().find(|(number, _)| *number == film)?.1)
}

/// The black and white film simulation that the color setting stands for, or None when it's a color
/// setting.
pub(crate) fn black_and_white(saturation: i64) -> Option<&'static str> {
    let mut films = BLACK_AND_WHITE_FILMS.iter();
    Some(films.find(|(number, _)| *number == saturation)?.1)
}

/// Whether the camera tones photos with `film`. Its manual says that it does so with Acros and
/// Monochrome, so not with Sepia.
pub(crate) fn is_toned(film: &str) -> bool {
    film != "Sepia" && BLACK_AND_WHITE_FILMS.iter().any(|(_, name)| *name == film)
}

/// The names that `film_simulation` can give, each once.
pub(crate) fn film_names() -> Vec<&'static str> {
    let color = FILMS.iter().map(|(_, name)| *name);
    let mut names: Vec<_> = color
        .chain(BLACK_AND_WHITE_FILMS.iter().map(|(_, name)| *name))
        .collect();
    // Velvia has two numbers, one after the other.
    names.dedup();
    names
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::maker_notes::tests::{maker_notes as notes, maker_notes_of};
    use crate::preview::tests::{
        camera_jpeg, jpeg_with, jpeg_with_maker_notes, jpeg_with_thumbnail, photo, raf_claiming,
        raf_with, solid_jpeg,
    };
    use cerno_test_files::with_restart_interval;
    use exif::Rational;

    pub(crate) fn rational(num: u32, denom: u32) -> Value {
        Value::Rational(vec![Rational { num, denom }])
    }

    pub(crate) fn ascii(text: &str) -> Value {
        Value::Ascii(vec![text.into()])
    }

    /// A JPEG with every shot detail, taken at this shutter speed.
    pub(crate) fn detailed_jpeg(shutter: (u32, u32)) -> Vec<u8> {
        with_restart_interval(&jpeg_with(
            &solid_jpeg(64, 48, [200, 0, 0]),
            &[
                (Tag::ExposureTime, rational(shutter.0, shutter.1)),
                (Tag::FNumber, rational(28, 10)),
                (Tag::PhotographicSensitivity, Value::Short(vec![400])),
                (Tag::DateTimeOriginal, ascii("2026:12:20 13:25:48")),
                (Tag::FocalLength, rational(185, 10)),
                (
                    Tag::MakerNote,
                    Value::Undefined(
                        maker_notes_of(&[
                            (FOCUS_PIXEL, &[1899, 1778]),
                            (SEQUENCE_NUMBER, &[3]),
                            (IMAGE_COUNT, &[1217]),
                            (FILM_MODE, &[0x600]),
                        ]),
                        0,
                    ),
                ),
                (Tag::PixelXDimension, Value::Long(vec![4416])),
                (Tag::PixelYDimension, Value::Long(vec![2944])),
                (Tag::LensModel, ascii("XF18-55mmF2.8-4 R LM OIS ")),
                (Tag::Make, ascii("FUJIFILM")),
                (Tag::Model, ascii("X-T5")),
            ],
        ))
    }

    fn texts(details: &ShotDetails) -> [Option<String>; 8] {
        [
            details.shutter_text(ShutterUnit::S),
            details.aperture_text(),
            details.iso_text(),
            details.focal_length_text(),
            details.lens.clone(),
            details.camera.clone(),
            details.film_simulation.clone(),
            details.taken_text(),
        ]
    }

    #[test]
    fn a_jpeg_gives_its_details() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let expected = [
            "1/250 s",
            "f/2.8",
            "ISO 400",
            "18.5 mm",
            "XF18-55mmF2.8-4 R LM OIS",
            "FUJIFILM X-T5",
            "Classic Chrome",
            "2026-12-20 13:25",
        ];
        assert_eq!(
            texts(&shot_details(&p).unwrap()),
            expected.map(|text| Some(text.to_string()))
        );
    }

    #[test]
    fn the_jpeg_counts_before_the_raf_unless_it_has_no_exif() {
        let shutter = |jpeg: Vec<u8>| {
            let tmp = tempfile::tempdir().unwrap();
            let raf = raf_with(&detailed_jpeg((1, 60)));
            let p = photo(tmp.path(), &[("a.jpg", jpeg), ("a.raf", raf)]);
            (shot_details(&p).unwrap().shutter_text(ShutterUnit::S)).unwrap()
        };
        assert_eq!(shutter(detailed_jpeg((1, 250))), "1/250 s");
        assert_eq!(shutter(solid_jpeg(64, 48, [0; 3])), "1/60 s");
        assert_eq!(shutter(Vec::new()), "1/60 s");
    }

    #[test]
    fn a_jpeg_that_only_names_its_camera_leaves_the_rest_to_the_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let named = jpeg_with(
            &solid_jpeg(64, 48, [0; 3]),
            &[(Tag::Model, ascii("X100VI"))],
        );
        let raf = raf_with(&detailed_jpeg((1, 60)));
        let p = photo(tmp.path(), &[("a.jpg", named), ("a.raf", raf)]);
        let details = shot_details(&p).unwrap();
        assert_eq!(details.shutter_text(ShutterUnit::S).unwrap(), "1/60 s");
        assert_eq!(details.camera.as_deref(), Some("FUJIFILM X-T5"));
        std::fs::remove_file(p.raf().unwrap()).unwrap();
        let camera = ShotDetails {
            camera: Some("X100VI".into()),
            ..ShotDetails::default()
        };
        assert_eq!(shot_details(&p).unwrap(), camera);
    }

    #[test]
    fn a_raf_on_its_own_uses_its_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.raf", raf_with(&detailed_jpeg((1, 60))))]);
        let details = shot_details(&p).unwrap();
        assert_eq!(details.shutter_text(ShutterUnit::S).unwrap(), "1/60 s");
    }

    #[test]
    fn a_photo_with_no_exif_gives_no_details() {
        for file in [
            solid_jpeg(64, 48, [0; 3]),
            b"not a jpeg".to_vec(),
            Vec::new(),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            for name in ["a.jpg", "a.raf"] {
                let p = photo(tmp.path(), &[(name, file.clone())]);
                assert_eq!(shot_details(&p).unwrap(), ShotDetails::default());
            }
        }
    }

    #[test]
    fn a_photo_whose_file_is_gone_is_an_error_unless_its_raf_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let raf = raf_with(&detailed_jpeg((1, 60)));
        let p = photo(
            tmp.path(),
            &[("a.jpg", detailed_jpeg((1, 60))), ("a.raf", raf)],
        );
        std::fs::remove_file(p.jpg().unwrap()).unwrap();
        assert!(shot_details(&p).unwrap().iso.is_some());
        std::fs::write(p.raf().unwrap(), b"no exif").unwrap();
        assert!(shot_details(&p).is_err());
        std::fs::remove_file(p.raf().unwrap()).unwrap();
        assert!(shot_details(&p).is_err());
    }

    #[test]
    fn a_detail_the_camera_doesnt_know_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = jpeg_with(
            &solid_jpeg(64, 48, [0; 3]),
            &[
                (Tag::ExposureTime, rational(1, 0)),
                (Tag::FNumber, rational(0, 1)),
                (Tag::PhotographicSensitivity, Value::Short(vec![0])),
                (Tag::DateTimeOriginal, ascii("0000:00:00 00:00:00")),
                (Tag::FocalLength, rational(0, 0)),
                (Tag::LensModel, ascii("  ")),
            ],
        );
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(shot_details(&p).unwrap(), ShotDetails::default());
    }

    #[test]
    fn an_iso_too_high_for_its_field_comes_from_another() {
        let iso = |extra: &[(Tag, Value)]| {
            let tmp = tempfile::tempdir().unwrap();
            let mut fields = vec![(Tag::PhotographicSensitivity, Value::Short(vec![65535]))];
            fields.extend_from_slice(extra);
            let jpeg = jpeg_with(&solid_jpeg(64, 48, [0; 3]), &fields);
            let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
            shot_details(&p).unwrap().iso
        };
        let high = Value::Long(vec![102_400]);
        let speed = (Tag::RecommendedExposureIndex, high);
        assert_eq!(iso(&[speed]), Some(102_400));
        assert_eq!(iso(&[]), None);
    }

    #[test]
    fn numbers_read_as_a_camera_shows_them() {
        for (seconds, expected) in [
            (1.0 / 32000.0, ["1/32000 s", "1/32000 sec", "1/32000"]),
            (10.0 / 1700.0, ["1/170 s", "1/170 sec", "1/170"]),
            (0.25, ["1/4 s", "1/4 sec", "1/4"]),
            (0.3, ["0.3 s", "0.3 sec", "0.3\""]),
            (2.5, ["2.5 s", "2.5 sec", "2.5\""]),
            (30.0, ["30 s", "30 sec", "30\""]),
        ] {
            assert_eq!(ShutterUnit::ALL.map(|unit| unit.write(seconds)), expected);
        }
        let aperture = |f| {
            let details = ShotDetails {
                aperture: Some(f),
                ..Default::default()
            };
            details.aperture_text().unwrap()
        };
        assert_eq!(aperture(0.95), "f/0.95");
        assert_eq!(aperture(2.0), "f/2");
        assert_eq!(aperture(3.6), "f/3.6");
        assert_eq!(aperture(16.0), "f/16");
    }

    #[test]
    fn the_camera_says_its_maker_once() {
        for (make, model, camera) in [
            (Some("FUJIFILM"), Some("X100VI"), Some("FUJIFILM X100VI")),
            (Some("Canon"), Some("Canon EOS R5"), Some("Canon EOS R5")),
            (
                Some("NIKON CORPORATION"),
                Some("NIKON Z 6"),
                Some("NIKON Z 6"),
            ),
            (Some("SONY"), Some(" "), Some("SONY")),
            (None, Some("X100VI"), Some("X100VI")),
            (None, None, None),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let names = [(Tag::Make, make), (Tag::Model, model)].into_iter();
            // An EXIF block can't be empty.
            let fields: Vec<_> = (names.filter_map(|(tag, name)| Some((tag, ascii(name?)))))
                .chain([(Tag::Orientation, Value::Short(vec![1]))])
                .collect();
            let jpeg = jpeg_with(&solid_jpeg(64, 48, [0; 3]), &fields);
            let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
            assert_eq!(shot_details(&p).unwrap().camera.as_deref(), camera);
        }
    }

    /// The focus point of a JPEG whose EXIF gives this pixel, and says the image is 400 × 300.
    fn focus_of(pixel: &[u16]) -> Option<[f64; 2]> {
        let tmp = tempfile::tempdir().unwrap();
        let notes = maker_notes_of(&[(FOCUS_PIXEL, pixel)]);
        let fields = [
            (Tag::PixelXDimension, Value::Short(vec![400])),
            (Tag::PixelYDimension, Value::Short(vec![300])),
            (Tag::MakerNote, Value::Undefined(notes, 0)),
        ];
        let jpeg = with_restart_interval(&jpeg_with(&solid_jpeg(64, 48, [0; 3]), &fields));
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        shot_details(&p).unwrap().focus
    }

    #[test]
    fn the_focus_point_is_a_part_of_the_photo_unless_it_isnt_on_it() {
        let middle = [99.5 / 400.0, 209.5 / 300.0];
        assert_eq!(focus_of(&[99, 209]), Some(middle));
        assert!(focus_of(&[399, 299]).is_some());
        for pixel in [&[400, 10][..], &[10, 300], &[0, 0], &[10]] {
            assert_eq!(focus_of(pixel), None, "{pixel:?}");
        }
        let tmp = tempfile::tempdir().unwrap();
        let notes = maker_notes_of(&[(FOCUS_PIXEL, &[10, 10])]);
        let jpeg =
            with_restart_interval(&jpeg_with_maker_notes(&solid_jpeg(64, 48, [0; 3]), notes));
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        assert_eq!(shot_details(&p).unwrap().focus, None, "no size to go by");
    }

    /// A JPEG that's `stored` in size, focused on the camera's pixel (99, 149). Its EXIF gives the
    /// size `said`, and maybe an orientation and a thumbnail: its orientation and its size.
    fn focused_jpeg(
        stored: (usize, usize),
        said: (u16, u16),
        orientation: Option<u16>,
        thumbnail: Option<(u16, (usize, usize))>,
    ) -> Vec<u8> {
        jpeg_focused_at([99, 149], stored, said, orientation, thumbnail)
    }

    /// `focused_jpeg` with its point at `pixel`.
    pub(crate) fn jpeg_focused_at(
        pixel: [u16; 2],
        stored: (usize, usize),
        said: (u16, u16),
        orientation: Option<u16>,
        thumbnail: Option<(u16, (usize, usize))>,
    ) -> Vec<u8> {
        let notes = maker_notes_of(&[(FOCUS_PIXEL, &pixel)]);
        let mut fields = vec![
            (Tag::ExposureTime, rational(1, 250)),
            (Tag::PixelXDimension, Value::Short(vec![said.0])),
            (Tag::PixelYDimension, Value::Short(vec![said.1])),
            (Tag::MakerNote, Value::Undefined(notes, 0)),
        ];
        fields.extend(orientation.map(|o| (Tag::Orientation, Value::Short(vec![o]))));
        let small = thumbnail.map(|(o, (w, h))| (o, solid_jpeg(w, h, [0; 3])));
        let small = small.as_ref().map(|(o, jpeg)| (*o, jpeg.as_slice()));
        jpeg_with_thumbnail(&solid_jpeg(stored.0, stored.1, [0; 3]), &fields, small)
    }

    /// Where the camera focused, on the picture as it stored it, 400 × 300.
    pub(crate) const FOCUSED: [f64; 2] = [99.5 / 400.0, 149.5 / 300.0];

    /// The portrait that orientation 8 turns upright, after an editor turned its pixels. The
    /// editors differ in the size that the EXIF then gives and in what they do to the thumbnail.
    pub(crate) fn turned_upright() -> [(&'static str, Vec<u8>); 6] {
        let (tall, wide) = ((60, 80), (80, 60));
        let (swapped, kept) = ((300, 400), (400, 300));
        [
            (
                "jpegtran",
                focused_jpeg(tall, swapped, Some(1), Some((8, wide))),
            ),
            ("magick", focused_jpeg(tall, kept, Some(1), Some((8, wide)))),
            (
                "exiftran",
                focused_jpeg(tall, swapped, Some(1), Some((1, tall))),
            ),
            ("pillow", focused_jpeg(tall, kept, None, None)),
            // A new thumbnail, padded out to the camera's shape.
            (
                "padded",
                focused_jpeg(tall, swapped, Some(1), Some((1, wide))),
            ),
            // The EXIF's old sizes beside a thumbnail that isn't wider than tall.
            (
                "square thumbnail",
                focused_jpeg(tall, kept, Some(1), Some((1, (80, 80)))),
            ),
        ]
    }

    /// The RAF of that portrait, focused on the same point. Its raw develops to the size of the
    /// picture the camera stored, 80 × 60.
    pub(crate) fn focused_raf() -> Vec<u8> {
        raf_claiming(&focused_jpeg((80, 60), (400, 300), Some(8), None), 80, 60)
    }

    /// The camera's focus point counts on the picture as it stored it, which the RAF keeps (#593).
    #[test]
    fn a_pair_whose_jpeg_was_turned_upright_takes_its_focus_point_from_the_raf() {
        for (editor, jpg) in turned_upright() {
            // An editor that keeps the restart markers shows the turn by the picture's layout alone.
            for jpg in [with_restart_interval(&jpg), jpg] {
                let tmp = tempfile::tempdir().unwrap();
                let p = photo(tmp.path(), &[("a.raf", focused_raf()), ("a.jpg", jpg)]);
                let details = shot_details(&p).unwrap();
                assert_eq!(details.focus, Some(FOCUSED), "{editor}");
            }
        }
    }

    /// A quarter turn that swaps the EXIF's sizes can leave the camera's point outside them.
    #[test]
    fn a_point_outside_a_turned_jpegs_sizes_still_comes_from_the_raf() {
        let point = [349, 149];
        let jpg = jpeg_focused_at(point, (60, 80), (300, 400), Some(1), Some((8, (80, 60))));
        let raf = jpeg_focused_at(point, (80, 60), (400, 300), Some(8), None);
        let raf = raf_claiming(&raf, 80, 60);
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.raf", raf), ("a.jpg", jpg)]);
        let focus = shot_details(&p).unwrap().focus;
        assert_eq!(focus, Some([349.5 / 400.0, 149.5 / 300.0]));
    }

    #[test]
    fn a_turned_jpeg_without_a_raf_has_no_focus_point() {
        for (editor, jpg) in turned_upright() {
            for jpg in [with_restart_interval(&jpg), jpg] {
                let tmp = tempfile::tempdir().unwrap();
                let p = photo(tmp.path(), &[("a.jpg", jpg)]);
                assert_eq!(shot_details(&p).unwrap().focus, None, "{editor}");
            }
        }
        // As the camera stores it, wide or tall, and with no orientation and wide.
        for (name, jpg) in [
            (
                "wide",
                focused_jpeg((80, 60), (400, 300), Some(1), Some((1, (80, 60)))),
            ),
            (
                "portrait",
                focused_jpeg((80, 60), (400, 300), Some(8), Some((8, (80, 60)))),
            ),
            (
                "tall",
                focused_jpeg((60, 80), (400, 300), Some(1), Some((1, (80, 60)))),
            ),
            (
                "no orientation",
                focused_jpeg((80, 60), (400, 300), None, None),
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let p = photo(tmp.path(), &[("a.jpg", with_restart_interval(&jpg))]);
            assert_eq!(shot_details(&p).unwrap().focus, Some(FOCUSED), "{name}");
        }
        // The camera's own square format, with a thumbnail padded to 4:3.
        let square = focused_jpeg((60, 60), (300, 300), Some(1), Some((1, (80, 60))));
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", with_restart_interval(&square))]);
        let focus = shot_details(&p).unwrap().focus;
        assert_eq!(focus, Some([99.5 / 300.0, 149.5 / 300.0]));
    }

    /// An app that crops a JPEG leaves the camera's point where it counted it, on the whole photo
    /// (#599). The crop may keep the camera's shape, and an app may rewrite the EXIF's sizes.
    #[test]
    fn a_cropped_jpeg_has_no_focus_point() {
        let cropped = focused_jpeg((320, 240), (320, 240), Some(1), None);
        let raf = focused_jpeg((400, 300), (400, 300), Some(1), None);
        for (name, raf) in [
            ("alone", None),
            ("a whole RAF", Some(raf_claiming(&raf, 400, 300))),
            // Without the raw's size, nothing says that the JPEG is the whole photo.
            ("a RAF that gives no size", Some(raf_with(&raf))),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let mut files = vec![("a.jpg", cropped.clone())];
            files.extend(raf.map(|raf| ("a.raf", raf)));
            let details = shot_details(&photo(tmp.path(), &files)).unwrap();
            assert_eq!(details.focus, None, "{name}");
            assert_eq!(details.shutter, Some(0.004), "{name}");
        }
    }

    /// A pair's JPEG that another app saved again at the camera's size still fits the RAF's point,
    /// whichever way round it's stored.
    #[test]
    fn a_whole_jpeg_that_was_coded_again_takes_its_focus_point_from_the_raf() {
        let raf = focused_jpeg((400, 300), (400, 300), Some(1), None);
        for size in [(400, 300), (300, 400)] {
            let tmp = tempfile::tempdir().unwrap();
            let jpg = jpeg_focused_at([9, 9], size, (400, 300), Some(6), None);
            let files = [("a.jpg", jpg), ("a.raf", raf_claiming(&raf, 400, 300))];
            let details = shot_details(&photo(tmp.path(), &files)).unwrap();
            assert_eq!(details.focus, Some(FOCUSED), "{size:?}");
        }
    }

    /// jpegtran drops the EXIF of a JPEG it crops unless asked to keep it, so the photo takes the RAF's
    /// details.
    #[test]
    fn a_cropped_jpeg_without_its_exif_takes_no_focus_point_from_the_raf() {
        let raf = focused_jpeg((400, 300), (400, 300), Some(1), None);
        let named = jpeg_with(
            &solid_jpeg(320, 240, [0; 3]),
            &[(Tag::Make, ascii("FUJIFILM")), (Tag::Model, ascii("X-T5"))],
        );
        for (name, jpg, focus) in [
            ("stripped", solid_jpeg(320, 240, [0; 3]), None),
            ("only a camera's name", named, None),
            ("whole", solid_jpeg(400, 300, [0; 3]), Some(FOCUSED)),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let files = [("a.jpg", jpg), ("a.raf", raf_claiming(&raf, 400, 300))];
            let details = shot_details(&photo(tmp.path(), &files)).unwrap();
            assert_eq!(details.focus, focus, "{name}");
            assert_eq!(details.shutter, Some(0.004), "{name}");
        }
    }

    /// An editor such as Photoshop keeps the restart markers, and may keep the maker notes. It saves the
    /// file without the camera's small preview and puts its own name in the EXIF. A camera without that
    /// preview writes its own. An app that only writes its name in the EXIF keeps the preview.
    #[test]
    fn a_jpeg_that_an_editor_saved_again_has_no_focus_point_of_its_own() {
        let raf = focused_jpeg((400, 300), (400, 300), Some(1), None);
        let saved = |software: &str, (width, height): (u16, u16)| {
            let notes = maker_notes_of(&[(FOCUS_PIXEL, &[99, 149])]);
            with_restart_interval(&jpeg_with(
                &solid_jpeg(width.into(), height.into(), [0; 3]),
                &[
                    (Tag::ExposureTime, rational(1, 250)),
                    (Tag::Software, ascii(software)),
                    (Tag::PixelXDimension, Value::Short(vec![width])),
                    (Tag::PixelYDimension, Value::Short(vec![height])),
                    (Tag::MakerNote, Value::Undefined(notes, 0)),
                ],
            ))
        };
        let camera = "Digital Camera X-E2 Ver2.00";
        let editor = "Adobe Photoshop CC 2017 (Windows)";
        let preview = solid_jpeg(160, 120, [0; 3]);
        let tagged = camera_jpeg(&saved(editor, (400, 300)), None, Some(&preview), 1000);
        for (name, jpg, with_raf, focus) in [
            (
                "the camera's",
                saved(camera, (400, 300)),
                false,
                Some(FOCUSED),
            ),
            ("only tagged", tagged, false, Some(FOCUSED)),
            ("cropped", saved(editor, (320, 240)), false, None),
            ("cropped, in a pair", saved(editor, (320, 240)), true, None),
            ("alone", saved(editor, (400, 300)), false, None),
            (
                "whole, in a pair",
                saved(editor, (400, 300)),
                true,
                Some(FOCUSED),
            ),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let mut files = vec![("a.jpg", jpg)];
            if with_raf {
                files.push(("a.raf", raf_claiming(&raf, 400, 300)));
            }
            let details = shot_details(&photo(tmp.path(), &files)).unwrap();
            assert_eq!(details.focus, focus, "{name}");
        }
    }

    #[test]
    fn only_a_frame_of_a_burst_or_bracket_has_a_number() {
        let frame = |tags: &[(u16, u16)]| {
            let tmp = tempfile::tempdir().unwrap();
            let jpeg = jpeg_with_maker_notes(&solid_jpeg(64, 48, [0; 3]), notes(tags));
            let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
            shot_details(&p).unwrap().frame
        };
        let second = |image_count| {
            let number = 2;
            Some(Frame {
                number,
                image_count,
            })
        };
        assert_eq!(frame(&[(SEQUENCE_NUMBER, 2)]), second(None));
        for count in [1217, 0x8000 | 1217] {
            let tags = [(SEQUENCE_NUMBER, 2), (IMAGE_COUNT, count)];
            assert_eq!(frame(&tags), second(Some(1217)));
        }
        assert_eq!(frame(&[(SEQUENCE_NUMBER, 0), (IMAGE_COUNT, 1217)]), None);
        assert_eq!(frame(&[(FILM_MODE, 0)]), None);
    }

    #[test]
    fn a_black_and_white_film_simulation_is_kept_with_the_colour_setting() {
        assert_eq!(film_simulation(&notes(&[(FILM_MODE, 0)])), Some("Provia"));
        // A colour of +4.
        let colour = notes(&[(SATURATION, 0xe0), (FILM_MODE, 0x800)]);
        assert_eq!(film_simulation(&colour), Some("Classic Neg."));
        let acros = notes(&[(SATURATION, 0x501)]);
        assert_eq!(film_simulation(&acros), Some("Acros+R"));
        assert_eq!(film_simulation(&notes(&[(FILM_MODE, 0xfff0)])), None);
        assert_eq!(film_simulation(b"another camera's notes"), None);
    }

    /// The photos of the owner's sample files.
    pub(crate) fn samples() -> Vec<Photo> {
        let folder = cerno_test_files::sample_folder();
        let photos = crate::scan_folder(&folder).unwrap();
        // A folder with no photos would let a test that loops over them pass without a check.
        assert!(!photos.is_empty(), "no photos in {}", folder.display());
        photos
    }

    /// Compares the details with exiftool's, on the sample files. Run with `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn the_sample_files_match_exiftool() {
        let photos = samples();
        assert!(!photos.is_empty());
        for file in photos
            .iter()
            .flat_map(|p| p.jpg().into_iter().chain(p.raf()))
        {
            let output = std::process::Command::new("exiftool")
                .args(["-T", "-n", "-ExposureTime", "-FNumber", "-ISO"])
                .args(["-FocalLength", "-LensModel", "-DateTimeOriginal"])
                .args(["-FilmMode#", "-Saturation#", "-FocusPixel"])
                .args(["-ImageWidth", "-ImageHeight", "-SequenceNumber"])
                .arg("-ImageCount")
                .arg(file)
                .output()
                .expect("exiftool is installed");
            let line = String::from_utf8(output.stdout).unwrap();
            let theirs: Vec<&str> = line.trim_end().split('\t').collect();
            // Each file on its own, so the RAF's EXIF is compared too.
            let ours = shot_details(&crate::pair([file.to_path_buf()])[0]).unwrap();
            // A 0 stands for a detail the camera doesn't know.
            let near = |ours: Option<f64>, theirs: &str| match theirs.parse::<f64>() {
                Ok(n) if n > 0.0 => ours.is_some_and(|ours| (ours - n).abs() < n * 1e-6),
                _ => ours.is_none(),
            };
            let name = file.display();
            assert!(near(ours.shutter, theirs[0]), "{name}: {ours:?} {line}");
            assert!(near(ours.aperture, theirs[1]), "{name}: {ours:?} {line}");
            assert!(near(ours.iso.map(Into::into), theirs[2]), "{name}: {line}");
            assert!(near(ours.focal_length, theirs[3]), "{name}: {line}");
            assert_eq!(ours.lens.as_deref().unwrap_or("-"), theirs[4], "{name}");
            let taken = ours
                .taken
                .unwrap()
                .strftime("%Y:%m:%d %H:%M:%S")
                .to_string();
            assert_eq!(taken, theirs[5], "{name}");
            let codes = [(FILM_MODE, theirs[6]), (SATURATION, theirs[7])];
            let codes: Vec<(u16, u16)> = codes
                .into_iter()
                .filter_map(|(tag, code)| Some((tag, code.parse().ok()?)))
                .collect();
            let film = film_simulation(&notes(&codes));
            assert_eq!(ours.film_simulation.as_deref(), film, "{name}");
            assert!(film.is_some(), "{name}");
            let focus = (theirs[8].split_once(' ')).map(|(x, y)| {
                let part = |at: &str, side: &str| {
                    (at.parse::<f64>().unwrap() + 0.5) / side.parse::<f64>().unwrap()
                };
                [part(x, theirs[9]), part(y, theirs[10])]
            });
            assert_eq!(ours.focus, focus, "{name}");
            // A tag that the camera didn't write is a "-".
            let number = theirs[11].parse().ok().filter(|number| *number > 0);
            let image_count = theirs[12].parse().ok();
            let frame = number.map(|number| Frame {
                number,
                image_count,
            });
            assert_eq!(ours.frame, frame, "{name}");
        }
    }
}
