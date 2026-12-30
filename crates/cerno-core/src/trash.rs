//! Puts files in the system's trash (D-130), from where the user can restore them. Nothing here
//! deletes a photo for good: a file that can't go to the trash stays where it is.
//!
//! On Linux this follows the freedesktop.org trash specification, version 1.0. Each disk has a trash
//! of its own, since a file moved to another disk's trash would first have to be copied there. On
//! macOS the system does it.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::file::{
    Exact, Renamed, Went, exists, folder_of, move_new, move_only, sync_names, write_new,
};
use crate::zone;

/// Where deleted photos go.
#[derive(Debug, Clone)]
pub struct Trash(Place);

#[derive(Debug, Clone)]
enum Place {
    System,
    Folder(PathBuf),
}

/// A file that is in the trash now.
#[derive(Debug)]
pub(crate) struct Trashed {
    from: PathBuf,
    /// Where it's now. None when macOS didn't say.
    at: Option<PathBuf>,
    /// Which file that is, since another one can have its place once the trash is emptied. None when
    /// Cerno can't look at it there.
    file: Option<Renamed>,
    /// The note that says where it was, which the system keeps by itself on macOS.
    note: Option<PathBuf>,
    /// The file that was copied, when the trash is on another disk.
    copied: Option<Exact>,
}

impl Trash {
    /// The user's own trash.
    pub fn system() -> Trash {
        Trash(Place::System)
    }

    /// A trash in `folder`, laid out as Linux does it. Tests use one, so that they never leave files in
    /// the user's own.
    pub fn in_folder(folder: PathBuf) -> Trash {
        Trash(Place::Folder(folder))
    }

    /// Puts the file at `path` in the trash. A link goes there itself, and not the file it leads to.
    pub(crate) fn put(&self, path: &Path) -> io::Result<Trashed> {
        // The folder's links are followed, but not a link at the file itself.
        let name = path.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        let from = fs::canonicalize(folder_of(path))?.join(name);
        fs::symlink_metadata(&from)?;
        match &self.0 {
            Place::System => put_in_system(from),
            Place::Folder(folder) => {
                make_private(folder)?;
                put_in(folder, None, from)
            }
        }
    }
}

impl Trashed {
    /// Puts the file back where it was. An error leaves it in the trash.
    pub(crate) fn put_back(&self) -> io::Result<()> {
        let at = (self.at.as_ref())
            .ok_or_else(|| io::Error::other("the system didn't say where it put it"))?;
        let file =
            (self.file.as_ref()).ok_or_else(|| io::Error::other("Cerno can't look at it there"))?;
        move_only(at, &self.from, file.id)?;
        if let Some(note) = &self.note {
            // Without its file, a note left behind does nothing.
            let _ = fs::remove_file(note);
        }
        Ok(())
    }

    /// Where the file is now, when the system said.
    pub(crate) fn at(&self) -> Option<&Path> {
        self.at.as_deref()
    }

    /// The file that was copied, when the trash is on another disk.
    pub(crate) fn copied(&self) -> Option<Exact> {
        self.copied
    }

    /// Where the file was.
    pub(crate) fn from(&self) -> &Path {
        &self.from
    }
}

#[cfg(target_os = "macos")]
fn put_in_system(from: PathBuf) -> io::Result<Trashed> {
    use objc2::rc::autoreleasepool;
    use objc2_foundation::{NSFileManager, NSString, NSURL};

    let text = (from.to_str()).ok_or_else(|| io::Error::other("its name isn't UTF-8 text"))?;
    let at = autoreleasepool(|_| {
        let url = NSURL::fileURLWithPath(&NSString::from_str(text));
        let mut at = None;
        NSFileManager::defaultManager()
            .trashItemAtURL_resultingItemURL_error(&url, Some(&mut at))
            .map_err(|e| io::Error::other(e.localizedDescription().to_string()))?;
        Ok::<_, io::Error>(at.and_then(|url| url.path()).map(|path| path.to_string()))
    })?;
    let at = at.map(PathBuf::from);
    Ok(Trashed {
        file: at.as_deref().and_then(Renamed::at),
        at,
        from,
        note: None,
        copied: None,
    })
}

#[cfg(not(target_os = "macos"))]
fn put_in_system(from: PathBuf) -> io::Result<Trashed> {
    let var = |name: &str| std::env::var_os(name);
    let mounted = fs::read("/proc/self/mountinfo")?;
    let listed = fs::read("/etc/fstab").unwrap_or_default();
    let home = Home {
        trash: home_trash(var).ok_or_else(|| io::Error::other("there is no home folder"))?,
        folder: var("HOME").map(PathBuf::from),
    };
    let user = rustix::process::getuid().as_raw();
    let (trash, top) = trash_for(&from, &home, (&mounted, &listed), disk_of, user)?;
    put_in(&trash, top.as_deref(), from)
}

