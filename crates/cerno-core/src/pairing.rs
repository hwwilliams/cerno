//! Groups the files in a folder into photos. A RAF and a JPEG with the same base name are one photo
//! (D-01), and the XMP sidecar with that base name belongs to it (D-16). A GIF is an item of its own
//! (D-180).

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// Which files a photo has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    RafJpg,
    Raf,
    Jpg,
    Gif,
}

/// One photo: a RAF, a JPEG or both, and its sidecar if there is one. Or a GIF on its own, which can
/// only be looked at (D-180).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Photo {
    base: OsString,
    raf: Option<PathBuf>,
    jpg: Option<PathBuf>,
    gif: Option<PathBuf>,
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

    /// The GIF. A photo with one has no other file.
    pub fn gif(&self) -> Option<&Path> {
        self.gif.as_deref()
    }

    /// The RAF, then the JPEG. Or the GIF. `files` has the sidecar as well.
    pub fn images(&self) -> impl Iterator<Item = &Path> {
        [self.raf(), self.jpg(), self.gif()].into_iter().flatten()
    }

    /// The sidecar, when one exists already.
    pub fn sidecar(&self) -> Option<&Path> {
        self.sidecar.as_deref()
    }

    /// The path that tells the photo from the others: its JPEG, or its RAF when it has none, or its GIF.
    pub fn key(&self) -> Option<&Path> {
        self.jpg().or(self.raf()).or(self.gif())
    }

    /// Every file the photo has: its JPEG, its RAF, its GIF and its sidecar.
    pub fn files(&self) -> impl Iterator<Item = &Path> {
        [self.jpg(), self.raf(), self.gif(), self.sidecar()]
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

    /// Whether the photo can have a sidecar, for a mark or a turn. A duplicate can't (D-86), and a GIF
    /// can't (D-180).
    pub fn can_be_marked(&self) -> bool {
        !self.duplicate && self.gif.is_none()
    }

    pub fn kind(&self) -> Kind {
        match (&self.raf, &self.jpg) {
            (Some(_), Some(_)) => Kind::RafJpg,
            (Some(_), None) => Kind::Raf,
            (None, Some(_)) => Kind::Jpg,
            (None, None) => Kind::Gif,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum FileType {
    Raf,
    Jpg,
    Gif,
    Xmp,
}

/// Extensions match in any case, and `.jpeg` counts as a JPEG (D-70). Names that start with a
/// dot are hidden files, such as the `._DSCF0001.JPG` files macOS writes on memory cards, and
/// are left out (D-73).
pub(crate) fn file_type(path: &Path) -> Option<FileType> {
    if path.file_name()?.as_encoded_bytes().starts_with(b".") {
        return None;
    }
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    match ext.as_str() {
        "raf" => Some(FileType::Raf),
        "jpg" | "jpeg" => Some(FileType::Jpg),
        "gif" => Some(FileType::Gif),
        "xmp" => Some(FileType::Xmp),
        _ => None,
    }
}

#[derive(Default)]
struct Group {
    raf: Vec<PathBuf>,
    jpg: Vec<PathBuf>,
    gif: Vec<PathBuf>,
    xmp: Vec<PathBuf>,
}

/// Groups files into photos. Files pair when they are in the same folder and their base names
/// match exactly, letter case included (D-71). A GIF pairs with nothing, and comes after the photos
/// that share its base name. Other files, and sidecars with no photo, are left out. Photos come back
/// sorted by folder, then base name.
///
/// Paths in one folder must name it the same way: `a.raf` and `./a.jpg` count as two folders.
/// `scan_folder` always passes them that way.
pub fn pair(files: impl IntoIterator<Item = PathBuf>) -> Vec<Photo> {
    let mut files: Vec<(FileType, PathBuf)> = files
        .into_iter()
        .filter_map(|p| file_type(&p).map(|t| (t, p)))
        .collect();
    files.sort_by(|a, b| a.1.cmp(&b.1));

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
            FileType::Gif => g.gif.push(path),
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
                gif: None,
                sidecar: g.xmp.into_iter().next(),
                duplicate: false,
            });
        }
        let extra = |raf: Option<PathBuf>, jpg: Option<PathBuf>| Photo {
            base: base.clone(),
            raf,
            jpg,
            gif: None,
            sidecar: None,
            duplicate: true,
        };
        photos.extend(raf.map(|p| extra(Some(p), None)));
        photos.extend(jpg.map(|p| extra(None, Some(p))));
        photos.extend(g.gif.into_iter().map(|gif| Photo {
            base: base.clone(),
            raf: None,
            jpg: None,
            gif: Some(gif),
            sidecar: None,
            duplicate: false,
        }));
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
        let photos = pair(paths(&["a.RAF", "a.jpg", "b.Raf", "b.JPEG", "c.jpeg"]));
        assert_eq!(
            summary(&photos),
            [
                ("a".into(), Kind::RafJpg, false),
                ("b".into(), Kind::RafJpg, false),
                ("c".into(), Kind::Jpg, false),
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
    fn a_gif_is_an_item_of_its_own_with_no_sidecar() {
        let photos = pair(paths(&[
            "a.gif", "a.jpg", "a.GIF", "a.raf", "a.xmp", "b.gif", "b.xmp",
        ]));
        assert_eq!(
            summary(&photos),
            [
                ("a".into(), Kind::RafJpg, false),
                ("a".into(), Kind::Gif, false),
                ("a".into(), Kind::Gif, false),
                ("b".into(), Kind::Gif, false),
            ]
        );
        let names = ["a.GIF", "a.gif", "b.gif"].map(|name| Path::new("/shoot").join(name));
        for (photo, name) in photos[1..].iter().zip(&names) {
            assert_eq!(photo.gif(), Some(&**name));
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
