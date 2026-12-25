//! Groups the files in a folder into photos. A RAF and a JPEG with the same base name are one photo
//! (D-01), and the XMP sidecar with that base name belongs to it (D-16). A view-only file, such
//! as a GIF, is an item of its own (D-180).

use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use crate::view_only::Format;

/// Which files a photo has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    RafJpg,
    Raf,
    Jpg,
    /// A file that can only be looked at (D-180).
    ViewOnly(Format),
}

/// One photo: a RAF, a JPEG or both, and its sidecar if there is one. Or a file on its own that
/// can only be looked at, such as a GIF (D-180).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    base: OsString,
    raf: Option<PathBuf>,
    jpg: Option<PathBuf>,
    view_only: Option<(Format, PathBuf)>,
    sidecar: Option<PathBuf>,
    duplicate: bool,
}

impl Photo {
    /// The file name without its extension. The photo's files and its sidecar share it.
    pub fn base(&self) -> &OsStr {
        &self.base
    }

    pub fn raf(&self) -> Option<&Path> {
        self.raf.as_deref()
    }

    pub fn jpg(&self) -> Option<&Path> {
        self.jpg.as_deref()
    }

    /// The view-only file, such as a GIF, and its format. A photo with one has no other file.
    pub fn view_only(&self) -> Option<(Format, &Path)> {
        (self.view_only.as_ref()).map(|(format, path)| (*format, path.as_path()))
    }

    pub(crate) fn view_only_file(&self) -> Option<&Path> {
        self.view_only().map(|(_, path)| path)
    }

    /// The RAF, then the JPEG. Or the view-only file. `files` has the sidecar as well.
    pub fn images(&self) -> impl Iterator<Item = &Path> {
        [self.raf(), self.jpg(), self.view_only_file()]
            .into_iter()
            .flatten()
    }

    /// The sidecar, when one exists already.
    pub fn sidecar(&self) -> Option<&Path> {
        self.sidecar.as_deref()
    }

    /// The path that tells the photo from the others: its JPEG, or its RAF when it has none, or its
    /// view-only file.
    pub fn key(&self) -> Option<&Path> {
        self.jpg().or(self.raf()).or(self.view_only_file())
    }

