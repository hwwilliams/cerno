//! Property tests of export names (#231). Each case makes a small shoot in a temp folder, picks a
//! name pattern, an output folder and what to do with a name that's taken, and exports every photo as
//! the dialog does. Whatever the case, an export never takes one of a photo's own files, and never
//! takes a name the next scan would give a photo (D-45).

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use cerno_core::{ExportFolder, Folder, Mark, Scan, Settings, scan_tree, write_mark};
use proptest::prelude::*;
use proptest::sample::{select, subsequence};

use super::*;
use crate::details::Details;
use crate::export_dialog::{NameCache, Picked, Plan, Which, Window};
use crate::list::{self, Row};
use crate::marks::Marks;
use crate::selection::Selection;
use crate::show::Show;
use crate::thumbs::tests::jpeg;

/// The base names photos may have. Two differ only in letter case, and one is a name that a number
/// added to `a` would give.
const BASES: [&str; 5] = ["a", "A", "b", "ab", "a_2"];
/// The extensions of a photo's files. Two of a kind make one of them a duplicate (D-72).
const IMAGES: [&str; 5] = ["raf", "RAF", "jpg", "JPG", "jpeg"];
/// The folders the photos are in, under the temp folder.
const SHOOTS: [&str; 2] = ["shoot", "shoot/sub"];
/// The parts a name pattern is made of. Some are a photo's base name, or the default preset's name in
/// the case `{preset}` gives it.
const PARTS: [&str; 10] = [
    "{name}", "{n}", "{preset}", "{date}", "a", "A", "b", "_2", "-", "share",
];
/// The output folders. `./` is each photo's own folder, `./export` is the export folder that
/// Settings has by default, and `./sub` holds photos. `./alias` is a link to `sub` from the shoot's
/// folder. `FULL` stands for a full path in the temp folder.
const OUTPUTS: [&str; 5] = ["./export", "./", "./sub", "./alias", FULL];
const FULL: &str = "full path";
/// Folders that may hold files before the export, where the output folders lead.
const FILLED: [&str; 4] = ["shoot/export", "shoot/sub/export", "shoot/sub/sub", "out"];

#[derive(Debug, Clone)]
struct Spec {
    shoot: usize,
    base: &'static str,
    images: Vec<&'static str>,
    /// The photo has a sidecar, with a mark in it.
    marked: bool,
}

#[derive(Debug, Clone)]
struct Case {
    /// One for each base name in each folder.
    specs: Vec<Spec>,
    /// Files in the folders of `FILLED` before the export: the folder's index, the base name and the
    /// extension.
    filled: Vec<(usize, &'static str, &'static str)>,
    pattern: String,
    output: usize,
    if_exists: IfExists,
    /// Settings add a number to a name that two photos would get, or keep Export off.
    numbered: bool,
}

fn spec() -> impl Strategy<Value = Spec> {
    (
        0..SHOOTS.len(),
        select(&BASES[..]),
        subsequence(&IMAGES[..], 1..=2),
        prop::bool::weighted(0.3),
    )
        .prop_map(|(shoot, base, images, marked)| Spec {
            shoot,
            base,
            images,
            marked,
        })
}

fn case() -> impl Strategy<Value = Case> {
    let filled = (
        0..FILLED.len(),
        select(&BASES[..]),
        select(&["jpg", "JPG", "raf"][..]),
    );
    let pattern = prop::collection::vec(select(&PARTS[..]), 1..4).prop_map(|parts| parts.concat());
    let if_exists = select(&[IfExists::Number, IfExists::Skip, IfExists::Replace][..]);
    (
        prop::collection::vec(spec(), 1..7),
        prop::collection::vec(filled, 0..4),
        pattern,
        0..OUTPUTS.len(),
        if_exists,
        prop::bool::weighted(0.8),
    )
        .prop_map(
            |(mut specs, filled, pattern, output, if_exists, numbered)| {
                let mut seen = BTreeSet::new();
                specs.retain(|s| seen.insert((s.shoot, s.base)));
                Case {
                    specs,
                    filled,
                    pattern,
                    output,
                    if_exists,
                    numbered,
                }
            },
        )
}

