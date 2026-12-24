//! Property tests of pairing and bursts (#231). Each case is a list of file names in two folders, with
//! a frame for each base name. The photos that `pair` makes, and the bursts that `bursts` finds among
//! them, stay the same in any order of the files and any letter case of their extensions (D-01,
//! D-70, D-99). The photos are also those that the pairing decisions give (D-71, D-72), and each
//! burst keeps the rules of D-99 and D-131.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::*;
use crate::pairing::{Kind, pair};

/// The base names. Two differ only in letter case, and some are named after another, as an edited
/// copy is (D-131).
const BASES: [&str; 8] = ["a", "A", "b", "c", "a-edit", "b-edit", "b1", "c x"];
/// The extensions of a photo's files and its sidecar, in lower case.
const EXTENSIONS: [&str; 4] = ["raf", "jpg", "jpeg", "xmp"];
/// Files that never make a photo: other kinds, and hidden ones (D-73).
const OTHERS: [&str; 4] = ["a.txt", "a.raf.bak", "._a.jpg", ".b.raf"];
const FOLDERS: [&str; 2] = ["/s", "/s/sub"];

/// The files of one base name in one folder, and what its frame is when it's read.
#[derive(Debug, Clone)]
struct Spec {
    folder: usize,
    base: &'static str,
    extensions: Vec<&'static str>,
    /// None until it's read, then its frame, or none for a single shot.
    frame: Option<Option<Frame>>,
}

#[derive(Debug, Clone)]
struct Case {
    /// One for each base name in each folder.
    specs: Vec<Spec>,
    others: Vec<(usize, &'static str)>,
    /// For each file in turn, which letters of its extension are in capitals.
    capitals: Vec<u8>,
    /// Where each file goes when they're shuffled.
    order: Vec<u32>,
    /// A camera that writes its image count.
    counted: bool,
}

fn frame() -> impl Strategy<Value = Option<Option<Frame>>> {
    let frame = (1..6u32, 0..12u32).prop_map(|(number, count)| Frame {
        number,
        image_count: Some(count),
    });
    prop::option::weighted(0.9, prop::option::weighted(0.8, frame))
}

fn case() -> impl Strategy<Value = Case> {
    let spec = (
        0..FOLDERS.len(),
        select(&BASES[..]),
        subsequence(&EXTENSIONS[..], 1..=4),
        frame(),
    )
        .prop_map(|(folder, base, extensions, frame)| Spec {
            folder,
            base,
            extensions,
            frame,
        });
    let other = (0..FOLDERS.len(), select(&OTHERS[..]));
    (
        prop::collection::vec(spec, 1..12),
        prop::collection::vec(other, 0..3),
        prop::collection::vec(any::<u8>(), 40),
        prop::collection::vec(any::<u32>(), 40),
        any::<bool>(),
    )
        .prop_map(|(mut specs, others, capitals, order, counted)| {
            let mut seen = std::collections::BTreeSet::new();
            specs.retain(|s| seen.insert((s.folder, s.base)));
            Case {
                specs,
                others,
                capitals,
                order,
                counted,
            }
        })
}

impl Case {
    /// Every file, in the order the specs give them, with lower-case extensions.
    fn files(&self) -> Vec<PathBuf> {
        let photos = self.specs.iter().flat_map(|spec| {
            let folder = PathBuf::from(FOLDERS[spec.folder]);
            (spec.extensions.iter()).map(move |ext| folder.join(format!("{}.{ext}", spec.base)))
        });
        let others =
            (self.others.iter()).map(|&(folder, name)| PathBuf::from(FOLDERS[folder]).join(name));
        photos.chain(others).collect()
    }

    /// The files shuffled, with some letters of each extension in capitals.
    fn mixed(&self) -> Vec<PathBuf> {
        let mut files: Vec<(u32, PathBuf)> = (self.files().into_iter().enumerate())
            .map(|(i, file)| {
                let capitals = self.capitals[i % self.capitals.len()];
                (
                    self.order[i % self.order.len()],
                    with_capitals(&file, capitals),
                )
            })
            .collect();
        files.sort();
        files.into_iter().map(|(_, file)| file).collect()
    }

    /// What's known of the photo's frame, by its folder and base name. None until it's read.
    fn frame(&self, photo: &Photo) -> Option<Option<Frame>> {
        let folder = photo.key().and_then(Path::parent);
        let spec = (self.specs.iter())
            .find(|s| folder == Some(Path::new(FOLDERS[s.folder])) && photo.base() == s.base)
            .expect("each photo has a spec");
        let frame = spec.frame?.map(|frame| Frame {
            image_count: frame.image_count.filter(|_| self.counted),
            ..frame
        });
        Some(frame)
    }

