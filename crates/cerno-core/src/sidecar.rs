//! Reads and writes a photo's mark in its XMP sidecar file (D-16). The text inside is the
//! `xmp` module's job. This one finds the file, and writes it whole or not at all.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::pairing::Photo;
use crate::scan::scan_folder;
use crate::xmp::{self, Mark};

/// How many times a write starts again when the sidecar changes while Cerno writes it.
const TRIES: usize = 3;

/// Where a photo's sidecar is, or goes when it has none yet: the base name with `.xmp`, in the
/// photo's folder. A duplicate has no sidecar of its own (D-86), so it gets `None`.
pub fn sidecar_path(photo: &Photo) -> Option<PathBuf> {
    if photo.is_duplicate() {
        return None;
    }
    Some(
        photo
            .sidecar()
            .map_or_else(|| new_path(photo), Path::to_owned),
    )
}

/// The photo's mark, read from its sidecar. A photo with no sidecar has none, and neither has a
/// duplicate (D-86).
pub fn read_mark(photo: &Photo) -> io::Result<Option<Mark>> {
    if photo.is_duplicate() {
        return Ok(None);
    }
    let path = match photo.sidecar() {
        Some(path) => path.to_owned(),
        // Most photos have no sidecar, so a quick look for each letter case of the name comes
        // before reading the folder.
        None if !any_case_exists(photo)? => return Ok(None),
        None => match on_disk(photo)? {
            Some(path) => path,
            None => return Ok(None),
        },
    };
    match read(&path)? {
        Some(sidecar) => xmp::mark(&sidecar.text),
        None => Ok(None),
    }
}

/// Writes `mark` to the photo's sidecar, or clears its mark when `mark` is `None`. Creates the
/// sidecar when needed, and deletes one Cerno created once nothing is left in it (D-42).
///
/// A duplicate (D-72) can't be marked, since the sidecar with its base name belongs to the
/// photo that paired (D-86). A read-only sidecar is left as it is.
pub fn write_mark(photo: &Photo, mark: Option<&Mark>) -> io::Result<()> {
    if photo.is_duplicate() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a duplicate has no sidecar of its own, so it can't be marked",
        ));
    }
    let target = Target::of(&sidecar_for_write(photo)?)?;
    for _ in 0..TRIES {
        if write_once(&target, mark)? {
            return Ok(());
        }
    }
    Err(io::Error::other(
        "the sidecar kept changing while Cerno wrote it",
    ))
}

/// One try at a write. `false` means the sidecar changed after Cerno read it, so nothing was
/// written.
fn write_once(target: &Target, mark: Option<&Mark>) -> io::Result<bool> {
    let old = read(&target.path)?;
    if old.as_ref().is_some_and(|o| o.permissions.readonly()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the sidecar is read-only",
        ));
    }
    let new = match xmp::with_mark(old.as_ref().map(|o| o.text.as_str()), mark)? {
        // Through a link Cerno deletes nothing, since the link may be another app's. It leaves
        // the file empty instead.
        None if target.linked && old.is_some() => Some(xmp::NEW_SIDECAR.to_owned()),
        new => new,
    };
    match (old, new) {
        (None, None) => Ok(true),
        (Some(old), Some(new)) if old.text == new => Ok(true),
        (old, Some(new)) => replace(&target.path, old.as_ref(), new.as_bytes()),
        (Some(old), None) => remove(&target.path, &old),
    }
}

/// The usual name for a photo's sidecar: its base name with `.xmp`, in its folder.
fn new_path(photo: &Photo) -> PathBuf {
    let file = photo
        .jpg()
        .or(photo.raf())
        .expect("a photo has a RAF or a JPEG");
    let mut name = photo.base().to_owned();
    name.push(".xmp");
    file.with_file_name(name)
}

