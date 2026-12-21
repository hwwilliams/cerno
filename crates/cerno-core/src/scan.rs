//! Reads folders and pairs their files into photos, one folder at a time or a whole tree.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};

use crate::pairing::{Photo, pair};

/// A folder in the tree, with its own photos and its subfolders.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    photos: Vec<Photo>,
    children: Vec<Folder>,
    error: Option<io::Error>,
}

impl Folder {
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The photos directly in this folder, sorted by base name.
    pub fn photos(&self) -> &[Photo] {
        &self.photos
    }

    /// The subfolders, sorted by name.
    pub fn children(&self) -> &[Folder] {
        &self.children
    }

    /// Why this folder couldn't be read. It then has no photos and no subfolders.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }
}

/// What a folder holds directly.
struct Listing {
    files: Vec<PathBuf>,
    dirs: Vec<PathBuf>,
}

fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Lists a folder. Hidden folders (D-74) and links to folders (D-75) are left out. A link to a
/// file counts as that file. An entry that disappears during the listing, or a link to nothing,
/// is skipped. Any other error is returned.
fn list(dir: &Path) -> io::Result<Listing> {
    let mut listing = Listing {
        files: Vec::new(),
        dirs: Vec::new(),
    };
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        // `DirEntry::file_type` doesn't follow links, so a link to a folder is never a folder here.
        let kind = match entry.file_type() {
            Ok(k) => k,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if kind.is_dir() {
            if !is_hidden(&entry.file_name()) {
                listing.dirs.push(path);
            }
            continue;
        }
        // `fs::metadata` follows links, so a link to a file counts.
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => listing.files.push(path),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    listing.dirs.sort();
    Ok(listing)
}

/// The photos directly in `dir`, sorted by base name. Subfolders are skipped. A link to a file
/// counts as that file. A file that disappears during the scan, or a link to nothing, is skipped.
/// Any other error, such as a folder that can be listed but not opened, is returned.
pub fn scan_folder(dir: &Path) -> io::Result<Vec<Photo>> {
    Ok(pair(list(dir)?.files))
}

/// Reads `root` and every folder under it (D-31). An error on `root` is returned. A subfolder that
/// can't be read is kept in the tree with its error, and the rest of the tree is still read.
pub fn scan_tree(root: &Path) -> io::Result<Folder> {
    let listing = list(root)?;
    Ok(Folder {
        path: root.to_path_buf(),
        photos: pair(listing.files),
        children: listing.dirs.iter().map(|d| scan_subtree(d)).collect(),
        error: None,
    })
}

fn scan_subtree(dir: &Path) -> Folder {
    scan_tree(dir).unwrap_or_else(|e| Folder {
        path: dir.to_path_buf(),
        photos: Vec::new(),
        children: Vec::new(),
        error: Some(e),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Kind;
    use std::fs;

    fn touch(dir: &Path, names: &[&str]) {
        for n in names {
            fs::write(dir.join(n), b"").unwrap();
        }
    }

    #[test]
    fn pairs_the_files_in_a_folder() {
        let tmp = tempfile::tempdir().unwrap();
        touch(
            tmp.path(),
            &[
                "DSCF0001.RAF",
                "DSCF0001.JPG",
                "DSCF0001.xmp",
                "DSCF0002.JPG",
                "notes.txt",
            ],
        );
        let photos = scan_folder(tmp.path()).unwrap();
        let kinds: Vec<_> = photos
            .iter()
            .map(|p| (p.base().to_string_lossy().into_owned(), p.kind()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("DSCF0001".into(), Kind::RafJpg),
                ("DSCF0002".into(), Kind::Jpg)
            ]
        );
        assert_eq!(
            photos[0].sidecar(),
            Some(tmp.path().join("DSCF0001.xmp").as_path())
        );
    }

    #[test]
    fn skips_subfolders_even_when_named_like_photos() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), &["a.jpg"]);
        fs::create_dir(tmp.path().join("picks")).unwrap();
        touch(&tmp.path().join("picks"), &["b.jpg"]);
        fs::create_dir(tmp.path().join("odd.jpg")).unwrap();
        let photos = scan_folder(tmp.path()).unwrap();
        let bases: Vec<_> = photos
            .iter()
            .map(|p| p.base().to_string_lossy().into_owned())
            .collect();
        assert_eq!(bases, ["a"]);
    }

    #[test]
    fn an_empty_folder_has_no_photos() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(scan_folder(tmp.path()).unwrap().is_empty());
    }

    #[test]
    fn a_missing_folder_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(scan_folder(&tmp.path().join("gone")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_a_file_counts_and_a_link_to_a_folder_does_not() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        touch(other.path(), &["real.jpg"]);
        std::os::unix::fs::symlink(other.path().join("real.jpg"), tmp.path().join("linked.jpg"))
            .unwrap();
        std::os::unix::fs::symlink(other.path(), tmp.path().join("folder.jpg")).unwrap();
        let photos = scan_folder(tmp.path()).unwrap();
        let bases: Vec<_> = photos
            .iter()
            .map(|p| p.base().to_string_lossy().into_owned())
            .collect();
        assert_eq!(bases, ["linked"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nothing_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), &["a.jpg"]);
        std::os::unix::fs::symlink(
            tmp.path().join("missing.jpg"),
            tmp.path().join("broken.jpg"),
        )
        .unwrap();
        let photos = scan_folder(tmp.path()).unwrap();
        let bases: Vec<_> = photos
            .iter()
            .map(|p| p.base().to_string_lossy().into_owned())
            .collect();
        assert_eq!(bases, ["a"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_can_be_listed_but_not_opened_is_an_error() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("locked");
        fs::create_dir(&dir).unwrap();
        touch(&dir, &["a.raf", "a.jpg"]);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o400)).unwrap();
        let result = scan_folder(&dir);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        // Root can open anything, so the check only holds for other users.
        if !is_root() {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[cfg(unix)]
    fn is_root() -> bool {
        std::fs::read_to_string("/proc/self/status")
            .ok()
            .and_then(|s| {
                s.lines()
                    .find(|l| l.starts_with("Uid:"))
                    .map(|l| l.split_whitespace().nth(1) == Some("0"))
            })
            .unwrap_or(false)
    }

    fn names(folders: &[Folder]) -> Vec<String> {
        folders
            .iter()
            .map(|f| f.path().file_name().unwrap().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn reads_every_folder_in_the_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        touch(root, &["top.jpg"]);
        for d in ["morning", "evening", "evening/late"] {
            fs::create_dir(root.join(d)).unwrap();
        }
        touch(&root.join("morning"), &["a.raf", "a.jpg"]);
        touch(&root.join("evening/late"), &["b.jpg"]);
        let tree = scan_tree(root).unwrap();
        assert_eq!(tree.photos().len(), 1);
        assert_eq!(names(tree.children()), ["evening", "morning"]);
        let evening = &tree.children()[0];
        assert!(evening.photos().is_empty());
        assert_eq!(names(evening.children()), ["late"]);
        assert_eq!(evening.children()[0].photos()[0].kind(), Kind::Jpg);
        assert_eq!(tree.children()[1].photos()[0].kind(), Kind::RafJpg);
    }

    #[test]
    fn skips_hidden_folders() {
        let tmp = tempfile::tempdir().unwrap();
        for d in [".thumbnails", ".Trash-1000", "picks"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
            touch(&tmp.path().join(d), &["a.jpg"]);
        }
        assert_eq!(names(scan_tree(tmp.path()).unwrap().children()), ["picks"]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_links_to_folders() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("real")).unwrap();
        touch(&tmp.path().join("real"), &["a.jpg"]);
        std::os::unix::fs::symlink(tmp.path(), tmp.path().join("real/loop")).unwrap();
        let tree = scan_tree(tmp.path()).unwrap();
        assert_eq!(names(tree.children()), ["real"]);
        assert!(tree.children()[0].children().is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn an_unreadable_subfolder_is_kept_with_its_error() {
        use std::os::unix::fs::PermissionsExt;
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        for d in ["a", "b", "c"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
            touch(&tmp.path().join(d), &["x.jpg"]);
        }
        let locked = tmp.path().join("b");
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
        let tree = scan_tree(tmp.path());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        let tree = tree.unwrap();
        assert_eq!(names(tree.children()), ["a", "b", "c"]);
        let b = &tree.children()[1];
        assert_eq!(b.error().unwrap().kind(), io::ErrorKind::PermissionDenied);
        assert!(b.photos().is_empty());
        assert_eq!(tree.children()[2].photos().len(), 1);
    }

    #[test]
    fn an_unreadable_top_folder_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(scan_tree(&tmp.path().join("gone")).is_err());
    }
}
