//! Reads folders and pairs their files into photos, one folder at a time or a whole tree.

use std::ffi::OsStr;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::file::LinkedFile;
use crate::pairing::{FileType, Photo, file_type, pair};

/// A folder in the tree, with its own photos and its subfolders.
#[derive(Debug)]
pub struct Folder {
    path: PathBuf,
    photos: Vec<Photo>,
    children: Vec<Folder>,
    error: Option<io::Error>,
}

impl Folder {
    pub(crate) fn new(path: PathBuf, photos: Vec<Photo>) -> Folder {
        Folder {
            path,
            photos,
            children: Vec::new(),
            error: None,
        }
    }

    /// The folder as reading it went: with its photos, or with why it can't be read.
    pub(crate) fn read(path: PathBuf, photos: io::Result<Vec<Photo>>) -> Folder {
        match photos {
            Ok(photos) => Folder::new(path, photos),
            Err(e) => Folder {
                error: Some(e),
                ..Folder::new(path, Vec::new())
            },
        }
    }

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

    /// Adds `folder` to this tree, under the folder that holds it and in name order among its
    /// siblings. Gives the folder back when the tree doesn't hold its parent.
    pub(crate) fn insert(&mut self, folder: Folder) -> Result<(), Folder> {
        let Some(parent) = folder.path.parent().and_then(|p| self.find_mut(p)) else {
            return Err(folder);
        };
        let at = parent.children.partition_point(|c| c.path < folder.path);
        parent.children.insert(at, folder);
        Ok(())
    }

    /// Adds `folder` as `insert` does. One the tree has already gets the photos of `folder` in place
    /// of its own, and keeps its subfolders. Returns whether anything but sidecars differs from before.
    pub(crate) fn put(&mut self, folder: Folder) -> Result<bool, Folder> {
        let Some(old) = self.find_mut(&folder.path) else {
            return self.insert(folder).map(|()| true);
        };
        let same = old.photos.len() == folder.photos.len()
            && std::iter::zip(&old.photos, &folder.photos).all(|(a, b)| a.has_same_files(b))
            && old.error.is_none()
            && folder.error.is_none();
        old.photos = folder.photos;
        old.error = folder.error;
        Ok(!same)
    }

    /// Takes the folder at `path` out of this tree, with every folder under it.
    pub(crate) fn remove(&mut self, path: &Path) {
        if let Some(parent) = path.parent().and_then(|p| self.find_mut(p)) {
            parent.children.retain(|c| c.path != path);
        }
    }

    fn find_mut(&mut self, path: &Path) -> Option<&mut Folder> {
        if self.path == path {
            return Some(self);
        }
        if !path.starts_with(&self.path) {
            return None;
        }
        self.children.iter_mut().find_map(|c| c.find_mut(path))
    }
}

/// What a folder holds directly.
pub(crate) struct Listing {
    pub(crate) files: Vec<PathBuf>,
    pub(crate) dirs: Vec<PathBuf>,
    /// The sidecars that are links, those to nothing included, and the file each one leads to as it
    /// was then.
    pub(crate) linked_sidecars: Vec<(PathBuf, Option<LinkedFile>)>,
}

pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Lists a folder. Hidden folders (D-74) and links to folders (D-75) are left out. A link to a
/// file counts as that file. An entry that can't be read, such as one that disappears during the
/// listing or a link to nothing, is skipped. An error on the folder itself is returned.
pub(crate) fn list(dir: &Path) -> io::Result<Listing> {
    let entries = std::fs::read_dir(dir)?;
    // Listing a folder needs read permission, but opening anything in it needs search
    // permission. Looking up `.` inside it needs search permission too, so a folder that can be
    // listed but not opened fails here instead of reading as files that can't be opened.
    std::fs::metadata(dir.join("."))?;
    let mut listing = Listing {
        files: Vec::new(),
        dirs: Vec::new(),
        linked_sidecars: Vec::new(),
    };
    for entry in entries {
        let entry = entry?;
        // `DirEntry::file_type` doesn't follow links, so a link to a folder is never a folder here.
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        if kind.is_dir() {
            if !is_hidden(&entry.file_name()) {
                listing.dirs.push(path);
            }
        } else if kind.is_file() {
            listing.files.push(path);
        } else if kind.is_symlink() {
            // `fs::metadata` follows the link, so a link to a file counts.
            let meta = std::fs::metadata(&path).ok();
            if matches!(file_type(&path), Some(FileType::Xmp)) {
                let file = meta.as_ref().map(LinkedFile::of_meta);
                listing.linked_sidecars.push((path.clone(), file));
            }
            if meta.is_some_and(|meta| meta.is_file()) {
                listing.files.push(path);
            }
        }
    }
    listing.dirs.sort();
    Ok(listing)
}

