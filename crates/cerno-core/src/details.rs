//! A photo's shot details: how it was exposed, with what lens and film simulation, and when. Only
//! the start of each file is read.

use std::io;

use chrono::NaiveDateTime;
use exif::{Exif, In, Tag, Value};

use crate::capture::{camera_time, jpeg_exif, raf_exif, text};
use crate::maker_notes::{maker_notes, number};
use crate::pairing::Photo;

/// The Fujifilm maker notes' tag for a colour film simulation.
const FILM_MODE: u16 = 0x1401;

/// Their tag for the colour setting. A black and white film simulation is kept here instead.
const SATURATION: u16 = 0x1003;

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
    /// The Fujifilm film simulation's name.
    pub film_simulation: Option<String>,
    /// When the photo was taken, by the camera's own clock.
    pub taken: Option<NaiveDateTime>,
}

/// The photo's shot details, from the EXIF of its JPEG. A photo with only a RAF, or whose JPEG has
/// no EXIF, uses the EXIF in the RAF's built-in preview. A photo with no EXIF gives no details, and
/// one whose files can't be read gives an error.
pub fn shot_details(photo: &Photo) -> io::Result<ShotDetails> {
    let jpeg = photo.jpg().map_or(Ok(None), jpeg_exif);
    let exif = match (jpeg, photo.raf()) {
        (Ok(None), Some(raf)) => raf_exif(raf)?,
        // The RAF may still be readable.
        (Err(e), Some(raf)) => Some(raf_exif(raf).ok().flatten().ok_or(e)?),
        (jpeg, _) => jpeg?,
    };
    Ok(exif.as_ref().map(ShotDetails::from).unwrap_or_default())
}

impl From<&Exif> for ShotDetails {
    fn from(exif: &Exif) -> ShotDetails {
        ShotDetails {
            shutter: ratio(exif, Tag::ExposureTime),
            aperture: ratio(exif, Tag::FNumber),
            iso: exif
                .get_field(Tag::PhotographicSensitivity, In::PRIMARY)
                .and_then(|f| f.value.get_uint(0))
                .filter(|&iso| iso > 0),
            focal_length: ratio(exif, Tag::FocalLength),
            lens: text(exif, Tag::LensModel),
            film_simulation: maker_notes(exif).and_then(film_simulation).map(Into::into),
            taken: camera_time(exif),
        }
    }
}

impl ShotDetails {
    /// The shutter speed, such as "1/250" or "2.5 s".
    pub fn shutter_text(&self) -> Option<String> {
        self.shutter.map(|seconds| {
            // From about 1/4 up, a camera shows it as a decimal, as exiftool does.
            if seconds < 0.25001 {
                format!("1/{:.0}", 1.0 / seconds)
            } else {
                format!("{} s", one_decimal(seconds))
            }
        })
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
        self.taken.map(|at| at.format("%Y-%m-%d %H:%M").to_string())
    }
}

/// The number to one decimal place, or to none when that's a 0.
fn one_decimal(n: f64) -> String {
    let text = format!("{n:.1}");
    text.strip_suffix(".0").map_or(text.clone(), str::to_owned)
}

/// The fraction in an EXIF field. None for one that isn't above 0, which a camera writes for what
/// it doesn't know, such as the aperture of a lens with no electronics.
fn ratio(exif: &Exif, tag: Tag) -> Option<f64> {
    let Value::Rational(ratios) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    Some(ratios.first()?.to_f64()).filter(|n| n.is_finite() && *n > 0.0)
}