    /// Every file the photo has: its JPEG, its RAF, its view-only file and its sidecar.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        [
            self.jpg(),
            self.raf(),
            self.view_only_file(),
            self.sidecar(),
        ]
        .into_iter()
        .flatten()
    }

    /// Whether `other` is this photo with the same image files. Their sidecars may differ.
    pub(crate) fn has_same_files(&self, other: &Photo) -> bool {
        self.images().eq(other.images()) && self.duplicate == other.duplicate
    }

    /// True for a file that shares its base name with another file of the same kind in its
    /// folder, such as `x.JPG` next to `x.jpg`. The first in byte order pairs. The others are
    /// photos of their own, without the sidecar, and the UI warns about them (D-72).
    pub fn is_duplicate(&self) -> bool {
        self.duplicate
    }

    /// Whether the photo can have a sidecar, for a mark or a turn. A duplicate can't (D-86), and a
    /// view-only file can't (D-180).
    pub fn can_be_marked(&self) -> bool {
        !self.duplicate && self.view_only.is_none()
    }

    /// Whether the photo can be exported. A view-only file can't (D-180).
    pub fn can_be_exported(&self) -> bool {
        self.view_only.is_none()
    }

    pub fn kind(&self) -> Kind {
        if let Some((format, _)) = self.view_only {
            return Kind::ViewOnly(format);
        }
        match (&self.raf, &self.jpg) {
            (Some(_), Some(_)) => Kind::RafJpg,
            (Some(_), None) => Kind::Raf,
            (None, _) => Kind::Jpg,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FileType {
    Raf,
    Jpg,
    ViewOnly(Format),
    Xmp,
}

/// The extensions of a JPEG, in lower case (D-70).
pub(crate) const JPEGS: [&str; 4] = ["jpg", "jpeg", "jpe", "jfif"];

/// Orders the files of one kind that share a folder and a base name. The first one pairs (D-72). A
/// `.jpe` or `.jfif` comes last, since it's most often a copy that a browser saved.
pub(crate) fn pairs_first(a: &Path, b: &Path) -> Ordering {
    let is_copy = |path: &Path| {
        let ext = path.extension().unwrap_or_default();
        ["jpe", "jfif"]
            .iter()
            .any(|copy| ext.eq_ignore_ascii_case(copy))
    };
    is_copy(a).cmp(&is_copy(b)).then_with(|| a.cmp(b))
}

/// Extensions match in any case, and a JPEG has one of several (D-70). Names that start with a dot
/// are hidden files, such as the `._DSCF0001.JPG` files macOS writes on memory cards, and are left
/// out (D-73).
pub(crate) fn file_type(path: &Path) -> Option<FileType> {
    if path.file_name()?.as_encoded_bytes().starts_with(b".") {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "raf" => Some(FileType::Raf),
        ext if JPEGS.contains(&ext) => Some(FileType::Jpg),
        "xmp" => Some(FileType::Xmp),
        ext => Format::of(ext).map(FileType::ViewOnly),
    }
}

#[derive(Default)]
struct Group {
    raf: Vec<PathBuf>,
    jpg: Vec<PathBuf>,
    view_only: Vec<(Format, PathBuf)>,
    xmp: Vec<PathBuf>,
}

/// Groups files into photos. Files pair when they are in the same folder and their base names
/// match exactly, letter case included (D-71). A view-only file pairs with nothing. It comes after
/// the photos that share its base name, in byte order with others like it (D-180). Other
/// files, and sidecars with no photo, are left out. Photos come back sorted by folder, then base
/// name.
///
/// Paths in one folder must name it the same way: `a.raf` and `./a.jpg` count as two folders.
/// `scan_folder` always passes them that way.
pub fn pair(files: impl IntoIterator<Item = PathBuf>) -> Vec<Photo> {
    let mut files: Vec<(FileType, PathBuf)> = files
        .into_iter()
        .filter_map(|p| file_type(&p).map(|t| (t, p)))
        .collect();
    files.sort_by(|a, b| pairs_first(&a.1, &b.1));

    let mut groups: BTreeMap<(PathBuf, OsString), Group> = BTreeMap::new();
    for (t, path) in files {
        let (Some(stem), dir) = (path.file_stem(), path.parent().unwrap_or(Path::new(""))) else {
            continue;
        };
        let g = groups
            .entry((dir.to_path_buf(), stem.to_os_string()))
            .or_default();
        match t {
            FileType::Raf => g.raf.push(path),
            FileType::Jpg => g.jpg.push(path),
            FileType::ViewOnly(format) => g.view_only.push((format, path)),
            FileType::Xmp => g.xmp.push(path),
        }
    }

    let mut photos = Vec::new();
    for ((_, base), g) in groups {
        let mut raf = g.raf.into_iter();
        let mut jpg = g.jpg.into_iter();
        let (first_raf, first_jpg) = (raf.next(), jpg.next());
        if first_raf.is_some() || first_jpg.is_some() {
            photos.push(Photo {
                base: base.clone(),
                raf: first_raf,
                jpg: first_jpg,
                view_only: None,
                sidecar: g.xmp.into_iter().next(),
                duplicate: false,
            });
        }
        let alone = |raf, jpg, view_only, duplicate| Photo {
            base: base.clone(),
            raf,
            jpg,
            view_only,
            sidecar: None,
            duplicate,
        };
        photos.extend(raf.map(|p| alone(Some(p), None, None, true)));
        photos.extend(jpg.map(|p| alone(None, Some(p), None, true)));
        photos.extend((g.view_only.into_iter()).map(|file| alone(None, None, Some(file), false)));
    }
    photos
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(names: &[&str]) -> Vec<PathBuf> {
        names
            .iter()
            .map(|n| PathBuf::from("/shoot").join(n))
            .collect()
    }

    fn summary(photos: &[Photo]) -> Vec<(String, Kind, bool)> {
        photos
            .iter()
            .map(|p| {
                (
                    p.base().to_string_lossy().into_owned(),
                    p.kind(),
                    p.is_duplicate(),
                )
            })
            .collect()
    }

    #[test]
    fn raf_and_jpg_with_one_base_name_are_one_photo() {
        let photos = pair(paths(&["DSCF0001.RAF", "DSCF0001.JPG"]));
        assert_eq!(summary(&photos), [("DSCF0001".into(), Kind::RafJpg, false)]);
        assert_eq!(photos[0].raf(), Some(Path::new("/shoot/DSCF0001.RAF")));
        assert_eq!(photos[0].jpg(), Some(Path::new("/shoot/DSCF0001.JPG")));
    }

    #[test]
    fn a_raf_or_jpg_on_its_own_is_a_photo_of_its_own_kind() {
        let photos = pair(paths(&["a.raf", "b.jpg"]));
        assert_eq!(
            summary(&photos),
            [
                ("a".into(), Kind::Raf, false),
                ("b".into(), Kind::Jpg, false)
            ]
        );
    }

    #[test]
    fn extensions_match_in_any_case_and_jpeg_counts() {
        let photos = pair(paths(&[
            "a.RAF", "a.jpg", "b.Raf", "b.JPEG", "c.jpeg", "d.raf", "d.jfif", "e.JPE",
        ]));
        assert_eq!(
            summary(&photos),
            [
                ("a".into(), Kind::RafJpg, false),
                ("b".into(), Kind::RafJpg, false),
                ("c".into(), Kind::Jpg, false),
                ("d".into(), Kind::RafJpg, false),
                ("e".into(), Kind::Jpg, false),
            ]
        );
    }

    #[test]
    fn base_names_must_match_in_case() {
        let photos = pair(paths(&["DSCF0001.RAF", "dscf0001.jpg"]));
        assert_eq!(
            summary(&photos),
            [
                ("DSCF0001".into(), Kind::Raf, false),
                ("dscf0001".into(), Kind::Jpg, false)
            ]
        );
    }

    #[test]
    fn other_files_are_left_out() {
        let photos = pair(paths(&[
            "a.jpg",
            "a.mov",
            "notes.txt",
            "README",
            ".jpg",
            "b.tif",
        ]));
        assert_eq!(summary(&photos), [("a".into(), Kind::Jpg, false)]);
    }

    #[test]
    fn the_sidecar_belongs_to_its_photo() {
        let photos = pair(paths(&["a.raf", "a.jpg", "a.XMP", "b.jpg", "orphan.xmp"]));
        assert_eq!(photos.len(), 2);
        assert_eq!(photos[0].sidecar(), Some(Path::new("/shoot/a.XMP")));
        assert_eq!(photos[1].sidecar(), None);
    }

    #[test]
    fn a_second_jpg_with_the_same_base_name_is_a_duplicate() {
        // Byte order puts "x.JPG" before "x.jpg", so the upper-case one pairs.
        let photos = pair(paths(&["x.raf", "x.jpg", "x.JPG", "x.xmp"]));
        assert_eq!(
            summary(&photos),
            [
                ("x".into(), Kind::RafJpg, false),
                ("x".into(), Kind::Jpg, true)
            ]
        );
        assert_eq!(photos[0].jpg(), Some(Path::new("/shoot/x.JPG")));
        assert_eq!(photos[0].sidecar(), Some(Path::new("/shoot/x.xmp")));
        assert_eq!(photos[1].jpg(), Some(Path::new("/shoot/x.jpg")));
        assert_eq!(photos[1].sidecar(), None);
    }

    #[test]
    fn jpg_and_jpeg_with_the_same_base_name_are_duplicates_too() {
        // Given out of byte order, to show the sort decides which one pairs.
        let photos = pair(paths(&["x.jpg", "x.jpeg"]));
        assert_eq!(
            summary(&photos),
            [
                ("x".into(), Kind::Jpg, false),
                ("x".into(), Kind::Jpg, true)
            ]
        );
        assert_eq!(photos[0].jpg(), Some(Path::new("/shoot/x.jpeg")));
        assert_eq!(photos[1].jpg(), Some(Path::new("/shoot/x.jpg")));
    }

    #[test]
    fn a_jpg_or_jpeg_pairs_before_a_copy_with_a_rarer_ending() {
        let photos = pair(paths(&[
            "x.raf", "x.JFIF", "x.jpe", "x.jpg", "x.jpeg", "x.xmp",
        ]));
        assert_eq!(photos[0].sidecar(), Some(Path::new("/shoot/x.xmp")));
        let jpgs: Vec<_> = photos.iter().map(|photo| photo.jpg().unwrap()).collect();
        let expected =
            ["x.jpeg", "x.jpg", "x.JFIF", "x.jpe"].map(|name| Path::new("/shoot").join(name));
        assert_eq!(jpgs, expected);
    }

    #[test]
    fn a_second_raf_with_the_same_base_name_is_a_duplicate() {
        let photos = pair(paths(&["x.raf", "x.RAF", "x.jpg", "x.xmp"]));
        assert_eq!(
            summary(&photos),
            [
                ("x".into(), Kind::RafJpg, false),
                ("x".into(), Kind::Raf, true)
            ]
        );
        assert_eq!(photos[0].raf(), Some(Path::new("/shoot/x.RAF")));
        assert_eq!(photos[0].sidecar(), Some(Path::new("/shoot/x.xmp")));
        assert_eq!(photos[1].raf(), Some(Path::new("/shoot/x.raf")));
        assert_eq!(photos[1].sidecar(), None);
    }

    #[test]
    fn duplicate_rafs_and_jpgs_do_not_pair_with_each_other() {
        let photos = pair(paths(&["x.raf", "x.jpg", "x.RAF", "x.JPG"]));
        assert_eq!(
            summary(&photos),
            [
                ("x".into(), Kind::RafJpg, false),
                ("x".into(), Kind::Raf, true),
                ("x".into(), Kind::Jpg, true),
            ]
        );
        assert_eq!(photos[0].raf(), Some(Path::new("/shoot/x.RAF")));
        assert_eq!(photos[0].jpg(), Some(Path::new("/shoot/x.JPG")));
    }

    #[test]
    fn a_view_only_file_is_an_item_of_its_own_with_no_sidecar() {
        let photos = pair(paths(&[
            "a.gif", "a.jpg", "a.GIF", "a.raf", "a.png", "a.xmp", "b.gif", "b.xmp",
        ]));
        assert_eq!(
            summary(&photos),
            [
                ("a".into(), Kind::RafJpg, false),
                ("a".into(), Kind::ViewOnly(Format::Gif), false),
                ("a".into(), Kind::ViewOnly(Format::Gif), false),
                ("a".into(), Kind::ViewOnly(Format::Png), false),
                ("b".into(), Kind::ViewOnly(Format::Gif), false),
            ]
        );
        let names = ["a.GIF", "a.gif", "a.png", "b.gif"].map(|name| Path::new("/shoot").join(name));
        for (photo, name) in photos[1..].iter().zip(&names) {
            assert_eq!(photo.view_only_file(), Some(&**name));
            assert_eq!(photo.key(), Some(&**name));
            assert!(photo.images().eq([name]) && photo.files().eq([name]));
            assert!(!photo.can_be_marked());
        }
        assert!(photos[0].can_be_marked());
        assert!(!photos[1].has_same_files(&photos[2]));
    }

    #[test]
    fn hidden_files_are_left_out() {
        let photos = pair(paths(&[
            "._a.JPG",
            ".hidden.jpg",
            "..jpg",
            "...raf",
            ".a.xmp",
            "a.JPG",
        ]));
        assert_eq!(summary(&photos), [("a".into(), Kind::Jpg, false)]);
        assert_eq!(photos[0].sidecar(), None);
    }

    #[test]
    fn a_sidecar_must_match_the_base_name_in_case() {
        let photos = pair(paths(&["DSCF0001.RAF", "dscf0001.xmp"]));
        assert_eq!(summary(&photos), [("DSCF0001".into(), Kind::Raf, false)]);
        assert_eq!(photos[0].sidecar(), None);
    }

    #[test]
    fn a_sidecar_in_another_folder_does_not_belong() {
        let photos = pair([
            PathBuf::from("/b/x.jpg"),
            PathBuf::from("/a/x.xmp"),
            PathBuf::from("/a/y.jpg"),
        ]);
        let jpgs: Vec<_> = photos
            .iter()
            .map(|p| p.jpg().unwrap().to_path_buf())
            .collect();
        assert_eq!(jpgs, [PathBuf::from("/a/y.jpg"), PathBuf::from("/b/x.jpg")]);
        assert!(photos.iter().all(|p| p.sidecar().is_none()));
    }

    #[cfg(unix)]
    #[test]
    fn names_that_are_not_utf8_still_pair() {
        use std::os::unix::ffi::OsStrExt;
        let name = |ext: &[u8]| {
            PathBuf::from("/shoot")
                .join(OsStr::from_bytes(&[b"pic_\xff.".as_slice(), ext].concat()))
        };
        let photos = pair([name(b"raf"), name(b"jpg")]);
        assert_eq!(photos.len(), 1);
        assert_eq!(photos[0].kind(), Kind::RafJpg);
        assert_eq!(photos[0].base().as_bytes(), b"pic_\xff");
    }

    #[test]
    fn files_in_different_folders_never_pair() {
        let photos = pair([PathBuf::from("/a/x.raf"), PathBuf::from("/b/x.jpg")]);
        assert_eq!(
            summary(&photos),
            [
                ("x".into(), Kind::Raf, false),
                ("x".into(), Kind::Jpg, false)
            ]
        );
    }

    #[test]
    fn only_the_last_extension_is_dropped_from_the_base_name() {
        let photos = pair(paths(&["a.b.raf", "a.b.jpg"]));
        assert_eq!(summary(&photos), [("a.b".into(), Kind::RafJpg, false)]);
    }

    #[test]
    fn photos_come_back_sorted_by_base_name() {
        let photos = pair(paths(&["c.jpg", "a.jpg", "b.raf"]));
        let bases: Vec<_> = summary(&photos).into_iter().map(|s| s.0).collect();
        assert_eq!(bases, ["a", "b", "c"]);
    }
}
