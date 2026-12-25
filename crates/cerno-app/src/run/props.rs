//! Property tests of Apply (#231). Each case makes a small shoot of RAF, JPEG and sidecar files in a
//! temp folder, with marks, move targets and files already in the targets. Then it applies the marks
//! as the window does, with a trash of its own. Whatever the case, each file is in exactly one place
//! afterwards, no file was written over, and each sidecar went with its photo.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use cerno_core::{MoveTarget, Scan, scan_folder, target_folder, write_mark};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::*;
use crate::list::Row;
use crate::marks::Marks;
use crate::plan::Source;

/// The base names photos may have. Two differ only in letter case, and one starts like another.
const BASES: [&str; 4] = ["a", "A", "b", "ab"];
/// The extensions of a photo's files. Two of a kind make one of them a duplicate (D-72). A
/// view-only file is an item of its own, which always stays (D-180).
const IMAGES: [&str; 13] = [
    "raf", "RAF", "jpg", "JPG", "jpeg", "jpe", "jfif", "gif", "png", "webp", "svg", "bmp", "ico",
];
/// The extensions of the files already in a target folder.
const FILLED_WITH: [&str; 8] = ["raf", "RAF", "jpg", "JPG", "jpeg", "jpe", "jfif", "xmp"];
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

/// Whether a sidecar was written by another app, and so keeps its file without its mark.
fn is_theirs(text: &[u8]) -> bool {
    let tag = b"dc:subject";
    text.windows(tag.len()).any(|w| w == tag)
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
    /// One for each base name in each folder.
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
        select(&FILLED_WITH[..]),
    );
    (
        prop::collection::vec(spec(), 1..8),
        prop::collection::vec(filled, 0..6),
    )
        .prop_map(|(mut specs, filled)| {
            let mut seen = BTreeSet::new();
            specs.retain(|s| seen.insert((s.shoot, s.base)));
            Case { specs, filled }
        })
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

/// Every file under `folder`, apart from those in `skip`, by its full path, and what it holds. Hidden
/// ones too, so a temp file left behind shows.
fn files(folder: &Path, skip: Option<&Path>) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten() {
        let entry = entry.unwrap();
        let path = entry.path();
        if !entry.file_type().unwrap().is_dir() {
            found.insert(path.clone(), fs::read(&path).unwrap());
        } else if Some(path.as_path()) != skip {
            found.extend(files(&path, skip));
        }
    }
    found
}

/// The files in the trash, by where each one was, and what it holds now.
fn trashed(trash: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let notes = files(&trash.join("info"), None);
    let kept = files(&trash.join("files"), None);
    assert_eq!(notes.len(), kept.len(), "each file in the trash has a note");
    let mut found = BTreeMap::new();
    for (note, text) in notes {
        let text = String::from_utf8(text).unwrap();
        let from = text.lines().find_map(|line| line.strip_prefix("Path="));
        let from = unescape(from.expect("the note says where the file was"));
        let file = trash.join("files").join(note.file_stem().unwrap());
        found.insert(from, kept[&file].clone());
    }
    found
}

/// A path as the trash's note writes it, with `%` and two hex digits for some bytes.
fn unescape(text: &str) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut bytes = text.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'%' => {
                let hex = [bytes.next().unwrap(), bytes.next().unwrap()];
                u8::from_str_radix(std::str::from_utf8(&hex).unwrap(), 16).unwrap()
            }
            b => b,
        });
    }
    PathBuf::from(std::ffi::OsString::from_vec(out))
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

/// The folder a photo in `from` goes to for `mark`, when it's a move that can be made.
fn target_of(mark: Option<&Mark>, from: &Path, home: &Path) -> Option<PathBuf> {
    match mark {
        Some(Mark::Move(to)) => target_folder(to, from, Some(home)).ok(),
        _ => None,
    }
}

/// Whether the disk that holds `root` ignores letter case, as a Mac's does.
fn ignores_case(root: &Path) -> bool {
    root.join("SHOOT").exists()
}

