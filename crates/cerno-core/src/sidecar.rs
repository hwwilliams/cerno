//! Reads and writes a photo's mark in its XMP sidecar file (D-16). The text inside is the
//! `xmp` module's job. This one finds the file, and writes it whole or not at all.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use crate::pairing::Photo;
use crate::xmp::{self, Mark};

/// Where a photo's sidecar is, or goes when it has none yet: the base name with `.xmp`, in the
/// photo's folder.
pub fn sidecar_path(photo: &Photo) -> PathBuf {
    if let Some(path) = photo.sidecar() {
        return path.to_owned();
    }
    let file = photo
        .jpg()
        .or(photo.raf())
        .expect("a photo has a RAF or a JPEG");
    let mut name = photo.base().to_owned();
    name.push(".xmp");
    file.with_file_name(name)
}

/// The photo's mark, read from its sidecar. A photo with no sidecar has none.
pub fn read_mark(photo: &Photo) -> io::Result<Option<Mark>> {
    match read(&sidecar_path(photo))? {
        Some(text) => xmp::mark(&text),
        None => Ok(None),
    }
}

/// Writes `mark` to the photo's sidecar, or clears its mark when `mark` is `None`. Creates the
/// sidecar when needed, and deletes one Cerno created once nothing is left in it (D-42).
///
/// A duplicate (D-72) can't be marked, since the sidecar with its base name belongs to the
/// photo that paired (D-86).
pub fn write_mark(photo: &Photo, mark: Option<&Mark>) -> io::Result<()> {
    if photo.is_duplicate() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a duplicate has no sidecar of its own, so it can't be marked",
        ));
    }
    let path = sidecar_path(photo);
    let old = read(&path)?;
    match xmp::with_mark(old.as_deref(), mark)? {
        Some(new) if old.as_deref() == Some(new.as_str()) => Ok(()),
        Some(new) => replace(&path, new.as_bytes()),
        None => match fs::remove_file(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            other => other,
        },
    }
}

/// A sidecar's text, or `None` when there's no file.
fn read(path: &Path) -> io::Result<Option<String>> {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidData, "the sidecar isn't UTF-8 text")
        }),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Replaces the file at `path` with `contents`. The new text goes to a hidden file in the same
/// folder first, which is then renamed over the old one, so a crash leaves either the old file
/// or the new one. Hidden files never count as photos or sidecars (D-73).
fn replace(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut name = std::ffi::OsString::from(".");
    name.push(path.file_name().expect("a sidecar path names a file"));
    name.push(".cerno-tmp");
    let temp = path.with_file_name(name);
    let written = write_new(&temp, path, contents).and_then(|()| fs::rename(&temp, path));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written?;
    sync_folder(path);
    Ok(())
}

/// Writes `contents` to a new file at `temp`, with the permissions of the file at `like` when
/// there is one, and makes sure it reaches the disk.
fn write_new(temp: &Path, like: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = File::create(temp)?;
    file.write_all(contents)?;
    match fs::metadata(like) {
        Ok(meta) => file.set_permissions(meta.permissions())?,
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    file.sync_all()
}

/// Makes sure a rename in the file's folder reaches the disk. This is a best effort: the
/// sidecar is already in place, and some file systems can't sync a folder.
fn sync_folder(path: &Path) {
    #[cfg(unix)]
    if let Some(folder) = path.parent()
        && let Ok(folder) = File::open(folder)
    {
        let _ = folder.sync_all();
    }
    #[cfg(not(unix))]
    let _ = path;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scan_folder;

    /// Another app's sidecar, with a rating and a keyword.
    const OTHER_APP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
   xmp:Rating="RATING">
   <dc:subject><rdf:Bag><rdf:li>harbour</rdf:li></rdf:Bag></dc:subject>
  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"#;

    /// A temp folder holding `files`, each given its contents.
    fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(tmp.path().join(name), text).unwrap();
        }
        tmp
    }

    /// The photo with base name `base`, as a fresh scan finds it. Rescanning stands in for a
    /// restart.
    fn photo(dir: &Path, base: &str) -> Photo {
        scan_folder(dir)
            .unwrap()
            .into_iter()
            .find(|p| p.base() == base && !p.is_duplicate())
            .unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn moved(target: &str) -> Mark {
        Mark::Move(target.into())
    }

    #[test]
    fn marks_read_back_the_same_after_a_restart() {
        let tmp = folder(&[("a.raf", ""), ("a.jpg", ""), ("b.jpg", "")]);
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        write_mark(&photo(tmp.path(), "b"), Some(&Mark::Delete)).unwrap();
        assert_eq!(
            names(tmp.path()),
            ["a.jpg", "a.raf", "a.xmp", "b.jpg", "b.xmp"]
        );
        let a = photo(tmp.path(), "a");
        assert_eq!(a.sidecar(), Some(tmp.path().join("a.xmp").as_path()));
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
        assert_eq!(
            read_mark(&photo(tmp.path(), "b")).unwrap(),
            Some(Mark::Delete)
        );
    }

    #[test]
    fn another_apps_sidecar_keeps_its_fields_through_a_mark_and_a_clear() {
        let original = OTHER_APP.replace("RATING", "3");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(Mark::Delete)
        );
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(
            fs::read_to_string(tmp.path().join("a.xmp")).unwrap(),
            original
        );
    }

    #[test]
    fn clearing_deletes_a_sidecar_cerno_made() {
        let tmp = folder(&[("a.jpg", "")]);
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
    }

    #[test]
    fn clearing_never_deletes_another_apps_sidecar() {
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "-1"))]);
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(Mark::Delete)
        );
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        let left = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(
            left.contains("harbour") && !left.contains("Rating"),
            "{left}"
        );
    }

    #[test]
    fn clearing_a_photo_with_no_sidecar_makes_none() {
        let tmp = folder(&[("a.jpg", "")]);
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
    }

    #[test]
    fn a_duplicate_cant_be_marked() {
        let tmp = folder(&[("x.jpg", ""), ("x.jpeg", "")]);
        let duplicate = scan_folder(tmp.path())
            .unwrap()
            .into_iter()
            .find(Photo::is_duplicate)
            .unwrap();
        let err = write_mark(&duplicate, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(names(tmp.path()), ["x.jpeg", "x.jpg"]);
    }

    #[test]
    fn the_sidecar_keeps_its_own_name() {
        let tmp = folder(&[("a.jpg", ""), ("a.XMP", &OTHER_APP.replace("RATING", "2"))]);
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        assert_eq!(names(tmp.path()), ["a.XMP", "a.jpg"]);
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(moved("./picks"))
        );
    }

    #[test]
    fn a_sidecar_that_isnt_text_is_left_alone() {
        let tmp = folder(&[("a.jpg", "")]);
        fs::write(tmp.path().join("a.xmp"), b"\xff\xfe").unwrap();
        let a = photo(tmp.path(), "a");
        assert_eq!(
            read_mark(&a).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let err = write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read(tmp.path().join("a.xmp")).unwrap(), b"\xff\xfe");
    }

    #[cfg(unix)]
    #[test]
    fn a_write_keeps_the_permissions_and_leaves_no_temp_file() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
        let path = tmp.path().join("a.xmp");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o640
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_write_leaves_the_old_sidecar() {
        use std::os::unix::fs::PermissionsExt;
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let a = photo(tmp.path(), "a");
        // A folder Cerno can't write to stops the temp file. Root can write anyway.
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let result = write_mark(&a, Some(&Mark::Delete));
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        if result.is_ok() {
            return;
        }
        assert_eq!(
            fs::read_to_string(tmp.path().join("a.xmp")).unwrap(),
            original
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }
}