/// The user's home folder, and the trash that goes with it. `XDG_DATA_HOME` can put that on another
/// disk.
#[cfg(not(target_os = "macos"))]
struct Home {
    trash: PathBuf,
    folder: Option<PathBuf>,
}

/// The trash in the user's home folder.
#[cfg(not(target_os = "macos"))]
fn home_trash(var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let absolute = |name| crate::folders::absolute(&var, name);
    let data =
        absolute("XDG_DATA_HOME").or_else(|| Some(absolute("HOME")?.join(".local/share")))?;
    Some(data.join("Trash"))
}

/// The number of the disk that `folder` is on, or would be.
#[cfg(not(target_os = "macos"))]
fn disk_of(folder: &Path) -> Option<u64> {
    use std::os::unix::fs::MetadataExt;
    let there = folder.ancestors().find_map(|f| fs::metadata(f).ok())?;
    Some(there.dev())
}

/// The trash for the file at `from`, made when it isn't there. It's the home trash for a file on the
/// same disk as that or as the home folder, and otherwise one at the top of the file's own disk, which
/// comes second. `mounted` and `listed` are the texts of `/proc/self/mountinfo` and `/etc/fstab`.
#[cfg(not(target_os = "macos"))]
fn trash_for(
    from: &Path,
    home: &Home,
    (mounted, listed): (&[u8], &[u8]),
    disk_of: impl Fn(&Path) -> Option<u64>,
    user: u32,
) -> io::Result<(PathBuf, Option<PathBuf>)> {
    use crate::mounts::{missing, real, top_of};
    let folder = folder_of(from);
    let top = top_of(folder, mounted);
    // One disk can be connected in two places, and then only its number is the same. The parts of a
    // btrfs disk have numbers of their own, and then only the place is.
    let is_near = |place: PathBuf| {
        let disk = disk_of(&place);
        top_of(&place, mounted) == top || (disk.is_some() && disk == disk_of(folder))
    };
    // The trash may be on another disk, or a link to one. It then serves both.
    let places = [
        Some(&*home.trash),
        home.trash.parent(),
        home.folder.as_deref(),
    ];
    let mut near = places.into_iter().flatten();
    let Some(top) = top
        .clone()
        .filter(|_| !near.any(|place| real(place).is_some_and(is_near)))
    else {
        let trash = real(&home.trash).unwrap_or_else(|| home.trash.clone());
        // A trash made in its place would be hidden once the disk is back.
        if let Some(disk) = missing(&trash, folder, listed, mounted) {
            let why = format!("the trash is on {}, which isn't connected", disk.display());
            return Err(io::Error::new(io::ErrorKind::NotFound, why));
        }
        return Ok((own_trash(trash, user)?, None));
    };
    let trash = disk_trash(&top, user).map_err(|e| {
        let why = format!("there is no trash on the disk at {}: {e}", top.display());
        io::Error::new(e.kind(), why)
    })?;
    Ok((trash, Some(top)))
}

/// The user's trash at the top of a disk, made when it isn't there.
#[cfg(not(target_os = "macos"))]
fn disk_trash(top: &Path, user: u32) -> io::Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    // One that the system's owner made for everybody. It counts only when nobody can take away what
    // others put there.
    let shared = top.join(".Trash");
    let usable = fs::symlink_metadata(&shared)
        .is_ok_and(|meta| meta.is_dir() && meta.permissions().mode() & 0o1000 != 0);
    if usable && let Ok(trash) = own_trash(shared.join(user.to_string()), user) {
        return Ok(trash);
    }
    own_trash(top.join(format!(".Trash-{user}")), user)
}

/// Gives the folder `trash`, made when it isn't there. It's an error when it isn't the user's own.
#[cfg(not(target_os = "macos"))]
fn own_trash(trash: PathBuf, user: u32) -> io::Result<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let made = make_private(&trash)?;
    // Another user may have made it, to see what is deleted.
    if fs::symlink_metadata(&trash)?.uid() != user {
        if made {
            // Next time, there would be no telling whose it is.
            let _ = fs::remove_dir(&trash);
            return Err(io::Error::other("the disk doesn't keep who owns a file"));
        }
        let why = format!("{} belongs to another user", trash.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    Ok(trash)
}

/// Makes a folder that only the user can look into, and says whether it did. False means that it was
/// there. A link to one is refused.
fn make_private(folder: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(folder) {
        Ok(meta) if meta.is_dir() => return Ok(false),
        Ok(_) => {
            let why = format!("{} isn't a folder", folder.display());
            return Err(io::Error::new(io::ErrorKind::NotADirectory, why));
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut builder = fs::DirBuilder::new();
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    let missing: Vec<&Path> = (folder.ancestors())
        .take_while(|folder| !folder.is_dir())
        .collect();
    for folder in missing.into_iter().rev() {
        match builder.create(folder) {
            // Another app made it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => {}
            other => other?,
        }
        // A crash could otherwise lose the trash, with the photos that are in it by then. The folder goes
        // again, since the next try would take one that's there for safe.
        sync_names(folder).inspect_err(|_| {
            let _ = fs::remove_dir(folder);
        })?;
    }
    Ok(true)
}

/// Keeps other users out of a trash that was there already, by giving it other permissions with `set`. A
/// photo from the folder `from`, which may be private, would otherwise be open to them in it.
fn close_to_others(
    trash: &Path,
    from: &Path,
    set: impl FnOnce(fs::Permissions) -> io::Result<()>,
) -> io::Result<()> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    let open_mode = || {
        let mode = fs::metadata(trash)?.permissions().mode();
        Ok::<_, io::Error>(Some(mode).filter(|mode| mode & 0o077 != 0))
    };
    let Some(mode) = open_mode()? else {
        return Ok(());
    };
    // It fails on a disk that keeps no permissions. A photo on the same disk was as open there before.
    let _ = set(fs::Permissions::from_mode(mode & 0o7700));
    if open_mode()?.is_some() && fs::metadata(trash)?.dev() != fs::metadata(from)?.dev() {
        let why = format!("other users can look into the trash at {}", trash.display());
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, why));
    }
    Ok(())
}