/// Whether a photo with the base name `base` couldn't go to `folder`, since the folder had a file that
/// would pair with it or be its sidecar. That file was there before Apply, or came during it. One
/// that was there before may have gone to the trash or a target since.
fn is_blocked(folder: &Path, base: &OsStr, root: &Path, applied: &Applied) -> bool {
    let same = |stem: &OsStr| match ignores_case(root) {
        true => stem.eq_ignore_ascii_case(base),
        false => stem == base,
    };
    let mut files = applied.before.keys().chain(applied.after.keys());
    files.any(|file| file.parent() == Some(folder) && file.file_stem().is_some_and(same))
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
        let folder = target_of(mark_of(spec, root).as_ref(), &from, &home)
            .unwrap_or_else(|| root.join(FILLED[i % FILLED.len()]));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join(format!("{}.{ext}", base.unwrap_or(spec.base)));
        let text = match ext {
            "xmp" => theirs(&file),
            _ => format!("filled {}", file.display()),
        };
        put(&file, &text);
    }
    for spec in &case.specs {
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
    let photos = SHOOTS.map(|shoot| scan_folder(&root.join(shoot)).unwrap());
    let mut marks = BTreeMap::new();
    for spec in &case.specs {
        let Some(mark) = mark_of(spec, root) else {
            continue;
        };
        let photo = photos[spec.shoot]
            .iter()
            .find(|p| p.base() == spec.base && p.can_be_marked());
        let Some(photo) = photo else {
            continue;
        };
        match write_mark(photo, Some(&mark)) {
            Ok(_) => {
                marks.insert(photo.key().unwrap().to_owned(), mark);
            }
            // A disk that ignores letter case gives both the sidecar of the one before (D-93).
            Err(_) if ignores_case(root) => {}
            Err(e) => panic!("{}: {e}", photo.base().display()),
        }
    }
    marks
}

/// A case after Apply.
struct Applied {
    rows: Vec<Row>,
    /// Each photo's mark, by its row's key.
    marks: BTreeMap<PathBuf, Mark>,
    /// The rows in the plan, by their keys.
    planned: BTreeSet<PathBuf>,
    /// Every file before Apply, and what it held.
    before: BTreeMap<PathBuf, Vec<u8>>,
    /// Every file outside the trash after Apply.
    after: BTreeMap<PathBuf, Vec<u8>>,
    /// The files in the trash, by where they were.
    in_trash: BTreeMap<PathBuf, Vec<u8>>,
    outcome: Outcome,
}

/// Makes the case's files under `root`, and applies the marks as the window does.
fn apply(case: &Case, root: &Path) -> Applied {
    let made = make(case, root);
    let shoot = root.join("shoot");
    let mut scan = Scan::start(shoot.clone(), || {});
    while scan.wait() {}
    let rows = list::rows(scan.scanned(), &shoot);
    let before = files(root, None);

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
    let left_out: BTreeSet<(PathBuf, &str)> = (case.specs.iter())
        .filter(|s| s.left_out)
        .map(|s| (root.join(SHOOTS[s.shoot]), s.base))
        .collect();
    for row in &rows {
        let spec = (row.key.parent().unwrap().to_owned(), row.name.as_str());
        if left_out.contains(&spec) && plan.included().any(|p| p.row.key == row.key) {
            plan.toggle(&row.key);
        }
    }
    let planned = plan.included().map(|p| p.row.key.clone()).collect();
    let places = Places {
        trash: Some(Trash::in_folder(root.join("Trash"))),
        home: Some(root.join("home")),
    };
    let mut run = Run::start(&ctx, &plan, places, marks.when_written());
    let outcome = run.task.wait().unwrap().unwrap();
    Applied {
        rows,
        marks: made,
        planned,
        before,
        after: files(root, Some(&root.join("Trash"))),
        in_trash: trashed(&root.join("Trash")),
        outcome,
    }
}

/// Where a photo's files are after Apply.
#[derive(Debug, PartialEq)]
enum Fate {
    Stayed,
    /// Moved to this folder. For its own folder, only the mark came out of its sidecar.
    Moved(PathBuf),
    Trashed,
}

/// What the photo's `file` holds once the photo has moved, or None when it should be gone. Its own
/// files are as they were. Cerno's own sidecar holds nothing more once the mark is out, so it goes
/// (D-42). Another app's is as it was before Cerno marked the photo.
fn after_move(file: &Path, photo: &Photo, before: &BTreeMap<PathBuf, Vec<u8>>) -> Option<Vec<u8>> {
    match Some(file) == photo.sidecar() {
        false => Some(before[file].clone()),
        true => is_theirs(&before[file]).then(|| theirs(file).into_bytes()),
    }
}

/// The name `file` has in `folder`.
fn moved(folder: &Path, file: &Path) -> PathBuf {
    folder.join(file.file_name().unwrap())
}