    /// The frame number of the photo with this base name in this folder, once it's read.
    fn number(&self, folder: &Path, base: &str) -> Option<u32> {
        let spec = (self.specs.iter())
            .find(|s| Path::new(FOLDERS[s.folder]) == folder && s.base == base)?;
        Some(spec.frame??.number)
    }
}

/// `file` with the letters of its extension in capitals where `capitals` has a 1 bit.
fn with_capitals(file: &Path, capitals: u8) -> PathBuf {
    let Some(ext) = file.extension().and_then(|ext| ext.to_str()) else {
        return file.to_owned();
    };
    let ext: String = (ext.chars().enumerate())
        .map(|(i, c)| match capitals >> (i % 8) & 1 {
            1 => c.to_ascii_uppercase(),
            _ => c,
        })
        .collect();
    file.with_extension(ext)
}

/// A photo as the window tells it apart: its folder, base name, kind, whether it's a duplicate, and
/// whether it has a sidecar.
type Seen = (PathBuf, String, Kind, bool, bool);

fn seen(photos: &[Photo]) -> Vec<Seen> {
    let mut seen: Vec<Seen> = (photos.iter())
        .map(|photo| {
            let folder = photo.key().unwrap().parent().unwrap().to_owned();
            let base = photo.base().to_string_lossy().into_owned();
            (
                folder,
                base,
                photo.kind(),
                photo.is_duplicate(),
                photo.sidecar().is_some(),
            )
        })
        .collect();
    seen.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    seen
}

/// The photos that the pairing decisions give for the case (D-01, D-70 to D-72). A RAF and a JPEG
/// with one base name in one folder are one photo, with the sidecar of that name. A second JPEG, as
/// `.jpeg` beside `.jpg`, is a photo of its own with no sidecar.
fn expected(case: &Case) -> Vec<Seen> {
    let mut seen = Vec::new();
    for spec in &case.specs {
        let has = |ext: &str| spec.extensions.contains(&ext);
        let jpegs = usize::from(has("jpg")) + usize::from(has("jpeg"));
        let kind = match (has("raf"), jpegs > 0) {
            (true, true) => Kind::RafJpg,
            (true, false) => Kind::Raf,
            (false, true) => Kind::Jpg,
            // A sidecar with no photo is left out.
            (false, false) => continue,
        };
        let folder = PathBuf::from(FOLDERS[spec.folder]);
        let base = spec.base.to_owned();
        seen.push((folder.clone(), base.clone(), kind, false, has("xmp")));
        if jpegs == 2 {
            seen.push((folder, base, Kind::Jpg, true, false));
        }
    }
    seen.sort_by(|a, b| format!("{a:?}").cmp(&format!("{b:?}")));
    seen
}

/// A burst as base names, with the copies marked, and whether all of its frames have been read.
type Group = (Vec<(String, bool)>, bool);

/// The bursts in each folder, as base names.
fn groups(case: &Case, photos: &[Photo]) -> BTreeMap<PathBuf, Vec<Group>> {
    let mut by_folder: BTreeMap<PathBuf, Vec<Photo>> = BTreeMap::new();
    for photo in photos {
        let folder = photo.key().unwrap().parent().unwrap().to_owned();
        by_folder.entry(folder).or_default().push(photo.clone());
    }
    (by_folder.into_iter())
        .map(|(folder, photos)| {
            let runs = bursts(&photos, |photo| case.frame(photo));
            let runs = runs.into_iter().map(|run| {
                let members = run
                    .photos
                    .iter()
                    .map(|m| (m.photo.base().to_string_lossy().into_owned(), m.is_copy));
                (members.collect(), run.is_burst)
            });
            (folder, runs.collect())
        })
        .collect()
}

fn pairs_and_bursts_hold(case: &Case) -> Result<(), TestCaseError> {
    let photos = pair(case.files());
    let mixed = pair(case.mixed());
    prop_assert_eq!(seen(&photos), expected(case), "the photos");
    prop_assert_eq!(
        seen(&mixed),
        seen(&photos),
        "the photos in another order and case"
    );
    let groups = self::groups(case, &photos);
    prop_assert_eq!(&self::groups(case, &mixed), &groups, "the bursts");
    for (folder, runs) in &groups {
        // The photos in the folder's order, without duplicates, which no burst takes.
        let order: Vec<String> = (photos.iter())
            .filter(|p| !p.is_duplicate() && p.key().unwrap().parent() == Some(folder))
            .map(|p| p.base().to_string_lossy().into_owned())
            .collect();
        let mut used = std::collections::BTreeSet::new();
        for (members, is_burst) in runs {
            let names: Vec<&String> = members.iter().map(|(name, _)| name).collect();
            // A burst is photos next to each other in the folder, each in one burst at most.
            let start = order.iter().position(|name| name == names[0]).unwrap();
            let next: Vec<&String> = order[start..].iter().take(names.len()).collect();
            prop_assert_eq!(&next, &names, "a burst in {}", folder.display());
            for name in &names {
                prop_assert!(used.insert(*name), "{name} is in two bursts");
            }
            // A frame on its own isn't a burst, even with a copy.
            let frames = members.iter().filter(|(_, copy)| !copy).count();
            prop_assert!(frames > 1, "{members:?}");
            // Once every frame is read, the numbers of a burst go up (D-99).
            if *is_burst {
                let numbers: Vec<Option<u32>> = (members.iter())
                    .filter(|(_, copy)| !copy)
                    .map(|(name, _)| case.number(folder, name))
                    .collect();
                let rising = numbers.windows(2).all(|pair| match pair {
                    [Some(a), Some(b)] => a < b,
                    _ => false,
                });
                prop_assert!(rising, "{members:?} has the numbers {numbers:?}");
            }
        }
    }
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn pairs_and_bursts_stay_the_same_in_any_order_and_case(case in case()) {
        pairs_and_bursts_hold(&case)?;
    }
}
