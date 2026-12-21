//! What a folder view shows: every photo in the folder and its subfolders, in order (D-31, D-32).

use std::path::Path;

use chrono::{DateTime, Utc};

use crate::pairing::Photo;
use crate::scan::Folder;

impl Folder {
    /// The number of photos in this folder and every folder under it. The tree shows it (D-31).
    pub fn total_photos(&self) -> usize {
        self.photos().len()
            + self
                .children()
                .iter()
                .map(Folder::total_photos)
                .sum::<usize>()
    }

    /// The number of folders under this one, at any depth.
    pub fn total_subfolders(&self) -> usize {
        self.children()
            .iter()
            .map(|c| 1 + c.total_subfolders())
            .sum()
    }

    /// The folder at `path`, if it is this one or under it.
    pub fn find(&self, path: &Path) -> Option<&Folder> {
        if self.path() == path {
            return Some(self);
        }
        if !path.starts_with(self.path()) {
            return None;
        }
        self.children().iter().find_map(|c| c.find(path))
    }
}

/// One photo in a view, with the folder that holds it.
#[derive(Debug, Clone, Copy)]
pub struct Entry<'a> {
    photo: &'a Photo,
    folder: &'a Path,
}

impl<'a> Entry<'a> {
    pub fn photo(&self) -> &'a Photo {
        self.photo
    }

    /// The folder that holds the photo.
    pub fn folder(&self) -> &'a Path {
        self.folder
    }
}

/// The photos shown for one folder of the tree.
pub struct View<'a> {
    folder: &'a Folder,
    entries: Vec<Entry<'a>>,
}

impl<'a> View<'a> {
    /// Builds the view for `folder`.
    ///
    /// A view of one folder keeps the folder's base-name order. When the view spans several
    /// folders, photos sort by time, then by file name, then by folder (D-32). `time` gives each
    /// photo's sort time, normally [`crate::sort_time`]. It is called once per photo, and only
    /// when the view spans several folders.
    pub fn new(folder: &'a Folder, mut time: impl FnMut(&Photo) -> DateTime<Utc>) -> Self {
        let mut entries = Vec::with_capacity(folder.total_photos());
        collect(folder, &mut entries);
        if !folder.children().is_empty() {
            entries.sort_by_cached_key(|e| (time(e.photo), e.photo.base(), e.folder));
        }
        View { folder, entries }
    }

    /// The folder the view is for.
    pub fn folder(&self) -> &'a Folder {
        self.folder
    }

    pub fn entries(&self) -> &[Entry<'a>] {
        &self.entries
    }

    /// How many folders under the view's folder it includes. The title bar shows it.
    pub fn subfolders(&self) -> usize {
        self.folder.total_subfolders()
    }

    /// For a photo that isn't directly in the view's folder, the subfolder that holds it, relative
    /// to the view's folder. The status bar names it.
    pub fn subfolder_of(&self, entry: &Entry<'a>) -> Option<&'a Path> {
        let rel = entry.folder.strip_prefix(self.folder.path()).ok()?;
        (!rel.as_os_str().is_empty()).then_some(rel)
    }
}

