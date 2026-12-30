//! What the window shows for the selected folder, as plain text: the photo list's rows, the
//! top bar and the status bar. Kept apart from egui so it can be tested.

use std::borrow::Cow;
use std::path::{Component, Path, PathBuf};
use std::sync::LazyLock;

use cerno_core::{
    Detail, ExportFolder, Kind, Mark, MoveTarget, Photo, Scanned, Settings, ShotDetails,
    ShutterUnit, Unwatched,
};
use unicode_segmentation::UnicodeSegmentation;

/// One photo in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Tells photos apart when the list is rebuilt (`Photo::key`).
    pub key: PathBuf,
    pub name: String,
    pub kind: Kind,
    /// The subfolder that holds the photo, relative to the selected folder, when it isn't
    /// directly in it.
    pub subfolder: Option<PathBuf>,
    /// Another file has the same base name, so this one pairs with nothing (D-72).
    pub duplicate: bool,
    pub photo: Photo,
}

impl Row {
    /// Whether the photo can be marked and turned. A duplicate can't (D-86), and a view-only
    /// file can't (D-180).
    pub fn can_be_marked(&self) -> bool {
        !self.duplicate && self.photo.can_be_marked()
    }
}

/// What to say when not every change that other apps make can be seen.
pub fn unwatched(why: &Unwatched) -> String {
    match why {
        Unwatched::Network => {
            "This folder is on a network drive. Changes made on other computers may \
                               not show until you open it again."
                .to_owned()
        }
        Unwatched::Failed(why) => format!(
            "Can't follow all changes in this folder: {why}. Cerno tries again by itself, and shows \
             what other apps changed once it can."
        ),
        Unwatched::GaveUp(why) => format!(
            "Can't follow all changes in this folder: {why}. Open it again to see what other apps \
             changed."
        ),
    }
}

/// The rows for the folder at `folder`, in view order (D-32). Empty until the scan has read it.
pub fn rows(scanned: &Scanned, folder: &Path) -> Vec<Row> {
    rows_leaving_out(scanned, folder, &ExportFolder::None)
}

/// The rows for the folder at `folder`, as `rows` gives them, without the photos in the `export`
/// folders under it (D-31).
pub fn rows_leaving_out(scanned: &Scanned, folder: &Path, export: &ExportFolder) -> Vec<Row> {
    let Some(view) = scanned.view_leaving_out(folder, export) else {
        return Vec::new();
    };
    view.entries()
        .iter()
        .filter_map(|e| {
            let photo: &Photo = e.photo();
            Some(Row {
                key: photo.key()?.to_path_buf(),
                name: photo.base().to_string_lossy().into_owned(),
                kind: photo.kind(),
                subfolder: view.subfolder_of(e).map(Path::to_path_buf),
                duplicate: photo.is_duplicate(),
                photo: photo.clone(),
            })
        })
        .collect()
}

pub fn kind_label(kind: Kind) -> &'static str {
    match kind {
        Kind::RafJpg => "RAF+JPG",
        Kind::Raf => "RAF only",
        Kind::Jpg => "JPG only",
        Kind::ViewOnly(format) => format.name(),
    }
}

/// How many characters of a photo's name the line under its thumbnail holds (D-111).
const NAME_END: usize = 4;

/// The end of a photo's name, for the line under its thumbnail.
pub fn name_end(name: &str) -> &str {
    // Whole characters as a reader sees them. An accent or a part of a Hangul syllable may be stored
    // apart from what it belongs to, as in some names from a Mac.
    match name.grapheme_indices(true).rev().nth(NAME_END - 1) {
        Some((start, _)) => &name[start..],
        None => name,
    }
}

/// The badge for a view-only file, and for a photo with only a RAF or only a JPEG. A pair has none.
pub fn kind_badge(kind: Kind) -> Option<&'static str> {
    match kind {
        Kind::RafJpg => None,
        Kind::Raf => Some("RAF"),
        Kind::Jpg => Some("JPG"),
        Kind::ViewOnly(format) => Some(format.name()),
    }
}

/// The target with `folder`, and its key. The first one, when two have it.
pub fn target_for<'a>(targets: &'a [MoveTarget], folder: &str) -> Option<(usize, &'a MoveTarget)> {
    let path = full(folder);
    // A target with no folder can't be moved to.
    (1..)
        .zip(targets)
        .find(|(_, target)| !folder.is_empty() && is_folder(&path, &target.folder))
}