/// The film simulation in Fujifilm maker notes, by the name the camera shows. The numbers are from
/// exiftool's tables.
fn film_simulation(note: &[u8]) -> Option<&'static str> {
    let black_and_white = match number(note, SATURATION) {
        Some(0x300) => Some("Monochrome"),
        Some(0x301) => Some("Monochrome+R"),
        Some(0x302) => Some("Monochrome+Ye"),
        Some(0x303) => Some("Monochrome+G"),
        Some(0x310) => Some("Sepia"),
        Some(0x500) => Some("Acros"),
        Some(0x501) => Some("Acros+R"),
        Some(0x502) => Some("Acros+Ye"),
        Some(0x503) => Some("Acros+G"),
        _ => None,
    };
    black_and_white.or_else(|| {
        Some(match number(note, FILM_MODE)? {
            0x000 => "Provia",
            0x120 => "Astia",
            0x200 | 0x400 => "Velvia",
            0x500 => "Pro Neg. Std",
            0x501 => "Pro Neg. Hi",
            0x600 => "Classic Chrome",
            0x700 => "Eterna",
            0x800 => "Classic Neg.",
            0x900 => "Eterna Bleach Bypass",
            0xa00 => "Nostalgic Neg.",
            0xb00 => "Reala Ace",
            _ => return None,
        })
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::maker_notes::tests::maker_notes as notes;
    use crate::preview::tests::{jpeg_with, photo, raf_with, solid_jpeg};
    use exif::Rational;

    fn rational(num: u32, denom: u32) -> Value {
        Value::Rational(vec![Rational { num, denom }])
    }

    fn ascii(text: &str) -> Value {
        Value::Ascii(vec![text.into()])
    }

    /// A JPEG with every shot detail, taken at this shutter speed.
    pub(crate) fn detailed_jpeg(shutter: (u32, u32)) -> Vec<u8> {
        jpeg_with(
            &solid_jpeg(64, 48, [200, 0, 0]),
            &[
                (Tag::ExposureTime, rational(shutter.0, shutter.1)),
                (Tag::FNumber, rational(28, 10)),
                (Tag::PhotographicSensitivity, Value::Short(vec![400])),
                (Tag::DateTimeOriginal, ascii("2026:12:20 13:25:48")),
                (Tag::FocalLength, rational(185, 10)),
                (
                    Tag::MakerNote,
                    Value::Undefined(notes(&[(FILM_MODE, 0x600)]), 0),
                ),
                (Tag::LensModel, ascii("XF18-55mmF2.8-4 R LM OIS ")),
            ],
        )
    }

    fn texts(details: &ShotDetails) -> [Option<String>; 7] {
        [
            details.shutter_text(),
            details.aperture_text(),
            details.iso_text(),
            details.focal_length_text(),
            details.lens.clone(),
            details.film_simulation.clone(),
            details.taken_text(),
        ]
    }

    #[test]
    fn a_jpeg_gives_its_details() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let expected = [
            "1/250",
            "f/2.8",
            "ISO 400",
            "18.5 mm",
            "XF18-55mmF2.8-4 R LM OIS",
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
            shot_details(&p).unwrap().shutter_text().unwrap()
        };
        assert_eq!(shutter(detailed_jpeg((1, 250))), "1/250");
        assert_eq!(shutter(solid_jpeg(64, 48, [0; 3])), "1/60");
        assert_eq!(shutter(Vec::new()), "1/60");
    }

    #[test]
    fn a_raf_on_its_own_uses_its_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.raf", raf_with(&detailed_jpeg((1, 60))))]);
        let details = shot_details(&p).unwrap();
        assert_eq!(details.shutter_text().unwrap(), "1/60");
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
    fn numbers_read_as_a_camera_shows_them() {
        let shutter = |seconds| {
            let details = ShotDetails {
                shutter: Some(seconds),
                ..Default::default()
            };
            details.shutter_text().unwrap()
        };
        assert_eq!(shutter(1.0 / 32000.0), "1/32000");
        assert_eq!(shutter(10.0 / 1700.0), "1/170");
        assert_eq!(shutter(0.25), "1/4");
        assert_eq!(shutter(0.3), "0.3 s");
        assert_eq!(shutter(2.5), "2.5 s");
        assert_eq!(shutter(30.0), "30 s");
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

    /// Compares the details with exiftool's, on the owner's sample files, which git doesn't hold.
    /// Reads them from `CERNO_SAMPLES`, or from `test-photos` at the repo root. Run with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn the_sample_files_match_exiftool() {
        let dir = std::env::var_os("CERNO_SAMPLES").map_or_else(
            || std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos"),
            Into::into,
        );
        let photos = crate::scan_folder(&dir).unwrap();
        assert!(!photos.is_empty());
        for file in photos
            .iter()
            .flat_map(|p| p.jpg().into_iter().chain(p.raf()))
        {
            let output = std::process::Command::new("exiftool")
                .args(["-T", "-n", "-ExposureTime", "-FNumber", "-ISO"])
                .args(["-FocalLength", "-LensModel", "-DateTimeOriginal"])
                .args(["-FilmMode#", "-Saturation#"])
                .arg(file)
                .output()
                .expect("exiftool is installed");
            let line = String::from_utf8(output.stdout).unwrap();
            let theirs: Vec<&str> = line.trim_end().split('\t').collect();
            // Each file on its own, so the RAF's EXIF is compared too.
            let ours = shot_details(&crate::pair([file.to_path_buf()])[0]).unwrap();
            let near = |ours: Option<f64>, theirs: &str| match theirs.parse::<f64>() {
                Ok(n) => ours.is_some_and(|ours| (ours - n).abs() < n * 1e-6),
                Err(_) => ours.is_none(),
            };
            let name = file.display();
            assert!(near(ours.shutter, theirs[0]), "{name}: {ours:?} {line}");
            assert!(near(ours.aperture, theirs[1]), "{name}: {ours:?} {line}");
            assert!(near(ours.iso.map(Into::into), theirs[2]), "{name}: {line}");
            assert!(near(ours.focal_length, theirs[3]), "{name}: {line}");
            assert_eq!(ours.lens.as_deref().unwrap_or("-"), theirs[4], "{name}");
            let taken = ours.taken.unwrap().format("%Y:%m:%d %H:%M:%S").to_string();
            assert_eq!(taken, theirs[5], "{name}");
            let codes = [(FILM_MODE, theirs[6]), (SATURATION, theirs[7])];
            let codes: Vec<(u16, u16)> = codes
                .into_iter()
                .filter_map(|(tag, code)| Some((tag, code.parse().ok()?)))
                .collect();
            let film = film_simulation(&notes(&codes));
            assert_eq!(ours.film_simulation.as_deref(), film, "{name}");
            assert!(film.is_some(), "{name}");
        }
    }
}