/// The photos directly in `dir`, sorted by base name. Subfolders are skipped. A link to a file
/// counts as that file. A file that disappears during the scan, or a link to nothing, is skipped.
/// An error on the folder itself, such as one that can be listed but not opened, is returned.
pub fn scan_folder(dir: &Path) -> io::Result<Vec<Photo>> {
    Ok(pair(list(dir)?.files))
}

/// Reads `root` and every folder under it (D-31). An error on `root` is returned. A subfolder that
/// can't be read is kept in the tree with its error, and the rest of the tree is still read. A
/// subfolder removed during the scan is left out.
pub fn scan_tree(root: &Path) -> io::Result<Folder> {
    let mut tree: Option<Folder> = None;
    walk(root, |folder| {
        match &mut tree {
            None => tree = Some(folder),
            Some(t) => t.insert(folder).expect("the walk sends parents first"),
        }
        ControlFlow::Continue(())
    })?;
    Ok(tree.expect("the walk sends the top folder first"))
}

/// Reads `root` and every folder under it, one folder at a time, and hands each to `visit` with
/// its own photos and no subfolders. `root` comes first, every folder comes before its
/// subfolders, and subfolders come in name order. `visit` stops the walk by returning
/// `Break`.
///
/// An error on `root` is returned before anything is visited. A subfolder that can't be read is
/// visited with its error. A subfolder removed during the walk is left out.
pub fn walk(root: &Path, mut visit: impl FnMut(Folder) -> ControlFlow<()>) -> io::Result<()> {
    walk_files(root, list, |dir, files| {
        visit(Folder::read(dir, files.map(pair)))
    })
}

/// Walks the tree as `walk` does, listing each folder with `list`, and hands `visit` the files each
/// one holds.
pub(crate) fn walk_files(
    root: &Path,
    mut list: impl FnMut(&Path) -> io::Result<Listing>,
    mut visit: impl FnMut(PathBuf, io::Result<Vec<PathBuf>>) -> ControlFlow<()>,
) -> io::Result<()> {
    let listing = list(root)?;
    let _ = walk_from(root, listing, &mut list, &mut visit);
    Ok(())
}