/// Whether two move folders are the same path, though typed another way, as "./picks/" and
/// "./picks" are, or "~/best" and "/home/u/best".
pub fn same_folder(a: &str, b: &str) -> bool {
    is_folder(&full(a), b)
}

/// Whether `now` is the same mark as `mark`, or neither is there. A move is the same when it goes to the same
/// folder, however that's written.
pub fn is_mark(now: Option<&Mark>, mark: Option<&Mark>) -> bool {
    match (now, mark) {
        (Some(Mark::Move(now)), Some(Mark::Move(mark))) => same_folder(now, mark),
        _ => now == mark,
    }
}

/// Whether the move folder `folder` is the one at `path`, which `full` gave. It's asked for every photo
/// with each filter, so it makes no path of its own.
pub fn is_folder(path: &Path, folder: &str) -> bool {
    match (folder.strip_prefix("~/"), home()) {
        (Some(rest), Some(home)) => {
            // A `./` at the start of either is no part of the path.
            let parts = |path| Path::components(path).filter(|part| *part != Component::CurDir);
            let rest = Path::new(rest.trim_start_matches('/'));
            (path.strip_prefix(home)).is_ok_and(|inside| parts(inside).eq(parts(rest)))
        }
        _ => path == Path::new(folder),
    }
}

/// The path of a move folder, with `~/` written out.
pub fn full(folder: &str) -> Cow<'_, Path> {
    cerno_core::full_folder(folder, home())
}

/// The user's home folder, as it was when Cerno started. Only a full path counts.
pub fn home() -> Option<&'static Path> {
    static HOME: LazyLock<Option<PathBuf>> = LazyLock::new(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        home.filter(|home| home.is_absolute())
    });
    HOME.as_deref()
}

/// The texts the tag of a photo marked for a move can show, longest first, for a tag to take the
/// first that fits. None for a mark that isn't a move. Each is made only when it's asked for, since
/// the first one mostly fits.
///
/// They hold the key and name of the target with the mark's folder, such as "2 Family", and
/// end with the key alone. When no target has it, they hold the folder as it was saved (D-121).
pub fn tag_texts<'a>(mark: &'a Mark, targets: &'a [MoveTarget]) -> Option<TagTexts<'a>> {
    move_texts(mark, targets, target_texts)
}

/// The texts for the tag under a thumbnail, as `tag_texts` gives them. A target shows only its key
/// (D-111).
pub fn short_tag_texts<'a>(mark: &'a Mark, targets: &'a [MoveTarget]) -> Option<TagTexts<'a>> {
    move_texts(mark, targets, |key, _| {
        Box::new(std::iter::once(key.to_string()))
    })
}

/// What `of_target` gives for the target with a move mark's folder, or the folder's own texts when no
/// target has it.
fn move_texts<'a>(
    mark: &'a Mark,
    targets: &'a [MoveTarget],
    of_target: impl FnOnce(usize, &'a MoveTarget) -> TagTexts<'a>,
) -> Option<TagTexts<'a>> {
    let Mark::Move(folder) = mark else {
        return None;
    };
    Some(match target_for(targets, folder) {
        Some((key, target)) => of_target(key, target),
        None => folder_texts(folder),
    })
}

pub type TagTexts<'a> = Box<dyn Iterator<Item = String> + 'a>;

/// Whether a part of a name is long enough for a tag to show. A shorter one doesn't tell two names
/// apart.
fn says_enough(part: &str) -> bool {
    part.graphemes(true).nth(2).is_some()
}

/// What the target with this key is called. One with no name is called by its key, such as
/// "Target 2".
pub fn target_name(key: usize, target: &MoveTarget) -> String {
    match target.name.trim() {
        "" => format!("Target {key}"),
        name => name.to_owned(),
    }
}

/// A target's key and name, then less and less of the name's start, then the key.
fn target_texts(key: usize, target: &MoveTarget) -> TagTexts<'_> {
    let whole = move || format!("{key} {}", target_name(key, target));
    let name = target.name.trim();
    let starts = name.grapheme_indices(true).rev().map(|(at, _)| &name[..at]);
    let starts = starts.take_while(|start| says_enough(start));
    Box::new(
        std::iter::once_with(whole)
            .chain(starts.map(move |start| format!("{key} {}…", start.trim_end())))
            .chain(std::iter::once_with(move || key.to_string())),
    )
}

