//! Reads a file, and writes one whole or not at all, so a crash never leaves half of one. Sidecars
//! and settings share this. Files that change folders are renamed or copied here too, and never over
//! another file.

use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, BufReader, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, SystemTime};

use rustix::fs::{CWD, OFlags, RenameFlags, renameat_with};
use rustix::io::Errno;

use crate::lock::Locked;

/// Whether a file couldn't be read or written for lack of permission, which the user can put right.
pub(crate) fn refused(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::PermissionDenied
}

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
        crate::links::wait_for_drive(path);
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
        #[cfg(test)]
        crate::links::test_drives::wait(path);
        Some(Stamp::of_meta(&fs::metadata(path).ok()?))
    }

    /// The stamp of the file with this `meta`.
    pub(crate) fn of_meta(meta: &fs::Metadata) -> Stamp {
        Stamp {
            size: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            number: std::os::unix::fs::MetadataExt::ino(meta),
        }
    }

    /// Whether the size and the time saved are the same, whatever the file's number.
    fn same_content(self, other: Stamp) -> bool {
        (self.size, self.modified) == (other.size, other.modified)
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
            Some(Id::of_meta(&fs::metadata(path).ok()?))
        }
        #[cfg(not(unix))]
        {
            let _ = path;
            None
        }
    }

    #[cfg(unix)]
    pub(crate) fn of_meta(meta: &fs::Metadata) -> Id {
        Id {
            drive: meta.dev(),
            number: meta.ino(),
        }
    }

    /// Whether `path` itself is this one. A link to it isn't.
    #[cfg(unix)]
    fn is_at(self, path: &Path) -> io::Result<bool> {
        Ok(Id::of_meta(&fs::symlink_metadata(path)?) == self)
    }
}

/// The second in which the file at `path` was last written, renamed or put there. An app can set the
/// time a file was saved, but not this one. For a link, it's the later of its own time and its file's. Now
/// where the system doesn't keep it.
pub fn touched(path: &Path) -> io::Result<SystemTime> {
    let file = touched_at(&fs::metadata(path)?);
    Ok(file.max(touched_at(&fs::symlink_metadata(path)?)))
}

/// What `touched` gives for the file or the link with this `meta` alone.
fn touched_at(meta: &fs::Metadata) -> SystemTime {
    #[cfg(unix)]
    {
        let at = std::os::unix::fs::MetadataExt::ctime(meta).max(0);
        SystemTime::UNIX_EPOCH + Duration::from_secs(at as u64)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        SystemTime::now()
    }
}

/// The time on the clock of the drive that holds `folder`, as it stamps a new file. A network drive's
/// is its server's, which may be far off this computer's. A hidden file is made and deleted to ask.
pub fn drive_time(folder: &Path) -> io::Result<SystemTime> {
    let probe = TempFile::new(folder, false)?;
    let meta = probe.file().metadata()?;
    let seconds = meta.ctime().max(0) as u64;
    Ok(SystemTime::UNIX_EPOCH + Duration::new(seconds, meta.ctime_nsec() as u32))
}

