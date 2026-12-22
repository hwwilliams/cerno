//! Reads a file, and writes one whole or not at all, so a crash never leaves half of one. Sidecars
//! and settings share this. Files that change folders are renamed or copied here too, and never over
//! another file.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use rustix::fs::{CWD, RenameFlags, renameat_with};
use rustix::io::Errno;

/// The folder that holds `path`. A bare file name is in the current folder.
pub(crate) fn folder_of(path: &Path) -> &Path {
    match path.parent() {
        Some(folder) if !folder.as_os_str().is_empty() => folder,
        _ => Path::new("."),
    }
}

/// The most a sidecar or the settings file may hold. A sidecar is a few KB, and more with an
/// editor's masks in it. A bigger file is damaged, or something else under that name.
const MOST_BYTES: u64 = 64 << 20;

/// The bytes of the file at `path` and its permissions, or None when there's no file. Refuses one
/// past `MOST_BYTES`, and anything but a file, such as a named pipe, which would wait for a writer
/// forever. `what` names
/// the file in that error, such as "the sidecar".
pub(crate) fn read(path: &Path, what: &str) -> io::Result<Option<(Vec<u8>, fs::Permissions)>> {
    let read = || {
        let meta = fs::metadata(path)?;
        if !meta.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("{what} isn't a file"),
            ));
        }
        let mut bytes = Vec::new();
        // Read through a limit, since the file may grow after its size is checked.
        File::open(path)?
            .take(MOST_BYTES + 1)
            .read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MOST_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("{what} is too big"),
            ));
        }
        Ok((bytes, meta.permissions()))
    };
    match read() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Whether anything is at `path`, a link to nothing included.
pub(crate) fn exists(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e),
    }
}

/// Where a write goes: the file, or the one it links to, so the link stays a link.
pub(crate) struct Target {
    pub(crate) path: PathBuf,
    pub(crate) linked: bool,
}

impl Target {
    /// `what` names the file in an error, such as "the sidecar".
    pub(crate) fn of(path: &Path, what: &str) -> io::Result<Target> {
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
                format!("{what} is a link to a file that isn't there"),
            )),
            Err(e) => Err(e),
        }
    }
}

/// Replaces the file at `path` with `contents`. They go to a hidden file in the same folder
/// first, which is then renamed over the old one, so a crash leaves either the old file or the
/// new one. Hidden files never count as photos or sidecars (D-73). The new file gets
/// `permissions`, those of the file it replaces, if there is one.
///
/// `still_wanted` is asked last, just before the rename. When it says no, nothing is written, and
/// the result is `false`.
pub(crate) fn replace(
    path: &Path,
    permissions: Option<&fs::Permissions>,
    contents: &[u8],
    still_wanted: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let mut temp = TempFile::holding(folder_of(path), permissions, contents)?;
    if !still_wanted()? {
        return Ok(false);
    }
    fs::rename(&temp.path, path)?;
    temp.renamed = true;
    sync_folder(path);
    Ok(true)
}

/// Writes `contents` to a new file at `path`, with `permissions` if given. It never takes the place
/// of anything: when the name is taken, even by a link, the error is `AlreadyExists`.
pub(crate) fn write_new(
    path: &Path,
    permissions: Option<&fs::Permissions>,
    contents: &[u8],
) -> io::Result<()> {
    let mut file = create_new(path, permissions.is_some())?;
    let written = file.write_all(contents).and_then(|()| {
        if let Some(permissions) = permissions {
            copy_permissions(&file, permissions);
        }
        file.sync_all()
    });
    if written.is_err() {
        // Half a file is no use. This call made it, so it's this call's to delete.
        let _ = fs::remove_file(path);
    } else {
        sync_folder(path);
    }
    written
}