/// Whether a file has the photo's base name with `.xmp` in any letter case, such as `a.XMP`. Its
/// eight spellings take eight quick looks, where reading the folder would take far longer.
fn any_case_exists(photo: &Photo) -> io::Result<bool> {
    let usual = new_path(photo);
    for spelling in 0..8u8 {
        let ext: String = "xmp"
            .chars()
            .enumerate()
            .map(|(i, c)| {
                if spelling & (1 << i) != 0 {
                    c.to_ascii_uppercase()
                } else {
                    c
                }
            })
            .collect();
        if exists(&usual.with_extension(ext))? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The sidecar a write goes to: the one the scan found, one that has appeared since with the
/// photo's base name and any letter case of `.xmp`, or a new one with the usual name.
///
/// Refuses when something Cerno can't use already has the usual name. On a disk that ignores
/// letter case, `DSCF0001.xmp` is also `dscf0001.xmp`, so two photos whose base names differ
/// only in case would share one sidecar. A link to nothing is refused too.
fn sidecar_for_write(photo: &Photo) -> io::Result<PathBuf> {
    if let Some(path) = photo.sidecar() {
        return Ok(path.to_owned());
    }
    if let Some(path) = on_disk(photo)? {
        return Ok(path);
    }
    let path = new_path(photo);
    if exists(&path)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "another file has the name this photo's sidecar needs, such as one named in another \
             letter case, or a link to nothing",
        ));
    }
    Ok(path)
}

/// The photo's sidecar as its folder holds it now, found the way a scan finds it.
fn on_disk(photo: &Photo) -> io::Result<Option<PathBuf>> {
    Ok(scan_folder(folder_of(&new_path(photo)))?
        .into_iter()
        .find(|p| p.base() == photo.base() && !p.is_duplicate())
        .and_then(|p| p.sidecar().map(Path::to_owned)))
}

/// Whether anything is at `path`, a link to nothing included.
fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// The folder that holds `path`. A bare file name is in the current folder.
fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    }
}

/// Where a write goes: the sidecar, or the file it links to, so the link stays a link.
struct Target {
    path: PathBuf,
    linked: bool,
}

impl Target {
    fn of(path: &Path) -> io::Result<Target> {
        let linked = match fs::symlink_metadata(path) {
            Ok(meta) => meta.file_type().is_symlink(),
            Err(e) if e.kind() == io::ErrorKind::NotFound => false,
            Err(e) => return Err(e),
        };
        if !linked {
            return Ok(Target {
                path: path.to_owned(),
                linked,
            });
        }
        match fs::canonicalize(path) {
            Ok(path) => Ok(Target { path, linked }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the sidecar is a link to a file that isn't there",
            )),
            Err(e) => Err(e),
        }
    }
}

/// A sidecar as Cerno read it.
struct Sidecar {
    text: String,
    permissions: fs::Permissions,
}

/// The sidecar at `path`, or `None` when there's no file. Refuses anything but a file, such as
/// a named pipe, which would wait for a writer forever.
fn read(path: &Path) -> io::Result<Option<Sidecar>> {
    let not_found = |e: io::Error| match e.kind() {
        io::ErrorKind::NotFound => Ok(None),
        _ => Err(e),
    };
    let meta = match fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) => return not_found(e),
    };
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the sidecar isn't a file",
        ));
    }
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) => return not_found(e),
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the sidecar isn't UTF-8 text"))?;
    Ok(Some(Sidecar {
        text,
        permissions: meta.permissions(),
    }))
}

/// Whether the sidecar at `path` is still as Cerno read it (`old`), so a write never loses a
/// change another app made in the meantime. Its permissions count too, so a sidecar made
/// read-only in the meantime is left alone (D-92).
fn unchanged(path: &Path, old: Option<&Sidecar>) -> io::Result<bool> {
    Ok(match old {
        None => !exists(path)?,
        Some(old) => read(path)?
            .is_some_and(|now| now.text == old.text && now.permissions == old.permissions),
    })
}

/// Replaces the sidecar at `path` with `contents`, as long as it's still as Cerno read it
/// (`old`). The new text goes to a hidden file in the same folder first, which is then renamed
/// over the old one, so a crash leaves either the old file or the new one. Hidden files never
/// count as photos or sidecars (D-73). `false` means the sidecar changed, so nothing was written.
fn replace(path: &Path, old: Option<&Sidecar>, contents: &[u8]) -> io::Result<bool> {
    let (mut temp, mut file) = TempFile::new(folder_of(path), old.is_some())?;
    file.write_all(contents)?;
    if let Some(old) = old {
        copy_permissions(&file, &old.permissions);
    }
    file.sync_all()?;
    drop(file);
    if !unchanged(path, old)? {
        return Ok(false);
    }
    fs::rename(&temp.path, path)?;
    temp.renamed = true;
    sync_folder(path);
    Ok(true)
}