/// Puts the file at `from` in the folder `trash`, with a note that says where it was. The note names a
/// place on the disk `top`, or a full path when that's None.
fn put_in(trash: &Path, top: Option<&Path>, from: PathBuf) -> io::Result<Trashed> {
    let (files, notes) = (trash.join("files"), trash.join("info"));
    close_to_others(trash, folder_of(&from), |mode| {
        fs::set_permissions(trash, mode)
    })?;
    make_private(&files)?;
    make_private(&notes)?;
    let place = top
        .and_then(|top| from.strip_prefix(top).ok())
        .unwrap_or(&from);
    let text = format!(
        "[Trash Info]\nPath={}\nDeletionDate={}\n",
        escaped(place),
        zone::now().strftime("%Y-%m-%dT%H:%M:%S")
    );
    let name = from.file_name().expect("a file's name");
    for n in 1..=u32::MAX {
        let name = numbered(name, n);
        let mut note = notes.join(&name).into_os_string();
        note.push(".trashinfo");
        let note = PathBuf::from(note);
        // The note comes first. Whoever makes it has the name, also against another app.
        match write_new(&note, None, text.as_bytes()) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other?,
        }
        // Without its note, no trash would show the file.
        sync_names(&note).inspect_err(|_| {
            let _ = fs::remove_file(&note);
        })?;
        let at = files.join(&name);
        let copied = match settle(move_new(&from, &at), &at, &note) {
            // A file without a note has the name. The next one may be free.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            other => other?,
        };
        return Ok(Trashed {
            from,
            file: Renamed::at(&at),
            at: Some(at),
            note: Some(note),
            copied,
        });
    }
    Err(io::Error::other("the trash has no name left for it"))
}

/// Ends a try to put a file in the trash as `at`, by how its move `went`. The note goes again after an
/// error, unless `at` may hold a copy of the file, which no trash would show without it. Gives the file
/// that was copied, when it was.
fn settle(
    went: io::Result<(Went, Option<Exact>)>,
    at: &Path,
    note: &Path,
) -> io::Result<Option<Exact>> {
    let error = match went {
        Ok((Went::Moved, copied)) => return Ok(copied),
        // It isn't Cerno's to put back, since the other app may have the photo's other files too.
        Ok((Went::Doubled, _)) => {
            io::Error::new(io::ErrorKind::NotFound, "another app took it just now")
        }
        Err(e) => e,
    };
    if error.kind() != io::ErrorKind::AlreadyExists && exists(at).unwrap_or(true) {
        let why = format!("{error}. A copy of it may be in the trash");
        return Err(io::Error::new(error.kind(), why));
    }
    let _ = fs::remove_file(note);
    Err(error)
}

/// The file's name in the trash, on try `n`: the second `a.raf` is `a.2.raf`. A name that would be too
/// long with the number and the note's `.trashinfo` gives way to a short one. The note has the real
/// name, which is the one a trash shows.
fn numbered(name: &OsStr, n: u32) -> OsString {
    let path = Path::new(name);
    let long = name.len() > 200;
    if n == 1 && !long {
        return name.to_owned();
    }
    let stem = path.file_stem().filter(|_| !long);
    let mut new = stem.unwrap_or(OsStr::new("photo")).to_owned();
    new.push(format!(".{n}"));
    if let Some(ext) = path.extension().filter(|ext| ext.len() < 20) {
        new.push(".");
        new.push(ext);
    }
    new
}

