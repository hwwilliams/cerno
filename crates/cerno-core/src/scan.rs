//! Reads a folder and pairs its files into photos. Walking into subfolders is a separate step.

use std::io;
use std::path::Path;

use crate::pairing::{Photo, pair};

/// The photos directly in `dir`, sorted by base name. Subfolders are skipped. A link to a file
/// counts as that file. A file that disappears during the scan, or a link to nothing, is skipped.
/// Any other error, such as a folder that can be listed but not opened, is returned.
pub fn scan_folder(dir: &Path) -> io::Result<Vec<Photo>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir)? {
        let path = entry?.path();
        // `fs::metadata` follows links, so a link to a file counts and a link to a folder doesn't.
        match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => files.push(path),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
    }
    Ok(pair(files))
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
        if !nix_is_root() {
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        }
    }

    /// Whether the tests run as root, which can open any folder. A new file belongs to the
    /// user who made it, so its owner gives the user on both Linux and macOS.
    #[cfg(unix)]
    fn nix_is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let file = tempfile::tempfile().unwrap();
        file.metadata().unwrap().uid() == 0
    }
}