/// Whether the file at `path` was `touched` at `time` or later. For a link, only the link itself
/// counts. Its file isn't looked at, since the drive that holds it may not answer.
pub(crate) fn touched_since(path: &Path, time: SystemTime) -> bool {
    let since = time.duration_since(SystemTime::UNIX_EPOCH);
    let since = Duration::from_secs(since.unwrap_or_default().as_secs());
    let meta = fs::symlink_metadata(path);
    meta.is_ok_and(|meta| touched_at(&meta) >= SystemTime::UNIX_EPOCH + since)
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

/// Replaces the file at `path` with `contents`, but never over a file that another app saves there
/// meanwhile (#601). They go to a hidden file in the same folder first, so a crash leaves either the
/// old file or the new one. Hidden files never count as photos or sidecars (D-73). The new file gets
/// `permissions`, those of the file it replaces, if there is one.
///
/// The new file and the old one trade names, so neither name is ever missing. The old file is then
/// looked at under its hidden name, and gets its own name back when an app has saved into it.
/// `trade_aside` does this on a disk that can't swap two files. What an app writes into the old file
/// after the last look at it is lost.
///
/// `still_wanted` is asked just before. `false` means that nothing was written, because it said no or
/// because another file has the name by now.
pub(crate) fn replace_unless_saved(
    path: &Path,
    permissions: Option<&fs::Permissions>,
    contents: &[u8],
    still_wanted: impl FnOnce() -> io::Result<bool>,
) -> io::Result<bool> {
    let mut temp = TempFile::holding(folder_of(path), permissions, contents)?;
    // The file as it is before `still_wanted` looks at it, so no save after that goes unseen.
    let old = Old::at(path)?;
    if !still_wanted()? {
        return Ok(false);
    }
    #[cfg(test)]
    hooks::run(&hooks::BEFORE_REPLACE, path);
    let Some(old) = old else {
        return place_unless_taken(&mut temp, path);
    };
    match trade(temp, path, move |at: &Path| old.is_unchanged(at))? {
        Trade::Done(_) => Ok(true),
        Trade::Refused => Ok(false),
        // There's no old file to keep any more.
        Trade::Gone(mut temp) => place_unless_taken(&mut temp, path),
    }
}

/// Held while a sidecar write may have the file out of its name.
static ASIDE: Mutex<()> = Mutex::new(());

/// Goes up as a write takes `ASIDE` and again as it's done, so it's odd in between.
static ASIDES: AtomicU64 = AtomicU64::new(0);

/// Does `look`, and does it again when it `missed` and a write may have had the file out of its name
/// meanwhile, as `trade_aside` does. The second look waits until the name is back.
pub(crate) fn look_past_a_move<T>(look: impl Fn() -> T, missed: impl FnOnce(&T) -> bool) -> T {
    let before = ASIDES.load(Ordering::SeqCst);
    let found = look();
    let still = before.is_multiple_of(2) && ASIDES.load(Ordering::SeqCst) == before;
    if still || !missed(&found) {
        return found;
    }
    let _moved = ASIDE.lock().unwrap_or_else(PoisonError::into_inner);
    look()
}

/// How `trade` went.
enum Trade {
    /// The new file has the name, and the old one is kept until this is dropped.
    Done(Kept),
    /// Nothing was written. Another app has saved under the name, and that save has it now.
    Refused,
    /// The old file went before it could be looked at, so the new one still has to be placed.
    Gone(TempFile),
}

/// Gives the new file `temp` the name `path`, in the place of the old file there. `is_old` is asked
/// of the old file once it's out of that name, and answers whether it's still the one to replace.
/// When it isn't, it gets its name back.
fn trade(
    temp: TempFile,
    path: &Path,
    is_old: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Trade> {
    // Taken before the swap, to know the new file by.
    let (new, sum) = (Stamp::of_meta(&temp.file().metadata()?), temp.sum);
    match swap(&temp.path, path) {
        Ok(()) => {
            // Synced here, so the new name is safe before the old file is deleted.
            sync_folder(path);
            // The hidden name is the old file's now, and dropping `temp` deletes it.
            if is_old(&temp.path).unwrap_or(false) {
                return Ok(Trade::Done(Kept(Some(temp))));
            }
            swap_back(temp, path, |at| {
                if Stamp::of_meta(&fs::symlink_metadata(at)?) != new {
                    return Ok(false);
                }
                // An app can write into the new file too and leave its size and time. The swap
                // back would delete that, so the error keeps both files (#608).
                match has_sum(at, sum)? {
                    true => Ok(true),
                    false => Err(io::Error::other("another app wrote into both files")),
                }
            })?;
            Ok(Trade::Refused)
        }
        Err(e) if e == Errno::NOENT => Ok(Trade::Gone(temp)),
        Err(e) if CANT_REFUSE.contains(&e) => trade_aside(temp, path, new, is_old),
        Err(e) => Err(e.into()),
    }
}

/// Whether the file at `at` has the bytes that sum to `sum`. One that Cerno can't read counts as
/// having them, since a new file has the old one's permissions, which may not let Cerno read it.
fn has_sum(at: &Path, sum: u64) -> io::Result<bool> {
    match File::open(at) {
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Ok(true),
        file => Ok(sum_of(file?)? == sum),
    }
}

/// Gives the file that `temp` traded names with its name back, as long as `is_new` says of the file at
/// `path` that it's still the one that took its place.
///
/// After an error, nothing is deleted. The other file is then under the hidden name in the error.
fn swap_back(
    temp: TempFile,
    path: &Path,
    is_new: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<()> {
    let back = || -> io::Result<()> {
        if !is_new(path)? {
            return Ok(());
        }
        #[cfg(test)]
        hooks::run(&hooks::BEFORE_REPLACE, path);
        match swap(&temp.path, path) {
            Err(e) if e == Errno::NOENT => return Ok(()),
            swapped => swapped?,
        }
        if !is_new(&temp.path)? {
            // Another app saved it just before the swap.
            swap(&temp.path, path)?;
        }
        Ok(())
    };
    if let Err(e) = back() {
        let hidden = temp.keep();
        let why = format!("{e}, and the other version is now {}", hidden.display());
        return Err(io::Error::new(e.kind(), why));
    }
    sync_folder(path);
    Ok(())
}

/// Does what `trade` does on a disk that can't swap two files, such as an NFS one on Linux. The old
/// file goes into a hidden folder first, where it's looked at, and the new one gets its name only
/// while nothing else has it (D-210 gives the one exception). So the name is missing for a moment.
/// After a kill in that moment, the old file stays in the hidden folder, and `bring_back` gives it its
/// name only when Cerno scans the folder as a shoot, or when it next reads it as the settings file.
fn trade_aside(
    mut temp: TempFile,
    path: &Path,
    new: Stamp,
    is_old: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Trade> {
    let sum = temp.sum;
    let mut written = false;
    let removed = remove_if(path, |hidden| {
        // Moved in here, so what it holds open is closed before the delete. An NFS disk would keep
        // that file.
        let is_old = is_old;
        if !is_old(hidden)? {
            return Ok(false);
        }
        // The old file goes either way. A file that another app has saved under the name meanwhile
        // would have replaced it too.
        let placed = place_unless_taken(&mut temp, path)?;
        // Looked at again, since an app that has the old file open can write into it while the new
        // one takes the name (#608).
        if !is_old(hidden)? {
            // The new file goes, so that the old one can have its name back.
            if placed {
                let is_new = |there: &Path| {
                    let stamp = Stamp::of_meta(&fs::symlink_metadata(there)?);
                    Ok(stamp.same_content(new) && has_sum(there, sum)?)
                };
                match remove_if(path, is_new) {
                    // `NotFound` means it has gone already. Passed on, it would read below as the
                    // old file having gone.
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    removed => or_changed(removed)?,
                }
            }
            return Ok(false);
        }
        written = placed;
        Ok(true)
    });
    match removed {
        Ok(_) if written => Ok(Trade::Done(Kept(None))),
        Ok(_) => Ok(Trade::Refused),
        // It went before it could be moved.
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Trade::Gone(temp)),
        Err(e) => Err(e),
    }
}

/// The file whose place `replace_unless_saved` takes, as it was found there.
struct Old {
    meta: fs::Metadata,
    open: Option<File>,
    /// The sum of its bytes. None for a link, and for a file that Cerno can't read.
    sum: Option<u64>,
}

impl Old {
    /// The file or link at `path`. None when there's none, and an error for a folder, which would
    /// trade names with the new file as a file does.
    fn at(path: &Path) -> io::Result<Option<Old>> {
        let meta = match fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => return Err(Errno::ISDIR.into()),
            Ok(meta) => meta,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let open = hold_open(path);
        // Only a file is read, since a pipe or a device may never end.
        let sum = (open.as_ref().filter(|_| meta.is_file())).and_then(|open| sum_of(open).ok());
        Ok(Some(Old { meta, open, sum }))
    }

    /// Whether `at` holds this file, with nothing saved into it since. An app can save into a file
    /// and leave its size and time as they were, so its bytes are compared too (#608).
    fn is_unchanged(&self, at: &Path) -> io::Result<bool> {
        let there = fs::symlink_metadata(at)?;
        // A disk may give a renamed file another number. The open file still tells which it is.
        let now = self.open.as_ref().and_then(|open| open.metadata().ok());
        if Id::of_meta(&there) != Id::of_meta(now.as_ref().unwrap_or(&self.meta))
            || !Stamp::of_meta(&there).same_content(Stamp::of_meta(&self.meta))
        {
            return Ok(false);
        }
        let Some(sum) = self.sum else {
            return Ok(true);
        };
        if sum_of(File::open(at)?)? != sum {
            return Ok(false);
        }
        #[cfg(test)]
        hooks::run(&hooks::AFTER_SUM, at);
        // Looked at again, since an app can write into it while it's read. The time of the last
        // change tells that, on a disk that keeps one.
        let after = fs::symlink_metadata(at)?;
        let changed = |meta: &fs::Metadata| (meta.ctime(), meta.ctime_nsec());
        Ok(changed(&after) == changed(&there) && Stamp::of_meta(&after) == Stamp::of_meta(&there))
    }
}

/// Gives `temp` the name `path`, unless another file has it by now. Gives whether it did.
fn place_unless_taken(temp: &mut TempFile, path: &Path) -> io::Result<bool> {
    // Closed first. An NFS disk keeps a hidden copy of an open file whose name goes, and so the hidden
    // folder that the name went into.
    temp.file = None;
    match rename(&temp.path, path, None) {
        Ok(_) => {
            temp.renamed = true;
            sync_folder(path);
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(false),
        // Some disks report a file saved just now this way. Unlike a name that Cerno has only
        // claimed, it holds something.
        Err(e)
            if e.to_string() == new_name_taken().to_string()
                && fs::symlink_metadata(path).is_ok_and(|there| there.len() > 0) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Does what `replace_unless_saved` does to a file that is there, and keeps the old one until the
/// result is dropped. `is_old` is asked of the old file, as `trade` says. None means that nothing was
/// written, because `still_wanted` or `is_old` said no, or because the file has gone.
pub(crate) fn replace_keeping(
    path: &Path,
    permissions: &fs::Permissions,
    contents: &[u8],
    still_wanted: impl FnOnce() -> io::Result<bool>,
    is_old: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Option<Kept>> {
    let Some(temp) = ready(path, permissions, contents, still_wanted)? else {
        return Ok(None);
    };
    // These are the sidecar's writes, so `look_past_a_move` waits for them.
    let moving = ASIDE.lock().unwrap_or_else(PoisonError::into_inner);
    ASIDES.fetch_add(1, Ordering::SeqCst);
    let traded = trade(temp, path, is_old);
    ASIDES.fetch_add(1, Ordering::SeqCst);
    drop(moving);
    Ok(match traded? {
        Trade::Done(kept) => Some(kept),
        Trade::Refused | Trade::Gone(_) => None,
    })
}

/// Does what `replace_keeping` does for a file that isn't a sidecar, and deletes the old one at once.
/// So `look_past_a_move` doesn't wait for it, and its readers wait in their own way. Gives whether
/// anything was written.
pub(crate) fn replace_if_old(
    path: &Path,
    permissions: &fs::Permissions,
    contents: &[u8],
    still_wanted: impl FnOnce() -> io::Result<bool>,
    is_old: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<bool> {
    let Some(temp) = ready(path, permissions, contents, still_wanted)? else {
        return Ok(false);
    };
    Ok(matches!(trade(temp, path, is_old)?, Trade::Done(_)))
}

/// A hidden file that holds `contents`, ready to trade names with the file at `path`. None when
/// `still_wanted` says no.
fn ready(
    path: &Path,
    permissions: &fs::Permissions,
    contents: &[u8],
    still_wanted: impl FnOnce() -> io::Result<bool>,
) -> io::Result<Option<TempFile>> {
    let temp = TempFile::holding(folder_of(path), Some(permissions), contents)?;
    if !still_wanted()? {
        return Ok(None);
    }
    #[cfg(test)]
    hooks::run(&hooks::BEFORE_REPLACE, path);
    Ok(Some(temp))
}

/// Has two files trade names in one step, so neither name is ever missing.
fn swap(one: &Path, other: &Path) -> Result<(), Errno> {
    #[cfg(test)]
    if hooks::NO_SAFE_RENAME.get() || hooks::ONLY_LINKS.get() {
        return Err(CANT_REFUSE[0]);
    }
    renameat_with(CWD, one, CWD, other, RenameFlags::EXCHANGE)
}

/// The file that `replace_keeping` replaced, under a hidden name. None on a disk that can't swap two
/// files, such as an NFS one on Linux, where the old one is gone.
pub(crate) struct Kept(Option<TempFile>);

impl Kept {
    /// Gives the old file its name back, as long as `is_new` says of the file there that it's still the one
    /// that took its place. What another app has saved there stays, and nothing comes back when the new
    /// file has gone. Where the old file wasn't kept, one with its `permissions` and `contents` is
    /// written.
    ///
    /// After an error, nothing is deleted. A file that was kept is then under the hidden name in the error.
    pub(crate) fn put_back(
        self,
        path: &Path,
        permissions: &fs::Permissions,
        contents: &[u8],
        is_new: impl Fn(&Path) -> io::Result<bool>,
    ) -> io::Result<()> {
        match self.0 {
            Some(temp) => swap_back(temp, path, is_new),
            // Only a disk that can't swap two files keeps none.
            None => {
                let still = || is_new(path);
                replace_keeping(path, permissions, contents, still, &is_new).map(drop)
            }
        }
    }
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

/// Writes `contents` to a new file at `path`, whole or not at all. They go to a hidden file in the
/// same folder first, which then gets its name, so a crash or a full disk leaves no part of the
/// file under it. A disk that can neither rename without replacing nor give a file a second name
/// is the exception: an empty file takes the name first there, and a crash can leave that. It never
/// takes the place of anything: when the name is taken, even by a link, the error is
/// `AlreadyExists`.
pub(crate) fn place_new(path: &Path, contents: &[u8]) -> io::Result<()> {
    TempFile::holding(folder_of(path), None, contents)?.place(path)?;
    sync_folder(path);
    Ok(())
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
        let _ = file.set_permissions(fs::Permissions::from_mode(permissions.mode() & 0o777));
    }
    #[cfg(not(unix))]
    let _ = (file, permissions);
}

/// A hidden file a write puts its text in, or a copy its bytes. It's deleted unless it was renamed
/// into place.
pub(crate) struct TempFile {
    path: PathBuf,
    /// None once `place_unless_taken` has closed it.
    file: Option<File>,
    /// The sum of what Cerno wrote in it.
    sum: u64,
    renamed: bool,
}

/// Whether `name` is one that `TempFile::name` gives, to this run of Cerno or another.
pub(crate) fn is_temp_name(name: &OsStr) -> bool {
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let middle = (name.to_str())
        .and_then(|name| name.strip_prefix(".cerno-")?.strip_suffix(".tmp"))
        .and_then(|middle| middle.split_once('-'));
    middle.is_some_and(|(run, n)| digits(run) && digits(n))
}

/// Counts the temp files this run has made, so each gets a name of its own.
static TEMP_FILES: AtomicU64 = AtomicU64::new(0);

impl TempFile {
    /// Makes a new temp file in `folder`. Its name is short, so it fits wherever the file's
    /// name fits, and never one that's there already, so two writes never share one. When
    /// `private`, only its owner can read it until it gets the old file's permissions.
    fn new(folder: &Path, private: bool) -> io::Result<TempFile> {
        loop {
            let path = TempFile::name(folder);
            match create_new(&path, private) {
                Ok(file) => {
                    return Ok(TempFile {
                        path,
                        file: Some(file),
                        sum: 0,
                        renamed: false,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn file(&self) -> &File {
        self.file.as_ref().expect("it's open until it's placed")
    }

    /// A hidden name in `folder` that this run hasn't used yet. `is_temp_name` knows it again.
    fn name(folder: &Path) -> PathBuf {
        let n = TEMP_FILES.fetch_add(1, Ordering::Relaxed);
        folder.join(format!(".cerno-{}-{n}.tmp", std::process::id()))
    }

    /// A new temp file in `folder` that holds `contents`, safely on the disk, with `permissions` if
    /// given.
    pub(crate) fn holding(
        folder: &Path,
        permissions: Option<&fs::Permissions>,
        contents: &[u8],
    ) -> io::Result<TempFile> {
        let mut temp = TempFile::new(folder, permissions.is_some())?;
        temp.sum = copy_summed(contents, &mut temp.file())?.1;
        if let Some(permissions) = permissions {
            copy_permissions(temp.file(), permissions);
        }
        temp.file().sync_all()?;
        Ok(temp)
    }

    /// Gives the file its name, `path`, in the same folder. It never takes the place of anything: when
    /// the name is taken, the error is `AlreadyExists`, and the file keeps its hidden name.
    pub(crate) fn place(&mut self, path: &Path) -> io::Result<Held> {
        let held = Held {
            version: Version::of(&self.path)?,
            mode: self.file().metadata()?.mode(),
            file: self.file().try_clone()?,
            sum: self.sum,
            gone: false,
        };
        rename(&self.path, path, None)?;
        self.renamed = true;
        Ok(held)
    }

    /// Leaves the file under its hidden name, and gives that.
    pub(crate) fn keep(mut self) -> PathBuf {
        self.renamed = true;
        self.path.clone()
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
pub(crate) struct Version {
    len: u64,
    modified: SystemTime,
}

impl Version {
    /// The version of the file at `path`. A link or a folder is an error.
    pub(crate) fn of(path: &Path) -> io::Result<Version> {
        Version::from_meta(&fs::symlink_metadata(path)?)
    }

    fn from_meta(meta: &fs::Metadata) -> io::Result<Version> {
        if !meta.is_file() {
            let why = "it isn't a file any more";
            return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        }
        Ok(Version {
            len: meta.len(),
            modified: meta.modified()?,
        })
    }
}

/// Which file it is exactly, and its version. Another file can have the same size and time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Exact {
    id: Id,
    version: Version,
}

/// What is at a path, and tells whether it's still the same.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Seen {
    File(Exact),
    /// A link, and where it leads.
    Link(PathBuf),
    /// A folder, or something else that is no photo.
    Other,
}

impl Seen {
    pub(crate) fn at(path: &Path) -> io::Result<Seen> {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_symlink() {
            return Ok(Seen::Link(fs::read_link(path)?));
        }
        let id = Id::of_meta(&meta);
        Ok(Version::from_meta(&meta)
            .map_or(Seen::Other, |version| Seen::File(Exact { id, version })))
    }

    /// Whether `now` is the same, once a rename took it to another folder. A file's number is only sure
    /// to go along on Linux.
    pub(crate) fn went_to(&self, now: &Seen) -> bool {
        match (self, now) {
            (Seen::File(old), Seen::File(now)) if !cfg!(target_os = "linux") => {
                old.version == now.version
            }
            _ => self == now,
        }
    }
}

/// A copy of a file, under a hidden name until it's placed.
pub(crate) struct Copied {
    pub(crate) temp: TempFile,
    pub(crate) original: Held,
}

/// Copies the file at `from` to a hidden file in `folder`, as `copy_into` does. After an error, nothing
/// is left of the copy.
pub(crate) fn copy_beside(from: &Path, folder: &Path) -> io::Result<Copied> {
    let mut temp = TempFile::new(folder, true)?;
    let original = copy_into(from, temp.file.as_mut().expect("it was just made"))?;
    temp.sum = original.sum;
    Ok(Copied { temp, original })
}

/// A file as Cerno copied or made it. It stays open, since some disks, such as FAT ones, give the number
/// of a file that nobody has open to another one.
#[derive(Debug)]
pub(crate) struct Held {
    pub(crate) version: Version,
    /// Its permissions. A photo that was made private while it was copied would be less so as the copy.
    mode: u32,
    file: File,
    /// The sum of its bytes.
    sum: u64,
    /// Whether it was gone from its place once it was copied. The copy is then the last one, whatever has
    /// its name later.
    pub(crate) gone: bool,
}

impl Held {
    fn id(&self) -> io::Result<Id> {
        Ok(Id::of_meta(&self.file.metadata()?))
    }

    /// None when its disk doesn't answer any more.
    fn exact(&self) -> Option<Exact> {
        let version = self.version;
        self.id().ok().map(|id| Exact { id, version })
    }

    /// Whether `path` is still this file, unchanged.
    pub(crate) fn is_at(&self, path: &Path) -> io::Result<bool> {
        let there = fs::symlink_metadata(path)?;
        Ok(Id::of_meta(&there) == self.id()?
            && there.mode() == self.mode
            && Version::from_meta(&there).is_ok_and(|now| now == self.version))
    }

    /// Whether the file at `path` still holds the same bytes. Its size and time can't tell when an app
    /// sets the time back, or when the disk keeps it to the second.
    pub(crate) fn has_same_bytes(&self, path: &Path) -> io::Result<bool> {
        Ok(sum_of(File::open(path)?)? == self.sum)
    }

    /// Whether `path` is still this file, with the same bytes. It reads the whole file.
    pub(crate) fn is_whole_at(&self, path: &Path) -> io::Result<bool> {
        Ok(self.is_at(path)? && self.has_same_bytes(path)? && self.is_at(path)?)
    }
}

/// A file as it was before Cerno copied it. It stays open, as in `Held`.
pub(crate) struct Before {
    version: Version,
    file: File,
    /// When anything about it last changed, to the nanosecond. An app can't set this time back.
    touched: (i64, i64),
}

impl Before {
    /// The file at `path`. A link or a folder is an error.
    pub(crate) fn of(path: &Path) -> io::Result<Before> {
        let version = Version::of(path)?;
        let file = File::open(path)?;
        let meta = file.metadata()?;
        let touched = (meta.ctime(), meta.ctime_nsec());
        Ok(Before {
            version,
            file,
            touched,
        })
    }

    /// Whether the file that was copied, the `original`, is this one, unchanged. Another file can have
    /// the same size and time.
    pub(crate) fn is(&self, original: &Held) -> io::Result<bool> {
        let now = self.file.metadata()?;
        // A file that went was touched by that too.
        let untouched = original.gone || (now.ctime(), now.ctime_nsec()) == self.touched;
        Ok(untouched && original.version == self.version && original.id()? == Id::of_meta(&now))
    }
}

/// The sum of the bytes of `from`, as `copy_summed` gives it.
fn sum_of(from: impl Read) -> io::Result<u64> {
    Ok(copy_summed(from, &mut io::sink())?.1)
}

/// Copies all of `from` into `to`. Gives how many bytes that was, and a sum that is another one for other
/// bytes.
fn copy_summed(from: impl Read, to: &mut impl Write) -> io::Result<(u64, u64)> {
    struct Summed<'a, W>(&'a mut W, DefaultHasher);
    impl<W: Write> Write for Summed<'_, W> {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let written = self.0.write(bytes)?;
            self.1.write(&bytes[..written]);
            Ok(written)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.0.flush()
        }
    }
    let mut to = Summed(to, DefaultHasher::new());
    let copied = io::copy(&mut BufReader::with_capacity(1 << 20, from), &mut to)?;
    Ok((copied, to.1.finish()))
}

/// Deletes the file at `path`, as long as it's still the one that is `held`, unchanged.
fn remove_unchanged(path: &Path, held: Held) -> io::Result<()> {
    remove_when(path, held, |_| Ok(()))
}

/// Deletes the file at `path`, as long as it's still the one that is `held`, unchanged. `may_go` is asked
/// once the file is out of reach of other apps, and gets its path there. After an error from it, the file
/// gets its name back.
pub(crate) fn remove_when(
    path: &Path,
    held: Held,
    may_go: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    if !held.is_at(path)? {
        return Err(io::Error::other("it changed in the meantime"));
    }
    // It's closed before the delete. An NFS disk would keep a file that is open.
    or_changed(remove_if(path, move |hidden| {
        may_go(hidden)?;
        // Last, since an app that still has the file open can write to it while `may_go` looks elsewhere.
        held.is_whole_at(hidden)
    }))
}

/// What a system says when the disk has no way to rename without replacing.
const CANT_REFUSE: [Errno; 4] = [Errno::INVAL, Errno::NOSYS, Errno::NOTSUP, Errno::OPNOTSUPP];

/// How a file came to its new name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Went {
    Moved,
    /// It has the new name, but its old one was gone before this could remove it. Another app may have
    /// deleted it, or moved it somewhere else.
    Doubled,
}

/// Which file a rename moved. It's kept open when Cerno may read it, since no new file can get its number
/// until it's closed, not even once it's deleted.
#[derive(Debug)]
pub(crate) struct Renamed {
    pub(crate) id: Id,
    _open: Option<File>,
}

impl Renamed {
    /// The file that is at `path` now, after another way to rename it. None when Cerno can't look at it.
    pub(crate) fn at(path: &Path) -> Option<Renamed> {
        let id = Id::of_meta(&fs::symlink_metadata(path).ok()?);
        let _open = hold_open(path);
        Some(Renamed { id, _open })
    }
}

/// Opens the file at `path`, if it can. It never waits, as a pipe would make it do, and follows no link.
fn hold_open(path: &Path) -> Option<File> {
    use std::os::unix::fs::OpenOptionsExt;
    let flags = OFlags::NONBLOCK | OFlags::NOFOLLOW;
    (File::options().read(true))
        .custom_flags(flags.bits().cast_signed())
        .open(path)
        .ok()
}

/// Renames `from` to `to`, which may be in another folder of the same disk. It never takes the place
/// of anything: when the name is taken, even by a link, the error is `AlreadyExists`. On another disk
/// the error is `CrossesDevices`. Either way, `from` stays where it is.
///
/// Gives how it went, and which file it was. That's known from before the rename, since another app may
/// put its own file at `to` right after.
pub(crate) fn rename_new(from: &Path, to: &Path) -> io::Result<(Went, Renamed)> {
    let open = hold_open(from);
    let old = Id::of_meta(&fs::symlink_metadata(from)?);
    let (went, new) = rename(from, to, None)?;
    #[cfg(test)]
    hooks::run(&hooks::AFTER_RENAME, to);
    let moved = Renamed {
        id: new.unwrap_or(old),
        _open: open,
    };
    Ok((went, moved))
}

/// Does what `rename_new` does, as long as `from` is still `file`. What another app has put there stays.
pub(crate) fn rename_only(from: &Path, to: &Path, file: Id) -> io::Result<()> {
    if !file.is_at(from)? {
        return Err(not_the_one());
    }
    let (_, new) = rename(from, to, Some(file))?;
    if !new.unwrap_or(file).is_at(to)? {
        // It came just before the rename.
        rename(to, from, None)?;
        return Err(not_the_one());
    }
    Ok(())
}

fn not_the_one() -> io::Error {
    io::Error::other("another app put a file of its own there")
}

/// Does what `rename_new` does. Gives how it went, and the file's number at `to` when it may be another
/// than before. A disk that can neither rename without replacing nor give a file a second name takes
/// only the file `only`, if that's given, as far as it can tell before the rename.
fn rename(from: &Path, to: &Path, only: Option<Id>) -> io::Result<(Went, Option<Id>)> {
    #[cfg(test)]
    if hooks::NO_SAFE_RENAME.get() || hooks::ONLY_LINKS.get() {
        return link_then_remove(from, to, only);
    }
    match renameat_with(CWD, from, CWD, to, RenameFlags::NOREPLACE) {
        // Some disks can't do it in one step, such as an NFS one on Linux.
        Err(e) if CANT_REFUSE.contains(&e) => link_then_remove(from, to, only),
        result => {
            result?;
            Ok((Went::Moved, None))
        }
    }
}

/// Does what `rename_new` does, and also to another disk. The file is then copied before the original
/// is deleted. Gives how it went, and the file that was copied when it was. The new file may not keep
/// that one's exact time.
pub(crate) fn move_new(from: &Path, to: &Path) -> io::Result<(Went, Option<Exact>)> {
    let went = match rename(from, to, None) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => copy_across(from, to, None)?,
        result => result.map(|(went, _)| (went, None))?,
    };
    sync_folder(to);
    sync_folder(from);
    Ok(went)
}

/// Does what `move_new` does, but only with this very `file`, which `hold_open` keeps apart from later
/// ones. Another one at `from` stays there.
pub(crate) fn move_only(from: &Path, to: &Path, file: Id) -> io::Result<()> {
    match rename_only(from, to, file) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_across(from, to, Some(file))?;
        }
        result => result?,
    }
    sync_folder(to);
    sync_folder(from);
    Ok(())
}

/// Copies the file to another disk, where it gets its name once it's whole, and deletes the original. A
/// link is made again there.
fn copy_across(from: &Path, to: &Path, only: Option<Id>) -> io::Result<(Went, Option<Exact>)> {
    let meta = fs::symlink_metadata(from)?;
    if only.is_some_and(|only| only != Id::of_meta(&meta)) {
        return Err(not_the_one());
    }
    if meta.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(from)?, to)?;
        let new = Id::of_meta(&fs::symlink_metadata(to)?);
        // Its name has to be safe too before the original goes.
        let remove_old = || sync_names(to).and_then(|()| remove_only(from, Id::of_meta(&meta)));
        return finish(remove_old, to, |path| new.is_at(path)).map(|went| (went, None));
    }
    let Copied { mut temp, original } = copy_beside(from, folder_of(to))?;
    if only.is_some_and(|only| original.id().ok() != Some(only)) {
        return Err(not_the_one());
    }
    let copied = original.exact();
    let placed = match temp.place(to) {
        // Its name may be taken, but there is no original to try the next one with.
        Err(e) if original.gone => {
            let why = format!("{e}, so its copy is {}", temp.keep().display());
            return Err(io::Error::other(why));
        }
        placed => placed?,
    };
    drop(temp);
    let safe = sync_names(to);
    #[cfg(test)]
    hooks::run(&hooks::AFTER_COPY, to);
    refuse_other(&placed, to)?;
    // What has its name by now isn't the original.
    if original.gone {
        return Ok((Went::Doubled, copied));
    }
    match safe.and_then(|()| remove_when(from, original, |_| refuse_other(&placed, to))) {
        Ok(()) => Ok((Went::Moved, copied)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Went::Doubled, copied)),
        Err(e) => {
            // Unless the original is known to be there, the copy may be the last one.
            match exists(from) {
                Ok(true) => {
                    let _ = remove_unchanged(to, placed);
                }
                Ok(false) => {}
                Err(check_error) => {
                    log::warn!(
                        "Can't check if {} exists before cleaning up: {check_error}",
                        from.display()
                    );
                }
            }
            Err(e)
        }
    }
}

/// `fs::hard_link`, which fails in a test that stands in for a disk with no hard links.
fn hard_link(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if hooks::NO_SAFE_RENAME.get() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    fs::hard_link(from, to)
}

/// Does what `rename_new` does, in two steps: the file gets its new name, and then loses the old one.
/// A crash between the two leaves it under both.
fn link_then_remove(from: &Path, to: &Path, only: Option<Id>) -> io::Result<(Went, Option<Id>)> {
    let file = Id::of_meta(&fs::symlink_metadata(from)?);
    if let Err(e) = hard_link(from, to) {
        return match e.kind() {
            io::ErrorKind::AlreadyExists
            | io::ErrorKind::NotFound
            | io::ErrorKind::CrossesDevices => Err(e),
            // Some disks, such as exFAT ones, can't give a file a second name.
            _ => claim_then_rename(from, to, only),
        };
    }
    #[cfg(test)]
    hooks::run(&hooks::AFTER_COPY, to);
    // Another app may take the new name while the old one is removed. Then the old one stays.
    let is_it = |hidden: &Path| match file.is_at(to) {
        Ok(true) => file.is_at(hidden),
        _ => Err(new_name_taken()),
    };
    let remove_old = || {
        // Its new name has to be safe before the old one goes.
        sync_names(to).map_err(|e| match exists(from) {
            // The new name may be the last one, so it stays.
            Ok(false) => io::ErrorKind::NotFound.into(),
            _ => e,
        })?;
        or_changed(remove_if(from, is_it))
    };
    let went = finish(remove_old, to, |path| file.is_at(path))?;
    Ok((went, None))
}

/// Does what `rename_new` does, on a disk that can neither rename without replacing nor give a file a
/// second name, such as an exFAT card on a Mac. An empty file takes the new name, which replaces
/// nothing, and the file is then renamed over it. The file is never in part under either name. A crash
/// between the two leaves the empty file, and the file under its old name.
fn claim_then_rename(from: &Path, to: &Path, only: Option<Id>) -> io::Result<(Went, Option<Id>)> {
    // No name is taken for a file that isn't there.
    fs::symlink_metadata(from)?;
    let claim = create_new(to, true)?;
    let own = Id::of_meta(&claim.metadata()?);
    // Whether `path` is still that file, with nothing written into it.
    let still_empty = |path: &Path| {
        let there = fs::symlink_metadata(path)?;
        Ok(Id::of_meta(&there) == own && there.len() == 0)
    };
    // What another app wrote into it stays.
    let undo = |e: io::Error| with_left(e, to, or_changed(remove_if(to, still_empty)));
    #[cfg(test)]
    hooks::run(&hooks::AFTER_CLAIM, to);
    let open = hold_open(from);
    let file = Id::of_meta(&fs::symlink_metadata(from).map_err(undo)?);
    if only.is_some_and(|only| only != file) {
        return Err(undo(not_the_one()));
    }
    // A network disk may refuse to rename over a file that is open.
    drop(claim);
    // Another app may have saved a file of its own over the empty one, or written into it. That
    // stays. One that does so between this look and the rename is replaced, as such a disk has no
    // rename that refuses (D-210).
    match still_empty(to) {
        Ok(true) => {}
        Ok(false) => return Err(new_name_taken()),
        Err(e) => {
            return Err(io::Error::new(
                e.kind(),
                format!("Can't check if {} is still empty: {e}", to.display()),
            ));
        }
    }
    fs::rename(from, to).map_err(undo)?;
    // A disk may give a renamed file another number. The open file still tells which it is.
    let now = open.and_then(|open| open.metadata().ok());
    Ok((Went::Moved, Some(now.map_or(file, |now| Id::of_meta(&now)))))
}

/// Ends a rename that made the new name `to` first, by removing the old one. `is_new` tells whether a file
/// is still the new one, as it was made. When another app has put a file of its own at `to`, the old one
/// stays. When it can't be removed, the new name goes again. When it's gone already, the new one may be
/// the last, so that stays.
fn finish(
    remove_old: impl FnOnce() -> io::Result<()>,
    to: &Path,
    is_new: impl Fn(&Path) -> io::Result<bool>,
) -> io::Result<Went> {
    if !is_new(to)? {
        return Err(new_name_taken());
    }
    match remove_old() {
        Ok(()) => Ok(Went::Moved),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Went::Doubled),
        Err(e) => Err(with_left(e, to, or_changed(remove_if(to, is_new)))),
    }
}

/// `error`, with where the new file `to` still is when it couldn't be `removed` after it.
fn with_left(error: io::Error, to: &Path, removed: io::Result<()>) -> io::Error {
    match removed {
        Err(why) if why.kind() != io::ErrorKind::NotFound => {
            let text = format!("{error}. {} is left there: {why}", to.display());
            io::Error::new(error.kind(), text)
        }
        _ => error,
    }
}

/// An error when `to` isn't the new file any more, as it was made.
fn refuse_other(new: &Held, to: &Path) -> io::Result<()> {
    match new.is_whole_at(to) {
        Ok(true) => Ok(()),
        _ => Err(new_name_taken()),
    }
}

/// Not `AlreadyExists`, which says that nothing was done. Here, the new name may still hold a copy.
fn new_name_taken() -> io::Error {
    io::Error::other("another app saved a file under its new name")
}

/// Deletes the name `path`, as long as it's still a name of `file`.
fn remove_only(path: &Path, file: Id) -> io::Result<()> {
    or_changed(remove_if(path, |hidden| file.is_at(hidden)))
}

/// Makes an error of the `false` that `remove_if` gives.
fn or_changed(removed: io::Result<bool>) -> io::Result<()> {
    match removed? {
        true => Ok(()),
        false => Err(io::Error::other("another app changed it in the meantime")),
    }
}

/// Deletes the file at `path` when `is_it` says that it's the one to delete. The file first goes into a
/// new hidden folder, where `is_it` looks at it. So what another app saves as `path` in the meantime is
/// never deleted. When it isn't the one, it gets its name back, and the result is `false`.
pub(crate) fn remove_if(
    path: &Path,
    is_it: impl FnOnce(&Path) -> io::Result<bool>,
) -> io::Result<bool> {
    let room = hidden_folder(folder_of(path))?;
    let hidden = room.join(path.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    // Held while the file is in there, so `bring_back` leaves it to this. Some disks can't lock a
    // folder.
    let lock = File::open(&room)
        .ok()
        .and_then(|room| Locked::new(room).ok());
    match fs::rename(path, &hidden) {
        // A share that dropped for a moment can say this of a rename it has done.
        Err(e) if e.kind() == io::ErrorKind::NotFound => match exists(&hidden) {
            Ok(true) => {}
            Ok(false) => {
                drop(lock);
                let _ = fs::remove_dir(&room);
                return Err(e);
            }
            Err(check_error) => {
                log::warn!(
                    "Can't check if {} exists after rename failed: {check_error}",
                    hidden.display()
                );
                drop(lock);
                let _ = fs::remove_dir(&room);
                return Err(e);
            }
        },
        Err(e) => {
            drop(lock);
            let _ = fs::remove_dir(&room);
            return Err(e);
        }
        Ok(()) => {}
    }
    #[cfg(test)]
    hooks::run(&hooks::AFTER_HIDE, path);
    let removed = match is_it(&hidden) {
        Ok(true) => match fs::remove_file(&hidden) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(true),
        },
        other => other,
    };
    if !matches!(removed, Ok(true))
        && let Err(e) = rename_new(&hidden, path)
    {
        let why = removed.map_or_else(|e| e.to_string(), |_| "another app changed it".to_owned());
        let why = format!("{why}, and it's now {}: {e}", hidden.display());
        return Err(io::Error::other(why));
    }
    // A network disk may keep a folder that is open.
    drop(lock);
    let _ = fs::remove_dir(&room);
    removed
}

/// Gives each file left in the hidden folders `rooms` its name back, beside its room. A Cerno that
/// is killed while it deletes a file leaves it in one (#548). A file that can't have its name back,
/// often because something else has it by now, stays where it is and is added to `stays`. No file is
/// ever deleted here. Gives whether any came back.
pub(crate) fn bring_back(rooms: &[PathBuf], stays: &mut Vec<PathBuf>) -> bool {
    let mut back = false;
    for room in rooms {
        match files_in(room) {
            // An empty one may be about to get a file.
            Ok(files) if files.is_empty() => continue,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            // What's in it can't be told, so the folder is.
            Err(e) => {
                log::warn!("Can't look into {}: {e}", room.display());
                stays.push(room.clone());
                continue;
            }
            Ok(_) => {}
        }
        let lock = match File::open(room).map(Locked::new) {
            // A Cerno is still at work on it.
            Ok(Err(TryLockError::WouldBlock)) => continue,
            lock => lock,
        };
        for hidden in files_in(room).unwrap_or_default() {
            let Some(name) = hidden.file_name() else {
                continue;
            };
            let path = folder_of(room).join(name);
            match move_new(&hidden, &path) {
                Ok(_) => {
                    log::info!("Brought back {}, which was left hidden", path.display());
                    back = true;
                }
                Err(e) if !exists(&hidden).unwrap_or(true) => {
                    log::info!("{} went by itself: {e}", hidden.display());
                }
                Err(e) => {
                    log::warn!("{} stays hidden: {e}", hidden.display());
                    stays.push(hidden);
                }
            }
        }
        drop(lock);
        let _ = fs::remove_dir(room);
    }
    back
}

/// Does what `bring_back` does for the hidden folders that hold the file at `path`, or the one it links
/// to. The settings folder is never scanned as a shoot, so its file needs this (#615). An empty file
/// under the name gives way, since a killed Cerno can leave one on a disk that D-210 describes. Gives
/// whether the file came back, and an error that says where it is when it stays hidden.
pub(crate) fn bring_back_beside(path: &Path) -> io::Result<bool> {
    // Followed by hand, since the file that a link leads to isn't there. A system follows no more
    // than 40 links.
    let mut path = path.to_owned();
    for _ in 0..40 {
        let Ok(to) = fs::read_link(&path) else {
            break;
        };
        path = folder_of(&path).join(to);
    }
    let (Some(name), Ok(entries)) = (path.file_name(), fs::read_dir(folder_of(&path))) else {
        return Ok(false);
    };
    let rooms: Vec<PathBuf> = (entries.flatten())
        .filter(|entry| is_temp_name(&entry.file_name()))
        .map(|entry| entry.path())
        .filter(|room| room.join(name).is_file())
        .collect();
    if rooms.is_empty() {
        return Ok(false);
    }
    // It holds nothing to lose.
    if fs::symlink_metadata(&path).is_ok_and(|there| there.is_file() && there.len() == 0) {
        fs::remove_file(&path)?;
    }
    let mut stays = Vec::new();
    let back = bring_back(&rooms, &mut stays);
    match stays.first() {
        Some(hidden) if !exists(&path)? => {
            let why = format!("it's left hidden at {}", hidden.display());
            Err(io::Error::other(why))
        }
        _ => Ok(back),
    }
}

/// The files and links in the folder `room`.
fn files_in(room: &Path) -> io::Result<Vec<PathBuf>> {
    let entries = fs::read_dir(room)?.flatten();
    let files = entries.filter(|entry| entry.file_type().is_ok_and(|kind| !kind.is_dir()));
    Ok(files.map(|entry| entry.path()).collect())
}

/// Makes a new hidden folder in `folder`, which only the user can look into.
fn hidden_folder(folder: &Path) -> io::Result<PathBuf> {
    use std::os::unix::fs::DirBuilderExt;
    loop {
        let path = TempFile::name(folder);
        match fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            // From a run that crashed, or a Cerno on another computer that shares the folder.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

/// Copies the file at `from` into `file`, a new and empty one, safely onto the disk. Its permissions, the
/// time it was saved and its attributes go along as far as the disk can keep them. A file that changes
/// while it's copied is an error. One that is only gone by the end isn't, since the copy may be the last
/// one. Gives the original.
fn copy_into(from: &Path, file: &mut File) -> io::Result<Held> {
    let version = Version::of(from)?;
    let original = File::open(from)?;
    let permissions = original.metadata()?.permissions();
    // `fs::copy` would give up on a disk that can't keep the permissions. On macOS, it would also lock
    // the copy of a locked file, which then couldn't be deleted.
    let (copied, sum) = copy_summed(&original, file)?;
    // Before the permissions, since a read-only file takes no attributes.
    copy_attributes(&original, file);
    copy_permissions(file, &permissions);
    let _ = file.set_modified(version.modified);
    file.sync_all()?;
    let mut original = Held {
        version,
        mode: permissions.mode(),
        file: original,
        sum,
        gone: false,
    };
    #[cfg(test)]
    hooks::run(&hooks::BEFORE_CHECK, from);
    let same = match original.is_at(from) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            original.gone = true;
            Version::from_meta(&original.file.metadata()?)? == version
        }
        other => other?,
    };
    if copied != version.len || file.metadata()?.len() != version.len || !same {
        return Err(io::Error::other("it changed while Cerno copied it"));
    }
    Ok(original)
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

/// Makes sure a rename or a delete in the file's folder reaches the disk. This is a best
/// effort, for a change that is made already.
pub(crate) fn sync_folder(path: &Path) {
    let _ = sync_names(path);
}

/// Does what `sync_folder` does, before something is deleted that would be lost without it. A disk that
/// can't sync a folder at all is no error.
pub(crate) fn sync_names(path: &Path) -> io::Result<()> {
    #[cfg(test)]
    if hooks::NO_SYNC.get() {
        return Err(Errno::IO.into());
    }
    #[cfg(unix)]
    {
        let folder = File::open(folder_of(path))?;
        // On macOS, this asks for more than a network disk may be able to do.
        if folder.sync_all().is_err() {
            match rustix::fs::fsync(&folder) {
                Err(e) if !CANT_SYNC.contains(&e) => return Err(e.into()),
                _ => {}
            }
        }
    }
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}

/// What a system says when the disk has no way to sync a folder.
const CANT_SYNC: [Errno; 5] = [
    Errno::INVAL,
    Errno::NOSYS,
    Errno::NOTSUP,
    Errno::OPNOTSUPP,
    Errno::NOTTY,
];

/// What a test changes about how files are copied, in its own thread.
#[cfg(test)]
pub(crate) mod hooks {
    use std::cell::{Cell, RefCell};
    use std::path::Path;
    use std::thread::LocalKey;

    type Act = RefCell<Option<Box<dyn FnMut(&Path)>>>;

    thread_local! {
        /// Every rename goes as on a disk that can neither rename without replacing nor give a file a
        /// second name, such as an exFAT card on a Mac.
        pub(crate) static NO_SAFE_RENAME: Cell<bool> = const { Cell::new(false) };
        /// Every rename is a new link, as on a disk that has those and nothing better.
        pub(crate) static ONLY_LINKS: Cell<bool> = const { Cell::new(false) };
        pub(super) static BEFORE_CHECK: Act = const { RefCell::new(None) };
        pub(crate) static AFTER_COPY: Act = const { RefCell::new(None) };
        pub(crate) static AFTER_CHECK: Act = const { RefCell::new(None) };
        pub(crate) static AFTER_HIDE: Act = const { RefCell::new(None) };
        /// The disk fails whenever a folder is synced.
        pub(crate) static NO_SYNC: Cell<bool> = const { Cell::new(false) };
        pub(super) static AFTER_RENAME: Act = const { RefCell::new(None) };
        pub(crate) static BEFORE_REPLACE: Act = const { RefCell::new(None) };
        pub(crate) static AFTER_CLAIM: Act = const { RefCell::new(None) };
        pub(crate) static AFTER_SUM: Act = const { RefCell::new(None) };
    }

    /// Has `act` called with the path of each file that is copied whole or has a second link, before
    /// anything else happens.
    pub(crate) fn on_copy(act: impl FnMut(&Path) + 'static) {
        AFTER_COPY.set(Some(Box::new(act)));
    }

    /// Has `act` called with the path of each file whose bytes are all read, before Cerno checks that it's
    /// still the same.
    pub(crate) fn on_read(act: impl FnMut(&Path) + 'static) {
        BEFORE_CHECK.set(Some(Box::new(act)));
    }

    /// Has `act` called with the path of each file that is about to be deleted, once it's hidden.
    pub(crate) fn on_hide(act: impl FnMut(&Path) + 'static) {
        AFTER_HIDE.set(Some(Box::new(act)));
    }

    /// Has `act` called with a photo's sidecar once every original was checked, before the first one is
    /// deleted.
    pub(crate) fn on_check(act: impl FnMut(&Path) + 'static) {
        AFTER_CHECK.set(Some(Box::new(act)));
    }

    /// Has `act` called with the new path of each file that was renamed, before anything else happens.
    pub(crate) fn on_rename(act: impl FnMut(&Path) + 'static) {
        AFTER_RENAME.set(Some(Box::new(act)));
    }

    /// Has `act` called with the path of each file that is about to be replaced, after the last look at
    /// it.
    pub(crate) fn on_replace(act: impl FnMut(&Path) + 'static) {
        BEFORE_REPLACE.set(Some(Box::new(act)));
    }

    /// Has `act` called with the path of each old file that Replace has just found to hold the same
    /// bytes, before it looks at the file once more.
    pub(crate) fn on_sum(act: impl FnMut(&Path) + 'static) {
        AFTER_SUM.set(Some(Box::new(act)));
    }

    /// Has `act` called with each new path that an empty file has just taken, before a file is renamed
    /// over it.
    pub(crate) fn on_claim(act: impl FnMut(&Path) + 'static) {
        AFTER_CLAIM.set(Some(Box::new(act)));
    }

    pub(crate) fn run(hook: &'static LocalKey<Act>, path: &Path) {
        // Taken out, since `act` may copy files itself.
        if let Some(mut act) = hook.take() {
            act(path);
            hook.set(Some(act));
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::sidecar::tests::is_root;

    /// Runs the ignored test `test`, given by its full name, on a disk of 1 MB, which it finds with
    /// `small_disk`. The test runs in a namespace of its own, where the disk is mounted. It's
    /// skipped when this system can't make one, as some don't allow it, and fails when the test does.
    #[cfg(target_os = "linux")]
    pub(crate) fn on_small_disk(test: &str) {
        use std::process::Command;
        let disk = tempfile::tempdir().unwrap();
        let mount = r#"mount -t tmpfs -o size=1m tmpfs "$CERNO_SMALL_DISK""#;
        let run = |script: &str| {
            Command::new("unshare")
                .args(["-Urm", "sh", "-c", script])
                .env("CERNO_SMALL_DISK", disk.path())
                .env("CERNO_TESTS", std::env::current_exe().unwrap())
                .env("CERNO_TEST", test)
                .output()
        };
        if !run(mount).is_ok_and(|output| output.status.success()) {
            println!("skipped: this system can't give the test a small disk");
            return;
        }
        let test = r#""$CERNO_TESTS" --exact "$CERNO_TEST" --ignored --nocapture"#;
        let output = run(&format!("{mount} && {test}")).unwrap();
        let said = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && said.contains("1 passed") && !said.contains("skipped"),
            "{said}"
        );
    }

    /// The disk of 1 MB for a test that `on_small_disk` runs, or None when it's run another way.
    #[cfg(target_os = "linux")]
    pub(crate) fn small_disk() -> Option<PathBuf> {
        let disk = std::env::var_os("CERNO_SMALL_DISK").map(PathBuf::from);
        if disk.is_none() {
            println!("skipped: only the test that makes a small disk runs this one");
        }
        disk
    }

    /// A temp folder in `/dev/shm`, which is in memory. No file can be renamed there from the other temp
    /// folders.
    #[cfg(target_os = "linux")]
    #[track_caller]
    pub(crate) fn folder_on_another_disk() -> tempfile::TempDir {
        let disk =
            tempfile::tempdir_in("/dev/shm").expect("the test needs /dev/shm for a second disk");
        let file = tempfile::NamedTempFile::new().unwrap();
        let renamed = fs::rename(file.path(), disk.path().join("probe"));
        assert_eq!(
            renamed.map_err(|e| e.kind()),
            Err(io::ErrorKind::CrossesDevices),
            "the other temp folders are on that disk too"
        );
        disk
    }

    pub(crate) fn set_mode(path: &Path, mode: u32) {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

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
        // Only the link itself is looked at here.
        let long_ago = SystemTime::UNIX_EPOCH;
        assert!(touched_since(&tmp.path().join("b.xmp"), long_ago));
    }

    #[test]
    fn a_bare_file_name_is_in_the_current_folder() {
        assert_eq!(folder_of(Path::new("a.xmp")), Path::new("."));
        assert_eq!(folder_of(Path::new("/shoot/a.xmp")), Path::new("/shoot"));
    }

    type Rename = fn(&Path, &Path) -> io::Result<(Went, Option<Id>)>;

    fn rename(from: &Path, to: &Path) -> io::Result<(Went, Option<Id>)> {
        super::rename(from, to, None)
    }

    fn link_then_remove(from: &Path, to: &Path) -> io::Result<(Went, Option<Id>)> {
        super::link_then_remove(from, to, None)
    }

    fn claim_then_rename(from: &Path, to: &Path) -> io::Result<(Went, Option<Id>)> {
        super::claim_then_rename(from, to, None)
    }

    /// Every way to rename without replacing.
    const RENAMES: [Rename; 4] = [rename, link_then_remove, claim_then_rename, |from, to| {
        copy_across(from, to, None).map(|(went, _)| (went, None))
    }];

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
    fn two_renames_of_one_file_never_lose_it() {
        for (way, rename) in RENAMES.iter().enumerate() {
            let tmp = tempfile::tempdir().unwrap();
            // What each said, which of the names were there after, and how often.
            let mut seen = std::collections::BTreeMap::new();
            for round in 0..500 {
                let from = tmp.path().join("a");
                fs::write(&from, "a").unwrap();
                let to = ["b", "c"].map(|name| tmp.path().join(format!("{name}{round}")));
                let start = std::sync::Barrier::new(2);
                let said = std::thread::scope(|s| {
                    let renames = to.each_ref().map(|to| {
                        s.spawn(|| {
                            start.wait();
                            rename(&from, to)
                                .map(|(went, _)| went)
                                .map_err(|e| e.kind())
                        })
                    });
                    renames.map(|r| r.join().unwrap())
                });
                let there = to.each_ref().map(|to| exists(to).unwrap());
                *seen.entry(format!("{said:?} {there:?}")).or_insert(0) += 1;
                // Each has the file exactly when it says so.
                if said.each_ref().map(Result::is_ok) != there || there == [false, false] {
                    seen.insert(format!("WRONG {said:?} {there:?}"), round);
                }
            }
            println!("way {way}: {seen:#?}");
            assert!(
                !seen.keys().any(|k| k.starts_with("WRONG")),
                "way {way}: {seen:#?}"
            );
            assert!(!exists(&tmp.path().join("a")).unwrap());
        }
    }

    #[test]
    fn a_new_name_stays_when_the_old_one_is_gone_already() {
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("b");
        fs::write(&to, "a").unwrap();
        let file = Id::of_meta(&fs::metadata(&to).unwrap());
        let is_new = |path: &Path| file.is_at(path);
        let went = finish(|| Err(io::ErrorKind::NotFound.into()), &to, is_new);
        assert_eq!(went.unwrap(), Went::Doubled);
        assert!(exists(&to).unwrap());
        finish(|| Err(io::ErrorKind::PermissionDenied.into()), &to, is_new).unwrap_err();
        assert!(!exists(&to).unwrap());
    }

    #[test]
    fn a_file_another_app_put_in_its_place_is_never_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "mine").unwrap();
        let mine = Id::of_meta(&fs::metadata(&file).unwrap());
        // Beside the first one, so the two can't get the same number.
        fs::write(tmp.path().join("b"), "theirs").unwrap();
        fs::rename(tmp.path().join("b"), &file).unwrap();
        remove_only(&file, mine).unwrap_err();
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        let theirs = Id::of_meta(&fs::metadata(&file).unwrap());
        remove_only(&file, theirs).unwrap();
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_copy_keeps_the_time_the_permissions_and_a_file_managers_tags() {
        use rustix::fs::{XattrFlags, getxattr, setxattr};
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, vec![7; 3_000_000]).unwrap();
        let tag = "user.xdg.tags";
        let tagged = setxattr(&from, tag, b"harbour", XattrFlags::empty()).is_ok();
        let saved = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000);
        File::open(&from).unwrap().set_modified(saved).unwrap();
        // A read-only file takes no more attributes, and its copy needs them all the same.
        let mut permissions = fs::metadata(&from).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&from, permissions.clone()).unwrap();

        copy_across(&from, &to, None).unwrap();
        assert!(!exists(&from).unwrap());
        assert_eq!(fs::read(&to).unwrap(), vec![7; 3_000_000]);
        let meta = fs::metadata(&to).unwrap();
        assert_eq!(meta.modified().unwrap(), saved);
        assert_eq!(meta.permissions(), permissions);
        if tagged {
            let mut kept = Vec::with_capacity(100);
            getxattr(&to, tag, rustix::buffer::spare_capacity(&mut kept)).unwrap();
            assert_eq!(kept, b"harbour");
        } else {
            println!("skipped the tags: the temp folder's disk keeps none");
        }
    }

    #[test]
    fn a_file_that_changed_since_its_stamp_isnt_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        let permissions = fs::metadata(tmp.path()).unwrap().permissions();
        let mut temp = TempFile::holding(tmp.path(), Some(&permissions), b"one").unwrap();
        let held = temp.place(&file).unwrap();
        fs::write(&file, "another").unwrap();
        assert!(remove_unchanged(&file, held).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "another");
        remove_unchanged(&file, hold(&file)).unwrap();
        assert!(!exists(&file).unwrap());
    }

    fn hold(path: &Path) -> Held {
        Held {
            version: Version::of(path).unwrap(),
            mode: fs::metadata(path).unwrap().mode(),
            file: File::open(path).unwrap(),
            sum: copy_summed(File::open(path).unwrap(), &mut io::sink())
                .unwrap()
                .1,
            gone: false,
        }
    }

    #[test]
    fn another_file_with_the_same_size_and_time_isnt_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, other) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&file, "mine").unwrap();
        fs::write(&other, "ours").unwrap();
        let held = hold(&file);
        let saved = held.version.modified;
        File::options()
            .write(true)
            .open(&other)
            .and_then(|other| other.set_modified(saved))
            .unwrap();
        fs::rename(&other, &file).unwrap();
        assert_eq!(Version::of(&file).unwrap(), held.version);
        remove_unchanged(&file, held).unwrap_err();
        assert_eq!(fs::read_to_string(&file).unwrap(), "ours");
    }

    /// Saves `text` in the file at `path`, which keeps its number and the time it was saved.
    pub(crate) fn save_with_the_old_time(path: &Path, text: &str) {
        let saved = fs::metadata(path).unwrap().modified().unwrap();
        fs::write(path, text).unwrap();
        (File::options().write(true).open(path))
            .and_then(|file| file.set_modified(saved))
            .unwrap();
    }

    /// An NFS disk would leave a hidden folder behind for an open one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_new_file_is_closed_before_its_hidden_name_goes() {
        hooks::ONLY_LINKS.set(true);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        let (tell, told) = std::sync::mpsc::channel();
        hooks::on_copy(move |new| {
            let folder = fs::canonicalize(folder_of(new)).unwrap();
            let open = fs::read_dir("/proc/self/fd").unwrap();
            let here = open.filter_map(|fd| fs::read_link(fd.ok()?.path()).ok());
            let _ = tell.send(here.filter(|file| file.starts_with(&folder)).count());
        });
        assert!(replace_unless_saved(&path, None, b"new", || Ok(true)).unwrap());
        assert_eq!(told.try_recv(), Ok(0));
    }

    #[test]
    fn a_look_that_a_write_ran_past_is_done_again_only_when_it_missed() {
        for missed in [true, false] {
            let looks = std::cell::Cell::new(0);
            let look = || {
                looks.set(looks.get() + 1);
                // A whole write goes by during the first look.
                if looks.get() == 1 {
                    ASIDES.fetch_add(2, Ordering::SeqCst);
                }
            };
            look_past_a_move(look, |_| missed);
            assert_eq!(looks.get(), if missed { 2 } else { 1 });
        }
    }

    #[test]
    fn a_save_that_cant_have_its_name_back_is_kept_and_named() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        fs::write(&path, "old").unwrap();
        let mut looks = 0;
        hooks::on_replace(move |path| {
            looks += 1;
            match looks {
                // Another app saves just before the write.
                1 => fs::write(path, "app's").unwrap(),
                // The disk then refuses the swap back.
                _ => set_mode(folder_of(path), 0o500),
            }
        });
        let error = replace_unless_saved(&path, None, b"new", || Ok(true)).unwrap_err();
        set_mode(tmp.path(), 0o700);
        let files = fs::read_dir(tmp.path()).unwrap();
        let mut files = files.map(|entry| entry.unwrap().path());
        let hidden = files.find(|file| *file != path).unwrap();
        assert_eq!(fs::read_to_string(&hidden).unwrap(), "app's");
        assert_eq!(fs::read_to_string(&path).unwrap(), "new");
        assert!(error.to_string().contains(hidden.to_str().unwrap()));
    }

    #[test]
    fn both_files_are_kept_when_an_app_writes_into_both_on_a_disk_that_cant_swap() {
        hooks::ONLY_LINKS.set(true);
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        fs::write(&path, "old").unwrap();
        let (new, mut looks) = (path.clone(), 0);
        hooks::on_sum(move |old| {
            looks += 1;
            // The second look at the old file comes after the new one has the name.
            if looks == 2 {
                fs::write(old, "the app's").unwrap();
                save_with_the_old_time(&new, "app");
            }
        });
        let error = replace_unless_saved(&path, None, b"new", || Ok(true)).unwrap_err();
        let files = fs::read_dir(tmp.path()).unwrap();
        let mut files = files.map(|entry| entry.unwrap().path());
        let hidden = files.find(|file| file.is_dir()).unwrap().join("a");
        assert_eq!(fs::read_to_string(&hidden).unwrap(), "the app's");
        assert_eq!(fs::read_to_string(&path).unwrap(), "app");
        assert!(error.to_string().contains(hidden.to_str().unwrap()));
    }

    #[test]
    fn a_file_that_has_gone_doesnt_count_as_the_new_one() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(has_sum(&tmp.path().join("gone"), 0).is_err());
    }

    #[test]
    fn an_edit_that_keeps_the_size_and_the_time_isnt_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        let edited = from.clone();
        hooks::on_copy(move |_| save_with_the_old_time(&edited, "ours"));
        copy_across(&from, &to, None).unwrap_err();
        assert_eq!(fs::read_to_string(&from).unwrap(), "ours");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_file_made_private_while_its_copied_isnt_deleted() {
        for before_the_check in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
            fs::write(&from, "mine").unwrap();
            fs::set_permissions(&from, fs::Permissions::from_mode(0o644)).unwrap();
            let file = from.clone();
            let close = move |_: &Path| {
                fs::set_permissions(&file, fs::Permissions::from_mode(0o600)).unwrap();
            };
            match before_the_check {
                true => hooks::on_read(close),
                false => hooks::on_copy(close),
            }
            copy_across(&from, &to, None).unwrap_err();
            assert_eq!(fs::metadata(&from).unwrap().mode() & 0o777, 0o600);
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn an_edit_of_the_copy_that_keeps_the_size_and_the_time_keeps_both_files() {
        for just_before_the_delete in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
            fs::write(&from, "mine").unwrap();
            let copy = to.clone();
            hooks::on_copy(move |_| {
                if !just_before_the_delete {
                    save_with_the_old_time(&copy, "ours");
                }
            });
            let copy = to.clone();
            hooks::on_hide(move |path| {
                if just_before_the_delete && path.ends_with("a") {
                    save_with_the_old_time(&copy, "ours");
                }
            });
            copy_across(&from, &to, None).unwrap_err();
            assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
            assert_eq!(fs::read_to_string(&to).unwrap(), "ours");
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
        }
    }

    #[test]
    fn an_edit_while_the_copy_is_looked_at_isnt_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "mine").unwrap();
        let held = hold(&file);
        let saved = held.version.modified;
        // An app that has had it open since before the delete.
        let mut open = File::options().write(true).open(&file).unwrap();
        let look = |_: &Path| {
            open.write_all(b"ours")?;
            open.set_modified(saved)
        };
        remove_when(&file, held, look).unwrap_err();
        assert_eq!(fs::read_to_string(&file).unwrap(), "ours");
    }

    #[test]
    fn a_sum_doesnt_depend_on_how_the_bytes_come() {
        let bytes: Vec<u8> = (0..3_000_000u32).map(|n| (n % 251) as u8).collect();
        let sum = |from: &mut dyn Read| copy_summed(from, &mut io::sink()).unwrap();
        let parts = (&bytes[..7])
            .chain(&bytes[7..70_001])
            .chain(&bytes[70_001..]);
        let whole = sum(&mut &bytes[..]);
        assert_eq!(whole.0, bytes.len() as u64);
        assert_eq!(sum(&mut { parts }), whole);
        assert_ne!(sum(&mut &bytes[1..]).1, whole.1);
    }

    #[test]
    fn the_old_name_stays_when_the_new_one_isnt_safe() {
        for rename in [link_then_remove, RENAMES[3]] {
            let tmp = tempfile::tempdir().unwrap();
            let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
            fs::write(&from, "mine").unwrap();
            hooks::NO_SYNC.set(true);
            rename(&from, &to).unwrap_err();
            assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn the_last_link_stays_when_its_name_isnt_safe() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        hooks::NO_SYNC.set(true);
        let old = from.clone();
        hooks::on_copy(move |_| fs::remove_file(&old).unwrap());
        assert_eq!(link_then_remove(&from, &to).unwrap().0, Went::Doubled);
        assert_eq!(fs::read_to_string(&to).unwrap(), "mine");
    }

    #[test]
    fn a_link_stays_when_the_name_of_its_new_one_isnt_safe() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        std::os::unix::fs::symlink("elsewhere", &from).unwrap();
        hooks::NO_SYNC.set(true);
        copy_across(&from, &to, None).unwrap_err();
        assert_eq!(fs::read_link(&from).unwrap(), Path::new("elsewhere"));
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_new_file_that_cant_be_deleted_is_named_in_the_error() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("b");
        fs::write(&to, "mine").unwrap();
        let refuse = || {
            set_mode(tmp.path(), 0o500);
            Err(io::Error::other("it's locked"))
        };
        let error = finish(refuse, &to, |_| Ok(true)).unwrap_err().to_string();
        set_mode(tmp.path(), 0o700);
        let left = format!("it's locked. {} is left there: ", to.display());
        assert!(error.starts_with(&left), "{error}");
    }

    #[test]
    fn a_file_may_hold_the_most_bytes() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.xmp");
        let file = File::create(&path).unwrap();
        file.set_len(MOST_BYTES).unwrap();
        let (bytes, _) = read(&path, "the sidecar").unwrap().unwrap();
        assert_eq!(bytes.len() as u64, MOST_BYTES);
    }

    #[test]
    fn a_path_that_cant_be_looked_at_isnt_taken_for_a_missing_file() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().join(name);
        fs::write(at("a"), "a").unwrap();
        exists(&at("a/b")).unwrap_err();
        assert!(Target::of(&at("a/b"), "the sidecar").is_err());
        std::os::unix::fs::symlink("round", at("round")).unwrap();
        let error = Target::of(&at("round"), "the sidecar").err().unwrap();
        assert_ne!(error.kind(), io::ErrorKind::NotFound, "{error}");
    }

    #[test]
    fn a_file_is_held_open_and_a_link_isnt_followed() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, link) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&file, "a").unwrap();
        std::os::unix::fs::symlink("a", &link).unwrap();
        assert!(hold_open(&file).is_some());
        assert!(hold_open(&link).is_none());
    }

    #[test]
    fn a_hidden_file_that_cant_be_deleted_is_an_error_that_names_it() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "mine").unwrap();
        // The only thing in the folder by then is the hidden one that the file went into.
        let room = |folder: &Path| fs::read_dir(folder).unwrap().next().unwrap().unwrap();
        hooks::on_hide(move |path| set_mode(&room(folder_of(path)).path(), 0o500));
        let error = remove_if(&file, |_| Ok(true)).unwrap_err().to_string();
        let room = room(tmp.path()).path();
        set_mode(&room, 0o700);
        let hidden = room.join("a");
        assert!(error.contains(hidden.to_str().unwrap()), "{error}");
        assert_eq!(fs::read_to_string(hidden).unwrap(), "mine");
    }

    #[test]
    fn a_hidden_file_that_is_gone_already_counts_as_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "mine").unwrap();
        let removed = remove_if(&file, |hidden| fs::remove_file(hidden).map(|()| true));
        assert!(removed.unwrap());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_file_that_cant_be_looked_at_after_its_copy_isnt_taken_for_gone() {
        if is_root() {
            return;
        }
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = from.path().join("a");
        fs::write(&file, "mine").unwrap();
        hooks::on_read(move |read| set_mode(folder_of(read), 0));
        let copied = copy_beside(&file, to.path());
        set_mode(from.path(), 0o700);
        let error = copied.err().unwrap();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_new_file_that_went_by_itself_isnt_said_to_be_left() {
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("b");
        fs::write(&to, "mine").unwrap();
        let refuse = || {
            fs::remove_file(&to).unwrap();
            Err(io::Error::other("it's locked"))
        };
        let error = finish(refuse, &to, |_| Ok(true)).unwrap_err();
        assert_eq!(error.to_string(), "it's locked");
    }

    #[test]
    fn a_folder_syncs_and_one_that_isnt_there_doesnt() {
        let tmp = tempfile::tempdir().unwrap();
        sync_names(&tmp.path().join("a")).unwrap();
        sync_names(&tmp.path().join("gone/a")).unwrap_err();
    }

    /// Linux can't sync the folders under `/proc`, as on some network disks.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_disk_that_cant_sync_a_folder_is_no_error() {
        let folder = File::open("/proc").unwrap();
        let error = rustix::fs::fsync(&folder).unwrap_err();
        assert!(CANT_SYNC.contains(&error), "{error}");
        sync_names(Path::new("/proc/version")).unwrap();
    }

    #[test]
    fn a_rename_keeps_the_old_file_when_another_app_took_the_new_name() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        // What the copy had for a number, before the other app put its file there.
        let own = Id::of_meta(&fs::metadata(&from).unwrap());
        fs::write(&to, "theirs").unwrap();
        let error = finish(|| fs::remove_file(&from), &to, |path| own.is_at(path)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&to).unwrap(), "theirs");
    }

    #[test]
    fn a_copy_that_another_app_changes_never_costs_the_original() {
        // In place, so the file keeps its number.
        hooks::on_copy(|copy| fs::write(copy, "half of it").unwrap());
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        copy_across(&from, &to, None).unwrap_err();
        assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
        assert_eq!(fs::read_to_string(&to).unwrap(), "half of it");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn the_last_copy_stays_when_its_name_is_taken() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "the last one").unwrap();
        fs::write(&to, "taken").unwrap();
        hooks::on_read(|read| fs::remove_file(read).unwrap());
        let error = copy_across(&from, &to, None).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::Other);
        let error = error.to_string();
        let copy = error.split("its copy is ").nth(1).unwrap();
        assert_eq!(fs::read_to_string(copy).unwrap(), "the last one");
        assert_eq!(fs::read_to_string(&to).unwrap(), "taken");
    }

    /// The copy goes to a hidden name, and gets its own by another way than a safe rename.
    #[test]
    fn a_file_goes_to_another_disk_with_no_safe_rename() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "a").unwrap();
        hooks::NO_SAFE_RENAME.set(true);
        assert_eq!(copy_across(&from, &to, None).unwrap().0, Went::Moved);
        assert_eq!(fs::read_to_string(&to).unwrap(), "a");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn an_empty_file_is_only_replaced_by_the_file_that_was_meant() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        let mine = File::open(&from).unwrap();
        let id = Id::of_meta(&mine.metadata().unwrap());
        // Another app replaces it after Cerno looked, and before the rename.
        fs::write(tmp.path().join("theirs"), "theirs").unwrap();
        fs::rename(tmp.path().join("theirs"), &from).unwrap();
        super::claim_then_rename(&from, &to, Some(id)).unwrap_err();
        assert_eq!(fs::read_to_string(&from).unwrap(), "theirs");
        assert!(!exists(&to).unwrap());
    }

    #[test]
    fn a_file_that_replaces_the_one_meant_as_the_name_is_taken_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        let mine = File::open(&from).unwrap();
        let id = Id::of_meta(&mine.metadata().unwrap());
        fs::write(tmp.path().join("theirs"), "theirs").unwrap();
        let (theirs, over) = (tmp.path().join("theirs"), from.clone());
        hooks::on_claim(move |_| fs::rename(&theirs, &over).unwrap());
        hooks::NO_SAFE_RENAME.set(true);
        rename_only(&from, &to, id).unwrap_err();
        assert_eq!(fs::read_to_string(&from).unwrap(), "theirs");
        assert!(!exists(&to).unwrap());
    }

    #[test]
    fn a_new_name_that_another_app_takes_never_costs_the_last_link() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().join(name);
        fs::write(at("a"), "mine").unwrap();
        fs::write(at("theirs"), "theirs").unwrap();
        let (theirs, to) = (at("theirs"), at("b"));
        hooks::on_hide(move |path| {
            if path.ends_with("a") {
                fs::rename(&theirs, &to).unwrap();
            }
        });
        link_then_remove(&at("a"), &at("b")).unwrap_err();
        assert_eq!(fs::read_to_string(at("a")).unwrap(), "mine");
        assert_eq!(fs::read_to_string(at("b")).unwrap(), "theirs");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn a_file_placed_on_a_disk_with_no_safe_rename_is_held() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a");
        let mut temp = TempFile::holding(tmp.path(), None, b"one").unwrap();
        hooks::NO_SAFE_RENAME.set(true);
        let held = temp.place(&file).unwrap();
        assert!(held.is_at(&file).unwrap());
        remove_unchanged(&file, held).unwrap();
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_file_saved_over_the_empty_one_is_never_replaced() {
        // Over it, and in its place, even with another empty file.
        for (in_place, saved) in [(true, "theirs"), (false, "theirs"), (false, "")] {
            let tmp = tempfile::tempdir().unwrap();
            let at = |name: &str| tmp.path().join(name);
            fs::write(at("a"), "mine").unwrap();
            fs::write(at("theirs"), saved).unwrap();
            let theirs = at("theirs");
            hooks::on_claim(move |new| match in_place {
                true => fs::write(new, saved).unwrap(),
                false => fs::rename(&theirs, new).unwrap(),
            });
            let error = claim_then_rename(&at("a"), &at("b")).unwrap_err();
            assert_eq!(error.to_string(), new_name_taken().to_string());
            assert_eq!(fs::read_to_string(at("a")).unwrap(), "mine");
            assert_eq!(fs::read_to_string(at("b")).unwrap(), saved);
        }
    }

    #[test]
    fn the_empty_file_goes_when_the_rename_over_it_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let (folder, to) = (tmp.path().join("folder"), tmp.path().join("b"));
        fs::create_dir(&folder).unwrap();
        let from = folder.join("a");
        fs::write(&from, "mine").unwrap();
        // Nothing can leave a folder that can't be written to.
        let mode = |mode| fs::set_permissions(&folder, fs::Permissions::from_mode(mode)).unwrap();
        let locked = folder.clone();
        hooks::on_claim(move |_| {
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        });
        let moved = claim_then_rename(&from, &to);
        mode(0o700);
        assert_eq!(moved.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&from).unwrap(), "mine");
        assert!(!exists(&to).unwrap());
    }

    #[test]
    fn the_empty_file_goes_when_the_old_one_went() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        let gone = from.clone();
        hooks::on_claim(move |_| fs::remove_file(&gone).unwrap());
        let error = claim_then_rename(&from, &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn what_another_app_writes_into_the_empty_file_is_never_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
        fs::write(&from, "mine").unwrap();
        let gone = from.clone();
        hooks::on_claim(move |new| {
            fs::write(new, "theirs").unwrap();
            fs::remove_file(&gone).unwrap();
        });
        claim_then_rename(&from, &to).unwrap_err();
        assert_eq!(fs::read_to_string(&to).unwrap(), "theirs");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_hidden_folder_that_cant_be_read_is_told() {
        let tmp = tempfile::tempdir().unwrap();
        let room = hidden_folder(tmp.path()).unwrap();
        fs::write(room.join("a"), "mine").unwrap();
        let mode = |mode| fs::set_permissions(&room, fs::Permissions::from_mode(mode)).unwrap();
        mode(0o000);
        let mut stays = Vec::new();
        let back = bring_back(std::slice::from_ref(&room), &mut stays);
        mode(0o700);
        assert!(!back);
        assert_eq!(stays, std::slice::from_ref(&room));
    }

    #[test]
    fn a_file_left_hidden_gets_its_name_back_once_it_is_free() {
        let tmp = tempfile::tempdir().unwrap();
        let (file, room) = (tmp.path().join("a"), hidden_folder(tmp.path()).unwrap());
        fs::write(room.join("a"), "mine").unwrap();
        // Saved since the kill.
        fs::write(&file, "another").unwrap();
        let mut stays = Vec::new();
        assert!(!bring_back(std::slice::from_ref(&room), &mut stays));
        assert_eq!(stays, [room.join("a")]);
        assert_eq!(fs::read_to_string(&file).unwrap(), "another");
        assert_eq!(fs::read_to_string(room.join("a")).unwrap(), "mine");

        fs::remove_file(&file).unwrap();
        assert!(bring_back(std::slice::from_ref(&room), &mut Vec::new()));
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
        assert!(!exists(&room).unwrap());
    }

    #[test]
    fn a_hidden_folder_or_file_that_goes_meanwhile_isnt_told() {
        let tmp = tempfile::tempdir().unwrap();
        let mut stays = Vec::new();
        assert!(!bring_back(&[tmp.path().join("gone")], &mut stays));
        assert!(stays.is_empty());

        let room = hidden_folder(tmp.path()).unwrap();
        let hidden = room.join("a");
        fs::write(&hidden, "mine").unwrap();
        // The file goes once its name is taken for it.
        hooks::NO_SAFE_RENAME.set(true);
        hooks::on_claim(move |_| fs::remove_file(&hidden).unwrap());
        assert!(!bring_back(std::slice::from_ref(&room), &mut stays));
        assert!(stays.is_empty());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_hidden_folder_in_use_is_left_alone() {
        let tmp = tempfile::tempdir().unwrap();
        // An empty one may be about to get a file.
        let room = hidden_folder(tmp.path()).unwrap();
        bring_back(std::slice::from_ref(&room), &mut Vec::new());
        assert!(exists(&room).unwrap());
        fs::remove_dir(&room).unwrap();
        let file = tmp.path().join("a");
        fs::write(&file, "mine").unwrap();
        let removed = remove_if(&file, |hidden| {
            let room = folder_of(hidden).to_owned();
            assert!(!bring_back(&[room], &mut Vec::new()));
            assert_eq!(fs::read_to_string(hidden).unwrap(), "mine");
            Ok(true)
        });
        assert!(removed.unwrap());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_hidden_file_that_is_there_already_is_never_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        // Left by a run that crashed, with the names this one would use next. Other tests take some of
        // the numbers meanwhile.
        let next = TEMP_FILES.load(Ordering::Relaxed);
        let left = |n: u64| (tmp.path()).join(format!(".cerno-{}-{n}.tmp", std::process::id()));
        for n in next..next + 200 {
            fs::write(left(n), "the last copy").unwrap();
        }
        let file = tmp.path().join("a");
        fs::write(&file, "a").unwrap();
        remove_unchanged(&file, hold(&file)).unwrap();
        assert!(!exists(&file).unwrap());
        for n in next..next + 200 {
            assert_eq!(fs::read_to_string(left(n)).unwrap(), "the last copy");
        }
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 200);
    }

    #[test]
    fn a_file_saved_while_the_old_one_is_deleted_is_never_lost() {
        for round in 0..500 {
            let tmp = tempfile::tempdir().unwrap();
            let (file, theirs) = (tmp.path().join("a"), tmp.path().join("theirs"));
            fs::write(&file, "old").unwrap();
            fs::write(&theirs, "theirs").unwrap();
            let held = hold(&file);
            let start = std::sync::Barrier::new(2);
            let removed = std::thread::scope(|s| {
                s.spawn(|| {
                    start.wait();
                    // Another app saves as Cerno does.
                    fs::rename(&theirs, &file).unwrap();
                });
                start.wait();
                remove_unchanged(&file, held)
            });
            let now = fs::read_to_string(&file);
            assert_eq!(now.unwrap(), "theirs", "round {round}, {removed:?}");
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        }
    }

    #[test]
    fn a_move_to_another_disk_keeps_the_copy_of_a_file_that_went() {
        for no_sync in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let (from, to) = (tmp.path().join("a"), tmp.path().join("b"));
            fs::write(&from, "the last one").unwrap();
            hooks::NO_SYNC.set(no_sync);
            hooks::on_read(|read| fs::remove_file(read).unwrap());
            // Another app takes the name right after.
            let theirs = from.clone();
            hooks::on_copy(move |_| fs::write(&theirs, "another one").unwrap());
            assert_eq!(copy_across(&from, &to, None).unwrap().0, Went::Doubled);
            assert_eq!(fs::read_to_string(&from).unwrap(), "another one");
            assert_eq!(fs::read_to_string(&to).unwrap(), "the last one");
        }
    }

    #[test]
    fn a_file_that_goes_while_its_copied_leaves_its_copy() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = from.path().join("a");
        fs::write(&file, "the last one").unwrap();
        hooks::on_read(|read| fs::remove_file(read).unwrap());
        let mut copy = copy_beside(&file, to.path()).unwrap();
        copy.temp.place(&to.path().join("a")).unwrap();
        let kept = fs::read_to_string(to.path().join("a")).unwrap();
        assert_eq!(kept, "the last one");

        // One that another app has saved instead is still there, so the copy goes.
        fs::write(&file, "old").unwrap();
        hooks::on_read(|read| fs::write(read, "newer").unwrap());
        assert!(copy_beside(&file, to.path()).is_err());
        assert_eq!(fs::read_dir(to.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_copy_that_isnt_placed_leaves_nothing() {
        let (from, to) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let file = from.path().join("a");
        fs::write(&file, "new").unwrap();
        fs::write(to.path().join("a"), "old").unwrap();
        let mut copy = copy_beside(&file, to.path()).unwrap();
        let error = copy.temp.place(&to.path().join("a")).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        drop(copy);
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
