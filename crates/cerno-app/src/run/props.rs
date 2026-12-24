//! Property tests of Apply (#231). Each case makes a small shoot of RAF, JPEG and sidecar files in a
//! temp folder, with marks, move targets and files already in the targets. Then it applies the marks
//! as the window does, with a trash of its own. Whatever the case, each file is in exactly one place
//! afterwards, no file was written over, and each sidecar went with its photo.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use cerno_core::{MoveTarget, Scan, scan_folder, target_folder, write_mark};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::*;
use crate::cases;
use crate::marks::Marks;
use crate::plan::Source;

/// The base names photos may have. Two differ only in letter case, and one starts like another.
const BASES: [&str; 4] = ["a", "A", "b", "ab"];
/// The extensions of a photo's files. Two of a kind make one of them a duplicate (D-72).
const IMAGES: [&str; 5] = ["raf", "RAF", "jpg", "JPG", "jpeg"];
/// The folders the photos are in, under the temp folder.
const SHOOTS: [&str; 2] = ["shoot", "shoot/sub"];
/// What a mark moves a photo to. `./picks/` is `./picks` written another way, and `./sub` holds
/// photos of its own. `FULL` stands for a full path in the temp folder, and `SHOOT` for the full path
/// of the shoot, which is the own folder of some photos.
const TARGETS: [&str; 6] = ["./picks", "./picks/", "./sub", "~/best", FULL, SHOOT];
const FULL: &str = "full path";
const SHOOT: &str = "shoot's path";
/// Folders that the targets lead to, where files are put before Apply for photos that aren't marked
/// for a move.
const FILLED: [&str; 5] = [
    "shoot/picks",
    "shoot/sub/picks",
    "shoot/sub/sub",
    "home/best",
    "elsewhere/full",
];

/// A sidecar written by another app, which keeps its file when Cerno takes the mark out.
const THEIRS: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:dc="http://purl.org/dc/elements/1.1/">
   <dc:subject><rdf:Bag><rdf:li>TAG</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

/// What another app wrote to the sidecar at `file`, with its path to tell it from the others.
fn theirs(file: &Path) -> String {
    THEIRS.replace("TAG", &file.display().to_string())
}

/// The files of one base name in one folder.
#[derive(Debug, Clone)]
struct Spec {
    shoot: usize,
    base: &'static str,
    images: Vec<&'static str>,
    /// The extension of another app's sidecar, when it has one.
    theirs: Option<&'static str>,
    /// None for no mark, then the trash, or the target with this index.
    mark: Option<Option<usize>>,
    /// The photo is left out of the plan, and keeps its mark.
    left_out: bool,
}

#[derive(Debug, Clone)]
struct Case {
    specs: Vec<Spec>,
    /// Files put in a target folder before Apply. Each is by a spec's index, and goes in the folder
    /// that the spec's mark moves its photo to. It takes the photo's base name, or the one given, and
    /// the extension.
    filled: Vec<(usize, Option<&'static str>, &'static str)>,
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        0..SHOOTS.len(),
        select(&BASES[..]),
        subsequence(&IMAGES[..], 1..=2),
        prop::option::of(select(&["xmp", "XMP"][..])),
        prop::option::weighted(0.8, prop::option::of(0..TARGETS.len())),
        prop::bool::weighted(0.15),
    )
        .prop_map(|(shoot, base, images, theirs, mark, left_out)| Spec {
            shoot,
            base,
            images,
            theirs,
            mark,
            left_out,
        })
}

fn case() -> impl Strategy<Value = Case> {
    let filled = (
        0..8usize,
        prop::option::of(select(&BASES[..])),
        select(&["raf", "RAF", "jpg", "JPG", "jpeg", "xmp"][..]),
    );
    (
        prop::collection::vec(spec(), 1..8),
        prop::collection::vec(filled, 0..6),
    )
        .prop_map(|(specs, filled)| Case { specs, filled })
}

