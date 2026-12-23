//! Reads a file, and writes one whole or not at all, so a crash never leaves half of one. Sidecars
//! and settings share this.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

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

/// What tells a file that changed from one that didn't, without reading it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Stamp {
    size: u64,
    modified: Option<SystemTime>,
    /// Another file with the same name has another number.
    #[cfg(unix)]
    number: u64,
}

impl Stamp {
    /// The stamp of the file at `path`, or of the one it links to. None when there's no file.
    pub(crate) fn of(path: &Path) -> Option<Stamp> {
        let meta = fs::metadata(path).ok()?;
        Some(Stamp {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            number: std::os::unix::fs::MetadataExt::ino(&meta),
        })
    }

    /// Whether the file was saved less than `within` away from now. A network drive's clock may be
    /// ahead.
    pub(crate) fn is_recent(&self, within: Duration) -> bool {
        self.modified.is_some_and(|saved| {
            let since = SystemTime::now().duration_since(saved);
            since.unwrap_or_else(|ahead| ahead.duration()) < within
        })
    }
}

/// Tells a file or folder from any other on this computer, by its drive's number and its own there.
/// Another one put at the same path has another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Id {
    pub(crate) drive: u64,
    number: u64,
}

impl Id {
    /// None when nothing is at `path`, or the system has no such numbers.
    pub(crate) fn of(path: &Path) -> Option<Id> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            let meta = fs::metadata(path).ok()?;
            Some(Id {
                drive: meta.dev(),
                number: meta.ino(),
            })
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }
}

/// The second in which the file at `path` was last written, renamed or put there. An app can set the
/// time a file was saved, but not this one. For a link, it's the later of its own time and its file's. Now
/// where the system doesn't keep it.
pub fn touched(path: &Path) -> io::Result<SystemTime> {
    let meta = fs::metadata(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let at = meta.ctime().max(fs::symlink_metadata(path)?.ctime());
        Ok(SystemTime::UNIX_EPOCH + Duration::from_secs(at.max(0) as u64))
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        Ok(SystemTime::now())
    }
}

/// Whether the file at `path` was `touched` at `time` or later.
pub(crate) fn touched_since(path: &Path, time: SystemTime) -> bool {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    let since = Duration::from_secs(since.unwrap_or_default().as_secs());
    touched(path).is_ok_and(|at| at >= SystemTime::UNIX_EPOCH + since)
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
    let (mut temp, mut file) = TempFile::new(folder_of(path), permissions.is_some())?;
    file.write_all(contents)?;
    if let Some(permissions) = permissions {
        copy_permissions(&file, permissions);
    }
    file.sync_all()?;
    drop(file);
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

/// A hidden file a write puts its text in. It's deleted unless it was renamed into place.
struct TempFile {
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

    #[cfg(unix)]
    #[test]
    fn a_link_put_there_now_counts_as_touched_now_whatever_it_links_to() {
        let tmp = tempfile::tempdir().unwrap();
        // It was there before this was built.
        let old = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/Cargo.toml"));
        let link = tmp.path().join("a.xmp");
        std::os::unix::fs::symlink(old, &link).unwrap();
        assert!(touched(&link).unwrap() > touched(old).unwrap());
        std::os::unix::fs::symlink("gone", tmp.path().join("b.xmp")).unwrap();
        assert!(touched(&tmp.path().join("b.xmp")).is_err());
    }

    #[test]
    fn a_bare_file_name_is_in_the_current_folder() {
        assert_eq!(folder_of(Path::new("a.xmp")), Path::new("."));
        assert_eq!(folder_of(Path::new("/shoot/a.xmp")), Path::new("/shoot"));
    }
}
