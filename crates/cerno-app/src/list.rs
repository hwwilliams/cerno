//! What the window shows for the selected folder, as plain text: the photo list's rows, the
//! title bar and the status bar. Kept apart from egui so it can be tested.

use std::path::{Path, PathBuf};

use cerno_core::{Kind, Photo, Scanned};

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

/// The status bar's text for the selected photo.
pub fn status(row: &Row) -> String {
    let mut parts = vec![row.name.clone()];
    if let Some(sub) = &row.subfolder {
        parts.push(format!("in {}", sub.display()));
    }
    parts.push(kind_label(row.kind).to_string());
    if row.duplicate {
        parts.push("duplicate name, not paired".to_string());
    }
    parts.join(" · ")
}

/// How far the scan has got, for the status bar. Nothing once it has finished.
pub fn progress(scanned: &Scanned) -> Option<&'static str> {
    if !scanned.is_listed() && !scanned.is_done() {
        Some("Listing folders…")
    } else if !scanned.is_done() {
        Some("Reading capture times…")
    } else {
        None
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

    fn scanned(files: &[&str]) -> (tempfile::TempDir, Scan) {
        let tmp = tempfile::tempdir().unwrap();
        for rel in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path).unwrap();
        }
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        while scan.wait() {}
        (tmp, scan)
    }

    #[test]
    fn rows_name_each_photo_its_kind_and_subfolder() {
        let (tmp, scan) = scanned(&["a.raf", "a.jpg", "x/y/b.raf", "x/c.JPG", "x/c.jpg"]);
        let mut rows = rows(scan.scanned(), tmp.path());
        rows.sort_by(|a, b| a.key.cmp(&b.key));
        let summary: Vec<_> = rows
            .iter()
            .map(|r| {
                let sub = r.subfolder.as_deref().map(|s| s.display().to_string());
                (r.name.as_str(), kind_label(r.kind), sub, r.duplicate)
            })
            .collect();
        assert_eq!(
            summary,
            [
                ("a", "RAF+JPG", None, false),
                ("c", "JPG only", Some("x".into()), false),
                ("c", "JPG only", Some("x".into()), true),
                ("b", "RAF only", Some("x/y".into()), false),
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
        };
        assert_eq!(status(&row), "DSCF0001 · RAF+JPG");
        row.subfolder = Some("card2/late".into());
        row.kind = Kind::Jpg;
        row.duplicate = true;
        assert_eq!(
            status(&row),
            "DSCF0001 · in card2/late · JPG only · duplicate name, not paired"
        );
    }

    #[test]
    fn progress_is_empty_once_the_scan_ends() {
        let (_tmp, scan) = scanned(&["a.jpg"]);
        assert_eq!(progress(scan.scanned()), None);
    }
}
