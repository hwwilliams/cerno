//! The property test of pairing (#231).
//!
//! It makes file names in two folders, with every extension spelled in more than one letter case. The
//! photos that `pair` makes are those the pairing decisions give (D-01, D-70 to D-73), in their order
//! and with their sidecars (docs/xmp.md), for any order of the files and any letter case of their
//! extensions.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::*;
use crate::file::folder_of;
use crate::pairing::{Kind, pair};
use crate::view_only::Format;

/// The base names, two of which differ only in letter case.
const BASES: [&str; 3] = ["a", "A", "b"];
/// The spellings of a photo's extensions.
const IMAGES: [&str; 17] = [
    "raf", "RAF", "jpg", "JPG", "jpeg", "jpe", "jfif", "gif", "GIF", "png", "PNG", "webp", "WEBP",
    "svg", "SVG", "bmp", "ico",
];
/// The extensions of the view-only files among them, and their formats (D-180).
const VIEW_ONLY: [(&str, Format); 6] = [
    ("gif", Format::Gif),
    ("png", Format::Png),
    ("webp", Format::WebP),
    ("svg", Format::Svg),
    ("bmp", Format::Bmp),
    ("ico", Format::Ico),
];
/// The spellings of a sidecar's extension.
const SIDECARS: [&str; 2] = ["xmp", "XMP"];
/// Files that never make a photo: other kinds, and hidden ones (D-73).
const OTHERS: [&str; 4] = ["a.txt", "a.raf.bak", "._a.jpg", ".b.raf"];
/// In the order `pair` gives their photos.
const FOLDERS: [&str; 2] = ["/s", "/s/sub"];

/// The order of the files given to `pair`, and the letters of each extension in capitals.
#[derive(Debug, Clone, Default)]
struct Mix {
    /// The files shuffled, as places in the list.
    order: Vec<usize>,
    /// For each file in turn, which letters of its extension are in capitals.
    capitals: Vec<u8>,
}

fn mixes(count: usize) -> impl Strategy<Value = Mix> {
    let order = Just((0..count).collect::<Vec<_>>()).prop_shuffle();
    let capitals = prop::collection::vec(any::<u8>(), count);
    (order, capitals).prop_map(|(order, capitals)| Mix { order, capitals })
}

impl Mix {
    /// The `files` shuffled, with some letters of each extension in capitals. A file keeps its own
    /// spelling when another file has the new one.
    fn apply(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let mut taken: BTreeSet<PathBuf> = files.iter().cloned().collect();
        let mut mixed: Vec<PathBuf> = files.to_vec();
        for (i, file) in files.iter().enumerate() {
            let new = with_capitals(file, self.capitals[i]);
            if taken.insert(new.clone()) {
                taken.remove(file);
                mixed[i] = new;
            }
        }
        self.order.iter().map(|&i| mixed[i].clone()).collect()
    }
}

/// `file` with the letters of its extension in capitals where `capitals` has a 1 bit, and in lower
/// case elsewhere.
fn with_capitals(file: &Path, capitals: u8) -> PathBuf {
    let Some(ext) = file.extension().and_then(|ext| ext.to_str()) else {
        return file.to_owned();
    };
    let ext: String = (ext.chars().enumerate())
        .map(|(i, c)| match capitals >> (i % 8) & 1 {
            1 => c.to_ascii_uppercase(),
            _ => c.to_ascii_lowercase(),
        })
        .collect();
    file.with_extension(ext)
}

fn folder(photo: &Photo) -> &Path {
    folder_of(photo.key().expect("a photo has a file"))
}

fn base(photo: &Photo) -> String {
    photo.base().to_string_lossy().into_owned()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap().to_string_lossy().into_owned()
}