/// Makes a new file at `path`. When `private`, only its owner can read it for now.
fn create_new(path: &Path, private: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    options.open(path)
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

/// A hidden file a write puts its text in, or a copy its bytes. It's deleted unless it was renamed
/// into place.
pub(crate) struct TempFile {
    path: PathBuf,
    renamed: bool,
}

/// Counts the temp files this run has made, so each gets a name of its own.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

impl TempFile {
    /// Makes a new temp file in `folder`. Its name is short, so it fits wherever the file's
    /// name fits, and never one that's there already, so two writes never share one. When
    /// `private`, only its owner can read it until it gets the old file's permissions.
    fn new(folder: &Path, private: bool) -> io::Result<(TempFile, File)> {
        loop {
            let n = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
            let path = folder.join(format!(".cerno-{}-{n}.tmp", std::process::id()));
            match create_new(&path, private) {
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

    /// A new temp file in `folder` that holds `contents`, safely on the disk, with `permissions` if
    /// given.
    pub(crate) fn holding(
        folder: &Path,
        permissions: Option<&fs::Permissions>,
        contents: &[u8],
    ) -> io::Result<TempFile> {
        let (temp, mut file) = TempFile::new(folder, permissions.is_some())?;
        file.write_all(contents)?;
        if let Some(permissions) = permissions {
            copy_permissions(&file, permissions);
        }
        file.sync_all()?;
        Ok(temp)
    }

    /// Gives the file its name, `path`, in the same folder. It never takes the place of anything: when
    /// the name is taken, the error is `AlreadyExists`, and the temp file is deleted. Gives the stamp
    /// of the file.
    pub(crate) fn place(mut self, path: &Path) -> io::Result<Stamp> {
        let stamp = Stamp::of(&self.path)?;
        rename_new(&self.path, path)?;
        self.renamed = true;
        Ok(stamp)
    }
}

impl Drop for TempFile {
    fn drop(&mut self) {
        if !self.renamed {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// What tells whether a file has changed since Cerno looked at it: its size and the time saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    len: u64,
    modified: SystemTime,
}

impl Stamp {
    /// The stamp of the file at `path`. A link or a folder is an error.
    pub(crate) fn of(path: &Path) -> io::Result<Stamp> {
        let meta = fs::symlink_metadata(path)?;
        if !meta.is_file() {
            let why = "it isn't a file any more";
            return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        }
        Ok(Stamp {
            len: meta.len(),
            modified: meta.modified()?,
        })
    }
}

/// A copy of a file, under a hidden name until it's placed.
pub(crate) struct Copied {
    pub(crate) temp: TempFile,
    /// The file as it was when it was copied.
    pub(crate) stamp: Stamp,
}

/// Copies the file at `from` to a hidden file in `folder`, whole and safely on the disk. Its
/// permissions, the time it was saved and its attributes go along as far as the disk can keep them. A
/// file that changes while it's copied is an error. After any error, nothing is left of the copy.
pub(crate) fn copy_beside(from: &Path, folder: &Path) -> io::Result<Copied> {
    let stamp = Stamp::of(from)?;
    let original = File::open(from)?;
    let permissions = original.metadata()?.permissions();
    let (temp, mut file) = TempFile::new(folder, true)?;
    // `fs::copy` would give up on a disk that can't keep the permissions. On macOS, it would also lock
    // the copy of a locked file, which then couldn't be deleted.
    let copied = io::copy(&mut BufReader::with_capacity(1 << 20, &original), &mut file)?;
    // Before the permissions, since a read-only file takes no attributes.
    copy_attributes(&original, &file);
    copy_permissions(&file, &permissions);
    let _ = file.set_modified(stamp.modified);
    file.sync_all()?;
    if copied != stamp.len || file.metadata()?.len() != stamp.len || Stamp::of(from)? != stamp {
        return Err(io::Error::other("it changed while Cerno copied it"));
    }
    Ok(Copied { temp, stamp })
}

/// Gives `to` the attributes other apps keep beside a file, such as a file manager's tags. What the
/// disk can't keep is left out.
fn copy_attributes(from: &File, to: &File) {
    use rustix::fs::{XattrFlags, fgetxattr, flistxattr, fsetxattr};
    // As long as they may be on Linux, and plenty for a tag on macOS.
    const MOST: usize = 64 << 10;
    let mut names = Vec::with_capacity(MOST);
    if flistxattr(from, rustix::buffer::spare_capacity(&mut names)).is_err() {
        return;
    }
    for name in names.split(|b| *b == 0).filter(|name| !name.is_empty()) {
        // The others belong to the system, such as who may read the file.
        if cfg!(target_os = "linux") && !name.starts_with(b"user.") {
            continue;
        }
        let mut value = Vec::with_capacity(MOST);
        if fgetxattr(from, name, rustix::buffer::spare_capacity(&mut value)).is_ok() {
            let _ = fsetxattr(to, name, &value, XattrFlags::empty());
        }
    }
}

/// Deletes the file at `path`, as long as it's still as it was when it got its `stamp`.
pub(crate) fn remove_unchanged(path: &Path, stamp: Stamp) -> io::Result<()> {
    if Stamp::of(path)? != stamp {
        return Err(io::Error::other("it changed in the meantime"));
    }
    fs::remove_file(path)
}

/// What a system says when the disk has no way to rename without replacing.
const CANT_REFUSE: [Errno; 4] = [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP];

/// Renames `from` to `to`, which may be in another folder of the same disk. It never takes the place
/// of anything: when the name is taken, even by a link, the error is `AlreadyExists`. On another disk
/// the error is `CrossesDevices`. Either way, `from` stays where it is.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some disks can't do it in one step, such as an NFS one on Linux.
        Err(e) if CANT_REFUSE.contains(&e) => link_then_remove(from, to),
        result => Ok(result?),
    }
}

/// Does what `rename_new` does, in two steps: the file gets its new name, and then loses the old one.
/// A crash between the two leaves it under both.
fn link_then_remove(from: &Path, to: &Path) -> io::Result<()> {
    if let Err(e) = fs::hard_link(from, to) {
        return match e.kind() {
            io::ErrorKind::AlreadyExists
            | io::ErrorKind::NotFound
            | io::ErrorKind::CrossesDevices => Err(e),
            // Some disks, such as exFAT ones, can't give a file a second name.
            _ => rename_onto_own(from, to),
        };
    }
    // Another app may have saved a new file under the old name since. That one isn't Cerno's to delete.
    let same = fs::symlink_metadata(from)
        .and_then(|from| Ok(is_same(&from, &fs::symlink_metadata(to)?)))
        .and_then(|same| {
            let changed = || io::Error::other("it changed while Cerno moved it");
            same.then_some(()).ok_or_else(changed)
        });
    same.and_then(|()| fs::remove_file(from)).inspect_err(|_| {
        let _ = fs::remove_file(to);
    })
}

/// Does what `rename_new` does, on a disk that has no better way: an empty file takes the name, and
/// `from` then takes that file's place. Another app that puts a file there between the two loses it.
fn rename_onto_own(from: &Path, to: &Path) -> io::Result<()> {
    // So a name is never taken for a file that isn't there.
    fs::symlink_metadata(from)?;
    let own = create_new(to, true)?;
    fs::rename(from, to).inspect_err(|_| {
        let still_own = || {
            let (own, now) = (own.metadata()?, fs::symlink_metadata(to)?);
            Ok::<_, io::Error>(is_same(&own, &now) && now.len() == 0)
        };
        if still_own().unwrap_or(false) {
            let _ = fs::remove_file(to);
        }
    })
}

/// Whether both are of one file, whatever its names.
fn is_same(a: &fs::Metadata, b: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (a.dev(), a.ino()) == (b.dev(), b.ino())
}

/// Makes sure a rename or a delete in the file's folder reaches the disk. This is a best
/// effort: the change is made already, and some file systems can't sync a folder.
pub(crate) fn sync_folder(path: &Path) {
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

    #[test]
    fn a_bare_file_name_is_in_the_current_folder() {
        assert_eq!(folder_of(Path::new("a.xmp")), Path::new("."));
        assert_eq!(folder_of(Path::new("/shoot/a.xmp")), Path::new("/shoot"));
    }

    /// Every way to rename without replacing.
    const RENAMES: [fn(&Path, &Path) -> io::Result<()>; 3] =
        [rename_new, link_then_remove, rename_onto_own];

    #[test]
    fn a_rename_never_takes_the_place_of_anything() {
        for rename in RENAMES {
            let tmp = tempfile::tempdir().unwrap();
            let at = |name: &str| tmp.path().join(name);
            fs::write(at("a"), "a").unwrap();
            fs::write(at("taken"), "old").unwrap();
            // An empty file is a file too, and so is a folder.
            fs::write(at("empty"), "").unwrap();
            fs::create_dir(at("folder")).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink("missing", at("link")).unwrap();
            for name in ["taken", "empty", "folder", "link"] {
                let error = rename(&at("a"), &at(name)).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{name}");
            }
            assert_eq!(fs::read_to_string(at("taken")).unwrap(), "old");
            assert!(exists(&at("empty")).unwrap() && exists(&at("link")).unwrap());

            rename(&at("a"), &at("folder/b")).unwrap();
            assert!(!exists(&at("a")).unwrap());
            assert_eq!(fs::read_to_string(at("folder/b")).unwrap(), "a");
        }
    }

    #[test]
    fn a_rename_that_fails_leaves_no_file_under_the_new_name() {
        for rename in RENAMES {
            let tmp = tempfile::tempdir().unwrap();
            let to = tmp.path().join("b");
            let error = rename(&tmp.path().join("gone"), &to).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert!(!exists(&to).unwrap());
        }
    }

    #[test]
    fn two_renames_to_one_name_never_lose_a_file() {
        for rename in RENAMES {
            let tmp = tempfile::tempdir().unwrap();
            for round in 0..50 {
                let to = tmp.path().join(format!("to{round}"));
                let from = ["a", "b"].map(|name| tmp.path().join(format!("{name}{round}")));
                for from in &from {
                    fs::write(from, from.to_str().unwrap()).unwrap();
                }
                let won = std::thread::scope(|s| {
                    let renames = from.each_ref().map(|from| s.spawn(|| rename(from, &to)));
                    renames.map(|r| r.join().unwrap().is_ok())
                });
                assert_eq!(won.iter().filter(|won| **won).count(), 1);
                for (from, won) in from.iter().zip(won) {
                    let kept = if won { &to } else { from };
                    assert_eq!(fs::read_to_string(kept).unwrap(), from.to_str().unwrap());
                }
            }
        }
    }

    #[test]
    fn two_renames_of_one_file_keep_one_of_it() {
        for rename in RENAMES {
            let tmp = tempfile::tempdir().unwrap();
            for round in 0..50 {
                let from = tmp.path().join("a");
                fs::write(&from, "a").unwrap();
                let to = ["b", "c"].map(|name| tmp.path().join(format!("{name}{round}")));
                let won = std::thread::scope(|s| {
                    let renames = to.each_ref().map(|to| s.spawn(|| rename(&from, to)));
                    renames.map(|r| r.join().unwrap().is_ok())
                });
                assert_eq!(won.iter().filter(|won| **won).count(), 1);
                assert!(!exists(&from).unwrap());
                for (to, won) in to.iter().zip(won) {
                    assert_eq!(fs::read_to_string(to).is_ok_and(|text| text == "a"), won);
                    assert_eq!(exists(to).unwrap(), won);
                }
            }
        }
    }

    #[test]
    fn a_file_that_changed_since_its_stamp_isnt_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        let permissions = fs::metadata(tmp.path()).unwrap().permissions();
        let temp = TempFile::holding(tmp.path(), Some(&permissions), b"one").unwrap();
        let stamp = temp.place(&file).unwrap();
        fs::write(&file, "another").unwrap();
        assert!(remove_unchanged(&file, stamp).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "another");
        remove_unchanged(&file, Stamp::of(&file).unwrap()).unwrap();
        assert!(!exists(&file).unwrap());
    }

    #[test]
    fn a_copy_is_whole_and_keeps_its_time_and_permissions() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = from.path().join("a");
        fs::write(&file, vec![7; 300_000]).unwrap();
        let saved = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        File::open(&file).unwrap().set_modified(saved).unwrap();
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions.clone()).unwrap();

        let Copied { temp, stamp } = copy_beside(&file, to.path()).unwrap();
        let copy = to.path().join("a");
        temp.place(&copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), vec![7; 300_000]);
        let meta = fs::metadata(&copy).unwrap();
        assert_eq!(meta.modified().unwrap(), saved);
        assert_eq!(meta.permissions(), permissions);
        remove_unchanged(&file, stamp).unwrap();
        assert!(!exists(&file).unwrap());
    }

    #[test]
    fn a_copy_keeps_what_a_file_manager_put_beside_the_file() {
        use rustix::fs::{XattrFlags, getxattr, setxattr};
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "a").unwrap();
        let tag = "user.xdg.tags";
        if let Err(e) = setxattr(&file, tag, b"harbour", XattrFlags::empty()) {
            println!("skipped: the temp folder's disk keeps no attributes: {e}");
            return;
        }
        // A read-only file takes no more attributes, and its copy needs them all the same.
        let mut permissions = fs::metadata(&file).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&file, permissions).unwrap();
        let to = tmp.path().join("b");
        (copy_beside(&file, tmp.path()).unwrap().temp)
            .place(&to)
            .unwrap();
        let mut kept = Vec::with_capacity(100);
        getxattr(&to, tag, rustix::buffer::spare_capacity(&mut kept)).unwrap();
        assert_eq!(kept, b"harbour");
        assert!(fs::metadata(&to).unwrap().permissions().readonly());
    }

    #[test]
    fn a_copy_that_isnt_placed_leaves_nothing() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = from.path().join("a");
        fs::write(&file, "new").unwrap();
        fs::write(to.path().join("a"), "old").unwrap();
        let copy = copy_beside(&file, to.path()).unwrap();
        let error = copy.temp.place(&to.path().join("a")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 1);
        assert_eq!(fs::read_to_string(to.path().join("a")).unwrap(), "old");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_copied() {
        let tmp = tempfile::tempdir().unwrap();
        let link = tmp.path().join("a");
        fs::write(tmp.path().join("b"), "b").unwrap();
        std::os::unix::fs::symlink("b", &link).unwrap();
        assert!(copy_beside(&link, tmp.path()).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }
}
