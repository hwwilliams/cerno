//! What the window shows for the selected folder, as plain text: the photo list's rows, the
//! title bar and the status bar. Kept apart from egui so it can be tested.

use std::path::{Path, PathBuf};

use cerno_core::{Kind, Mark, Photo, Scanned};

/// One photo in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// Tells photos apart when the list is rebuilt: the photo's JPEG, or its RAF when it has none.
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

/// The rows for the folder at `folder`, in view order (D-32). Empty until the scan has read it.
pub fn rows(scanned: &Scanned, folder: &Path) -> Vec<Row> {
    let Some(view) = scanned.view(folder) else {
        return Vec::new();
    };
    view.entries()
        .iter()
        .filter_map(|e| {
            let photo: &Photo = e.photo();
            Some(Row {
                key: photo.jpg().or(photo.raf())?.to_path_buf(),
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
    }
}

/// The title bar: the folder's path, the number of photos, and how many subfolders the view
/// includes.
pub fn title(folder: &Path, photos: usize, subfolders: usize) -> String {
    let photos = count(photos, "photo", "photos");
    match subfolders {
        0 => format!("{} · {photos}", folder.display()),
        n => format!(
            "{} · {photos}, including {}",
            folder.display(),
            count(n, "subfolder", "subfolders")
        ),
    }
}

/// The status bar's text for the current photo.
pub fn status(row: &Row, mark: Option<&Mark>) -> String {
    let mut parts = vec![row.name.clone()];
    if let Some(sub) = &row.subfolder {
        parts.push(format!("in {}", sub.display()));
    }
    parts.push(kind_label(row.kind).to_string());
    if row.duplicate {
        parts.push("duplicate name, not paired".to_string());
    }
    parts.extend(mark.map(mark_label));
    parts.join(" · ")
}

/// A mark, in words.
pub fn mark_label(mark: &Mark) -> String {
    match mark {
        Mark::Delete => "marked for delete".to_string(),
        Mark::Move(target) => format!("marked to move to {target}"),
    }
}

/// The counts of the marks in view, for the status bar: "3 to delete · 5 to move". Nothing when
/// no photo in view is marked.
pub fn mark_counts<'a>(marks: impl Iterator<Item = &'a Mark>) -> Option<String> {
    let (mut deletes, mut moves) = (0, 0);
    for mark in marks {
        match mark {
            Mark::Delete => deletes += 1,
            Mark::Move(_) => moves += 1,
        }
    }
    let parts: Vec<String> = [(deletes, "to delete"), (moves, "to move")]
        .into_iter()
        .filter(|&(n, _)| n > 0)
        .map(|(n, what)| format!("{n} {what}"))
        .collect();
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// How far the scan has got, for the status bar. Nothing once it has ended.
pub fn progress(listed: bool, done: bool) -> Option<&'static str> {
    match (listed, done) {
        (_, true) => None,
        (false, false) => Some("Listing folders…"),
        (true, false) => Some("Reading capture times…"),
    }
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
        let p = Path::new("/shoots/2026-12-20");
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
    fn the_status_names_the_subfolder_and_a_duplicate() {
        let mut row = Row {
            key: "/s/DSCF0001.JPG".into(),
            name: "DSCF0001".into(),
            kind: Kind::RafJpg,
            subfolder: None,
            duplicate: false,
            photo: cerno_core::pair(["/s/DSCF0001.JPG".into()]).remove(0),
        };
        assert_eq!(status(&row, None), "DSCF0001 · RAF+JPG");
        row.subfolder = Some("card2/late".into());
        row.kind = Kind::Jpg;
        row.duplicate = true;
        assert_eq!(
            status(&row, None),
            "DSCF0001 · in card2/late · JPG only · duplicate name, not paired"
        );
    }

    #[test]
    fn the_status_names_the_mark() {
        let row = Row {
            key: "/s/DSCF0001.JPG".into(),
            name: "DSCF0001".into(),
            kind: Kind::RafJpg,
            subfolder: None,
            duplicate: false,
            photo: cerno_core::pair(["/s/DSCF0001.JPG".into()]).remove(0),
        };
        assert_eq!(
            status(&row, Some(&Mark::Delete)),
            "DSCF0001 · RAF+JPG · marked for delete"
        );
        assert_eq!(
            status(&row, Some(&Mark::Move("./picks".into()))),
            "DSCF0001 · RAF+JPG · marked to move to ./picks"
        );
    }

    #[test]
    fn mark_counts_leave_out_what_isnt_there() {
        let delete = Mark::Delete;
        let picks = Mark::Move("./picks".into());
        let rest = Mark::Move("./rest".into());
        assert_eq!(mark_counts([].into_iter()), None);
        assert_eq!(
            mark_counts([&delete, &picks, &delete, &rest].into_iter()).as_deref(),
            Some("2 to delete · 2 to move")
        );
        assert_eq!(
            mark_counts([&delete].into_iter()).as_deref(),
            Some("1 to delete")
        );
        assert_eq!(
            mark_counts([&picks].into_iter()).as_deref(),
            Some("1 to move")
        );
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
