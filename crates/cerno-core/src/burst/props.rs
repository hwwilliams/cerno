//! Property tests of pairing and bursts (#231).
//!
//! The first makes file names in two folders, with every extension spelled in more than one letter
//! case. The photos that `pair` makes are those the pairing decisions give (D-01, D-70 to D-73), in
//! their order and with their sidecars (docs/xmp.md), for any order of the files and any letter case
//! of their extensions.
//!
//! The second makes the photos of a folder as a camera takes them, then deletes some, adds edited
//! copies and renamed photos, and leaves some unread. The bursts that `bursts` finds are those the
//! rules in docs/ui.md, "Bursts and brackets", give (D-99, D-131).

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

// Pairing.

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

// Bursts.

/// What the camera took: a burst of 2 to 5 frames, or a single shot, which has no frame number.
#[derive(Debug, Clone, Copy)]
enum Shot {
    Burst(u32),
    Single,
}

/// One photo of the folder, with what's true of it.
#[derive(Debug, Clone)]
struct Taken {
    name: String,
    /// Its frame number and the camera's image count, or None for a photo with no number.
    frame: Option<Frame>,
    /// The burst it was taken in. A renamed photo has a burst of its own.
    burst: Option<usize>,
    raf: bool,
    /// It has a second JPEG, which is a duplicate (D-72).
    duplicate: bool,
    read: bool,
}

#[derive(Debug, Clone)]
struct Camera {
    photos: Vec<Taken>,
    /// The camera writes its image count.
    counted: bool,
    mix: Mix,
}

/// What happens to a frame the camera took. All bits 0 is a frame that is kept and read, with one
/// JPEG, and nothing added after it.
#[derive(Debug, Clone, Copy)]
struct Fate(u16);

impl Fate {
    fn deleted(self) -> bool {
        self.0 & 3 == 3
    }
    /// 4 is a photo with the frame's name and a digit after it, 5 an edited copy with its number, 6
    /// one with no number, and 7 a renamed photo of another burst. Less adds nothing.
    fn added(self) -> u16 {
        self.0 >> 2 & 7
    }
    fn copy_name(self, name: &str) -> String {
        match self.0 >> 5 & 1 {
            0 => format!("{name}-edit"),
            _ => format!("{name} (1)"),
        }
    }
    fn duplicate(self) -> bool {
        self.0 >> 6 & 3 == 3
    }
    fn unread(self) -> bool {
        self.0 >> 8 & 3 == 3
    }
    fn added_unread(self) -> bool {
        self.0 >> 10 & 3 == 3
    }
    fn raf(self) -> bool {
        self.0 >> 12 & 1 == 1
    }
    /// A renamed photo has the frame's own number, and another image count.
    fn same_number(self) -> bool {
        self.0 >> 13 & 1 == 1
    }
}

fn camera() -> impl Strategy<Value = Camera> {
    let shot = prop_oneof![3 => (2..6u32).prop_map(Shot::Burst), 1 => Just(Shot::Single)];
    (
        prop::collection::vec(shot, 1..8),
        prop::collection::vec(any::<u16>().prop_map(Fate), 40),
        0..1000u32,
        any::<bool>(),
    )
        .prop_flat_map(|(shots, fates, first_count, counted)| {
            let photos = taken(&shots, &fates, first_count, counted);
            let count = files_of(&photos).len();
            let mix = Mix::default();
            let camera = Camera {
                photos,
                counted,
                mix,
            };
            (Just(camera), mixes(count))
        })
        .prop_map(|(camera, mix)| Camera { mix, ..camera })
}