fn walk_from(
    dir: &Path,
    listing: Listing,
    list: &mut impl FnMut(&Path) -> io::Result<Listing>,
    visit: &mut impl FnMut(PathBuf, io::Result<Vec<PathBuf>>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    visit(dir.to_path_buf(), Ok(listing.files))?;
    for sub in listing.dirs {
        match list(&sub) {
            Ok(l) => walk_from(&sub, l, list, visit)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => visit(sub, Err(e))?,
        }
    }
    ControlFlow::Continue(())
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
    #[test]
    fn a_folder_that_can_be_listed_but_not_opened_fails_even_with_only_subfolders() {
        use std::os::unix::fs::PermissionsExt;
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("locked");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o400)).unwrap();
        let result = scan_tree(&dir);
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_loop_or_a_link_into_a_locked_folder_is_skipped() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        touch(tmp.path(), &["ok.jpg"]);
        std::os::unix::fs::symlink("loop.jpg", tmp.path().join("loop.jpg")).unwrap();
        let locked = tempfile::tempdir().unwrap();
        touch(locked.path(), &["x.jpg"]);
        std::os::unix::fs::symlink(locked.path().join("x.jpg"), tmp.path().join("x.jpg")).unwrap();
        fs::set_permissions(locked.path(), fs::Permissions::from_mode(0o000)).unwrap();
        let result = scan_tree(tmp.path());
        fs::set_permissions(locked.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let tree = result.unwrap();
        let bases: Vec<_> = tree
            .photos()
            .iter()
            .map(|p| p.base().to_string_lossy().into_owned())
            .collect();
        // Root can follow the link into the locked folder.
        if is_root() {
            assert_eq!(bases, ["ok", "x"]);
        } else {
            assert_eq!(bases, ["ok"]);
        }
    }

    #[test]
    fn a_subfolder_removed_during_the_walk_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["a", "b"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
        }
        let mut seen = Vec::new();
        walk(tmp.path(), |f| {
            // Remove b once the top folder has been read, before the walk gets to it.
            let _ = fs::remove_dir(tmp.path().join("b"));
            seen.push(f.path().to_path_buf());
            ControlFlow::Continue(())
        })
        .unwrap();
        assert_eq!(seen, [tmp.path().to_path_buf(), tmp.path().join("a")]);
    }

    #[test]
    fn the_walk_sends_parents_first_and_subfolders_in_name_order() {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["b", "a/y", "a/x"] {
            fs::create_dir_all(tmp.path().join(d)).unwrap();
        }
        touch(&tmp.path().join("a/x"), &["p.jpg"]);
        let mut seen = Vec::new();
        walk(tmp.path(), |f| {
            assert!(f.children().is_empty());
            let rel = f.path().strip_prefix(tmp.path()).unwrap();
            seen.push((rel.to_string_lossy().into_owned(), f.photos().len()));
            ControlFlow::Continue(())
        })
        .unwrap();
        let expected = [("", 0), ("a", 0), ("a/x", 1), ("a/y", 0), ("b", 0)];
        assert_eq!(seen, expected.map(|(p, n)| (p.to_string(), n)));
    }

    #[test]
    fn the_walk_stops_when_asked() {
        let tmp = tempfile::tempdir().unwrap();
        for d in ["a", "b", "c"] {
            fs::create_dir(tmp.path().join(d)).unwrap();
        }
        let mut seen = 0;
        walk(tmp.path(), |_| {
            seen += 1;
            if seen == 2 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
        .unwrap();
        assert_eq!(seen, 2);
    }

    #[test]
    fn insert_puts_a_folder_under_its_parent_in_name_order() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = |rel: &str| Folder::new(tmp.path().join(rel), Vec::new());
        let mut root = folder("");
        for rel in ["b", "a", "a/x"] {
            root.insert(folder(rel)).unwrap();
        }
        assert_eq!(names(root.children()), ["a", "b"]);
        assert_eq!(names(root.children()[0].children()), ["x"]);
        assert!(root.insert(folder("missing/y")).is_err());
        let elsewhere = Folder::new("/elsewhere".into(), Vec::new());
        assert!(root.insert(elsewhere).is_err());
    }

    #[test]
    fn a_folder_put_again_keeps_its_subfolders_and_one_removed_takes_them_along() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("a/x")).unwrap();
        fs::create_dir(tmp.path().join("b")).unwrap();
        let mut root = scan_tree(tmp.path()).unwrap();
        let a = tmp.path().join("a");
        root.put(Folder::new(a.clone(), pair([a.join("p.jpg")])))
            .unwrap();
        assert_eq!(root.children()[0].photos().len(), 1);
        assert_eq!(names(root.children()[0].children()), ["x"]);
        root.remove(&a);
        assert_eq!(names(root.children()), ["b"]);
    }

    /// Whether the tests run as root, which can open any folder. A new file belongs to the
    /// user who made it, so its owner gives the user on both Linux and macOS.
    #[cfg(unix)]
    fn is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let file = tempfile::tempfile().unwrap();
        file.metadata().unwrap().uid() == 0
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