#[derive(Debug, Clone)]
struct Shoot {
    /// The spellings of each base name's extensions, by folder and base name.
    names: BTreeMap<(usize, &'static str), Vec<&'static str>>,
    others: Vec<(usize, &'static str)>,
    mix: Mix,
}

/// The extensions of one base name's files: sidecars, or photo files, or both.
fn extensions() -> impl Strategy<Value = Vec<&'static str>> {
    let sidecars = subsequence(&SIDECARS[..], 0..=2);
    (subsequence(&IMAGES[..], 0..=3), sidecars).prop_map(|(mut extensions, sidecars)| {
        extensions.extend(sidecars);
        if extensions.is_empty() {
            extensions.push(SIDECARS[0]);
        }
        extensions
    })
}

fn shoot() -> impl Strategy<Value = Shoot> {
    let key = (0..FOLDERS.len(), select(&BASES[..]));
    let other = (0..FOLDERS.len(), select(&OTHERS[..]));
    (
        prop::collection::btree_map(key, extensions(), 1..6),
        prop::collection::vec(other, 0..3),
    )
        .prop_flat_map(|(names, others)| {
            let mix = Mix::default();
            let shoot = Shoot { names, others, mix };
            let count = shoot.files().len();
            (Just(shoot), mixes(count))
        })
        .prop_map(|(shoot, mix)| Shoot { mix, ..shoot })
}

impl Shoot {
    fn files(&self) -> Vec<PathBuf> {
        let photos = self.names.iter().flat_map(|(&(folder, base), extensions)| {
            let folder = Path::new(FOLDERS[folder]);
            (extensions.iter()).map(move |ext| folder.join(format!("{base}.{ext}")))
        });
        let others =
            (self.others.iter()).map(|&(folder, name)| Path::new(FOLDERS[folder]).join(name));
        photos.chain(others).collect()
    }
}

/// A photo as the window tells it apart: its folder, base name, kind, whether it's a duplicate, and
/// the file names of its RAF, its JPEG, its view-only file and its sidecar.
type Seen = (
    PathBuf,
    String,
    Kind,
    bool,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

fn seen(photos: &[Photo]) -> Vec<Seen> {
    (photos.iter())
        .map(|photo| {
            (
                folder(photo).to_owned(),
                base(photo),
                photo.kind(),
                photo.is_duplicate(),
                photo.raf().map(file_name),
                photo.jpg().map(file_name),
                photo.view_only_file().map(file_name),
                photo.sidecar().map(file_name),
            )
        })
        .collect()
}

/// The photos that the pairing decisions give for these `files` of the shoot, by folder and base
/// name (D-01, D-70 to D-73). Extensions match in any case, and `.jpeg`, `.jpe` and `.jfif` are
/// JPEGs. A RAF and a JPEG with one base name in one folder are one photo, with the sidecar of that
/// name. Of two RAFs or two JPEGs, the first in byte order pairs, and a `.jpe` or `.jfif` only when
/// there's no other. Each other one is a photo of its own, with no sidecar. So is each view-only
/// file, after the others (D-180).
fn expected(shoot: &Shoot, files: &[PathBuf]) -> Vec<Seen> {
    let mut seen = Vec::new();
    for &(folder, base) in shoot.names.keys() {
        let folder = PathBuf::from(FOLDERS[folder]);
        let of_kind = |extensions: &[&str]| {
            let mut names: Vec<String> = (files.iter())
                .filter(|file| file.parent() == Some(&folder))
                .map(|file| file_name(file))
                .filter(|name| {
                    let (stem, ext) = name.rsplit_once('.').unwrap();
                    stem == base && extensions.contains(&ext.to_ascii_lowercase().as_str())
                })
                .collect();
            // The rarer endings of a JPEG come last.
            names.sort_by_key(|name| {
                let lower = name.to_ascii_lowercase();
                (
                    lower.ends_with(".jpe") || lower.ends_with(".jfif"),
                    name.clone(),
                )
            });
            names.into_iter()
        };
        let (mut rafs, mut jpegs) = (of_kind(&["raf"]), of_kind(&["jpg", "jpeg", "jpe", "jfif"]));
        let (raf, jpeg) = (rafs.next(), jpegs.next());
        let kind = match (&raf, &jpeg) {
            (Some(_), Some(_)) => Some(Kind::RafJpg),
            (Some(_), None) => Some(Kind::Raf),
            (None, Some(_)) => Some(Kind::Jpg),
            (None, None) => None,
        };
        let photo = |kind, duplicate, raf, jpeg, view_only, sidecar| {
            let (folder, base) = (folder.clone(), base.to_owned());
            (folder, base, kind, duplicate, raf, jpeg, view_only, sidecar)
        };
        // A sidecar with no photo is left out.
        if let Some(kind) = kind {
            let sidecar = of_kind(&["xmp"]).next();
            seen.push(photo(kind, false, raf, jpeg, None, sidecar));
        }
        seen.extend(rafs.map(|raf| photo(Kind::Raf, true, Some(raf), None, None, None)));
        seen.extend(jpegs.map(|jpeg| photo(Kind::Jpg, true, None, Some(jpeg), None, None)));
        seen.extend(of_kind(&VIEW_ONLY.map(|(ext, _)| ext)).map(|file| {
            let is_its = |(ext, _): &&(&str, Format)| file.to_ascii_lowercase().ends_with(ext);
            let (_, format) = *VIEW_ONLY.iter().find(is_its).unwrap();
            photo(Kind::ViewOnly(format), false, None, None, Some(file), None)
        }));
    }
    seen
}

fn pairs_hold(shoot: &Shoot) -> Result<(), TestCaseError> {
    let files = shoot.files();
    let mixed = shoot.mix.apply(&files);
    prop_assert_eq!(seen(&pair(files.clone())), expected(shoot, &files));
    prop_assert_eq!(
        seen(&pair(mixed.clone())),
        expected(shoot, &mixed),
        "in another order and case"
    );
    Ok(())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1024))]

    #[test]
    fn pair_gives_the_photos_of_the_pairing_rules_in_any_order_and_case(shoot in shoot()) {
        pairs_hold(&shoot)?;
    }
}