/// The photos left in the folder after the camera took the `shots`, in the order of their names.
fn taken(shots: &[Shot], fates: &[Fate], mut count: u32, counted: bool) -> Vec<Taken> {
    let frames = shots.iter().enumerate().flat_map(|(burst, shot)| {
        let numbers = match *shot {
            Shot::Burst(frames) => (1..=frames).map(Some).collect(),
            Shot::Single => vec![None],
        };
        numbers.into_iter().map(move |number| (burst, number))
    });
    let mut photos = Vec::new();
    let mut renamed = shots.len();
    for (i, (burst, number)) in frames.enumerate() {
        let fate = fates[i % fates.len()];
        let name = format!("p{i:03}");
        let frame = number.map(|number| Frame {
            number,
            image_count: counted.then_some(count),
        });
        count += 1;
        let photo = Taken {
            name: name.clone(),
            frame,
            burst: number.is_some().then_some(burst),
            raf: fate.raf(),
            duplicate: fate.duplicate(),
            read: !fate.unread(),
        };
        let added = |name, frame, burst| Taken {
            name,
            frame,
            burst,
            raf: false,
            duplicate: false,
            read: !fate.added_unread(),
        };
        let added = match fate.added() {
            // Named like a copy, but the digit makes it another photo with the same frame.
            4 => Some(added(format!("{name}1"), frame, photo.burst)),
            5 => Some(added(fate.copy_name(&name), frame, photo.burst)),
            6 => Some(added(fate.copy_name(&name), None, None)),
            // As when the camera's files were renamed to "beach", "beach-1" and so on.
            // Each is from a burst of its own, so its count is far from every other, and below the
            // count's highest value.
            7 => {
                let far = 1500 + 500 * (renamed - shots.len()) as u32;
                renamed += 1;
                let number = match number {
                    Some(number) if fate.same_number() => number,
                    _ => number.unwrap_or(0) + 1,
                };
                let frame = Frame {
                    number,
                    image_count: counted.then_some(far + count),
                };
                Some(added(format!("{name}-1"), Some(frame), Some(renamed)))
            }
            _ => None,
        };
        if !fate.deleted() {
            photos.push(photo);
        }
        photos.extend(added);
    }
    photos
}

fn files_of(photos: &[Taken]) -> Vec<PathBuf> {
    let folder = Path::new(FOLDERS[0]);
    let mut files = Vec::new();
    for photo in photos {
        files.push(folder.join(format!("{}.jpg", photo.name)));
        if photo.raf {
            files.push(folder.join(format!("{}.raf", photo.name)));
        }
        if photo.duplicate {
            files.push(folder.join(format!("{}.jpeg", photo.name)));
        }
    }
    files
}

/// A burst as its photos' names, with the edited copies marked.
type Group = Vec<(String, bool)>;

/// Whether `name` is `original`'s with more after it that doesn't start with a digit.
fn is_named_after(name: &str, original: &str) -> bool {
    let more = name
        .strip_prefix(original)
        .and_then(|more| more.chars().next());
    more.is_some_and(|c| !c.is_ascii_digit())
}

impl Camera {
    fn photo(&self, photo: &Photo) -> &Taken {
        let name = base(photo);
        (self.photos.iter())
            .find(|taken| taken.name == name)
            .expect("each photo was taken")
    }

    /// The bursts that the rules in docs/ui.md give once every photo is read (D-99, D-131). A copy is
    /// named after the frame before it, and has its number or none. When both have the camera's
    /// count, it's the same too. A copy doesn't end a burst. The next
    /// frame joins the burst when its number is higher, and the camera's count shows it's from the
    /// same burst. Any other photo with no number ends the burst. One frame isn't a burst, even with
    /// a copy. Duplicates aren't in `photos`.
    fn expected(&self) -> Vec<Group> {
        let mut groups = Vec::new();
        let mut group: Group = Vec::new();
        let end = |group: &mut Group, groups: &mut Vec<Group>| {
            if group.iter().filter(|(_, copy)| !copy).count() > 1 {
                groups.push(group.clone());
            }
            group.clear();
        };
        let mut original: Option<&Taken> = None;
        let mut last: Option<&Taken> = None;
        for photo in &self.photos {
            let is_copy = original.is_some_and(|original| {
                is_named_after(&photo.name, &original.name)
                    && photo.frame.is_none_or(|frame| {
                        original.frame.is_some_and(|of| {
                            let counts = [of.image_count, frame.image_count];
                            of.number == frame.number
                                && (counts.contains(&None) || counts[0] == counts[1])
                        })
                    })
            });
            if is_copy {
                group.push((photo.name.clone(), true));
                continue;
            }
            original = Some(photo);
            let Some(frame) = photo.frame else {
                end(&mut group, &mut groups);
                last = None;
                continue;
            };
            let joins = last.is_some_and(|last| {
                last.frame.unwrap().number < frame.number
                    && (!self.counted || last.burst == photo.burst)
            });
            if !joins {
                end(&mut group, &mut groups);
            }
            group.push((photo.name.clone(), false));
            last = Some(photo);
        }
        end(&mut group, &mut groups);
        groups
    }
}