/// Deletes the sidecar at `path`, as long as it's still as Cerno read it (`old`). `false` means
/// it changed, so nothing was deleted.
fn remove(path: &Path, old: &Sidecar) -> io::Result<bool> {
    if !unchanged(path, Some(old))? {
        return Ok(false);
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        other => other?,
    }
    sync_folder(path);
    Ok(true)
}

/// Gives the new file the old one's permissions. Some disks, such as FAT ones, can't keep them,
/// and the write goes on without.
fn copy_permissions(file: &File, permissions: &fs::Permissions) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = file.set_permissions(fs::Permissions::from_mode(permissions.mode() & 0o777));
    }
    #[cfg(not(unix))]
    let _ = (file, permissions);
}

/// A hidden file a write puts its text in. It's deleted unless it was renamed into place.
struct TempFile {
    path: PathBuf,
    renamed: bool,
}

/// Counts the temp files this run has made, so each gets a name of its own.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

impl TempFile {
    /// Makes a new temp file in `folder`. Its name is short, so it fits wherever the sidecar's
    /// name fits, and never one that's there already, so two writes never share one. When
    /// `private`, only its owner can read it until it gets the old file's permissions.
    fn new(folder: &Path, private: bool) -> io::Result<(TempFile, File)> {
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        loop {
            let n = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
            let path = folder.join(format!(".cerno-{}-{n}.tmp", std::process::id()));
            match options.open(&path) {
                Ok(file) => {
                    let temp = TempFile {
                        path,
                        renamed: false,
                    };
                    return Ok((temp, file));
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.renamed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Makes sure a rename or a delete in the file's folder reaches the disk. This is a best
/// effort: the change is made already, and some file systems can't sync a folder.
fn sync_folder(path: &Path) {
    #[cfg(unix)]
    if let Ok(folder) = File::open(folder_of(path)) {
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
        // Unlike a new file under any usual umask, and unlike a temp file kept private.
        fs::set_permissions(&path, fs::Permissions::from_mode(0o604)).unwrap();
        write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o604
        );
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(Mark::Delete)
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
        if is_root() {
            return;
        }
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(
            fs::read_to_string(tmp.path().join("a.xmp")).unwrap(),
            original
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_write_that_fails_after_its_temp_file_is_made_deletes_it() {
        // A folder where the sidecar should be lets the temp file be made, then fails.
        let tmp = folder(&[("a.jpg", "")]);
        fs::create_dir(tmp.path().join("a.xmp")).unwrap();
        let old = Sidecar {
            text: String::new(),
            permissions: fs::metadata(tmp.path().join("a.jpg"))
                .unwrap()
                .permissions(),
        };
        assert!(replace(&tmp.path().join("a.xmp"), Some(&old), b"new").is_err());
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_sidecar_that_changed_since_it_was_read_is_left_alone() {
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        let mut old = read(&path).unwrap().unwrap();
        old.text = OTHER_APP.replace("RATING", "4");
        assert!(!replace(&path, Some(&old), b"new").unwrap());
        assert!(!remove(&path, &old).unwrap());
        // A sidecar that appeared since Cerno found none.
        assert!(!replace(&path, None, b"new").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_made_read_only_since_it_was_read_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        let old = read(&path).unwrap().unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        assert!(!replace(&path, Some(&old), b"new").unwrap());
        assert!(!remove(&path, &old).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[test]
    fn a_duplicate_reads_no_mark_and_has_no_sidecar() {
        let tmp = folder(&[("x.jpeg", ""), ("x.jpg", "")]);
        write_mark(&photo(tmp.path(), "x"), Some(&Mark::Delete)).unwrap();
        let duplicate = scan_folder(tmp.path())
            .unwrap()
            .into_iter()
            .find(Photo::is_duplicate)
            .unwrap();
        assert_eq!(read_mark(&duplicate).unwrap(), None);
        assert_eq!(sidecar_path(&duplicate), None);
    }

    #[test]
    fn one_photo_can_be_written_again_and_again_without_a_rescan() {
        let tmp = folder(&[("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        write_mark(&a, Some(&moved("./picks"))).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
        write_mark(&a, None).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
    }

    #[test]
    fn a_sidecar_made_after_the_scan_is_used_with_its_own_name() {
        let tmp = folder(&[("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        let other = OTHER_APP.replace("RATING", "2");
        fs::write(tmp.path().join("a.XMP"), &other).unwrap();
        // Clearing a photo that has no mark leaves the new file as it is.
        write_mark(&a, None).unwrap();
        assert_eq!(fs::read_to_string(tmp.path().join("a.XMP")).unwrap(), other);
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        assert_eq!(names(tmp.path()), ["a.XMP", "a.jpg"]);
        // The photo from before the file was made reads the mark back too.
        assert_eq!(read_mark(&a).unwrap(), Some(Mark::Delete));
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(Mark::Delete)
        );
    }

    #[test]
    fn a_photo_with_a_long_name_can_be_marked() {
        // 251 bytes with `.jpg` or `.xmp`, close to the 255 most file systems allow.
        let base = "a".repeat(247);
        let tmp = folder(&[(&format!("{base}.jpg"), "")]);
        write_mark(&photo(tmp.path(), &base), Some(&Mark::Delete)).unwrap();
        assert_eq!(
            read_mark(&photo(tmp.path(), &base)).unwrap(),
            Some(Mark::Delete)
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_read_only_sidecar_is_left_alone() {
        use std::os::unix::fs::PermissionsExt;
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        fs::set_permissions(&path, fs::Permissions::from_mode(0o444)).unwrap();
        let err = write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_sidecar_is_written_through_its_link_and_never_deleted() {
        use std::os::unix::fs::symlink;
        let elsewhere = folder(&[("b.jpg", "")]);
        write_mark(&photo(elsewhere.path(), "b"), Some(&Mark::Delete)).unwrap();
        let real = elsewhere.path().join("b.xmp");
        let tmp = folder(&[("a.jpg", "")]);
        let link = tmp.path().join("a.xmp");
        symlink(&real, &link).unwrap();

        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            read_mark(&photo(elsewhere.path(), "b")).unwrap(),
            Some(moved("./picks"))
        );

        // Cerno made the file, but clearing it through the link empties it instead.
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(fs::read_to_string(&real).unwrap(), xmp::NEW_SIDECAR);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nothing_is_never_replaced() {
        let tmp = folder(&[("a.jpg", "")]);
        let link = tmp.path().join("a.xmp");
        std::os::unix::fs::symlink(tmp.path().join("missing.xmp"), &link).unwrap();
        let a = photo(tmp.path(), "a");
        assert_eq!(read_mark(&a).unwrap(), None);
        let err = write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_named_pipe_where_the_sidecar_goes_is_refused_without_waiting() {
        let tmp = folder(&[("a.jpg", "")]);
        let status = std::process::Command::new("mkfifo")
            .arg(tmp.path().join("a.xmp"))
            .status()
            .unwrap();
        assert!(status.success());
        let a = photo(tmp.path(), "a");
        assert_eq!(read_mark(&a).unwrap(), None);
        let err = write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        let fifo = tmp.path().join("a.xmp");
        assert_eq!(
            read(&fifo).err().map(|e| e.kind()),
            Some(io::ErrorKind::InvalidInput)
        );
    }

    #[test]
    fn a_bare_file_name_is_in_the_current_folder() {
        assert_eq!(folder_of(Path::new("a.xmp")), Path::new("."));
        assert_eq!(folder_of(Path::new("/shoot/a.xmp")), Path::new("/shoot"));
    }

    /// Whether the tests run as root, which can write to any folder. A new file belongs to the
    /// user who made it, so its owner gives the user on both Linux and macOS.
    #[cfg(unix)]
    fn is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let file = tempfile::tempfile().unwrap();
        file.metadata().unwrap().uid() == 0
    }
}
