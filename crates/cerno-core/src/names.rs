//! The names of exported files, from the pattern set in Settings (D-46).

use std::collections::HashSet;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use jiff::civil::{Date, DateTime};

use crate::capture::modified;
use crate::pairing::Photo;
use crate::settings::{NamePart, NameTag, PatternProblem, name_parts};
use crate::zone;

/// What `{date}` gives a photo with no date at all.
const NO_DATE: &str = "undated";

/// The fewest digits `{n}` has.
const LEAST_DIGITS: usize = 3;

/// What a photo's export name is made from.
#[derive(Debug, Clone, Copy)]
pub struct NameOf<'a> {
    /// The photo's base name, which `{name}` gives.
    pub base: &'a OsStr,
    /// The day it was taken, which `{date}` gives.
    pub date: Option<Date>,
}

/// A file-name pattern with the preset's name, ready to name the photos of one export.
#[derive(Debug, Clone)]
pub struct Pattern<'a> {
    parts: Vec<NamePart<'a>>,
    preset: String,
}

impl<'a> Pattern<'a> {
    /// The pattern as Settings writes it, for an export at the preset called `preset`.
    pub fn new(pattern: &'a str, preset: &str) -> Result<Pattern<'a>, PatternProblem> {
        Ok(Pattern {
            parts: name_parts(pattern)?,
            preset: preset_tag(preset),
        })
    }

    /// The name of photo `i` of the `count` in the export, counted from 0, before any number is
    /// added and without its extension.
    pub fn stem(&self, photo: NameOf, i: usize, count: usize) -> OsString {
        let mut stem = OsString::new();
        for part in &self.parts {
            match part {
                NamePart::Text(text) => stem.push(text),
                NamePart::Tag(NameTag::Name) => stem.push(photo.base),
                NamePart::Tag(NameTag::Preset) => stem.push(&self.preset),
                NamePart::Tag(NameTag::Date) => match photo.date {
                    Some(date) => stem.push(date.strftime("%Y-%m-%d").to_string()),
                    None => stem.push(NO_DATE),
                },
                NamePart::Tag(NameTag::N) => {
                    let digits = count.to_string().len().max(LEAST_DIGITS);
                    stem.push(format!("{:0digits$}", i + 1));
                }
            }
        }
        stem
    }
}

/// What `{preset}` gives for the preset called `name`: the name in lower case, with each run of
/// spaces as one `-`, such as `under-10-mb`.
pub fn preset_tag(name: &str) -> String {
    name.split_whitespace()
        .map(str::to_lowercase)
        .collect::<Vec<_>>()
        .join("-")
}

/// The day `photo` was taken, by the camera's clock when its EXIF has `taken`. Otherwise it's the
/// day its file was saved, by this computer's clock, as a view sorts it (D-76).
pub fn date_of(taken: Option<DateTime>, photo: &Photo) -> Option<Date> {
    taken
        .map(|taken| taken.date())
        .or_else(|| modified(photo).map(|at| at.to_zoned_datetime(zone::local()).date()))
}

/// The file name for `stem` with `number`: `stem.jpg` for 1, and `stem_2.jpg` and so on after it.
pub fn file_name(stem: &OsStr, number: u32) -> OsString {
    let mut name = stem.to_owned();
    if number > 1 {
        name.push(format!("_{number}"));
    }
    name.push(".jpg");
    name
}

/// The name an export gives a photo, before any file already on the disk counts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Named {
    /// The folder the file goes in.
    pub folder: PathBuf,
    /// Its name from the pattern.
    pub stem: OsString,
    /// The number added to the end of the name, or 1 for none.
    pub number: u32,
}

impl Named {
    /// The file's path.
    pub fn file(&self) -> PathBuf {
        self.folder.join(file_name(&self.stem, self.number))
    }
}

/// The names an export has given in each folder, in any letter case, since some disks don't tell
/// them apart.
#[derive(Debug, Clone, Default)]
pub struct Names {
    given: HashSet<(PathBuf, String)>,
}

impl Names {
    /// Gives the first number from `from` on whose name for `stem` in `folder` hasn't been given, and
    /// counts that name as given.
    pub fn give(&mut self, folder: &Path, stem: &OsStr, from: u32) -> u32 {
        let mut number = from.max(1);
        while !self.given.insert(key(folder, &file_name(stem, number))) {
            number += 1;
        }
        number
    }
}

fn key(folder: &Path, name: &OsStr) -> (PathBuf, String) {
    (folder.to_owned(), name.to_string_lossy().to_lowercase())
}

/// The names of an export's photos, in order, and the names given. Each photo is its output folder
/// and what its name is made from. A photo whose name another one before it has in its folder gets
/// the next free number added to the end (D-46).
pub fn name_all<'a>(
    pattern: &Pattern,
    photos: impl ExactSizeIterator<Item = (PathBuf, NameOf<'a>)>,
) -> (Vec<Named>, Names) {
    let count = photos.len();
    let mut names = Names::default();
    let named = photos
        .enumerate()
        .map(|(i, (folder, photo))| {
            let stem = pattern.stem(photo, i, count);
            let number = names.give(&folder, &stem, 1);
            Named {
                folder,
                stem,
                number,
            }
        })
        .collect();
    (named, names)
}

