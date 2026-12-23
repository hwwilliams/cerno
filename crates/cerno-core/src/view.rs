//! What a folder view shows: every photo in the folder and its subfolders, in order (D-31, D-32).

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use chrono::{DateTime, Utc};

use crate::export::OutputFolder;
use crate::mounts::real;
use crate::pairing::Photo;
use crate::scan::Folder;

/// Which folders are export folders. A view of a folder above one leaves out its photos, and those
/// of the folders inside it (D-31). Otherwise each exported copy would show next to its original.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ExportFolder {
    /// No folder is, as when export saves in each photo's own folder.
    #[default]
    None,
    /// The folder at this path inside any folder, such as `export` for `./export`.
    Inside(PathBuf),
    /// The folder at this full path.
    At(PathBuf),
}

impl ExportFolder {
    /// The export folders for the output folder `folder`, as Settings writes it (D-45). `home` is the
    /// user's home folder, for one that starts with `~/`. A folder that can't be used makes none.
    pub fn new(folder: &str, home: Option<&Path>) -> ExportFolder {
        match OutputFolder::new(folder, home) {
            Ok(OutputFolder::Inside(inside)) if !inside.as_os_str().is_empty() => {
                ExportFolder::Inside(inside)
            }
            // With its links followed, as the folder opened has them.
            Ok(OutputFolder::At(at)) => ExportFolder::At(real(&at).unwrap_or(at)),
            _ => ExportFolder::None,
        }
    }

    /// Whether the folder at `path`, a full path with no links in it, is an export folder. On macOS,
    /// whose disks don't tell names apart by letter case, the case doesn't count.
    pub fn is(&self, path: &Path) -> bool {
        let names = |path: &Path| path.components().count();
        let same = |a: &Path, b: &Path| {
            (a.components().rev().zip(b.components().rev()))
                .all(|(a, b)| same_name(a.as_os_str(), b.as_os_str()))
        };
        match self {
            ExportFolder::None => false,
            // Longer, so the folder it's inside is part of `path`.
            ExportFolder::Inside(inside) => names(path) > names(inside) && same(path, inside),
            ExportFolder::At(at) => names(path) == names(at) && same(path, at),
        }
    }
}