/// Writes a file that isn't there yet. A disk that ignores letter case may have it under another
/// spelling, and then it's left out.
fn put(path: &Path, bytes: &[u8]) {
    match fs::File::create_new(path) {
        Ok(mut file) => file.write_all(bytes).unwrap(),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// Every file under `folder`, by its full path, and what it holds. Links are left out, so each file
/// counts once.
fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(files(&path));
        } else if kind.is_file() {
            found.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    found
}

/// Every photo a scan of `root` finds, by its key.
fn photos(root: &Path) -> BTreeMap<PathBuf, Photo> {
    fn add(folder: &Folder, found: &mut BTreeMap<PathBuf, Photo>) {
        for photo in folder.photos() {
            found.insert(photo.key().unwrap().to_owned(), photo.clone());
        }
        folder.children().iter().for_each(|child| add(child, found));
    }
    let mut found = BTreeMap::new();
    add(&scan_tree(root).unwrap(), &mut found);
    found
}

/// What a file with the extension `ext` holds: a small JPEG, or a RAF that can't be read. A photo
/// then starts from its JPEG, or fails.
fn image(ext: &str) -> Vec<u8> {
    match ext.eq_ignore_ascii_case("raf") {
        true => b"not a raw".to_vec(),
        false => jpeg(24, 16),
    }
}

/// Makes the case's files under `root`.
fn make(case: &Case, root: &Path) {
    fs::create_dir_all(root.join("shoot/sub")).unwrap();
    std::os::unix::fs::symlink("sub", root.join("shoot/alias")).unwrap();
    for &(folder, base, ext) in &case.filled {
        let folder = root.join(FILLED[folder]);
        fs::create_dir_all(&folder).unwrap();
        put(&folder.join(format!("{base}.{ext}")), &image(ext));
    }
    for spec in &case.specs {
        let folder = root.join(SHOOTS[spec.shoot]);
        for ext in &spec.images {
            put(&folder.join(format!("{}.{ext}", spec.base)), &image(ext));
        }
    }
    let photos = SHOOTS.map(|shoot| cerno_core::scan_folder(&root.join(shoot)).unwrap());
    for spec in case.specs.iter().filter(|s| s.marked) {
        let photo = photos[spec.shoot]
            .iter()
            .find(|p| p.base() == spec.base && !p.is_duplicate());
        // A disk that ignores letter case gives two photos one sidecar (D-93).
        if let Some(photo) = photo {
            let _ = write_mark(photo, Some(&Mark::Delete));
        }
    }
}

/// Reads every row's details, as the window does in the background, until each one's date is known.
fn read_dates(details: &mut Details, rows: &[Row]) {
    details.want_all(rows.iter().map(|row| (row.key.as_path(), &row.photo)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while !rows.iter().all(|row| details.is_done(&row.key)) {
        assert!(Instant::now() < deadline, "the dates never came");
        // As each frame does.
        details.want(std::iter::empty());
        thread::sleep(Duration::from_millis(1));
        details.poll();
    }
}

/// The lower-case base name of `file` in its folder with links followed, as the next scan pairs it on
/// a disk that ignores letter case.
fn name_key(file: &Path) -> (PathBuf, String) {
    let folder = fs::canonicalize(file.parent().unwrap()).unwrap();
    let stem = file.file_stem().unwrap().to_string_lossy().to_lowercase();
    (folder, stem)
}

fn export_keeps_off_the_photos_names(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    make(case, &root);
    let shoot = root.join("shoot");
    let mut scan = Scan::start(shoot.clone(), || {});
    while scan.wait() {}
    let settings = Settings {
        number_repeated_names: case.numbered,
        ..Settings::default()
    };
    let export_folder = ExportFolder::new(&settings.export_folder, None);
    let rows = list::rows_leaving_out(scan.scanned(), &shoot, &export_folder);
    let ctx = egui::Context::default();
    let mut marks = Marks::new(&ctx);
    for row in &rows {
        marks.read_now(row);
    }
    let mut show = Show::default();
    show.set_photos(rows.clone());
    show.update(&marks, &settings.targets);
    let mut details = Details::new(&ctx, None);
    read_dates(&mut details, &rows);
    let selection = Selection::default();
    let window = Window {
        current: rows.first(),
        show: &show,
        selection: &selection,
        marks: &marks,
        details: &details,
        settings: &settings,
        looking: None,
        scanned: scan.scanned(),
        root: &shoot,
        export_folder: &export_folder,
    };
    let output = match OUTPUTS[case.output] {
        FULL => root.join("out").to_str().unwrap().to_owned(),
        output => output.to_owned(),
    };
    let picked = Picked {
        which: Some(Which::All),
        folder: output,
        pattern: case.pattern.clone(),
        if_exists: case.if_exists,
        ..Picked::new(&window)
    };
    let plan = Plan::new(&picked, &window, &mut NameCache::default());
    // Settings keep Export off for some patterns, such as one that gives two photos one name.
    let Some(order) = plan.order(&picked, &window) else {
        return Ok(());
    };
    let jobs = order.jobs.len();
    let before = files(&root);
    let photos_before = photos(&root);
    let protected: BTreeSet<_> = rows.iter().map(|row| name_key(&row.key)).collect();

    let mut run = ExportRun::start(&ctx, order);
    let outcome = run.wait().unwrap().unwrap();
    let after = files(&root);

    let done = outcome.exported + outcome.skipped + outcome.failed.len();
    prop_assert_eq!(done, jobs, "each photo was exported, skipped or failed");
    // Each photo with a JPEG to start from has a name it can take, unless Skip or Replace says
    // otherwise.
    if case.if_exists == IfExists::Number {
        let readable = rows.iter().filter(|row| row.photo.jpg().is_some()).count();
        prop_assert_eq!(outcome.exported, readable, "{:?}", outcome.failed);
    }
    // The photos' own files stay as they were.
    for row in &rows {
        for file in row.photo.files() {
            prop_assert_eq!(after.get(file), before.get(file), "{}", file.display());
        }
    }
    let changed = after
        .iter()
        .filter(|(path, text)| before.get(*path) != Some(*text));
    for (path, _) in changed {
        prop_assert!(
            !protected.contains(&name_key(path)),
            "the export took the name {}",
            path.display()
        );
        if case.if_exists != IfExists::Replace {
            prop_assert!(
                !before.contains_key(path),
                "{} was replaced",
                path.display()
            );
        }
    }
    // The next scan gives each photo the files it had.
    let photos_after = photos(&root);
    for row in &rows {
        let key = &row.key;
        prop_assert_eq!(
            photos_after.get(key),
            photos_before.get(key),
            "{}",
            key.display()
        );
    }
    Ok(())
}

proptest! {
    // Each try at a smaller case writes its files again, so a long hunt would take minutes.
    // `PROPTEST_CASES` gives another number of cases.
    #![proptest_config(ProptestConfig {
        cases: 128,
        max_shrink_iters: 512,
        ..ProptestConfig::default()
    })]

    #[test]
    fn an_export_never_takes_a_photos_file_or_name(case in case()) {
        export_keeps_off_the_photos_names(&case)?;
    }
}