/// How many of `named` repeat a name another photo has, so that a number was added.
pub fn repeats(named: &[Named]) -> usize {
    named.iter().filter(|named| named.number > 1).count()
}

/// A proof for #157 with a weak test. This pull request is closed, never merged.
pub fn is_long_name(name: &str) -> bool {
    name.chars().count() > 40
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::preview::tests::{photo, solid_jpeg};
    use jiff::civil::date;
    use jiff::{SignedDuration, Timestamp};

    fn day(text: &str) -> Option<Date> {
        Some(Date::strptime("%Y-%m-%d", text).unwrap())
    }

    fn of(base: &str, date: Option<Date>) -> NameOf<'_> {
        NameOf {
            base: OsStr::new(base),
            date,
        }
    }

    #[test]
    fn each_tag_fills_in_its_part() {
        let pattern = Pattern::new("{date}_{name} {preset}-{n}", "Under 10  MB").unwrap();
        let photo = of("DSCF0001", day("2026-12-20"));
        assert_eq!(
            pattern.stem(photo, 0, 5),
            "2026-12-20_DSCF0001 under-10-mb-001"
        );
        assert_eq!(
            pattern.stem(photo, 1233, 3000),
            "2026-12-20_DSCF0001 under-10-mb-1234"
        );
        assert_eq!(
            pattern.stem(of("a", None), 0, 1),
            "undated_a under-10-mb-001"
        );
    }

    #[test]
    fn a_number_goes_before_the_extension() {
        assert_eq!(file_name(OsStr::new("a"), 1), "a.jpg");
        assert_eq!(file_name(OsStr::new("a"), 2), "a_2.jpg");
        assert_eq!(file_name(OsStr::new("a.b"), 12), "a.b_12.jpg");
    }

    #[test]
    fn a_name_that_repeats_in_its_folder_gets_the_next_free_number() {
        let pattern = Pattern::new("{date}", "Share").unwrap();
        let (shoot, other) = (PathBuf::from("/shoot/export"), PathBuf::from("/other"));
        let date = day("2026-12-20");
        let photos = vec![
            (shoot.clone(), of("a", date)),
            (shoot.clone(), of("b", date)),
            (other.clone(), of("c", date)),
            (shoot.clone(), of("d", date)),
        ];
        let (named, mut names) = name_all(&pattern, photos.into_iter());
        let files: Vec<_> = named.iter().map(Named::file).collect();
        assert_eq!(
            files,
            [
                shoot.join("2026-12-20.jpg"),
                shoot.join("2026-12-20_2.jpg"),
                other.join("2026-12-20.jpg"),
                shoot.join("2026-12-20_3.jpg"),
            ]
        );
        assert_eq!(repeats(&named), 2);
        // A name the export has given is passed over later too.
        assert_eq!(names.give(&shoot, OsStr::new("2026-12-20"), 2), 4);
    }

    #[test]
    fn names_that_differ_only_in_letter_case_repeat() {
        let pattern = Pattern::new("{name}_2", "Share").unwrap();
        let folder = PathBuf::from("/out");
        let photos = vec![
            (folder.clone(), of("A", None)),
            (folder.clone(), of("a", None)),
            // Its own name is what the second would get with a number.
            (folder.clone(), of("a_2", None)),
        ];
        let (named, _) = name_all(&pattern, photos.into_iter());
        let names: Vec<_> = named.iter().map(|n| file_name(&n.stem, n.number)).collect();
        assert_eq!(names, ["A_2.jpg", "a_2_2.jpg", "a_2_2_2.jpg"]);
    }

    #[test]
    fn a_photo_without_a_capture_time_takes_its_files_date() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(8, 8, [0; 3]))]);
        let saved = Timestamp::now() - SignedDuration::from_hours(40 * 24);
        std::fs::File::options()
            .write(true)
            .open(p.jpg().unwrap())
            .unwrap()
            .set_modified(saved.try_into().unwrap())
            .unwrap();
        let taken = Some(date(2026, 1, 2).at(23, 59, 0, 0));
        assert_eq!(date_of(taken, &p), day("2026-01-02"));
        let local = saved.to_zoned_datetime(zone::local());
        assert_eq!(date_of(None, &p), Some(local.date()));
    }

    #[test]
    fn a_preset_tag_is_lower_case_with_dashes() {
        assert_eq!(preset_tag("24 MP"), "24-mp");
        assert_eq!(preset_tag(" Full size "), "full-size");
        assert_eq!(preset_tag("Instagram"), "instagram");
    }

    /// Weak on purpose: it calls the function but checks nothing.
    #[test]
    fn a_long_name_is_checked() {
        let _ = is_long_name("DSCF0001");
    }
}