/// Where the row's photo went. An error when its files are split up or changed.
fn fate_of(row: &Row, applied: &Applied, home: &Path) -> Result<Fate, TestCaseError> {
    let Applied {
        before,
        after,
        in_trash,
        ..
    } = applied;
    let files: Vec<&Path> = row.photo.files().collect();
    let from = row.key.parent().unwrap();
    let same =
        |now: &BTreeMap<PathBuf, Vec<u8>>| files.iter().all(|f| now.get(*f) == Some(&before[*f]));
    // Another photo may have come to its place since.
    let gone_from_here = files.iter().all(|f| after.get(*f) != Some(&before[*f]));
    let moved_to = |folder: &Path| {
        let now = |f: &Path| after.get(&moved(folder, f)).cloned();
        files
            .iter()
            .all(|f| now(f) == after_move(f, &row.photo, before))
    };
    if same(after) {
        return Ok(Fate::Stayed);
    }
    if same(in_trash) && gone_from_here {
        return Ok(Fate::Trashed);
    }
    match target_of(applied.marks.get(&row.key), from, home) {
        Some(folder) if (folder == from || gone_from_here) && moved_to(&folder) => {
            Ok(Fate::Moved(folder))
        }
        _ => {
            let now: Vec<_> = (files.iter())
                .map(|f| (f, after.contains_key(*f), in_trash.contains_key(*f)))
                .collect();
            let key = row.key.display();
            Err(TestCaseError::fail(format!(
                "{key} is split up or changed: {now:?}"
            )))
        }
    }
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

fn apply_keeps_every_file(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let applied = apply(case, &root);
    let Applied { before, after, .. } = &applied;

    // What each file should hold after Apply, by where it should be.
    let mut expected = BTreeMap::new();
    let mut expected_trash = BTreeSet::new();
    let mut owned = BTreeSet::new();
    for row in &applied.rows {
        let fate = fate_of(row, &applied, &root.join("home"))?;
        let mark = applied.marks.get(&row.key);
        let in_plan = applied.planned.contains(&row.key) && !row.duplicate;
        let went = matches!(
            (&fate, mark),
            (Fate::Trashed, Some(Mark::Delete)) | (Fate::Moved(_), Some(Mark::Move(_)))
        );
        let key = row.key.display();
        prop_assert!(
            fate == Fate::Stayed || (in_plan && went),
            "{key} was {fate:?} with {mark:?}"
        );
        let gone = applied.outcome.gone.contains(&row.key);
        prop_assert_eq!(gone, fate != Fate::Stayed, "{} {:?}", key, fate);
        // A planned photo stays only when a file in its target is in the way. Nothing stops the trash.
        if in_plan && fate == Fate::Stayed {
            let from = row.key.parent().unwrap();
            let target = target_of(mark, from, &root.join("home"));
            let base = row.photo.base();
            let blocked =
                target.is_some_and(|t| t != from && is_blocked(&t, base, &root, &applied));
            prop_assert!(blocked, "{key} stayed with {mark:?}");
        }
        for file in row.photo.files() {
            owned.insert(file.to_owned());
            match &fate {
                Fate::Stayed => claim(&mut expected, file, before[file].clone())?,
                Fate::Trashed => {
                    expected_trash.insert(file.to_owned());
                }
                Fate::Moved(folder) => {
                    if let Some(text) = after_move(file, &row.photo, before) {
                        claim(&mut expected, &moved(folder, file), text)?;
                    }
                }
            }
        }
    }
    let outcome = &applied.outcome;
    let done = outcome.gone.len() + outcome.failed.len();
    prop_assert_eq!(
        done,
        applied.planned.len(),
        "each planned photo went or failed"
    );
    // Files that are no photo's stay as they were.
    for (path, text) in before {
        if !owned.contains(path) {
            claim(&mut expected, path, text.clone())?;
        }
    }
    let (now, want): (BTreeSet<_>, BTreeSet<_>) =
        (after.keys().collect(), expected.keys().collect());
    prop_assert_eq!(now, want, "the files after Apply");
    for (path, text) in &expected {
        prop_assert_eq!(&after[path], text, "{} changed", path.display());
    }
    let trash: BTreeSet<&PathBuf> = applied.in_trash.keys().collect();
    prop_assert_eq!(
        trash,
        expected_trash.iter().collect(),
        "the files in the trash"
    );
    Ok(())
}

proptest! {
    // Each try at a smaller case writes its files again, so a long hunt would take minutes.
    // `PROPTEST_CASES` gives another number of cases.
    #![proptest_config(ProptestConfig {
        cases: 256,
        max_shrink_iters: 512,
        ..ProptestConfig::default()
    })]

    #[test]
    fn apply_puts_each_file_in_one_place_and_writes_over_none(case in case()) {
        apply_keeps_every_file(&case)?;
    }
}