/// All of a folder's path, then its own name, such as "…/picks", then less and less of that name's
/// end.
fn folder_texts(folder: &str) -> TagTexts<'_> {
    let trimmed = folder.trim_end_matches('/');
    let (before, name) = trimmed.rsplit_once('/').unwrap_or(("", trimmed));
    let own_name = (!before.is_empty()).then_some(name);
    let ends = name.grapheme_indices(true).skip(1);
    let ends = ends.map(|(at, _)| &name[at..]);
    let ends = ends.take_while(|end| says_enough(end));
    Box::new(
        std::iter::once_with(|| folder.to_owned())
            .chain(own_name.into_iter().map(|name| format!("…/{name}")))
            .chain(ends.map(|end| format!("…{end}"))),
    )
}

/// The top bar: the folder's `path`, the number of photos, and how many subfolders the view
/// includes.
pub fn title(path: &str, photos: usize, subfolders: usize) -> String {
    let photos = self::photos(photos);
    match subfolders {
        0 => format!("{path} · {photos}"),
        n => format!(
            "{path} · {photos}, including {}",
            count(n, "subfolder", "subfolders")
        ),
    }
}

/// The shutter, the aperture and the ISO. None for one that the photo doesn't have.
pub fn exposure(details: &ShotDetails, unit: ShutterUnit) -> [Option<String>; 3] {
    [
        details.shutter_text(unit),
        details.aperture_text(),
        details.iso_text(),
    ]
}

/// The texts the overlay shows for the details picked in `settings`, in their order (D-117). A detail
/// the photo doesn't have, or that hasn't loaded, is left out.
pub fn overlay(row: &Row, details: Option<&ShotDetails>, settings: &Settings) -> Vec<String> {
    let unknown = ShotDetails::default();
    let details = details.unwrap_or(&unknown);
    let texts = |detail| match detail {
        Detail::FileName => vec![Some(row.name.clone())],
        Detail::FileKind => vec![Some(kind_label(row.kind).to_owned())],
        Detail::Exposure => exposure(details, settings.shutter_unit).into(),
        Detail::FocalLength => vec![details.focal_length_text()],
        Detail::Lens => vec![details.lens.clone()],
        Detail::RecipeName => {
            let recipe = (details.recipe.as_ref()).and_then(|photo| settings.recipe_with(photo));
            vec![recipe.map(|recipe| recipe.name.clone())]
        }
        Detail::FilmSimulation => vec![details.film_simulation.clone()],
        Detail::CaptureTime => vec![details.taken_text()],
    };
    (settings.overlay.iter())
        .flat_map(|&detail| texts(detail))
        .flatten()
        .collect()
}

/// What the status bar says about a photo in `subfolder`, such as "in card2".
pub fn subfolder_note(subfolder: &Path) -> String {
    format!("in {}", subfolder.display())
}

/// What the status bar says about a duplicate.
pub const DUPLICATE: &str = "duplicate name, not paired";

/// A mark, in words.
pub fn mark_label(mark: &Mark) -> String {
    match mark {
        Mark::Delete => "marked for delete".to_string(),
        Mark::Move(target) => format!("marked to move to {target}"),
    }
}

/// The counts of the marks in view, for the status bar: 3 "to delete" and 5 "to move". A count of
/// none is left out.
pub fn mark_counts<'a>(marks: impl Iterator<Item = &'a Mark>) -> Vec<(usize, &'static str)> {
    let (mut deletes, mut moves) = (0, 0);
    for mark in marks {
        match mark {
            Mark::Delete => deletes += 1,
            Mark::Move(_) => moves += 1,
        }
    }
    counts(deletes, moves)
}

/// The counts for this many photos marked for delete, and for a move.
pub fn counts(deletes: usize, moves: usize) -> Vec<(usize, &'static str)> {
    [(deletes, "to delete"), (moves, "to move")]
        .into_iter()
        .filter(|&(n, _)| n > 0)
        .collect()
}

