//! Reads folders and pairs their files into photos, one folder at a time or a whole tree.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};

use crate::file::{Stamp, is_temp_name};
use crate::links::{Followed, linked_file};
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
    /// The photo files and sidecars that are links, those to nothing included, and the file each one
    /// leads to as it was then.
    pub(crate) links: HashMap<PathBuf, Option<Metadata>>,
    /// The hidden folders that a file goes into to be deleted. One that is still there may hold a
    /// file that a kill left (#548).
    pub(crate) hidden_rooms: Vec<PathBuf>,
}

impl Listing {
    /// The stamp of the file at `path`. That of a link is as it was followed then, so that no link
    /// is followed here.
    pub(crate) fn stamp(&self, path: &Path) -> Option<Stamp> {
        match self.links.get(path) {
            Some(file) => file.as_ref().map(Stamp::of_meta),
            None => Stamp::of(path),
        }
    }
}

pub(crate) fn is_hidden(name: &OsStr) -> bool {
    name.as_encoded_bytes().starts_with(b".")
}

/// Lists a folder. Hidden folders (D-74) and links to folders (D-75) are left out. A link to a
/// file counts as that file. An entry that can't be read, such as one that disappears during the
/// listing or a link to nothing, is skipped. An error on the folder itself is returned.
pub(crate) fn list(dir: &Path) -> io::Result<Listing> {
    list_with(dir, |links| {
        let file = |link: &PathBuf| Some(linked_file(link).ok().flatten());
        links.iter().map(file).collect()
    })
}

/// Whether `dir` can be listed. No link in it is followed.
pub(crate) fn readable(dir: &Path) -> io::Result<()> {
    list_with(dir, |_| Vec::new()).map(drop)
}

/// Lists a folder as `list` does, and has `follow` give the file that each link leads to, in the
/// same order. A photo has all its files or none. So a link that isn't known yet counts as a file
/// when the folder holds another file of its photo, and is left out otherwise.
pub(crate) fn list_with(
    dir: &Path,
    follow: impl FnOnce(&[PathBuf]) -> Vec<Followed>,
) -> io::Result<Listing> {
    let entries = std::fs::read_dir(dir)?;
    // Listing a folder needs read permission, but opening anything in it needs search
    // permission. Looking up `.` inside it needs search permission too, so a folder that can be
    // listed but not opened fails here instead of reading as files that can't be opened.
    std::fs::metadata(dir.join("."))?;
    let mut listing = Listing {
        files: Vec::new(),
        dirs: Vec::new(),
        links: HashMap::new(),
        hidden_rooms: Vec::new(),
    };
    let mut links = Vec::new();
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
            } else if is_temp_name(&entry.file_name()) {
                listing.hidden_rooms.push(path);
            }
        } else if kind.is_file() {
            listing.files.push(path);
        } else if kind.is_symlink() && file_type(&path).is_some() {
            links.push(path);
        }
    }
    let files = follow(&links);
    // The base names of the photos with a file that's known to be there.
    let mut here = HashSet::new();
    if files.iter().any(Option::is_none) {
        let found =
            std::iter::zip(&links, &files).filter(|(_, file)| matches!(file, Some(Some(_))));
        let images = listing.files.iter().chain(found.map(|(link, _)| link));
        let images = images.filter(|path| !matches!(file_type(path), None | Some(FileType::Xmp)));
        here.extend(images.filter_map(|path| path.file_stem().map(OsStr::to_owned)));
    }
    for (link, file) in links.into_iter().zip(files) {
        let counts = match &file {
            Some(file) => file.is_some(),
            None => link.file_stem().is_some_and(|stem| here.contains(stem)),
        };
        if counts {
            listing.files.push(link.clone());
        }
        listing.links.insert(link, file.flatten());
    }
    listing.dirs.sort();
    Ok(listing)
}

/// The photos directly in `dir`, sorted by base name. Subfolders are skipped. A link to a file
/// counts as that file. A file that disappears during the scan, or a link to nothing, is skipped.
/// An error on the folder itself is returned.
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
    walk_files(root, list, |dir, listing| {
        visit(Folder::read(
            dir,
            listing.map(|listing| pair(listing.files)),
        ))
    })
}

/// Walks the tree as `walk` does, listing each folder with `list`, and hands `visit` what each one
/// holds, without its subfolders.
pub(crate) fn walk_files(
    root: &Path,
    mut list: impl FnMut(&Path) -> io::Result<Listing>,
    mut visit: impl FnMut(PathBuf, io::Result<Listing>) -> ControlFlow<()>,
) -> io::Result<()> {
    let listing = list(root)?;
    let _ = walk_from(root, listing, &mut list, &mut visit);
    Ok(())
}

fn walk_from(
    dir: &Path,
    listing: Listing,
    list: &mut impl FnMut(&Path) -> io::Result<Listing>,
    visit: &mut impl FnMut(PathBuf, io::Result<Listing>) -> ControlFlow<()>,
) -> ControlFlow<()> {
    let mut listing = listing;
    let dirs = std::mem::take(&mut listing.dirs);
    visit(dir.to_path_buf(), Ok(listing))?;
    for sub in dirs {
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
    use crate::sidecar::tests::is_root;
    use std::fs;

    fn touch(dir: &Path, names: &[&str]) {
        for n in names {
            fs::write(dir.join(n), b"").unwrap();
        }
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
    fn a_link_to_a_file_counts_and_no_other_link_does() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let locked = tempfile::tempdir().unwrap();
        touch(other.path(), &["real.jpg"]);
        touch(locked.path(), &["x.jpg"]);
        fs::create_dir(tmp.path().join("sub")).unwrap();
        for (to, link) in [
            (other.path().join("real.jpg"), "linked.jpg"),
            (other.path().into(), "folder.jpg"),
            (tmp.path().into(), "sub/loop"),
            ("missing.jpg".into(), "broken.jpg"),
            ("loop.jpg".into(), "loop.jpg"),
            (locked.path().join("x.jpg"), "x.jpg"),
        ] {
            symlink(to, tmp.path().join(link)).unwrap();
        }
        fs::set_permissions(locked.path(), fs::Permissions::from_mode(0o000)).unwrap();
        let tree = scan_tree(tmp.path());
        fs::set_permissions(locked.path(), fs::Permissions::from_mode(0o700)).unwrap();
        let tree = tree.unwrap();
        let bases: Vec<_> = tree.photos().iter().map(Photo::base).collect();
        // Root can follow the link into the locked folder.
        let counted: &[&str] = if is_root() {
            &["linked", "x"]
        } else {
            &["linked"]
        };
        assert_eq!(bases, counted);
        assert_eq!(names(tree.children()), ["sub"]);
        assert!(tree.children()[0].children().is_empty());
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
}