/// The runs that `bursts` finds among the `photos`, every one of them read or only those the camera
/// says, checked against the rules that hold for any run. Gives each run's photos, and whether it's
/// known to be a burst.
fn runs(
    camera: &Camera,
    photos: &[Photo],
    all_read: bool,
) -> Result<Vec<(Group, bool)>, TestCaseError> {
    let known = |photo: &Photo| {
        let taken = camera.photo(photo);
        (all_read || taken.read).then_some(taken.frame)
    };
    let order: Vec<&Photo> = photos.iter().filter(|p| !p.is_duplicate()).collect();
    let place = |photo: &Photo| order.iter().position(|p| std::ptr::eq(*p, photo));
    let mut used = BTreeSet::new();
    let mut runs = Vec::new();
    for run in bursts(photos, known) {
        let places: Vec<Option<usize>> = run.photos.iter().map(|m| place(m.photo)).collect();
        // A run is photos next to each other in the folder, with no duplicate, each in one run at
        // most.
        let first = places[0].expect("a run takes no duplicate");
        let next: Vec<Option<usize>> = (first..first + places.len()).map(Some).collect();
        prop_assert_eq!(&places, &next, "{:?}", run);
        for &place in &places {
            prop_assert!(used.insert(place), "{place:?} is in two runs");
        }
        let group = (run.photos.iter()).map(|m| (base(m.photo), m.is_copy));
        runs.push((group.collect(), run.is_burst));
    }
    Ok(runs)
}

fn bursts_hold(camera: &Camera) -> Result<(), TestCaseError> {
    let files = files_of(&camera.photos);
    let photos = pair(files.clone());
    let full = runs(camera, &photos, true)?;
    prop_assert!(full.iter().all(|(_, is_burst)| *is_burst), "{full:?}");
    let groups: Vec<Group> = full.into_iter().map(|(group, _)| group).collect();
    prop_assert_eq!(&groups, &camera.expected(), "once every photo is read");
    // A burst shows once all of its frames and the photos next to them are read (docs/ui.md), and
    // only a burst shows.
    let partly = runs(camera, &photos, false)?;
    for (run, is_burst) in &partly {
        if *is_burst {
            prop_assert!(groups.contains(run), "{run:?} isn't a burst");
        }
    }
    let order: Vec<&Taken> = (photos.iter())
        .filter(|photo| !photo.is_duplicate())
        .map(|photo| camera.photo(photo))
        .collect();
    for group in &groups {
        let start = order
            .iter()
            .position(|taken| taken.name == group[0].0)
            .unwrap();
        let end = start + group.len();
        let mut from = start.saturating_sub(1);
        // The photo before may be an edited copy, and the burst would then go on from the frame before
        // it (D-131). So that frame has to be read too.
        if from > 0 && is_named_after(&order[from].name, &order[from - 1].name) {
            from -= 1;
        }
        let around = &order[from..(end + 1).min(order.len())];
        if around.iter().all(|taken| taken.read) {
            let shows = partly.contains(&(group.clone(), true));
            prop_assert!(shows, "{group:?} doesn't show in {partly:?}");
        }
    }
    // Until then, each burst is in one run that may grow, as `Run` says. A run that isn't known to be
    // a burst doesn't show, and may take a copy for a frame until the frame is read.
    for group in &groups {
        let names = |group: &[(String, bool)]| group.iter().map(|(name, _)| name.clone()).collect();
        let group: Vec<String> = names(group);
        let within = (partly.iter()).any(|(run, _)| {
            let run: Vec<String> = names(run);
            run.windows(group.len())
                .any(|part| part == group.as_slice())
        });
        prop_assert!(within, "{group:?} is split in {partly:?}");
    }
    let mixed = pair(camera.mix.apply(&files));
    prop_assert_eq!(
        runs(camera, &mixed, false)?,
        partly,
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

    #[test]
    fn bursts_are_those_of_the_rules_however_much_is_read(camera in camera()) {
        bursts_hold(&camera)?;
    }
}