/// The photos of `folder` and every folder under it. Folders come in path order, so photos with
/// the same time and name are already in folder order.
fn collect<'a>(folder: &'a Folder, out: &mut Vec<Entry<'a>>) {
    out.extend(folder.photos().iter().map(|p| Entry {
        photo: p,
        folder: folder.path(),
    }));
    for child in folder.children() {
        collect(child, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan_tree;
    use std::fs;
    use std::path::PathBuf;

    /// Builds a tree of empty photo files from (folder, file) pairs under a temp root.
    fn tree(files: &[(&str, &str)]) -> (tempfile::TempDir, Folder) {
        let tmp = tempfile::tempdir().unwrap();
        for (dir, file) in files {
            let d = tmp.path().join(dir);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(file), b"").unwrap();
        }
        let t = scan_tree(tmp.path()).unwrap();
        (tmp, t)
    }

    /// Sort times by base name: "b" at minute 2 and so on. Unknown names get minute 0.
    fn minutes(times: &'static [(&'static str, i64)]) -> impl Fn(&Photo) -> DateTime<Utc> {
        move |p: &Photo| {
            let m = times
                .iter()
                .find(|(n, _)| p.base() == *n)
                .map_or(0, |t| t.1);
            DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(m)
        }
    }

    fn bases(view: &View) -> Vec<String> {
        view.entries()
            .iter()
            .map(|e| e.photo().base().to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn counts_include_every_subfolder() {
        let (_tmp, root) = tree(&[
            (".", "a.jpg"),
            ("x", "b.jpg"),
            ("x/y", "c.jpg"),
            ("x/y", "d.raf"),
            ("z", "e.jpg"),
        ]);
        assert_eq!(root.total_photos(), 5);
        assert_eq!(root.total_subfolders(), 3);
        let x = &root.children()[0];
        assert_eq!(x.total_photos(), 3);
        assert_eq!(x.total_subfolders(), 1);
    }

    #[test]
    fn a_view_spanning_folders_sorts_by_time_then_name() {
        // d is collected before c, so only the name puts c first.
        let (_tmp, root) = tree(&[
            (".", "d.jpg"),
            ("x", "a.jpg"),
            ("x/y", "b.jpg"),
            ("z", "c.jpg"),
        ]);
        let view = View::new(&root, minutes(&[("a", 3), ("b", 1), ("c", 2), ("d", 2)]));
        assert_eq!(bases(&view), ["b", "c", "d", "a"]);
        assert_eq!(view.subfolders(), 3);
    }

    #[test]
    fn equal_times_and_names_sort_by_folder() {
        let (_tmp, root) = tree(&[("b", "x.jpg"), ("a", "x.jpg")]);
        let view = View::new(&root, minutes(&[]));
        let folders: Vec<_> = view
            .entries()
            .iter()
            .map(|e| e.folder().file_name().unwrap().to_owned())
            .collect();
        assert_eq!(folders, ["a", "b"]);
    }

    #[test]
    fn a_view_of_one_folder_keeps_name_order() {
        let (_tmp, root) = tree(&[(".", "a.jpg"), (".", "b.jpg")]);
        let view = View::new(&root, minutes(&[("a", 5), ("b", 1)]));
        assert_eq!(bases(&view), ["a", "b"]);
        assert_eq!(view.subfolders(), 0);
    }

    #[test]
    fn a_subfolder_narrows_the_view() {
        let (_tmp, root) = tree(&[(".", "a.jpg"), ("x", "b.jpg"), ("x/y/z", "c.jpg")]);
        let x = root.find(&root.path().join("x")).unwrap();
        let view = View::new(x, minutes(&[("b", 2), ("c", 1)]));
        assert_eq!(bases(&view), ["c", "b"]);
        let subs: Vec<_> = view
            .entries()
            .iter()
            .map(|e| view.subfolder_of(e).map(Path::to_path_buf))
            .collect();
        assert_eq!(subs, [Some(PathBuf::from("y/z")), None]);
    }

    #[test]
    fn find_goes_deep_and_tells_similar_names_apart() {
        let (_tmp, root) = tree(&[("a/b/c", "x.jpg"), ("a/bc", "y.jpg")]);
        let c = root.path().join("a/b/c");
        assert_eq!(root.find(&c).unwrap().path(), c);
        let bc = root.path().join("a/bc");
        assert_eq!(root.find(&bc).unwrap().photos()[0].base(), "y");
    }

    #[test]
    fn names_the_subfolder_of_photos_not_directly_in_the_view() {
        let (_tmp, root) = tree(&[(".", "a.jpg"), ("x/y", "b.jpg")]);
        let view = View::new(&root, minutes(&[("a", 1), ("b", 2)]));
        let subs: Vec<Option<PathBuf>> = view
            .entries()
            .iter()
            .map(|e| view.subfolder_of(e).map(Path::to_path_buf))
            .collect();
        assert_eq!(subs, [None, Some(PathBuf::from("x/y"))]);
    }

    #[test]
    fn find_returns_nothing_outside_the_tree() {
        let (_tmp, root) = tree(&[("x", "a.jpg")]);
        assert!(root.find(Path::new("/elsewhere")).is_none());
        assert!(root.find(&root.path().join("missing")).is_none());
        assert!(root.find(root.path()).is_some());
    }

    #[test]
    fn the_time_function_runs_once_per_photo_and_only_when_sorting() {
        let (_tmp, root) = tree(&[(".", "a.jpg"), ("x", "b.jpg"), ("x", "c.raf")]);
        let mut calls = 0;
        View::new(&root, |_| {
            calls += 1;
            DateTime::UNIX_EPOCH
        });
        assert_eq!(calls, 3);
        calls = 0;
        View::new(&root.children()[0], |_| {
            calls += 1;
            DateTime::UNIX_EPOCH
        });
        assert_eq!(calls, 0);
    }
}