/// The place of the photo that is number `n` of the `count` in view, for the status bar and full view.
pub fn place(n: usize, count: usize) -> String {
    format!("{n} of {count}")
}

/// What a screen reader says for a photo's `place`.
pub fn place_label(place: &str) -> String {
    format!("Photo {place}")
}

/// How far the scan has got, for the status bar. Nothing once it has ended.
pub fn progress(listed: bool, done: bool) -> Option<&'static str> {
    match (listed, done) {
        (_, true) => None,
        (false, false) => Some("Listing folders…"),
        (true, false) => Some("Reading capture times…"),
    }
}

/// A number of photos, such as "1 photo" or "12 photos".
pub fn photos(n: usize) -> String {
    count(n, "photo", "photos")
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use cerno_core::Scan;
    use std::fs::{self, File};

    /// Empty photo files, all with the same modified time, so the view sorts them by name and
    /// then by folder (D-32).
    fn scanned(files: &[&str]) -> (tempfile::TempDir, Scan) {
        let tmp = tempfile::tempdir().unwrap();
        for rel in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path)
                .unwrap()
                .set_modified(std::time::UNIX_EPOCH)
                .unwrap();
        }
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        while scan.wait() {}
        (tmp, scan)
    }

    fn summary(rows: &[Row]) -> Vec<(String, &'static str, Option<String>, bool)> {
        rows.iter()
            .map(|r| {
                let sub = r.subfolder.as_deref().map(|s| s.display().to_string());
                (r.name.clone(), kind_label(r.kind), sub, r.duplicate)
            })
            .collect()
    }

    #[test]
    fn a_folder_that_isnt_followed_says_why() {
        assert!(unwatched(&Unwatched::Network).contains("network drive"));
        let failed = unwatched(&Unwatched::Failed("no room".to_owned()));
        let gave_up = unwatched(&Unwatched::GaveUp("no room".to_owned()));
        for text in [&failed, &gave_up] {
            assert!(text.contains("in this folder: no room. "), "{text}");
            assert!(!text.contains("  "), "{text}");
        }
        // Only a folder that's never tried again has to be opened again.
        assert!(failed.contains("tries again by itself"), "{failed}");
        assert!(!failed.contains("Open it again"), "{failed}");
        assert!(gave_up.contains("Open it again"), "{gave_up}");
    }

    #[test]
    fn the_overlay_lists_the_picked_details_in_order_and_leaves_out_what_isnt_known() {
        let (tmp, scan) = scanned(&["a.jpg", "a.raf"]);
        let row = &rows(scan.scanned(), tmp.path())[0];
        let file = tmp.path().join("settings.toml");
        let street = "[[recipes]]\nname = \"Street\"\nfilm_simulation = \"Acros\"\n";
        fs::write(&file, street).unwrap();
        let recipe = Settings::load(&file).unwrap().recipes.remove(0);
        let mut details = ShotDetails {
            recipe: Some(recipe.settings.clone()),
            shutter: Some(0.004),
            aperture: Some(2.8),
            iso: Some(400),
            focal_length: Some(23.0),
            lens: Some("XF23mmF2".into()),
            film_simulation: Some("Acros".into()),
            ..Default::default()
        };
        let texts = |details: Option<&ShotDetails>, picked: &[Detail]| {
            let settings = Settings {
                overlay: picked.iter().copied().collect(),
                recipes: vec![recipe.clone()],
                ..Settings::default()
            };
            overlay(row, details, &settings).join(", ")
        };
        assert_eq!(
            texts(Some(&details), &Detail::ALL),
            "a, RAF+JPG, 1/250 s, f/2.8, ISO 400, 23 mm, XF23mmF2, Street, Acros"
        );
        // A photo with no recipe, as from another camera.
        details.recipe = None;
        assert_eq!(texts(Some(&details), &[Detail::RecipeName]), "");
        details.aperture = None;
        let picked = [Detail::Lens, Detail::Exposure];
        assert_eq!(texts(Some(&details), &picked), "1/250 s, ISO 400, XF23mmF2");
        // Not loaded yet.
        assert_eq!(texts(None, &Detail::ALL), "a, RAF+JPG");
        assert_eq!(texts(Some(&details), &[]), "");
    }

    #[test]
    fn rows_name_each_photo_its_kind_and_subfolder_in_view_order() {
        let (tmp, scan) = scanned(&[
            "d.raf",
            "d.jpg",
            "x/y/b.raf",
            "x/c.jpeg",
            "x/c.jpg",
            "z/a.jpg",
        ]);
        let rows = rows(scan.scanned(), tmp.path());
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            summary(&rows),
            [
                ("a".into(), "JPG only", s("z"), false),
                ("b".into(), "RAF only", s("x/y"), false),
                ("c".into(), "JPG only", s("x"), false),
                ("c".into(), "JPG only", s("x"), true),
                ("d".into(), "RAF+JPG", None, false),
            ]
        );
    }

    #[test]
    fn rows_of_a_subfolder_name_folders_from_there() {
        let (tmp, scan) = scanned(&["a.jpg", "x/b.jpg", "x/y/c.jpg"]);
        let rows = rows(scan.scanned(), &tmp.path().join("x"));
        let s = |v: &str| Some(v.to_string());
        assert_eq!(
            summary(&rows),
            [
                ("b".into(), "JPG only", None, false),
                ("c".into(), "JPG only", s("y"), false),
            ]
        );
    }

    #[test]
    fn a_folder_not_in_the_tree_has_no_rows() {
        let (tmp, scan) = scanned(&["a.jpg"]);
        assert!(rows(scan.scanned(), &tmp.path().join("missing")).is_empty());
    }

    #[test]
    fn the_title_counts_photos_and_subfolders() {
        let p = "/shoots/2026-12-20";
        assert_eq!(title(p, 1, 0), "/shoots/2026-12-20 · 1 photo");
        assert_eq!(
            title(p, 120, 3),
            "/shoots/2026-12-20 · 120 photos, including 3 subfolders"
        );
        assert_eq!(
            title(p, 2, 1),
            "/shoots/2026-12-20 · 2 photos, including 1 subfolder"
        );
    }

    #[test]
    fn a_names_end_is_its_last_four_characters() {
        assert_eq!(name_end("DSCF0031"), "0031");
        assert_eq!(name_end("0031"), "0031");
        assert_eq!(name_end("a1"), "a1");
        assert_eq!(name_end(""), "");
        // Characters, whatever their size in bytes.
        assert_eq!(name_end("fête-été"), "-été");
        assert_eq!(name_end("写真一二三"), "真一二三");
        // Accents apart from their letters, as some files from a Mac have them.
        assert_eq!(
            name_end("fe\u{302}te-e\u{301}te\u{301}"),
            "-e\u{301}te\u{301}"
        );
        // 한글사진, with each syllable in its parts.
        let [han, geul, sa, jin] = [
            "\u{1112}\u{1161}\u{11ab}",
            "\u{1100}\u{1173}\u{11af}",
            "\u{1109}\u{1161}",
            "\u{110c}\u{1175}\u{11ab}",
        ];
        let end = [han, geul, sa, jin].concat();
        assert_eq!(name_end(&format!("DSCF{end}")), end);
    }

    #[test]
    fn only_a_photo_with_one_file_has_a_kind_badge() {
        let badges = [Kind::RafJpg, Kind::Raf, Kind::Jpg].map(kind_badge);
        assert_eq!(badges, [None, Some("RAF"), Some("JPG")]);
    }

    /// Targets with these names and folders, for the keys from 1 on.
    fn targets<const N: usize>(targets: [(&str, &str); N]) -> [MoveTarget; N] {
        targets.map(|(name, folder)| MoveTarget {
            name: name.to_owned(),
            folder: folder.to_owned(),
        })
    }

    #[test]
    fn a_tag_has_the_key_and_name_of_the_target_with_the_marks_folder() {
        let all = targets([
            ("Picks", "./picks"),
            ("", ""),
            ("Family", "/mnt/family"),
            ("Again", "/mnt/family"),
            ("", "./raw"),
            (" ", "./blank"),
        ]);
        let first = |folder: &str| {
            tag_texts(&Mark::Move(folder.into()), &all)
                .unwrap()
                .next()
                .unwrap()
        };
        assert_eq!(first("./picks"), "1 Picks");
        assert_eq!(first("/mnt/family"), "3 Family");
        assert_eq!(first("./raw"), "5 Target 5");
        assert_eq!(first("./blank"), "6 Target 6");
        // No target has these, so there is no key.
        assert_eq!(first("./gone"), "./gone");
        assert_eq!(first(""), "");
        assert!(tag_texts(&Mark::Delete, &all).is_none());

        // Under a thumbnail, a target has only its key.
        let short = |folder: &str| {
            let mark = Mark::Move(folder.into());
            short_tag_texts(&mark, &all).unwrap().collect::<Vec<_>>()
        };
        assert_eq!(short("/mnt/family"), ["3"]);
        assert_eq!(short("./gone")[..2], ["./gone", "…/gone"]);
        assert!(short_tag_texts(&Mark::Delete, &all).is_none());
    }

    #[test]
    fn a_folder_in_the_home_folder_is_the_same_however_its_written() {
        let home = home().unwrap().to_str().unwrap();
        for (a, b, same) in [
            ("~/best", format!("{home}/best"), true),
            ("~//best/", format!("{home}/best"), true),
            ("~/./best", format!("{home}/best"), true),
            ("~/./best", "~/./best".to_owned(), true),
            ("~/.", home.to_owned(), true),
            ("./picks", "./picks/".to_owned(), true),
            ("~/best", "./best".to_owned(), false),
            ("~/best", format!("{home}/other"), false),
        ] {
            assert_eq!(same_folder(a, &b), same, "{a} and {b}");
            assert_eq!(same_folder(&b, a), same, "{b} and {a}");
        }
    }

    #[test]
    fn a_targets_tag_gets_shorter_down_to_its_key() {
        let texts = |name| {
            let all = targets([("", ""), (name, "./a")]);
            let mark = Mark::Move("./a".into());
            tag_texts(&mark, &all).unwrap().collect::<Vec<_>>()
        };
        assert_eq!(
            texts("Family"),
            ["2 Family", "2 Famil…", "2 Fami…", "2 Fam…", "2"]
        );
        assert_eq!(texts("Raw"), ["2 Raw", "2"]);
        // No space before the "…".
        assert_eq!(texts("For us")[2..], ["2 For…", "2 For…", "2"]);
        assert_eq!(texts("Fe\u{301}te")[1..], ["2 Fe\u{301}t…", "2"]);
    }

    #[test]
    fn a_folders_tag_gets_shorter_from_the_start() {
        let texts = |folder: &str| {
            let mark = Mark::Move(folder.into());
            tag_texts(&mark, &[]).unwrap().collect::<Vec<_>>()
        };
        assert_eq!(
            texts("/mnt/2026/picks"),
            ["/mnt/2026/picks", "…/picks", "…icks", "…cks"]
        );
        assert_eq!(texts("./abc/"), ["./abc/", "…/abc"]);
        assert_eq!(texts("abcd"), ["abcd", "…bcd"]);
        assert_eq!(texts("/abcd"), ["/abcd", "…bcd"]);
        assert_eq!(texts("ab"), ["ab"]);
        assert_eq!(texts("/"), ["/"]);
        assert_eq!(texts("e\u{301}te\u{301}s")[1..], ["…te\u{301}s"]);
    }

    #[test]
    fn marks_are_named_in_words() {
        assert_eq!(mark_label(&Mark::Delete), "marked for delete");
        assert_eq!(
            mark_label(&Mark::Move("./picks".into())),
            "marked to move to ./picks"
        );
    }

    #[test]
    fn mark_counts_leave_out_what_isnt_there() {
        let delete = Mark::Delete;
        let picks = Mark::Move("./picks".into());
        let rest = Mark::Move("./rest".into());
        assert!(mark_counts([].into_iter()).is_empty());
        assert_eq!(
            mark_counts([&delete, &picks, &delete, &rest].into_iter()),
            [(2, "to delete"), (2, "to move")]
        );
        assert_eq!(mark_counts([&delete].into_iter()), [(1, "to delete")]);
        assert_eq!(mark_counts([&picks].into_iter()), [(1, "to move")]);
    }

    #[test]
    fn progress_follows_the_scan() {
        assert_eq!(progress(false, false), Some("Listing folders…"));
        assert_eq!(progress(true, false), Some("Reading capture times…"));
        assert_eq!(progress(true, true), None);
        // A scan that failed or was cancelled ends without listing.
        assert_eq!(progress(false, true), None);
    }
}