/// Whether two names in a path name the same file or folder.
fn same_name(a: &OsStr, b: &OsStr) -> bool {
    a == b
        || cfg!(target_os = "macos")
            && a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

impl Folder {
    /// The number of photos in this folder and every folder under it. The tree shows it (D-31).
    pub fn total_photos(&self) -> usize {
        self.photos_in_view(&ExportFolder::None)
    }

    /// The number of folders under this one, at any depth.
    pub fn total_subfolders(&self) -> usize {
        self.subfolders_in_view(&ExportFolder::None)
    }

    /// The number of photos a view of this folder shows. That's every photo in it and the folders
    /// under it, apart from those in export folders under it and the folders inside them (D-31).
    pub fn photos_in_view(&self, export: &ExportFolder) -> usize {
        self.photos().len()
            + (self.children_in_view(export))
                .map(|c| c.photos_in_view(export))
                .sum::<usize>()
    }

    /// The number of folders under this one, at any depth, that a view of it includes.
    pub fn subfolders_in_view(&self, export: &ExportFolder) -> usize {
        (self.children_in_view(export))
            .map(|c| 1 + c.subfolders_in_view(export))
            .sum()
    }

    /// The subfolders a view of this folder includes: all but the export folders.
    fn children_in_view<'a, 'b>(
        &'a self,
        export: &'b ExportFolder,
    ) -> impl Iterator<Item = &'a Folder> + use<'a, 'b> {
        (self.children().iter()).filter(|c| !export.is(c.path()))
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
    subfolders: usize,
}

impl<'a> View<'a> {
    /// Builds the view for `folder`.
    ///
    /// A view of one folder keeps the folder's base-name order. When the view spans several
    /// folders, photos sort by time, then by file name, then by folder (D-32). `time` gives each
    /// photo's sort time, normally [`crate::sort_time`]. It is called once per photo, and only
    /// when the view spans several folders.
    pub fn new(folder: &'a Folder, time: impl FnMut(&Photo) -> DateTime<Utc>) -> Self {
        View::leaving_out(folder, &ExportFolder::None, time)
    }

    /// Builds the view for `folder` as `new` does, without the photos in the export folders under it
    /// (D-31).
    pub fn leaving_out(
        folder: &'a Folder,
        export: &ExportFolder,
        mut time: impl FnMut(&Photo) -> DateTime<Utc>,
    ) -> Self {
        let mut entries = Vec::new();
        let subfolders = collect(folder, export, &mut entries);
        if subfolders > 0 {
            entries.sort_by_cached_key(|e| (time(e.photo), e.photo.base(), e.folder));
        }
        View {
            folder,
            entries,
            subfolders,
        }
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
        self.subfolders
    }

    /// For a photo that isn't directly in the view's folder, the subfolder that holds it, relative
    /// to the view's folder. The status bar names it.
    pub fn subfolder_of(&self, entry: &Entry<'a>) -> Option<&'a Path> {
        let rel = entry.folder.strip_prefix(self.folder.path()).ok()?;
        (!rel.as_os_str().is_empty()).then_some(rel)
    }
}

/// The photos of `folder` and every folder under it that isn't an export folder or inside one.
/// Folders come in path order, so photos with the same time and name are already in folder order.
/// Gives how many folders under `folder` it took in.
fn collect<'a>(folder: &'a Folder, export: &ExportFolder, out: &mut Vec<Entry<'a>>) -> usize {
    out.extend(folder.photos().iter().map(|p| Entry {
        photo: p,
        folder: folder.path(),
    }));
    (folder.children_in_view(export))
        .map(|child| 1 + collect(child, export, out))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan_tree;
    use std::fs;
    use std::path::PathBuf;

    /// Builds a tree of empty photo files from (folder, file) pairs under a temp root. The tree is
    /// read by the root's path with its links followed, as the app opens a folder. On macOS the temp
    /// folder is under `/var`, which is a link.
    fn tree(files: &[(&str, &str)]) -> (tempfile::TempDir, Folder) {
        let tmp = tempfile::tempdir().unwrap();
        for (dir, file) in files {
            let d = tmp.path().join(dir);
            fs::create_dir_all(&d).unwrap();
            fs::write(d.join(file), b"").unwrap();
        }
        let t = scan_tree(&fs::canonicalize(tmp.path()).unwrap()).unwrap();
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
    fn the_export_folders_set_in_settings_are_found_by_their_paths() {
        // A full path is checked with its links followed. The home folder is a real folder, since on
        // macOS `/home` is a link.
        let tmp = tempfile::tempdir().unwrap();
        let home = fs::canonicalize(tmp.path()).unwrap();
        let export = |folder: &str| ExportFolder::new(folder, Some(&home));
        let is = |export: &ExportFolder, path: &Path| export.is(path);
        let full = |name: &str| home.join(name);
        let inside = export("./out/./jpegs/");
        assert_eq!(inside, ExportFolder::Inside(PathBuf::from("out/jpegs")));
        assert!(is(&inside, Path::new("/shoot/out/jpegs")));
        assert!(is(&inside, Path::new("/shoot/day/out/jpegs")));
        assert!(!is(&inside, Path::new("/shoot/out")));
        assert!(!is(&inside, Path::new("/shoot/myout/jpegs")));
        assert!(!is(&inside, Path::new("/shoot/out/jpegs/more")));
        let home_folder = export("~/exports/");
        assert!(is(&home_folder, &full("exports")));
        assert!(!is(&home_folder, Path::new("/shoot/exports")));
        let at = export(full("out").to_str().unwrap());
        assert!(is(&at, &full("out")));
        assert!(!is(&at, &full("out/more")));
        assert!(!is(&at, &home));
        // The photo's own folder, and folders that can't be used, leave nothing out.
        for none in ["./", "./.", "export", "", "./../out"] {
            assert_eq!(export(none), ExportFolder::None, "{none:?}");
        }
        assert_eq!(ExportFolder::new("~/exports", None), ExportFolder::None);
    }

    #[test]
    fn a_view_above_an_export_folder_leaves_its_photos_out() {
        let (_tmp, root) = tree(&[
            (".", "a.jpg"),
            ("export", "a_share.jpg"),
            ("export/more", "b_share.jpg"),
            ("day", "c.jpg"),
            ("day/export", "c_share.jpg"),
        ]);
        let export = ExportFolder::new("./export", None);
        assert_eq!(root.photos_in_view(&export), 2);
        assert_eq!(root.subfolders_in_view(&export), 1);
        let view = View::leaving_out(&root, &export, minutes(&[]));
        assert_eq!(bases(&view), ["a", "c"]);
        assert_eq!(view.subfolders(), 1);
        // The export folder's own view shows its photos, and those of the folders inside it.
        let copies = root.find(&root.path().join("export")).unwrap();
        assert_eq!(copies.photos_in_view(&export), 2);
        let view = View::leaving_out(copies, &export, minutes(&[]));
        assert_eq!(bases(&view), ["a_share", "b_share"]);
        // Without an export folder, every photo is in view.
        assert_eq!(root.photos_in_view(&ExportFolder::None), 5);
        let at = ExportFolder::new(root.path().join("day").to_str().unwrap(), None);
        assert_eq!(root.photos_in_view(&at), 3);
    }

    #[test]
    #[cfg(unix)]
    fn an_export_folder_reached_through_a_link_is_found_by_where_it_is() {
        let tmp = tempfile::tempdir().unwrap();
        let real = fs::canonicalize(tmp.path()).unwrap();
        fs::create_dir(real.join("pictures")).unwrap();
        std::os::unix::fs::symlink(real.join("pictures"), real.join("link")).unwrap();
        let through = real.join("link").join("out");
        let export = ExportFolder::new(through.to_str().unwrap(), None);
        assert!(export.is(&real.join("pictures").join("out")));
    }

    #[test]
    fn a_view_whose_only_subfolders_are_export_folders_keeps_name_order() {
        let (_tmp, root) = tree(&[(".", "a.jpg"), (".", "b.jpg"), ("export", "c.jpg")]);
        let export = ExportFolder::new("./export", None);
        let view = View::leaving_out(&root, &export, minutes(&[("a", 5), ("b", 1)]));
        assert_eq!(bases(&view), ["a", "b"]);
        assert_eq!(view.subfolders(), 0);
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
