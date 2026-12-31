//! Property tests of export names (#231). Each case makes a small shoot in a temp folder, picks a
//! name pattern, an output folder and what to do with a name that's taken, and exports every photo as
//! the dialog does. Whatever the case, an export never takes one of a photo's own files, and never
//! takes a name the next scan would give a photo in view (D-45). The photos in the export folder are
//! out of view (D-31), so an export may replace them.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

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

/// The base names photos may have. Two differ only in letter case, and `a_2` is a name that a number
/// added to `a` would give. `24-mp` is what `{preset}` gives for the first preset, which the dialog
/// starts with, and `001` is what `{n}` gives the first photo.
const BASES: [&str; 6] = ["a", "A", "b", "a_2", "24-mp", "001"];
/// The extensions of a photo's files. Two of a kind make one of them a duplicate (D-72).
const IMAGES: [&str; 7] = ["raf", "RAF", "jpg", "JPG", "jpeg", "jpe", "jfif"];
/// The folders the photos are in, under the temp folder.
const SHOOTS: [&str; 2] = ["shoot", "shoot/sub"];
/// The parts a name pattern is made of. Some text makes a photo's base name.
const PARTS: [&str; 10] = [
    "{name}", "{n}", "{preset}", "{date}", "a", "A", "b", "_2", "-", "24-mp",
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
    /// Files in the folders of `FILLED` before the export: the folder, the base name and the
    /// extension.
    filled: Vec<(&'static str, &'static str, &'static str)>,
    pattern: String,
    output: &'static str,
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
        select(&FILLED[..]),
        select(&BASES[..]),
        select(&["jpg", "JPG", "raf"][..]),
    );
    let pattern = prop::collection::vec(select(&PARTS[..]), 1..4).prop_map(|parts| parts.concat());
    let if_exists = select(&[IfExists::Number, IfExists::Skip, IfExists::Replace][..]);
    (
        prop::collection::vec(spec(), 1..7),
        prop::collection::vec(filled, 0..4),
        pattern,
        select(&OUTPUTS[..]),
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
pub(crate) fn put(path: &Path, bytes: &[u8]) {
    match fs::File::create_new(path) {
        Ok(mut file) => file.write_all(bytes).unwrap(),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => panic!("{}: {e}", path.display()),
    }
}

/// Every file under `folder`, hidden ones too, by its full path, and what it holds. For a link, that's
/// the path it leads to.
pub(crate) fn files(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut found = BTreeMap::new();
    for entry in fs::read_dir(folder).into_iter().flatten() {
        let entry = entry.unwrap();
        let path = entry.path();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(files(&path));
        } else if kind.is_symlink() {
            let to = fs::read_link(&path).unwrap();
            found.insert(path, to.into_os_string().into_encoded_bytes());
        } else {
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
    if ext.eq_ignore_ascii_case("raf") {
        b"not a raw".to_vec()
    } else {
        jpeg(24, 16)
    }
}

/// Makes the case's files under `root`.
fn make(case: &Case, root: &Path) {
    fs::create_dir_all(root.join("shoot/sub")).unwrap();
    std::os::unix::fs::symlink("sub", root.join("shoot/alias")).unwrap();
    for &(folder, base, ext) in &case.filled {
        let folder = root.join(folder);
        fs::create_dir_all(&folder).unwrap();
        // Smaller than the photos' JPEGs, so an export never holds the same bytes.
        let bytes = if ext == "raf" { image(ext) } else { jpeg(8, 8) };
        put(&folder.join(format!("{base}.{ext}")), &bytes);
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
        let Some(photo) = photo else {
            continue;
        };
        // A disk that ignores letter case gives both the sidecar of the one before (D-93).
        if let Err(e) = write_mark(photo, Some(&Mark::Delete))
            && !root.join("SHOOT").exists()
        {
            panic!("{}: {e}", photo.base().display());
        }
    }
}

/// Reads every row's details, as the window does in the background, until each one's date is known.
fn read_dates(details: &mut Details, rows: &[Row]) {
    details.want_all(rows.iter().map(|row| (row.key.as_path(), &row.photo)));
    crate::waits::until_true("the dates", || {
        // As each frame does.
        details.poll();
        details.want(std::iter::empty());
        rows.iter().all(|row| details.is_done(&row.key))
    });
}

/// The lower-case base name of `file` in its folder with links followed, as the next scan pairs it on
/// a disk that ignores letter case.
fn name_key(file: &Path) -> (PathBuf, String) {
    let folder = fs::canonicalize(file.parent().unwrap()).unwrap();
    let stem = file.file_stem().unwrap().to_string_lossy().to_lowercase();
    (folder, stem)
}

/// The rows of the photos in view, outside the export folder (D-31), and what an export of all of
/// them would do once the dialog has filled in the names. An error when Settings keep Export off, as for a
/// pattern that gives two photos one name, and then the problems the dialog says.
fn export_order(case: &Case, root: &Path) -> Result<(Vec<Row>, Order), Vec<String>> {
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
    if case.pattern.contains("{date}") {
        read_dates(&mut details, &rows);
    }
    let selection = Selection::default();
    let window = Window {
        current: rows.first(),
        shown: &rows,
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
    let output = match case.output {
        FULL => root.join("out").to_str().unwrap().to_owned(),
        output => output.to_owned(),
    };
    let picked = Picked {
        which: Some(Which::Shown),
        folder: output,
        pattern: case.pattern.clone(),
        if_exists: case.if_exists,
        ..Picked::new(&window)
    };
    let plan = Plan::new(&picked, &window, &mut NameCache::default());
    let problems = plan.problems.clone();
    let order = plan.order(&picked, &window).ok_or(problems)?;
    Ok((rows, order))
}

/// The paths of `files`, by their `name_key`.
fn by_name<'a>(
    files: impl Iterator<Item = &'a PathBuf>,
) -> BTreeMap<(PathBuf, String), BTreeSet<&'a PathBuf>> {
    let mut found: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for file in files {
        found.entry(name_key(file)).or_default().insert(file);
    }
    found
}

fn export_keeps_off_the_photos_names(case: &Case) -> Result<(), TestCaseError> {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    make(case, &root);
    let (rows, order) = match export_order(case, &root) {
        Ok(ready) => ready,
        // Only two photos with one name keep Export off, and only with numbering off in Settings.
        Err(problems) => {
            let repeats = |problem: &String| problem.contains("would repeat a name");
            prop_assert!(
                !case.numbered && !problems.is_empty() && problems.iter().all(repeats),
                "{problems:?}"
            );
            return Ok(());
        }
    };
    let jobs = order.jobs.len();
    let before = files(&root);
    let photos_before = photos(&root);

    let mut run = ExportRun::start(&egui::Context::default(), order);
    let outcome = run.wait().unwrap().unwrap();
    let after = files(&root);

    let done = outcome.exported + outcome.skipped + outcome.failed.len();
    prop_assert_eq!(done, jobs, "each photo was exported, skipped or failed");
    // Each photo with a JPEG to start from has a name it can take. Skip may leave it out, and Replace
    // fails it on a photo's name. One with only a RAF that can't be read fails.
    let readable = rows.iter().filter(|row| row.photo.jpg().is_some()).count();
    let unreadable = jobs - readable;
    let photos_name = |e: &io::Error| e.to_string().contains("name of a photo");
    let failed_on_name = outcome
        .failed
        .iter()
        .filter(|(_, e)| photos_name(e))
        .count();
    match case.if_exists {
        IfExists::Number => prop_assert_eq!(outcome.exported, readable, "{:?}", outcome.failed),
        IfExists::Skip => prop_assert!(outcome.failed.len() <= unreadable, "{:?}", outcome.failed),
        IfExists::Replace => {
            let others = outcome.failed.len() - failed_on_name;
            prop_assert!(others <= unreadable, "{:?}", outcome.failed);
        }
    }
    // Each export is a file of its own, so none took the place of another from the same run.
    let made = after
        .iter()
        .filter(|(path, text)| before.get(*path) != Some(*text));
    prop_assert_eq!(made.count(), outcome.exported, "the files the export made");
    // The photos' own files stay as they were.
    for row in &rows {
        for file in row.photo.files() {
            prop_assert_eq!(after.get(file), before.get(file), "{}", file.display());
        }
    }
    if case.if_exists != IfExists::Replace {
        for (path, text) in &before {
            prop_assert_eq!(
                after.get(path),
                Some(text),
                "{} was replaced",
                path.display()
            );
        }
    }
    // No file has a photo's base name in its folder, in any letter case, that didn't before.
    let (names_before, names_after) = (by_name(before.keys()), by_name(after.keys()));
    for row in &rows {
        let name = name_key(&row.key);
        prop_assert_eq!(
            names_after.get(&name),
            names_before.get(&name),
            "the export took the name of {}",
            row.key.display()
        );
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
        // In milliseconds. A case that waits in vain takes two minutes, so shrinking could go on for hours.
        max_shrink_time: 300_000,
        ..ProptestConfig::default()
    })]

    #[test]
    fn an_export_never_takes_a_photos_file_or_name(case in case()) {
        export_keeps_off_the_photos_names(&case)?;
    }
}