/// A path as a note and a `file:` address hold it: every byte that isn't a letter, a digit or one of
/// `-._~/` is `%` and two hex digits.
pub fn escaped(path: &Path) -> String {
    let mut text = String::new();
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            text.push(b.into());
        } else {
            text.push_str(&format!("%{b:02X}"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::log_file::tests::shape;
    use crate::sidecar::tests::{folder, names};

    /// A trash for a test, in a folder of its own.
    fn trash() -> (tempfile::TempDir, Trash) {
        let tmp = tempfile::tempdir().unwrap();
        let trash = Trash::in_folder(tmp.path().join("Trash"));
        (tmp, trash)
    }

    #[test]
    fn a_file_goes_to_the_trash_with_a_note_and_comes_back() {
        let tmp = folder(&[("a b%é.raf", "raf")]);
        let (bin, trash) = trash();
        let file = tmp.path().join("a b%é.raf");
        let trashed = trash.put(&file).unwrap();
        assert!(names(tmp.path()).is_empty());
        let files = bin.path().join("Trash/files");
        let notes = bin.path().join("Trash/info");
        assert_eq!(fs::read_to_string(files.join("a b%é.raf")).unwrap(), "raf");
        let note = fs::read_to_string(notes.join("a b%é.raf.trashinfo")).unwrap();
        let lines: Vec<&str> = note.lines().collect();
        let [head, path, date] = lines[..] else {
            panic!("{note}")
        };
        assert_eq!(head, "[Trash Info]");
        let place = fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(path, format!("Path={}/a%20b%25%C3%A9.raf", place.display()));
        let date = date.strip_prefix("DeletionDate=").unwrap();
        jiff::civil::DateTime::strptime("%Y-%m-%dT%H:%M:%S", date).unwrap();
        assert_eq!(shape(date), "9999±99±99T99:99:99");

        trashed.put_back().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "raf");
        assert!(names(&files).is_empty() && names(&notes).is_empty());
    }

    #[test]
    fn an_escaped_path_keeps_every_byte() {
        use std::os::unix::ffi::OsStrExt;
        for (path, text) in [
            (&b"/a/B-1_2.~jpg"[..], "/a/B-1_2.~jpg"),
            (
                "/été 'a' \"b\" #1 100%20 $(x);&/写真?.RAF".as_bytes(),
                "/%C3%A9t%C3%A9%20%27a%27%20%22b%22%20%231%20100%2520%20%24%28x%29%3B%26/%E5%86%99%E7%9C%9F%3F.RAF",
            ),
            (b"/a\xff.jpg", "/a%FF.jpg"),
        ] {
            assert_eq!(escaped(Path::new(OsStr::from_bytes(path))), text);
        }
    }

    #[test]
    fn files_with_one_name_all_stay_in_the_trash() {
        let (bin, trash) = trash();
        let files = bin.path().join("Trash/files");
        for text in ["one", "two", "three"] {
            let tmp = folder(&[("a.raf", text)]);
            trash.put(&tmp.path().join("a.raf")).unwrap();
            if text == "two" {
                // A file that another app left without a note.
                fs::write(files.join("a.3.raf"), "theirs").unwrap();
            }
        }
        let held: Vec<(String, String)> = (names(&files).into_iter())
            .map(|name| (name.clone(), fs::read_to_string(files.join(name)).unwrap()))
            .collect();
        let expected = [
            ("a.2.raf", "two"),
            ("a.3.raf", "theirs"),
            ("a.4.raf", "three"),
            ("a.raf", "one"),
        ];
        assert_eq!(
            held,
            expected.map(|(name, text)| (name.into(), text.into()))
        );
        assert_eq!(
            names(&bin.path().join("Trash/info")),
            ["a.2.raf.trashinfo", "a.4.raf.trashinfo", "a.raf.trashinfo"]
        );
    }

    #[test]
    fn a_name_too_long_for_a_note_gets_a_short_one() {
        // 251 bytes, close to the 255 most file systems allow.
        let name = format!("{}.jpg", "a".repeat(247));
        let tmp = folder(&[(&name, "")]);
        let (bin, trash) = trash();
        let trashed = trash.put(&tmp.path().join(&name)).unwrap();
        assert_eq!(names(&bin.path().join("Trash/files")), ["photo.1.jpg"]);
        let note = bin.path().join("Trash/info/photo.1.jpg.trashinfo");
        assert!(fs::read_to_string(note).unwrap().contains(&name));
        trashed.put_back().unwrap();
        assert_eq!(names(tmp.path()), [name]);
    }

    #[test]
    fn a_file_that_cant_come_back_stays_in_the_trash() {
        let tmp = folder(&[("a.raf", "mine")]);
        let (bin, trash) = trash();
        let file = tmp.path().join("a.raf");
        let trashed = trash.put(&file).unwrap();
        fs::write(&file, "theirs").unwrap();
        let error = trashed.put_back().unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
        assert_eq!(names(&bin.path().join("Trash/files")), ["a.raf"]);
        assert_eq!(names(&bin.path().join("Trash/info")), ["a.raf.trashinfo"]);
    }

    /// The desktop empties the trash, and then another app trashes a file with the same name.
    #[test]
    fn another_file_in_the_trash_never_comes_back_for_the_users() {
        let tmp = folder(&[("a.raf", "mine")]);
        let (bin, trash) = trash();
        let file = tmp.path().join("a.raf");
        let trashed = trash.put(&file).unwrap();
        fs::remove_file(bin.path().join("Trash/files/a.raf")).unwrap();
        fs::remove_file(bin.path().join("Trash/info/a.raf.trashinfo")).unwrap();
        let other = folder(&[("a.raf", "theirs")]);
        trash.put(&other.path().join("a.raf")).unwrap();
        trashed.put_back().unwrap_err();
        assert!(names(tmp.path()).is_empty());
        let theirs = fs::read_to_string(bin.path().join("Trash/files/a.raf"));
        assert_eq!(theirs.unwrap(), "theirs");
        assert_eq!(names(&bin.path().join("Trash/info")), ["a.raf.trashinfo"]);
    }

    #[test]
    fn a_missing_file_leaves_no_note() {
        let tmp = folder(&[]);
        let (bin, trash) = trash();
        trash.put(&tmp.path().join("a.raf")).unwrap_err();
        assert!(names(bin.path()).is_empty());
    }

    #[test]
    fn a_link_goes_to_the_trash_and_its_file_stays() {
        let tmp = folder(&[("b", "real")]);
        std::os::unix::fs::symlink("b", tmp.path().join("a.raf")).unwrap();
        let (bin, trash) = trash();
        trash.put(&tmp.path().join("a.raf")).unwrap();
        assert_eq!(names(tmp.path()), ["b"]);
        let link = bin.path().join("Trash/files/a.raf");
        assert!(fs::symlink_metadata(link).unwrap().is_symlink());
    }

    /// Two parts of one disk that allow no rename between them are like two disks here.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_is_copied_where_it_cant_be_renamed() {
        let Ok(tmp) = tempfile::tempdir_in("/dev/shm") else {
            println!("skipped: there is no /dev/shm here");
            return;
        };
        let file = tmp.path().join("a.raf");
        fs::write(&file, "raf").unwrap();
        let (bin, trash) = trash();
        let trashed = trash.put(&file).unwrap();
        assert!(names(tmp.path()).is_empty());
        assert_eq!(names(&bin.path().join("Trash/files")), ["a.raf"]);
        trashed.put_back().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "raf");
        assert!(names(&bin.path().join("Trash/files")).is_empty());

        // A link is made again, and its file stays.
        let link = tmp.path().join("b.raf");
        std::os::unix::fs::symlink("a.raf", &link).unwrap();
        let trashed = trash.put(&link).unwrap();
        assert_eq!(names(tmp.path()), ["a.raf"]);
        trashed.put_back().unwrap();
        assert_eq!(fs::read_link(&link).unwrap(), Path::new("a.raf"));
    }

    /// Two parts of one disk that allow no rename between them are like two disks here.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_copy_that_another_app_changes_keeps_its_note() {
        let Ok(tmp) = tempfile::tempdir_in("/dev/shm") else {
            println!("skipped: there is no /dev/shm here");
            return;
        };
        let file = tmp.path().join("a.raf");
        fs::write(&file, "raf").unwrap();
        let (bin, trash) = trash();
        crate::file::hooks::on_copy(|copy| fs::write(copy, "changed").unwrap());
        let error = trash.put(&file).unwrap_err().to_string();
        assert!(error.contains("may be in the trash"), "{error}");
        assert_eq!(fs::read_to_string(&file).unwrap(), "raf");
        assert_eq!(names(&bin.path().join("Trash/files")), ["a.raf"]);
        assert_eq!(names(&bin.path().join("Trash/info")), ["a.raf.trashinfo"]);
    }

    #[test]
    fn a_trash_that_a_crash_could_lose_takes_nothing() {
        let tmp = folder(&[("a.raf", "raf")]);
        let bin = folder(&[]);
        let trash = Trash::in_folder(bin.path().join("share/Trash"));
        crate::file::hooks::NO_SYNC.set(true);
        trash.put(&tmp.path().join("a.raf")).unwrap_err();
        assert_eq!(names(tmp.path()), ["a.raf"]);
        assert!(names(bin.path()).is_empty());
        crate::file::hooks::NO_SYNC.set(false);
        trash.put(&tmp.path().join("a.raf")).unwrap();
        assert_eq!(names(&bin.path().join("share/Trash/files")), ["a.raf"]);
        // The folders are there now, but not the next note.
        let b = tmp.path().join("b.raf");
        fs::write(&b, "raf").unwrap();
        crate::file::hooks::NO_SYNC.set(true);
        trash.put(&b).unwrap_err();
        assert_eq!(names(tmp.path()), ["b.raf"]);
        let notes = names(&bin.path().join("share/Trash/info"));
        assert_eq!(notes, ["a.raf.trashinfo"]);
    }

    #[test]
    fn a_copy_that_may_be_the_last_keeps_its_note() {
        let tmp = folder(&[("a.raf", "raf"), ("note", "")]);
        let (at, note) = (tmp.path().join("a.raf"), tmp.path().join("note"));
        for went in [
            Ok(Went::Doubled),
            Err(io::ErrorKind::PermissionDenied.into()),
        ] {
            let error = settle(went.map(|went| (went, None)), &at, &note)
                .unwrap_err()
                .to_string();
            assert!(error.contains("may be in the trash"), "{error}");
            assert_eq!(names(tmp.path()), ["a.raf", "note"]);
        }
        // The file under a taken name isn't a copy.
        settle(Err(io::ErrorKind::AlreadyExists.into()), &at, &note).unwrap_err();
        assert_eq!(names(tmp.path()), ["a.raf"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_copied_file_that_cant_be_deleted_leaves_nothing_in_the_trash() {
        use std::os::unix::fs::PermissionsExt;
        let Ok(tmp) = tempfile::tempdir_in("/dev/shm") else {
            println!("skipped: there is no /dev/shm here");
            return;
        };
        let file = tmp.path().join("a.raf");
        fs::write(&file, "raf").unwrap();
        let mode = |mode| {
            fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode)).unwrap();
        };
        mode(0o500);
        if fs::write(tmp.path().join("b"), "").is_ok() {
            println!("skipped: this user can write anywhere");
            return;
        }
        let (bin, trash) = trash();
        let error = trash.put(&file).unwrap_err();
        mode(0o700);
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&file).unwrap(), "raf");
        assert!(names(&bin.path().join("Trash/files")).is_empty());
        assert!(names(&bin.path().join("Trash/info")).is_empty());
    }

    /// Runs only where the Checks workflow does, since it uses the trash of whoever runs it.
    #[cfg(target_os = "macos")]
    #[test]
    fn the_macos_trash_takes_a_file_and_gives_it_back() {
        use crate::file::Seen;
        if std::env::var_os("CI").is_none() {
            println!("skipped: this would use your own trash");
            return;
        }
        // On the same disk as the home folder, whose trash this is.
        let home = std::env::var_os("HOME").expect("a home folder");
        let tmp = tempfile::tempdir_in(home).unwrap();
        let file = tmp.path().join("cerno test é.raf");
        fs::write(&file, "raf").unwrap();
        let before = Seen::at(&file).unwrap();
        let trashed = Trash::system().put(&file).unwrap();
        assert!(!file.exists());
        let at = trashed.at.clone().expect("where it is");
        // A photo that looks changed there is brought back.
        assert!(before.went_to(&Seen::at(&at).unwrap()));
        assert_eq!(fs::read_to_string(&at).unwrap(), "raf");
        assert!(at.components().any(|part| part.as_os_str() == ".Trash"));
        trashed.put_back().unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "raf");
        assert!(!at.exists());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_trash_that_stays_open_takes_nothing_from_another_disk() {
        use std::os::unix::fs::PermissionsExt;
        let Ok(other) = tempfile::tempdir_in("/dev/shm") else {
            println!("skipped: there is no /dev/shm here");
            return;
        };
        let (tmp, near) = (folder(&[]), folder(&[]));
        let mode =
            |mode| fs::set_permissions(tmp.path(), fs::Permissions::from_mode(mode)).unwrap();
        // As a disk does that keeps no permissions.
        let ignore = |_| Ok(());
        mode(0o755);
        let error = close_to_others(tmp.path(), other.path(), ignore).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        close_to_others(tmp.path(), near.path(), ignore).unwrap();
        close_to_others(tmp.path(), other.path(), |mode| {
            fs::set_permissions(tmp.path(), mode)
        })
        .unwrap();
        mode(0o700);
        close_to_others(tmp.path(), other.path(), ignore).unwrap();
    }

    #[cfg(target_os = "linux")]
    mod on_linux {
        use super::*;
        use crate::folders::tests::vars;
        use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};

        #[test]
        fn the_home_trash_is_where_the_system_looks() {
            let home = |set| home_trash(vars(set));
            let own = Some(PathBuf::from("/home/u/.local/share/Trash"));
            assert_eq!(home(&[("HOME", "/home/u")]), own);
            assert_eq!(home(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "data")]), own);
            assert_eq!(
                home(&[("HOME", "/home/u"), ("XDG_DATA_HOME", "/data")]),
                Some("/data/Trash".into())
            );
            assert_eq!(home(&[]), None);
        }

        /// A folder that stands in for a disk, and the user's number.
        fn disk() -> (tempfile::TempDir, PathBuf, u32) {
            let tmp = tempfile::tempdir().unwrap();
            let top = fs::canonicalize(tmp.path()).unwrap();
            let user = fs::metadata(&top).unwrap().uid();
            (tmp, top, user)
        }

        #[test]
        fn a_home_trash_on_a_disk_that_isnt_connected_isnt_made() {
            let (_tmp, top, user) = disk();
            for folder in ["home", "data"] {
                fs::create_dir(top.join(folder)).unwrap();
            }
            let home = Home {
                trash: top.join("data/Trash"),
                folder: Some(top.join("home")),
            };
            let place = |at: &Path| format!("1 1 0:1 / {} rw - ext4 a rw\n", at.display());
            let listed = format!("UUID=1 {} ext4 defaults 0 0\n", top.join("data").display());
            let find = |mounted: &str| {
                let disks = (mounted.as_bytes(), listed.as_bytes());
                trash_for(&top.join("home/a.raf"), &home, disks, |_| Some(1), user)
            };
            let error = find(&place(Path::new("/"))).unwrap_err().to_string();
            assert!(error.contains("isn't connected"), "{error}");
            assert!(names(&top.join("data")).is_empty());
            find(&[place(Path::new("/")), place(&top.join("data"))].concat()).unwrap();
            assert_eq!(names(&top.join("data")), ["Trash"]);
        }

        #[test]
        fn each_disk_has_a_trash_of_its_own() {
            let (_tmp, top, user) = disk();
            for folder in ["home/data", "usb/2026"] {
                fs::create_dir_all(top.join(folder)).unwrap();
            }
            let place =
                |n: u32, at: &Path| format!("{n} 1 0:{n} / {} rw - ext4 a rw\n", at.display());
            let mounted = [
                place(1, Path::new("/")),
                place(2, &top.join("home")),
                place(3, &top.join("usb")),
                place(4, &top.join("again")),
            ]
            .concat();
            let home = top.join("home/data/Trash");
            let homes = Home {
                trash: home.clone(),
                folder: None,
            };
            // The third is the home disk, connected in a second place.
            let disk_of = |at: &Path| Some(u64::from(at.starts_with(top.join("usb"))));
            let find = |from: &str| {
                trash_for(
                    &top.join(from),
                    &homes,
                    (mounted.as_bytes(), b""),
                    disk_of,
                    user,
                )
            };
            for on_home_disk in ["home/a.raf", "again/a.raf"] {
                assert_eq!(find(on_home_disk).unwrap(), (home.clone(), None));
            }
            let usb = top.join("usb");
            let own = usb.join(format!(".Trash-{user}"));
            assert_eq!(
                find("usb/2026/a.raf").unwrap(),
                (own.clone(), Some(usb.clone()))
            );
            for made in [&home, &own] {
                let mode = fs::metadata(made).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o700, "{}", made.display());
            }

            // The note names the place on the disk, wherever that is connected next.
            fs::write(usb.join("2026/a.raf"), "").unwrap();
            put_in(&own, Some(&usb), usb.join("2026/a.raf")).unwrap();
            let note = fs::read_to_string(own.join("info/a.raf.trashinfo")).unwrap();
            assert!(note.contains("\nPath=2026/a.raf\n"), "{note}");
        }

        #[test]
        fn a_home_trash_that_is_a_link_serves_both_disks() {
            let (_tmp, top, user) = disk();
            for folder in ["home", "big/Trash"] {
                fs::create_dir_all(top.join(folder)).unwrap();
            }
            let home = Home {
                trash: top.join("home/Trash"),
                folder: None,
            };
            symlink(top.join("big/Trash"), &home.trash).unwrap();
            let mounted = ["home", "big", "usb"]
                .map(|disk| format!("1 1 0:1 / {} rw - ext4 a rw\n", top.join(disk).display()));
            let find = |from: &str| {
                let mounted = mounted.concat();
                trash_for(
                    &top.join(from),
                    &home,
                    (mounted.as_bytes(), b""),
                    |_| None,
                    user,
                )
            };
            for from in ["home/a.raf", "big/a.raf"] {
                assert_eq!(find(from).unwrap(), (top.join("big/Trash"), None));
            }
            fs::create_dir(top.join("usb")).unwrap();
            assert_eq!(find("usb/a.raf").unwrap().1, Some(top.join("usb")));
        }

        #[test]
        fn a_home_trash_on_another_disk_serves_the_home_folder_too() {
            let (_tmp, top, user) = disk();
            for folder in ["home/u/2026", "big", "usb"] {
                fs::create_dir_all(top.join(folder)).unwrap();
            }
            // As with `XDG_DATA_HOME` on the other disk.
            let home = Home {
                trash: top.join("big/data/Trash"),
                folder: Some(top.join("home/u")),
            };
            let mounted = ["home", "big", "usb"]
                .map(|disk| format!("1 1 0:1 / {} rw - ext4 a rw\n", top.join(disk).display()))
                .concat();
            let find = |from: &str| {
                trash_for(
                    &top.join(from),
                    &home,
                    (mounted.as_bytes(), b""),
                    |_| None,
                    user,
                )
            };
            for from in ["home/u/2026/a.raf", "big/a.raf"] {
                assert_eq!(find(from).unwrap(), (home.trash.clone(), None));
            }
            assert_eq!(find("usb/a.raf").unwrap().1, Some(top.join("usb")));
        }

        #[test]
        fn a_trash_that_others_can_look_into_is_closed_to_them() {
            let (_tmp, top, user) = disk();
            let trash = disk_trash(&top, user).unwrap();
            fs::set_permissions(&trash, fs::Permissions::from_mode(0o755)).unwrap();
            fs::write(top.join("a.raf"), "").unwrap();
            put_in(&trash, Some(&top), top.join("a.raf")).unwrap();
            let mode = fs::metadata(&trash).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o700);
        }

        #[test]
        fn a_disk_that_keeps_no_owners_has_no_trash() {
            let (_tmp, top, user) = disk();
            // The folder it makes belongs to somebody else, as on such a disk.
            let error = disk_trash(&top, user + 1).unwrap_err().to_string();
            assert!(error.contains("who owns a file"), "{error}");
            assert!(names(&top).is_empty());
        }

        #[test]
        fn a_shared_trash_is_used_only_when_its_safe() {
            let (_tmp, top, user) = disk();
            let shared = top.join(".Trash");
            let own = top.join(format!(".Trash-{user}"));
            let mode =
                |mode| fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
            fs::create_dir(&shared).unwrap();
            // Anybody could take away what is in it.
            mode(0o777);
            assert_eq!(disk_trash(&top, user).unwrap(), own);
            mode(0o1777);
            assert_eq!(
                disk_trash(&top, user).unwrap(),
                shared.join(user.to_string())
            );
            // A link may lead anywhere.
            fs::rename(&shared, top.join("elsewhere")).unwrap();
            symlink("elsewhere", &shared).unwrap();
            assert_eq!(disk_trash(&top, user).unwrap(), own);
        }

        /// KDE's tool runs with a bus and folders of its own, so the user's trash is out of it.
        #[test]
        #[ignore = "needs KDE's kioclient and ktrash6, and dbus-run-session"]
        fn the_desktop_restores_what_cerno_trashed() {
            let tmp = folder(&[("a b.raf", "raf"), ("a b.jpg", "jpg"), ("a b.xmp", "xmp")]);
            let (bin, trash) = trash();
            for name in ["a b.raf", "a b.jpg", "a b.xmp"] {
                trash.put(&tmp.path().join(name)).unwrap();
            }
            assert!(names(tmp.path()).is_empty());
            let script = "kioclient ls trash:/ && \
                for name in raf jpg xmp; do ktrash6 --restore \"trash:/0-a b.$name\" || exit 1; done";
            let output = std::process::Command::new("dbus-run-session")
                .args(["--", "sh", "-c", script])
                .env("HOME", bin.path())
                .env("XDG_DATA_HOME", bin.path())
                .env("XDG_CONFIG_HOME", bin.path().join("config"))
                .env("XDG_CACHE_HOME", bin.path().join("cache"))
                .env("QT_QPA_PLATFORM", "offscreen")
                .output()
                .expect("dbus-run-session is installed");
            let said = String::from_utf8_lossy(&output.stdout);
            let errors = String::from_utf8_lossy(&output.stderr);
            assert!(output.status.success(), "{said}{errors}");
            assert_eq!(
                names(tmp.path()),
                ["a b.jpg", "a b.raf", "a b.xmp"],
                "{said}{errors}"
            );
            assert_eq!(
                fs::read_to_string(tmp.path().join("a b.raf")).unwrap(),
                "raf"
            );
        }

        #[test]
        fn another_users_home_trash_is_refused() {
            let (_tmp, top, user) = disk();
            let home = Home {
                trash: top.join("data/Trash"),
                folder: None,
            };
            fs::create_dir_all(&home.trash).unwrap();
            let mounted = b"1 1 0:1 / / rw - ext4 a rw\n";
            let find = |user| trash_for(&top.join("a.raf"), &home, (mounted, b""), |_| None, user);
            assert_eq!(find(user).unwrap(), (home.trash.clone(), None));
            let error = find(user + 1).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }

        #[test]
        fn another_users_trash_or_a_link_is_refused() {
            let (_tmp, top, user) = disk();
            let other = user + 1;
            fs::create_dir(top.join(format!(".Trash-{other}"))).unwrap();
            let error = disk_trash(&top, other).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
            fs::create_dir(top.join("elsewhere")).unwrap();
            symlink("elsewhere", top.join(format!(".Trash-{user}"))).unwrap();
            let error = disk_trash(&top, user).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotADirectory);
        }
    }
}