/// Writes a file that isn't there yet. A disk that ignores letter case may have it under another
/// spelling, and then it's left out.
fn put(path: &Path, text: &str) {
    match fs::File::create_new(path) {
        Ok(mut file) => file.write_all(text.as_bytes()).unwrap(),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// Every file under `folder`, by its full path, and what it holds. Hidden ones too, so a temp file
/// left behind shows.
fn files(folder: &Path, found: &mut BTreeMap<PathBuf, Vec<u8>>) {
    for entry in fs::read_dir(folder).into_iter().flatten() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            files(&path, found);
        } else {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
}

/// The files in the trash, by where each one was, and what it holds now.
fn trashed(trash: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut notes = BTreeMap::new();
    files(&trash.join("info"), &mut notes);
    let mut kept = BTreeMap::new();
    files(&trash.join("files"), &mut kept);
    assert_eq!(notes.len(), kept.len(), "each file in the trash has a note");
    let mut found = BTreeMap::new();
    for (note, text) in notes {
        let text = String::from_utf8(text).unwrap();
        let from = text.lines().find_map(|line| line.strip_prefix("Path="));
        let from = unescape(from.expect("the note says where the file was"));
        let name = note.file_stem().unwrap();
        let file = trash.join("files").join(name);
        found.insert(from, kept[&file].clone());
    }
    found
}

/// A path as the trash's note writes it, with `%` and two hex digits for some bytes.
fn unescape(text: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(hex, 16).unwrap());
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    PathBuf::from(std::ffi::OsString::from_vec(out))
}

/// Whether a sidecar was written by another app, and so keeps its file without its mark.
fn is_theirs(text: &[u8]) -> bool {
    text.windows(10).any(|w| w == b"dc:subject")
}

/// Where a photo's files are after Apply.
#[derive(Debug, PartialEq)]
enum Fate {
    Stayed,
    /// Moved to this folder. For its own folder, only the mark came out of its sidecar.
    Moved(PathBuf),
    Trashed,
}

/// Says that the file at `path` should hold `text` after Apply. Two files can't be in one place.
fn claim(
    expected: &mut BTreeMap<PathBuf, Vec<u8>>,
    path: &Path,
    text: Vec<u8>,
) -> Result<(), TestCaseError> {
    let had = expected.insert(path.to_owned(), text);
    prop_assert!(had.is_none(), "two files went to {}", path.display());
    Ok(())
}

/// The mark of a spec's photo, with the folders of the temp folder `root`.
fn mark_of(spec: &Spec, root: &Path) -> Option<Mark> {
    let to = match spec.mark? {
        None => return Some(Mark::Delete),
        Some(t) if TARGETS[t] == FULL => root.join("elsewhere/full").to_str()?.to_owned(),
        Some(t) if TARGETS[t] == SHOOT => root.join("shoot").to_str()?.to_owned(),
        Some(t) => TARGETS[t].to_owned(),
    };
    Some(Mark::Move(to))
}

/// Makes the case's files under `root`, and gives each photo's mark.
fn make(case: &Case, root: &Path) -> BTreeMap<PathBuf, Mark> {
    let home = root.join("home");
    for folder in ["shoot/sub", "home", "elsewhere"] {
        fs::create_dir_all(root.join(folder)).unwrap();
    }
    for &(i, base, ext) in &case.filled {
        let spec = &case.specs[i % case.specs.len()];
        let from = root.join(SHOOTS[spec.shoot]);
        let folder = match mark_of(spec, root) {
            Some(Mark::Move(to)) => target_folder(&to, &from, Some(&home)).ok(),
            _ => None,
        };
        let folder = folder.unwrap_or_else(|| root.join(FILLED[i % FILLED.len()]));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{}.{ext}", base.unwrap_or(spec.base)));
        let text = match ext {
            "xmp" => theirs(&file),
            _ => format!("filled {}", file.display()),
        };
        put(&file, &text);
    }
    let mut seen = BTreeSet::new();
    let specs = case.specs.iter().filter(|s| seen.insert((s.shoot, s.base)));
    let specs: Vec<&Spec> = specs.collect();
    for spec in &specs {
        let folder = root.join(SHOOTS[spec.shoot]);
        for ext in &spec.images {
            let file = folder.join(format!("{}.{ext}", spec.base));
            put(&file, &format!("image {}", file.display()));
        }
        if let Some(ext) = spec.theirs {
            let file = folder.join(format!("{}.{ext}", spec.base));
            put(&file, &theirs(&file));
        }
    }
    let mut marks = BTreeMap::new();
    for spec in specs {
        let Some(mark) = mark_of(spec, root) else {
            continue;
        };
        let folder = root.join(SHOOTS[spec.shoot]);
        let photos = scan_folder(&folder).unwrap();
        let photo = photos
            .iter()
            .find(|p| p.base() == spec.base && !p.is_duplicate());
        // A disk that ignores letter case may give the sidecar to another photo (D-93).
        if let Some(photo) = photo
            && write_mark(photo, Some(&mark)).is_ok()
        {
            marks.insert(photo.key().unwrap().to_owned(), mark);
        }
    }
    marks
}

fn apply_keeps_every_file(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let home = root.join("home");
    let made = make(case, &root);
    let shoot = root.join("shoot");
    let mut scan = Scan::start(shoot.clone(), || {});
    while scan.wait() {}
    let rows = list::rows(scan.scanned(), &shoot);
    let mut before = BTreeMap::new();
    files(&root, &mut before);

    let ctx = egui::Context::default();
    let mut marks = Marks::new(&ctx);
    for row in &rows {
        marks.read_now(row);
    }
    let targets = [("Picks", "./picks"), ("Best", "~/best")].map(|(name, folder)| MoveTarget {
        name: name.into(),
        folder: folder.into(),
    });
    let mut plan = Plan::default();
    plan.update(&Source {
        shown: &rows,
        in_view: &rows,
        all: &rows,
        marks: &marks,
        targets: &targets,
        with_others: true,
    });
    let left_out: BTreeSet<&str> = (case.specs.iter())
        .filter(|s| s.left_out)
        .map(|s| s.base)
        .collect();
    for row in &rows {
        if left_out.contains(row.name.as_str()) && plan.included().any(|p| p.row.key == row.key) {
            plan.toggle(&row.key);
        }
    }
    let planned: BTreeSet<PathBuf> = plan.included().map(|p| p.row.key.clone()).collect();
    let places = Places {
        trash: Some(Trash::in_folder(root.join("Trash"))),
        home: Some(home.clone()),
    };
    let mut run = Run::start(&ctx, &plan, places, marks.when_written());
    let outcome = run.task.wait().unwrap().unwrap();
    drop(marks);

    let mut after = BTreeMap::new();
    files(&root, &mut after);
    after.retain(|path, _| !path.starts_with(root.join("Trash")));
    let in_trash = trashed(&root.join("Trash"));

    // What each original file should be now, by where it is.
    let mut expected: BTreeMap<PathBuf, Vec<u8>> = BTreeMap::new();
    let mut expected_trash = BTreeSet::new();
    let mut owned = BTreeSet::new();
    for row in &rows {
        let photo = &row.photo;
        let files: Vec<&Path> = photo.files().collect();
        owned.extend(files.iter().map(|f| f.to_path_buf()));
        let sidecar = photo.sidecar();
        let from = row.key.parent().unwrap();
        let mark = made.get(&row.key);
        let at = |folder: &Path, file: &Path| folder.join(file.file_name().unwrap());
        let moved_to = |folder: &Path| {
            files.iter().all(|f| {
                let there = after.get(&at(folder, f));
                match Some(*f) == sidecar {
                    // Cerno's own holds nothing more once the mark is out, so it goes (D-42).
                    // Another app's keeps the rest.
                    true => there.is_some() == is_theirs(&before[*f]),
                    false => there == Some(&before[*f]),
                }
            })
        };
        // Another photo may have come to its place since.
        let gone_from_here = files.iter().all(|f| after.get(*f) != Some(&before[*f]));
        let fate = if files.iter().all(|f| after.get(*f) == Some(&before[*f])) {
            Fate::Stayed
        } else if files.iter().all(|f| in_trash.get(*f) == Some(&before[*f])) && gone_from_here {
            Fate::Trashed
        } else {
            let target = match mark {
                Some(Mark::Move(to)) => target_folder(to, from, Some(&home)).ok(),
                _ => None,
            };
            match target {
                Some(folder) if folder == from && moved_to(&folder) => Fate::Moved(folder),
                Some(folder) if gone_from_here && moved_to(&folder) => Fate::Moved(folder),
                _ => {
                    let now: Vec<_> = (files.iter())
                        .map(|f| (f, after.contains_key(*f), in_trash.contains_key(*f)))
                        .collect();
                    return Err(TestCaseError::fail(format!(
                        "{} is split up or changed: {now:?}",
                        row.key.display()
                    )));
                }
            }
        };
        let in_plan = planned.contains(&row.key);
        let allowed = match (&fate, mark) {
            (Fate::Stayed, _) => true,
            (_, _) if !in_plan || row.duplicate => false,
            (Fate::Trashed, Some(Mark::Delete)) => true,
            (Fate::Moved(_), Some(Mark::Move(_))) => true,
            _ => false,
        };
        prop_assert!(allowed, "{} was {fate:?} with {mark:?}", row.key.display());
        prop_assert_eq!(
            outcome.gone.contains(&row.key),
            fate != Fate::Stayed,
            "{} {:?}",
            row.key.display(),
            fate
        );
        for file in &files {
            match &fate {
                Fate::Stayed => {
                    claim(&mut expected, file, before[*file].clone())?;
                }
                Fate::Trashed => {
                    expected_trash.insert(file.to_path_buf());
                }
                Fate::Moved(folder) => {
                    let there = at(folder, file);
                    // Another app's sidecar is as it was before Cerno marked the photo.
                    let text = match Some(*file) == sidecar {
                        true => theirs(file).into_bytes(),
                        false => before[*file].clone(),
                    };
                    if after.contains_key(&there) {
                        claim(&mut expected, &there, text)?;
                    }
                }
            }
        }
    }
    // Files that are no photo's stay as they were.
    for (path, text) in &before {
        if !owned.contains(path) {
            claim(&mut expected, path, text.clone())?;
        }
    }
    let now: BTreeSet<&PathBuf> = after.keys().collect();
    let want: BTreeSet<&PathBuf> = expected.keys().collect();
    prop_assert_eq!(now, want, "the files after Apply");
    for (path, text) in &expected {
        prop_assert_eq!(&after[path], text, "{} changed", path.display());
    }
    let trash: BTreeSet<&PathBuf> = in_trash.keys().collect();
    prop_assert_eq!(
        trash,
        expected_trash.iter().collect(),
        "the files in the trash"
    );
    Ok(())
}

proptest! {
    #![proptest_config(cases::config(256))]

    #[test]
    fn apply_puts_each_file_in_one_place_and_writes_over_none(case in case()) {
        apply_keeps_every_file(&case)?;
    }
}
