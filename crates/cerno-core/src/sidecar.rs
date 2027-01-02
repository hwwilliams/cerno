//! Reads and writes a photo's mark (D-16), turn (D-105), crop (D-04) and border (D-56) in its XMP
//! sidecar file. The text inside is the `xmp` module's job. This one finds the file, and writes it
//! whole or not at all.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};

use crate::border::Border;
use crate::crop::Crop;
use crate::file::{self, Kept, Target, exists, folder_of, sync_folder};
use crate::links::wait_for_drive;
use crate::mounts;
use crate::pairing::Photo;
use crate::preview::camera_orientation;
use crate::thumb::{Turn, turned};
use crate::xmp::{self, Fields, Mark};

/// How many times a write starts again when the sidecar changes while Cerno writes it.
const TRIES: usize = 3;

/// Held through each write, so a mark and a turn written at the same moment both stay. There's one for
/// each sidecar, so a write that waits with a drive that has stopped answering holds up no write
/// elsewhere. Photos whose links lead to one sidecar share it.
static WRITING: Mutex<BTreeMap<PathBuf, &Mutex<()>>> = Mutex::new(BTreeMap::new());

/// Where a photo's sidecar is, or goes when it has none yet: the base name with `.xmp`, in the
/// photo's folder. None for a photo that can't be marked.
pub fn sidecar_path(photo: &Photo) -> Option<PathBuf> {
    if !photo.can_be_marked() {
        return None;
    }
    Some(
        photo
            .sidecar()
            .map(|p| p.to_owned())
            .or_else(|| new_path(photo).ok()),
    )
}

/// The photo's mark, EXIF orientation from 1 to 8, crop and border, read from its sidecar, whichever
/// app wrote them. The photo shows turned by that orientation in place of its file's own (D-105).
/// A photo with no sidecar has none of them, and neither has one that can't be marked. A sidecar that
/// is a link to a missing file is an error.
pub fn read_sidecar(photo: &Photo) -> io::Result<Fields> {
    find(photo)?.map_or(Ok(Fields::default()), |(_, sidecar)| {
        xmp::fields(&sidecar.text)
    })
}

/// The mark that `read_sidecar` gives.
pub fn read_mark(photo: &Photo) -> io::Result<Option<Mark>> {
    Ok(read_sidecar(photo)?.mark)
}

/// The orientation that `read_sidecar` gives.
pub fn read_orientation(photo: &Photo) -> io::Result<Option<u16>> {
    Ok(read_sidecar(photo)?.orientation)
}

/// The orientation to show the photo in, in place of its files' own. A sidecar that can't be read
/// counts as having none, so the photo still shows.
pub(crate) fn shown_orientation(photo: &Photo) -> Option<u16> {
    read_orientation(photo).ok().flatten()
}

/// The orientation to turn the photo's files by: the one in its sidecar, or else the camera's (D-105).
/// None leaves each file's own.
pub(crate) fn turn_of(photo: &Photo) -> Option<u16> {
    shown_orientation(photo).or_else(|| camera_orientation(photo).ok())
}

/// The orientation that `turn_of` gives, and what the sidecar holds, which is read once for both. A
/// sidecar that can't be read is an error here, since the photo might have a turn, a crop or a border.
pub(crate) fn turn_and_fields(photo: &Photo) -> io::Result<(Option<u16>, Fields)> {
    let saved = read_sidecar(photo).map_err(|e| {
        let why = format!("its sidecar can't be read: {e}");
        io::Error::new(e.kind(), why)
    })?;
    let turn = (saved.orientation).or_else(|| camera_orientation(photo).ok());
    Ok((turn, saved))
}

/// The photo's sidecar, read from disk, and where it is. None for a photo that can't be marked.
pub(crate) fn find(photo: &Photo) -> io::Result<Option<(PathBuf, Sidecar)>> {
    // A write can have its name for a moment, on a disk that can't swap two files (`trade_aside`).
    // On one that D-210 describes, an empty file then holds the name.
    file::look_past_a_move(
        || find_now(photo),
        |found| !matches!(found, Ok(Some((_, sidecar))) if !sidecar.text.is_empty()),
    )
}

/// What `find` gives, from one look.
fn find_now(photo: &Photo) -> io::Result<Option<(PathBuf, Sidecar)>> {
    if !photo.can_be_marked() {
        return Ok(None);
    }
    if let Some(path) = photo.sidecar()
        && let Some(sidecar) = read(path)?
    {
        return Ok(Some((path.to_owned(), sidecar)));
    }
    // It has none, or the one the scan found is gone, and another may have come with the extension in
    // another letter case.
    let Some(path) = on_disk(photo)? else {
        return Ok(None);
    };
    if let Some(sidecar) = read(&path)? {
        return Ok(Some((path, sidecar)));
    }
    // It went just now. When only the file it links to did, that's an error.
    Target::of(&path, "the sidecar")?;
    Ok(None)
}

/// Writes `mark` to the photo's sidecar, or clears its mark when `mark` is `None`. Creates the
/// sidecar when needed, and deletes one Cerno created once nothing is left in it (D-42). Gives the
/// mark the photo had before.
///
/// A photo that can't be marked is an error. A read-only sidecar is left as it is, and so is one that
/// already holds this mark. A photo that was moved, trashed or deleted since isn't marked, so that no
/// sidecar is left where it was.
pub fn write_mark(photo: &Photo, mark: Option<&Mark>) -> io::Result<Option<Mark>> {
    Ok(write_mark_keeping(photo, mark)?.mark)
}

/// What a photo's sidecar held before a mark was written, so that `put_back` can make it so again.
#[derive(Debug, Clone, PartialEq)]
pub struct Before {
    /// The mark the photo had.
    mark: Option<Mark>,
    /// The mark written in its place.
    written: Option<Mark>,
    /// Where the sidecar was, when there was one. Another app may have given it another name than
    /// the usual one.
    path: Option<PathBuf>,
    /// The sidecar's text, or `None` for no file. It's kept when writing the old mark back wouldn't
    /// give the same bytes, as when its fields would come back after a turn's. It's also kept when the
    /// write deletes the sidecar, or leaves it empty through a link.
    text: Option<Option<String>>,
}

impl Before {
    /// The mark the photo had.
    pub fn mark(&self) -> Option<&Mark> {
        self.mark.as_ref()
    }
}

/// Does what `write_mark` does, and gives what the sidecar held before, for `put_back`.
pub fn write_mark_keeping(photo: &Photo, mark: Option<&Mark>) -> io::Result<Before> {
    write_mark_keeping_unless(photo, mark, |had, want| had == want)
}

/// Does what `write_mark_keeping` does, and leaves the sidecar as it is when `same` says the mark it
/// holds is the same as `mark`.
pub fn write_mark_keeping_unless(
    photo: &Photo,
    mark: Option<&Mark>,
    same: impl Fn(Option<&Mark>, Option<&Mark>) -> bool,
) -> io::Result<Before> {
    let _writing = lock(photo);
    let path = sidecar_for_write(photo).ok();
    let path = path.filter(|path| exists(path).unwrap_or(false));
    let mut before = None;
    write_locked(photo, |old| {
        let had = old.map_or(Ok(None), xmp::mark)?;
        let new = if same(had.as_ref(), mark) {
            old.map(str::to_owned)
        } else {
            xmp::with_mark(old, mark)?
        };
        // A mark that can't be written back keeps its text instead, such as one whose edit would
        // leave XML that isn't well-formed.
        let back = xmp::with_mark(new.as_deref(), had.as_ref()).ok();
        let keep = new.is_none() || back.as_ref().map(Option::as_deref) != Some(old);
        before = Some(Before {
            text: keep.then(|| old.map(str::to_owned)),
            mark: had,
            written: mark.cloned(),
            path: path.clone(),
        });
        Ok(new)
    })?;
    before.ok_or_else(|| {
        io::Error::other("a write that succeeds should have read the sidecar")
    })
}

/// Puts the photo's sidecar back as it was `before` a mark was written. While it still holds what that
/// write left, every byte comes back, and a sidecar that the write deleted (D-42) comes back too. When
/// another app has changed it since, only the old mark comes back, and the other app's change stays.
pub fn put_back(photo: &Photo, before: &Before) -> io::Result<()> {
    let _writing = lock(photo);
    // One that the write deleted comes back under its own name. While it's there, the other spellings
    // aren't looked at, since one may be a link to a drive that has stopped answering.
    let gone = (before.path.as_deref())
        .filter(|path| !exists(path).unwrap_or(false) && matches!(on_disk(photo), Ok(None)));
    write_locked_to(photo, gone, |now| {
        if let Some(text) = &before.text {
            let left = xmp::with_mark(text.as_deref(), before.written.as_ref())?;
            // Through a link, a sidecar that would go is left empty instead.
            if left.as_deref() == now || left.is_none() && now == Some(xmp::NEW_SIDECAR) {
                return Ok(text.clone());
            }
        }
        xmp::with_mark(now, before.mark.as_ref())
    })
}

/// Turns the photo 90° from the way it shows now, and writes its new orientation to the sidecar.
/// Turning it back to the camera's orientation removes the field (D-105). The photo's files never
/// change. Gives the orientation the sidecar has now. A photo that can't be marked can't be turned.
pub fn turn_photo(photo: &Photo, turn: Turn) -> io::Result<Option<u16>> {
    refuse_unmarkable(photo)?;
    let camera = camera_orientation(photo)?;
    let mut has = None;
    write(photo, |old| {
        let now = old.map_or(Ok(None), xmp::orientation)?;
        let new = turned(now.unwrap_or(camera), turn);
        has = (new != camera).then_some(new);
        xmp::with_orientation(old, has)
    })?;
    Ok(has)
}

/// Writes `crop` to the photo's sidecar, or clears its crop when `crop` is `None` (D-04). The sidecar is
/// made and deleted as `write_mark` does it. The crop is one of the photo as its files store it
/// (`Crop::stored`). A tilted crop from another app is left as it is, which is an error (D-184). So is a
/// crop of a photo that can't be marked.
pub fn write_crop(photo: &Photo, crop: Option<Crop>) -> io::Result<()> {
    write(photo, |old| xmp::with_crop(old, crop))
}

/// Writes `border` to the photo's sidecar, or clears its border when `border` is `None` (D-56).
/// The sidecar is made and deleted as `write_mark` does it.
pub fn write_border(photo: &Photo, border: Option<Border>) -> io::Result<()> {
    write(photo, |old| xmp::with_border(old, border))
}

/// Writes the photo's sidecar, unless it can't have one (`Photo::can_be_marked`). `edit` gives its new text from its
/// old, with `None` for no file. It runs again when the sidecar changes during the write.
fn write(
    photo: &Photo,
    edit: impl FnMut(Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<()> {
    let _writing = lock(photo);
    write_locked(photo, edit)
}

/// Does what `write` does, for a caller that holds the `lock`.
pub(crate) fn write_locked(
    photo: &Photo,
    edit: impl FnMut(Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<()> {
    write_locked_to(photo, None, edit)
}

/// Does what `write_locked` does, to the sidecar at `path` when one is given.
fn write_locked_to(
    photo: &Photo,
    path: Option<&Path>,
    mut edit: impl FnMut(Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<()> {
    refuse_unmarkable(photo)?;
    let path = match path {
        Some(path) => path.to_owned(),
        None => sidecar_for_write(photo)?,
    };
    for _ in 0..TRIES {
        // Each try, since another app may have put a link there since the last one.
        let target = Target::of(&path, "the sidecar")?;
        if write_once(photo, &target, &mut edit)? {
            return Ok(());
        }
    }
    Err(io::Error::other(
        "the sidecar kept changing while Cerno wrote it",
    ))
}

/// Keeps the photo's sidecar from being written for as long as it's held.
pub(crate) fn lock(photo: &Photo) -> MutexGuard<'static, ()> {
    // One is made for each sidecar that comes up, and stays.
    let writing: &Mutex<()> = WRITING
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(lock_key(photo))
        .or_insert_with(|| Box::leak(Box::default()));
    // A write that panicked leaves the sidecar whole.
    writing.lock().unwrap_or_else(|e| e.into_inner())
}

/// The sidecar that a write for the photo changes, with the links on the way to it followed as far as
/// they lead, and its name in lower case, since a disk may ignore letter case.
fn lock_key(photo: &Photo) -> PathBuf {
    let path = photo
        .sidecar()
        .map(|p| p.to_owned())
        .or_else(|| new_path(photo).ok())
        .unwrap_or_else(|| photo.base().to_os_string().into());
    let to = fs::read_link(&path).map(|to| folder_of(&path).join(to));
    let to = to.unwrap_or(path);
    let real = mounts::real(&to).unwrap_or(to);
    let name = real.file_name().map(|name| name.to_ascii_lowercase());
    name.map_or_else(|| real.clone(), |name| real.with_file_name(name))
}

/// An error for a photo that has none of its files left where they were. A link counts while it leads to
/// a file.
fn refuse_gone(photo: &Photo) -> io::Result<()> {
    let gone = io::Error::new(io::ErrorKind::NotFound, "the photo isn't there any more");
    let mut error = None;
    for file in photo.images() {
        match fs::metadata(file) {
            Ok(meta) if meta.is_file() => return Ok(()),
            Err(e) if e.kind() != io::ErrorKind::NotFound => error = Some(e),
            _ => {}
        }
    }
    Err(error.unwrap_or(gone))
}

/// An error for a duplicate, since the sidecar with its base name belongs to the photo that paired
/// (D-86), and for a view-only file, such as a GIF (D-180).
pub(crate) fn refuse_unmarkable(photo: &Photo) -> io::Result<()> {
    if photo.can_be_marked() {
        return Ok(());
    }
    let why = match photo.view_only() {
        Some((format, _)) => format!("{} files can't be marked, turned, cropped or bordered", format.name()),
        None => "a duplicate has no sidecar of its own, so it can't be marked, turned, cropped or bordered"
            .to_owned(),
    };
    Err(io::Error::new(io::ErrorKind::InvalidInput, why))
}

/// One try at a write. `false` means the sidecar changed after Cerno read it, so nothing was
/// written.
fn write_once(
    photo: &Photo,
    target: &Target,
    edit: impl FnOnce(Option<&str>) -> io::Result<Option<String>>,
) -> io::Result<bool> {
    refuse_gone(photo)?;
    let old = read(&target.path)?;
    if old.as_ref().is_some_and(|o| o.permissions.readonly()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the sidecar is read-only",
        ));
    }
    let new = match edit(old.as_ref().map(|o| o.text.as_str()))? {
        // Through a link Cerno deletes nothing, since the link may be another app's. It leaves
        // the file empty instead.
        None if target.linked && old.is_some() => Some(xmp::NEW_SIDECAR.to_owned()),
        new => new,
    };
    match (old, new) {
        (None, None) => Ok(true),
        (Some(old), Some(new)) if old.text == new => Ok(true),
        (old, Some(new)) => replace(photo, target, old.as_ref(), new.as_bytes()),
        (Some(old), None) => {
            // It held nothing but what is cleared, so it goes even when the photo has gone.
            let removed = remove(&target.path, &old)?;
            refuse_gone(photo)?;
            Ok(removed)
        }
    }
}

/// The usual name for a photo's sidecar: its base name with `.xmp`, in its folder.
fn new_path(photo: &Photo) -> io::Result<PathBuf> {
    let file = photo.key().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a photo has no file for its sidecar",
        )
    })?;
    let mut name = photo.base().to_owned();
    name.push(".xmp");
    Ok(file.with_file_name(name))
}

/// What `folder` has under the name `base` with the extension `ext`, in any letter case. The eight
/// spellings of `xmp` take eight quick looks, where reading the folder would take far longer. A disk
/// that ignores letter case may give another spelling than the file's own.
pub(crate) fn any_case(folder: &Path, base: &OsStr, ext: &str) -> io::Result<Option<PathBuf>> {
    for path in spellings(folder, base, ext) {
        if exists(&path)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The file named `base` in `folder` with every way to write the extension `ext` in upper and lower case.
pub(crate) fn spellings(folder: &Path, base: &OsStr, ext: &str) -> impl Iterator<Item = PathBuf> {
    (0..1u32 << ext.len()).map(move |spelling| {
        let mut name = base.to_owned();
        name.push(".");
        for (i, c) in ext.chars().enumerate() {
            let c = if spelling & (1 << i) != 0 {
                c.to_ascii_uppercase()
            } else {
                c
            };
            name.push(c.encode_utf8(&mut [0; 4]));
        }
        folder.join(name)
    })
}

/// The sidecar a write goes to: the one the scan found if it's still there, one that has appeared since
/// with the photo's base name and any letter case of `.xmp`, or a new one with the usual name.
///
/// Refuses when something Cerno can't use already has the usual name. On a disk that ignores
/// letter case, `DSCF0001.xmp` is also `dscf0001.xmp`, so two photos whose base names differ
/// only in case would share one sidecar. A link to nothing is refused too (`on_disk`).
fn sidecar_for_write(photo: &Photo) -> io::Result<PathBuf> {
    if let Some(path) = photo.sidecar() {
        // A link to nothing gives NotFound too.
        let gone = fs::metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound);
        if !gone {
            return Ok(path.to_owned());
        }
    }
    if let Some(path) = on_disk(photo)? {
        return Ok(path);
    }
    let path = new_path(photo)?;
    if exists(&path)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            "something else has the name this photo's sidecar needs, such as a folder, or a file named \
             in another letter case",
        ));
    }
    Ok(path)
}

/// The photo's sidecar as its folder holds it now, by the rules a scan finds it by. A link that can't be
/// followed is an error when there's no other sidecar, since the photo's marks and edits aren't known.
pub(crate) fn on_disk(photo: &Photo) -> io::Result<Option<PathBuf>> {
    let there = all_named(folder_of(&new_path(photo)?), photo.base(), "xmp")?;
    if let Some(path) = first_file(&there) {
        return Ok(Some(path));
    }
    // A link to a folder isn't a sidecar.
    for link in there.iter().filter(|path| path.is_symlink()) {
        Target::of(link, "the sidecar")?;
    }
    Ok(None)
}

/// The file `folder` holds with exactly this base name, and the extension `ext` in any letter case.
pub(crate) fn file_named(folder: &Path, base: &OsStr, ext: &str) -> io::Result<Option<PathBuf>> {
    Ok(first_file(&all_named(folder, base, ext)?))
}

/// The first of `paths` that is a file, or a link to one.
fn first_file(paths: &[PathBuf]) -> Option<PathBuf> {
    // `Path::is_file` follows a link.
    let leads_to_file = |path: &&PathBuf| {
        wait_for_drive(path);
        path.is_file()
    };
    paths.iter().find(leads_to_file).cloned()
}

/// Everything `folder` holds with exactly this base name, and the extension `ext` in any letter case, in
/// byte order. Only names are compared, since this runs each time a photo marked or turned since the
/// scan is loaded.
fn all_named(folder: &Path, base: &OsStr, ext: &str) -> io::Result<Vec<PathBuf>> {
    // Most often there is none, so a quick look comes before reading the folder.
    if any_case(folder, base, ext)?.is_none() {
        return Ok(Vec::new());
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        let matches = name.file_stem() == Some(base)
            && (name.extension()).is_some_and(|found| found.eq_ignore_ascii_case(ext));
        if matches {
            found.push(entry.path());
        }
    }
    found.sort();
    Ok(found)
}

/// A sidecar as Cerno read it.
pub(crate) struct Sidecar {
    pub(crate) text: String,
    pub(crate) permissions: fs::Permissions,
}

/// The sidecar at `path`, or `None` when there's no file.
pub(crate) fn read(path: &Path) -> io::Result<Option<Sidecar>> {
    let Some((bytes, permissions)) = file::read(path, "the sidecar")? else {
        return Ok(None);
    };
    let text = String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "the sidecar isn't UTF-8 text"))?;
    Ok(Some(Sidecar { text, permissions }))
}

/// Whether the sidecar at `path` is still as Cerno read it (`old`), so a write never loses a
/// change another app made in the meantime. Its permissions count too, so a sidecar made
/// read-only in the meantime is left alone (D-92).
pub(crate) fn unchanged(path: &Path, old: Option<&Sidecar>) -> io::Result<bool> {
    Ok(match old {
        None => !exists(path)?,
        Some(old) => read(path)?
            .is_some_and(|now| now.text == old.text && now.permissions == old.permissions),
    })
}

/// Replaces the photo's sidecar, the `target`, with `contents`, as long as it's still as Cerno read it
/// (`old`). `false` means the sidecar changed, so nothing was written. Another app can save it between
/// the last look and the write, so the file that loses its name is looked at again (#606). Another
/// Cerno may move the photo away at any moment, so that's looked at just before the write, and again
/// after it.
fn replace(
    photo: &Photo,
    target: &Target,
    old: Option<&Sidecar>,
    contents: &[u8],
) -> io::Result<bool> {
    let path = &target.path;
    let still_wanted = || {
        refuse_gone(photo)?;
        unchanged(path, old)
    };
    let Some(old) = old else {
        let written = file::replace_unless_saved(path, None, contents, still_wanted)?;
        if written {
            take_back_if_gone(photo, target, contents)?;
        }
        return Ok(written);
    };
    // `path` is never a link, so one that has its name by now is another app's.
    let is_old = |at: &Path| Ok(!at.is_symlink() && unchanged(at, Some(old))?);
    let kept = file::replace_keeping(path, &old.permissions, contents, still_wanted, is_old)?;
    // Another Cerno that moved the photo took the sidecar too. Then nothing is written.
    let Some(kept) = kept else {
        return Ok(false);
    };
    refuse_gone(photo).map_err(|gone| match put_old_back(path, old, kept, contents) {
        Ok(()) => gone,
        Err(e) => {
            let why = format!("{gone}, and its old sidecar can't be put back: {e}");
            io::Error::new(gone.kind(), why)
        }
    })?;
    Ok(true)
}

/// Puts the `old` sidecar, `kept` since it was replaced with `contents`, back at `path`. The new one stays
/// when another app has changed it since, or made it read-only (D-92). Nothing comes back when the new
/// one has gone with the photo.
fn put_old_back(path: &Path, old: &Sidecar, kept: Kept, contents: &[u8]) -> io::Result<()> {
    let is_new = |at: &Path| {
        let now = read(at)?;
        Ok(now.is_some_and(|now| now.text.as_bytes() == contents && !now.permissions.readonly()))
    };
    kept.put_back(path, &old.permissions, old.text.as_bytes(), is_new)
}

/// Gives an error when the photo has gone, and deletes the sidecar just made at `target` with
/// `contents`. It stays while anything still has the name of one of the photo's files, such as a link to a
/// disk that isn't connected. One that another app has changed since stays, and so does one that was
/// reached through a link, since it may be another photo's.
fn take_back_if_gone(photo: &Photo, target: &Target, contents: &[u8]) -> io::Result<()> {
    refuse_gone(photo).inspect_err(|_| {
        let mut files = photo.images();
        if !target.linked
            && files.all(|file| exists(file).is_ok_and(|there| !there))
            && let Ok(Some(now)) = read(&target.path)
            && now.text.as_bytes() == contents
        {
            let _ = remove(&target.path, &now);
        }
    })
}

/// Deletes the sidecar at `path`, as long as it's still as Cerno read it (`old`). `false` means
/// it changed, so nothing was deleted. It's looked at again where no other app can save over it.
pub(crate) fn remove(path: &Path, old: &Sidecar) -> io::Result<bool> {
    remove_when(path, old, || Ok(()))
}

/// Does what `remove` does, unless `may_go` gives an error once the sidecar is out of reach of other
/// apps. Then it gets its name back.
pub(crate) fn remove_when(
    path: &Path,
    old: &Sidecar,
    may_go: impl FnOnce() -> io::Result<()>,
) -> io::Result<bool> {
    if !unchanged(path, Some(old))? {
        return Ok(false);
    }
    let is_it = |hidden: &Path| {
        may_go()?;
        // Last, since an app that still has it open can write to it while `may_go` looks elsewhere.
        unchanged(hidden, Some(old))
    };
    let removed = match file::remove_if(path, is_it) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        other => other?,
    };
    sync_folder(path);
    Ok(removed)
}

#[cfg(test)]
pub(crate) mod tests {
    use std::time::Instant;

    use super::*;
    use crate::crop::SavedCrop;
    use crate::file::tests::{save_with_the_old_time, set_mode};
    use crate::preview::tests::{camera_jpeg, solid_jpeg};
    use crate::scan_folder;
    use std::time::Duration;

    /// Another app's sidecar, with a rating and a keyword.
    pub(crate) const OTHER_APP: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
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
    pub(crate) fn folder(files: &[(&str, &str)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (name, text) in files {
            fs::write(tmp.path().join(name), text).unwrap();
        }
        tmp
    }

    /// The photo with base name `base`, as a fresh scan finds it. Rescanning stands in for a
    /// restart.
    pub(crate) fn photo(dir: &Path, base: &str) -> Photo {
        scan_folder(dir)
            .unwrap()
            .into_iter()
            .find(|p| p.base() == base && !p.is_duplicate())
            .unwrap()
    }

    /// The names of the files in `dir`, in order.
    pub(crate) fn names(dir: &Path) -> Vec<String> {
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

    /// A photo whose JPEG has this orientation, in `dir`.
    fn turnable(dir: &Path, orientation: Option<u16>) -> Photo {
        let jpeg = camera_jpeg(&solid_jpeg(60, 40, [0; 3]), orientation, None, 0);
        crate::preview::tests::photo(dir, &[("a.jpg", jpeg)])
    }

    #[test]
    fn a_turn_reads_back_after_a_restart_and_leaves_the_photo_file_alone() {
        let tmp = folder(&[]);
        let a = turnable(tmp.path(), Some(8));
        let before = fs::read(tmp.path().join("a.jpg")).unwrap();
        assert_eq!(read_orientation(&a).unwrap(), None);
        turn_photo(&a, Turn::Left).unwrap();
        assert_eq!(read_orientation(&photo(tmp.path(), "a")).unwrap(), Some(3));
        assert_eq!(fs::read(tmp.path().join("a.jpg")).unwrap(), before);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_sidecar_that_took_the_place_of_the_one_found_is_read_and_written() {
        let tmp = folder(&[("a.jpg", ""), ("a.XMP", OTHER_APP)]);
        let a = photo(tmp.path(), "a");
        fs::remove_file(tmp.path().join("a.XMP")).unwrap();
        assert_eq!(read_mark(&a).unwrap(), None);
        let theirs = OTHER_APP.replace("RATING", "-1");
        fs::write(tmp.path().join("a.xmp"), theirs).unwrap();
        assert_eq!(read_mark(&a).unwrap(), Some(Mark::Delete));
        write_mark(&a, Some(&moved("./picks"))).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
        let text = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(!text.contains("xmp:Rating"), "{text}");
    }

    fn fields(mark: Option<Mark>, orientation: Option<u16>, crop: Option<Crop>) -> Fields {
        Fields {
            mark,
            orientation,
            crop: crop.map(SavedCrop::Straight),
            border: None,
        }
    }

    #[test]
    fn a_crop_is_written_beside_a_mark_and_a_turn_and_never_into_the_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let a = turnable(tmp.path(), Some(8));
        let jpeg = fs::read(a.jpg().unwrap()).unwrap();
        let crop = Crop::new([0.1, 0.2, 0.7, 0.9]);
        write_crop(&a, crop).unwrap();
        turn_photo(&a, Turn::Right).unwrap();
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        let turned = read_orientation(&a).unwrap();
        assert!(turned.is_some());
        let all = fields(Some(Mark::Delete), turned, crop);
        assert_eq!(read_sidecar(&a).unwrap(), all, "the crop's fields stay");
        write_mark(&a, None).unwrap();
        turn_photo(&a, Turn::Left).unwrap();
        assert_eq!(read_sidecar(&a).unwrap(), fields(None, None, crop));
        write_crop(&a, None).unwrap();
        assert!(!sidecar_path(&a).unwrap().exists(), "Cerno made it (D-42)");
        assert_eq!(fs::read(a.jpg().unwrap()).unwrap(), jpeg);
    }

    #[test]
    fn four_turns_the_same_way_remove_the_field() {
        for orientation in [None, Some(1), Some(6), Some(2)] {
            for turn in [Turn::Left, Turn::Right] {
                let tmp = folder(&[]);
                let a = turnable(tmp.path(), orientation);
                for _ in 0..3 {
                    turn_photo(&a, turn).unwrap();
                    assert!(read_orientation(&a).unwrap().is_some());
                }
                turn_photo(&a, turn).unwrap();
                assert_eq!(names(tmp.path()), ["a.jpg"], "{orientation:?} {turn:?}");
            }
        }
    }

    #[test]
    fn a_turn_starts_from_the_orientation_another_app_wrote() {
        let tmp = folder(&[]);
        let a = turnable(tmp.path(), Some(1));
        let theirs = OTHER_APP.replace(
            r#"xmp:Rating="RATING""#,
            r#"xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="3""#,
        );
        fs::write(tmp.path().join("a.xmp"), theirs).unwrap();
        assert_eq!(turn_photo(&a, Turn::Right).unwrap(), Some(8));
        assert_eq!(read_orientation(&a).unwrap(), Some(8));
        assert_eq!(turn_photo(&a, Turn::Right).unwrap(), None);
        assert_eq!(read_orientation(&a).unwrap(), None);
        let left = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(left.contains("harbour"), "{left}");
    }

    #[test]
    #[ignore = "needs exiftool, and the owner's sample photos, which git doesn't hold"]
    fn exiftool_reads_the_turn_and_the_crop() {
        let samples = cerno_test_files::sample_folder();
        let tmp = folder(&[]);
        // A copy, since the samples are never written next to.
        let raf = tmp.path().join("a.raf");
        fs::copy(samples.join("2026-12-20_0001.raf"), &raf).unwrap();
        let exiftool = |tag: &str, file: &Path| {
            let output = std::process::Command::new("exiftool")
                .args(["-s3", "-n", tag])
                .arg(file)
                .output()
                .expect("exiftool is installed");
            String::from_utf8(output.stdout).unwrap().trim().to_owned()
        };
        // The sample is a portrait, which its EXIF says to turn 90° to the left.
        assert_eq!(exiftool("-Orientation", &raf), "8");
        turn_photo(&photo(tmp.path(), "a"), Turn::Right).unwrap();
        turn_photo(&photo(tmp.path(), "a"), Turn::Right).unwrap();
        let sidecar = tmp.path().join("a.xmp");
        assert_eq!(exiftool("-XMP-tiff:Orientation", &sidecar), "6");
        let crop = Crop::new([0.1, 0.25, 0.654_321, 1.0]);
        write_crop(&photo(tmp.path(), "a"), crop).unwrap();
        for (tag, value) in [
            ("-XMP-crs:HasCrop", "1"),
            ("-XMP-crs:CropLeft", "0.1"),
            ("-XMP-crs:CropTop", "0.25"),
            ("-XMP-crs:CropRight", "0.654321"),
            ("-XMP-crs:CropBottom", "1"),
            ("-XMP-crs:CropAngle", "0"),
            ("-XMP-tiff:Orientation", "6"),
        ] {
            let read = exiftool(tag, &sidecar);
            let read = read.replace("True", "1");
            assert_eq!(
                read.parse::<f64>().ok(),
                value.parse().ok(),
                "{tag}: {read}"
            );
        }
    }

    #[test]
    fn marks_and_turns_written_at_once_all_stay() {
        let tmp = folder(&[]);
        let a = turnable(tmp.path(), Some(1));
        std::thread::scope(|s| {
            s.spawn(|| (0..41).for_each(|_| _ = turn_photo(&a, Turn::Right).unwrap()));
            for i in 0..41 {
                let picks = |on: bool| on.then(|| moved("./picks"));
                let before = write_mark(&a, picks(i % 2 == 0).as_ref()).unwrap();
                assert_eq!(before, picks(i % 2 == 1));
            }
        });
        assert_eq!(read_orientation(&a).unwrap(), Some(6));
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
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
    fn a_write_gives_the_mark_that_was_there_before() {
        let tmp = folder(&[("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        assert_eq!(write_mark(&a, None).unwrap(), None);
        assert_eq!(names(tmp.path()), ["a.jpg"], "no sidecar is made");
        assert_eq!(write_mark(&a, Some(&Mark::Delete)).unwrap(), None);
        assert_eq!(
            write_mark(&a, Some(&moved("./picks"))).unwrap(),
            Some(Mark::Delete)
        );
        assert_eq!(write_mark(&a, None).unwrap(), Some(moved("./picks")));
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

    /// The bytes of the file at `path`, or `None` when there's none.
    fn bytes(path: &Path) -> Option<Vec<u8>> {
        fs::read(path).ok()
    }

    #[test]
    fn a_mark_put_back_leaves_every_byte_as_it_was() {
        let theirs = |rating: &str| Some(OTHER_APP.replace("RATING", rating));
        // The sidecar to start with, a mark Cerno wrote on it before, and the mark written in its place.
        let cases = [
            // Cerno makes the sidecar, and deletes it again.
            (None, None, Some(Mark::Delete)),
            // Cerno's own sidecar, deleted once its mark is cleared (D-42).
            (None, Some(moved("./picks")), None),
            (None, Some(Mark::Delete), Some(moved("./picks"))),
            // Another app's sidecar and its rating (D-84, D-85).
            (theirs("3"), None, Some(Mark::Delete)),
            (theirs("3"), Some(Mark::Delete), None),
            (theirs("2"), Some(moved("./picks")), None),
            // Another app's rating of -1, which Cerno takes for a delete mark.
            (theirs("-1"), None, None),
            (theirs("-1"), None, Some(moved("./picks"))),
        ];
        for (i, (start, first, then)) in cases.into_iter().enumerate() {
            let mut files = vec![("a.jpg", "")];
            files.extend(start.as_deref().map(|text| ("a.xmp", text)));
            let tmp = folder(&files);
            let path = tmp.path().join("a.xmp");
            if first.is_some() {
                write_mark(&photo(tmp.path(), "a"), first.as_ref()).unwrap();
            }
            let was = bytes(&path);
            let before = write_mark_keeping(&photo(tmp.path(), "a"), then.as_ref()).unwrap();
            assert_ne!(bytes(&path), was, "case {i}");
            put_back(&photo(tmp.path(), "a"), &before).unwrap();
            assert_eq!(bytes(&path), was, "case {i}");
        }
    }

    #[test]
    fn a_mark_that_is_there_already_leaves_every_byte_as_it_was() {
        let tmp = folder(&[("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        let path = tmp.path().join("a.xmp");
        let picks = Mark::Move("./picks".into());
        write_mark(&a, Some(&picks)).unwrap();
        // Another app's rating of -1, which a move mark takes away (D-87).
        let text = fs::read_to_string(&path).unwrap();
        let start = "<rdf:Description ";
        let rated = r#"<rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="-1" "#;
        assert!(text.contains(start), "{text}");
        let text = text.replacen(start, rated, 1);
        fs::write(&path, &text).unwrap();
        let has = read_mark(&a).unwrap();
        let before = write_mark_keeping(&a, has.as_ref()).unwrap();
        assert_eq!(before.mark(), has.as_ref());
        assert_eq!(has, Some(picks));
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
    }

    #[test]
    fn a_mark_put_back_beside_a_turn_leaves_every_byte_as_it_was() {
        let tmp = folder(&[]);
        let a = marked_and_turned(tmp.path());
        let path = tmp.path().join("a.xmp");
        let was = fs::read(&path).unwrap();
        let before = write_mark_keeping(&a, None).unwrap();
        assert_eq!(before.mark(), Some(&Mark::Delete));
        assert_eq!(read_sidecar(&a).unwrap(), fields(None, Some(6), None));
        put_back(&a, &before).unwrap();
        assert_eq!(fs::read(&path).unwrap(), was);
    }

    /// A photo with a delete mark and a turn, the kind whose sidecar `put_back` keeps the text of, in
    /// `dir`.
    fn marked_and_turned(dir: &Path) -> Photo {
        let a = turnable(dir, Some(1));
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        turn_photo(&a, Turn::Right).unwrap();
        a
    }

    #[test]
    fn a_sidecar_changed_since_keeps_the_change_and_gets_its_mark_back() {
        let tmp = folder(&[]);
        let a = marked_and_turned(tmp.path());
        let before = write_mark_keeping(&a, None).unwrap();
        turn_photo(&a, Turn::Right).unwrap();
        put_back(&a, &before).unwrap();
        assert_eq!(
            read_sidecar(&a).unwrap(),
            fields(Some(Mark::Delete), Some(3), None)
        );
    }

    #[test]
    fn a_target_xml_cant_hold_is_left_alone() {
        let tmp = folder(&[("a.jpg", "")]);
        let path = tmp.path().join("a.xmp");
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        // XML 1.0 can't hold a control character, even as a reference (#216).
        let theirs = fs::read_to_string(&path)
            .unwrap()
            .replace("./picks", "&#1;picks");
        fs::write(&path, &theirs).unwrap();
        let a = photo(tmp.path(), "a");
        assert_eq!(
            read_mark(&a).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let err = write_mark_keeping(&a, None).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert_eq!(fs::read_to_string(&path).unwrap(), theirs);
    }

    #[test]
    fn a_sidecar_put_back_keeps_the_name_another_app_gave_it() {
        let tmp = folder(&[("a.jpg", "")]);
        write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
        let path = tmp.path().join("a.XMP");
        fs::rename(tmp.path().join("a.xmp"), &path).unwrap();
        let was = fs::read(&path).unwrap();
        let before = write_mark_keeping(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
        put_back(&photo(tmp.path(), "a"), &before).unwrap();
        assert_eq!(names(tmp.path()), ["a.XMP", "a.jpg"]);
        assert_eq!(fs::read(&path).unwrap(), was);
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_sidecar_left_empty_is_put_back_through_its_link() {
        use std::os::unix::fs::symlink;
        let elsewhere = folder(&[("b.jpg", "")]);
        write_mark(&photo(elsewhere.path(), "b"), Some(&Mark::Delete)).unwrap();
        let real = elsewhere.path().join("b.xmp");
        let tmp = folder(&[("a.jpg", "")]);
        let link = tmp.path().join("a.xmp");
        symlink(&real, &link).unwrap();
        let was = fs::read(&real).unwrap();
        let before = write_mark_keeping(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), xmp::NEW_SIDECAR);
        put_back(&photo(tmp.path(), "a"), &before).unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read(&real).unwrap(), was);
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_made_read_only_since_isnt_put_back() {
        let tmp = folder(&[]);
        let a = marked_and_turned(tmp.path());
        let path = tmp.path().join("a.xmp");
        let before = write_mark_keeping(&a, None).unwrap();
        let cleared = fs::read(&path).unwrap();
        set_mode(&path, 0o444);
        let err = put_back(&a, &before).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read(&path).unwrap(), cleared);
    }

    #[test]
    fn a_duplicate_cant_be_marked_or_turned() {
        let tmp = folder(&[("x.jpg", ""), ("x.jpeg", "")]);
        let scanned = || {
            let mut photos = scan_folder(tmp.path()).unwrap().into_iter();
            photos.find(Photo::is_duplicate).unwrap()
        };
        let duplicate = scanned();
        let err = write_mark(&duplicate, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let err = turn_photo(&duplicate, Turn::Left).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(names(tmp.path()), ["x.jpeg", "x.jpg"]);
        // The sidecar with its base name belongs to the photo that paired.
        write_mark(&photo(tmp.path(), "x"), Some(&Mark::Delete)).unwrap();
        let duplicate = scanned();
        assert_eq!(read_mark(&duplicate).unwrap(), None);
        assert_eq!(sidecar_path(&duplicate), None);
    }

    #[test]
    fn a_gif_has_no_sidecar_and_cant_be_marked_or_turned() {
        let tmp = folder(&[("x.gif", ""), ("x.xmp", &OTHER_APP.replace("RATING", "-1"))]);
        let gif = scan_folder(tmp.path()).unwrap().remove(0);
        assert_eq!(read_sidecar(&gif).unwrap(), Fields::default());
        assert_eq!(sidecar_path(&gif), None);
        let err = write_mark(&gif, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let err = turn_photo(&gif, Turn::Left).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(names(tmp.path()), ["x.gif", "x.xmp"]);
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

    #[cfg(unix)]
    #[test]
    fn a_photo_whose_link_breaks_during_a_write_keeps_its_sidecar() {
        // A link to itself can't be followed at all, and the other one leads nowhere.
        for (to, other) in [("a.raf", true), ("a.raf", false), ("nowhere", false)] {
            let tmp = folder(&[("real", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
            let raf = tmp.path().join("a.raf");
            std::os::unix::fs::symlink("real", &raf).unwrap();
            if other {
                fs::write(tmp.path().join("a.jpg"), "").unwrap();
            }
            let a = photo(tmp.path(), "a");
            // Right after the new sidecar is in place, as Cerno looks for the photo again.
            let target = Target::of(&tmp.path().join("a.xmp"), "the sidecar").unwrap();
            let contents = fs::read(&target.path).unwrap();
            fs::remove_file(&raf).unwrap();
            std::os::unix::fs::symlink(to, &raf).unwrap();
            assert_eq!(take_back_if_gone(&a, &target, &contents).is_ok(), other);
            assert_eq!(fs::read(&target.path).unwrap(), contents);
        }
    }

    #[test]
    fn a_link_or_a_folder_with_the_photos_name_isnt_the_photo() {
        let tmp = folder(&[("real", "")]);
        let file = tmp.path().join("a.jpg");
        std::os::unix::fs::symlink("real", &file).unwrap();
        let a = photo(tmp.path(), "a");
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        write_mark(&a, None).unwrap();
        fs::remove_file(tmp.path().join("real")).unwrap();
        write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
    }

    #[test]
    fn a_photo_that_is_gone_gets_no_sidecar() {
        let tmp = folder(&[("a.raf", ""), ("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        // One file is still a photo.
        fs::remove_file(tmp.path().join("a.raf")).unwrap();
        write_mark(&a, None).unwrap();
        fs::remove_file(tmp.path().join("a.jpg")).unwrap();
        let err = write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
        assert_eq!(err.to_string(), "the photo isn't there any more");
        assert!(names(tmp.path()).is_empty());
    }

    #[test]
    fn a_photo_that_goes_during_a_write_gets_no_sidecar() {
        // The first time it had no sidecar. The second time that goes too, so the write starts again.
        for files in [&["a.jpg"][..], &["a.jpg", "a.xmp"]] {
            let tmp = folder(&[("a.jpg", "")]);
            if files.len() == 2 {
                write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
            }
            let result = write(&photo(tmp.path(), "a"), |old| {
                for file in files {
                    let _ = fs::remove_file(tmp.path().join(file));
                }
                xmp::with_mark(old, Some(&Mark::Delete))
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::NotFound);
            assert!(names(tmp.path()).is_empty());
        }
    }

    /// A sidecar that isn't reached through a link.
    fn own(path: &Path) -> Target {
        Target {
            path: path.to_owned(),
            linked: false,
        }
    }

    #[test]
    fn a_sidecar_written_just_after_its_photo_went_is_taken_back() {
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", "mine")]);
        let a = photo(tmp.path(), "a");
        let path = tmp.path().join("a.xmp");
        take_back_if_gone(&a, &own(&path), b"mine").unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        fs::remove_file(tmp.path().join("a.jpg")).unwrap();
        take_back_if_gone(&a, &own(&path), b"not what is there").unwrap_err();
        assert_eq!(names(tmp.path()), ["a.xmp"]);
        // Through a link it may be another photo's.
        let linked = Target {
            linked: true,
            ..own(&path)
        };
        take_back_if_gone(&a, &linked, b"mine").unwrap_err();
        assert_eq!(names(tmp.path()), ["a.xmp"]);
        take_back_if_gone(&a, &own(&path), b"mine").unwrap_err();
        assert!(names(tmp.path()).is_empty());
    }

    /// Marks the photo in `tmp` for delete, while another app moves its files away just before the new
    /// sidecar gets its name. Gives the write's error.
    fn mark_as_it_goes(tmp: &tempfile::TempDir) -> io::Error {
        let a = photo(tmp.path(), "a");
        let files: Vec<PathBuf> = a.images().map(Path::to_owned).collect();
        file::hooks::on_replace(move |_| {
            for file in &files {
                let _ = fs::remove_file(file);
            }
        });
        write_mark(&a, Some(&Mark::Delete)).unwrap_err()
    }

    /// As on a disk that can't swap two files.
    const SWAPS: [bool; 2] = [true, false];

    #[test]
    fn a_sidecar_whose_photo_goes_during_a_write_gets_its_old_text_back() {
        use std::os::unix::fs::PermissionsExt;
        // Cerno's own as well, since it can hold a crop or stars.
        let own = xmp::with_mark(None, Some(&moved("./picks"))).unwrap();
        for (old, swaps) in [OTHER_APP.replace("RATING", "2"), own.unwrap()]
            .iter()
            .flat_map(|old| SWAPS.map(|swaps| (old, swaps)))
        {
            file::hooks::ONLY_LINKS.set(!swaps);
            let tmp = folder(&[("a.raf", ""), ("a.jpg", ""), ("a.xmp", old)]);
            let path = tmp.path().join("a.xmp");
            set_mode(&path, 0o640);
            let error = mark_as_it_goes(&tmp);
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert_eq!(error.to_string(), "the photo isn't there any more");
            assert_eq!(names(tmp.path()), ["a.xmp"]);
            assert_eq!(fs::read_to_string(&path).unwrap(), *old);
            let permissions = fs::metadata(&path).unwrap().permissions();
            assert_eq!(permissions.mode() & 0o777, 0o640);
        }
    }

    #[test]
    fn a_linked_sidecar_whose_photo_goes_during_a_write_gets_its_old_text_back() {
        for swaps in SWAPS {
            file::hooks::ONLY_LINKS.set(!swaps);
            let old = OTHER_APP.replace("RATING", "2");
            let tmp = folder(&[("a.jpg", ""), ("real", &old)]);
            let link = tmp.path().join("a.xmp");
            std::os::unix::fs::symlink("real", &link).unwrap();
            mark_as_it_goes(&tmp);
            assert_eq!(names(tmp.path()), ["a.xmp", "real"]);
            assert_eq!(fs::read_to_string(&link).unwrap(), old);
            assert!(link.is_symlink());
        }
    }

    #[test]
    fn a_sidecar_made_for_a_photo_that_goes_during_the_write_is_deleted() {
        let tmp = folder(&[("a.raf", ""), ("a.jpg", "")]);
        let error = mark_as_it_goes(&tmp);
        assert_eq!(error.to_string(), "the photo isn't there any more");
        assert!(names(tmp.path()).is_empty());
    }

    #[test]
    fn a_sidecar_that_goes_with_its_photo_during_a_write_stays_gone() {
        for swaps in SWAPS {
            file::hooks::ONLY_LINKS.set(!swaps);
            let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
            let from = tmp.path().to_owned();
            file::hooks::on_replace(move |_| {
                let _ = fs::remove_file(from.join("a.jpg"));
                let _ = fs::remove_file(from.join("a.xmp"));
            });
            let error = write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap_err();
            assert_eq!(error.to_string(), "the photo isn't there any more");
            assert!(names(tmp.path()).is_empty());
        }
    }

    #[test]
    fn a_sidecar_that_holds_only_the_cleared_mark_goes_with_an_error_when_its_photo_does() {
        let tmp = folder(&[("a.jpg", "")]);
        let a = photo(tmp.path(), "a");
        write_mark(&a, Some(&Mark::Delete)).unwrap();
        let jpg = tmp.path().join("a.jpg");
        file::hooks::on_hide(move |_| fs::remove_file(&jpg).unwrap());
        let error = write_mark(&a, None).unwrap_err();
        assert_eq!(error.to_string(), "the photo isn't there any more");
        assert!(names(tmp.path()).is_empty());
    }

    /// Replaces the sidecar `a.xmp`, which holds "old", with "mine", has `then` called with its path, and
    /// puts the old one back.
    fn put_back_after(
        swaps: bool,
        then: impl FnOnce(&Path),
    ) -> (tempfile::TempDir, io::Result<()>) {
        file::hooks::on_replace(|_| {});
        file::hooks::ONLY_LINKS.set(!swaps);
        let tmp = folder(&[("a.xmp", "old")]);
        let path = tmp.path().join("a.xmp");
        let old = read(&path).unwrap().unwrap();
        let permissions = &old.permissions;
        let kept = file::replace_keeping(&path, permissions, b"mine", || Ok(true), |_| Ok(true));
        let kept = kept.unwrap().unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "mine");
        then(&path);
        let result = put_old_back(&path, &old, kept, b"mine");
        (tmp, result)
    }

    #[test]
    fn what_another_app_does_to_the_new_sidecar_is_kept_when_the_old_one_would_come_back() {
        let all = |tmp: &tempfile::TempDir| {
            let read = |name| fs::read_to_string(tmp.path().join(name)).unwrap();
            names(tmp.path()).into_iter().map(read).collect::<Vec<_>>()
        };
        for swaps in SWAPS {
            let (tmp, result) = put_back_after(swaps, |_| {});
            result.unwrap();
            assert_eq!(all(&tmp), ["old"]);
            // It saves the sidecar, makes it read-only, or takes it away.
            let (tmp, result) = put_back_after(swaps, |path| fs::write(path, "theirs").unwrap());
            result.unwrap();
            assert_eq!(all(&tmp), ["theirs"]);
            let (tmp, result) = put_back_after(swaps, |path| set_mode(path, 0o444));
            result.unwrap();
            assert_eq!(all(&tmp), ["mine"]);
            let (tmp, result) = put_back_after(swaps, |path| fs::remove_file(path).unwrap());
            result.unwrap();
            assert!(all(&tmp).is_empty());
        }
    }

    #[test]
    fn what_another_app_does_just_before_the_old_sidecar_comes_back_is_kept() {
        // Once the new sidecar was looked at for the last time.
        let at = |swaps, act: fn(&Path)| put_back_after(swaps, |_| file::hooks::on_replace(act));
        for swaps in SWAPS {
            let (tmp, result) = at(swaps, |path| fs::write(path, "theirs").unwrap());
            result.unwrap();
            assert_eq!(names(tmp.path()), ["a.xmp"]);
            let text = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
            assert_eq!(text, "theirs");
            let (tmp, result) = at(swaps, |path| fs::remove_file(path).unwrap());
            result.unwrap();
            assert!(names(tmp.path()).is_empty());
        }
        // Something that can't be read has its name, so the old one is kept beside it.
        let (tmp, result) = at(true, |path| {
            fs::remove_file(path).unwrap();
            fs::create_dir(path).unwrap();
        });
        let error = result.unwrap_err().to_string();
        assert!(error.contains("the other version is now "), "{error}");
        let there = names(tmp.path());
        assert_eq!(there.len(), 2);
        assert_eq!(fs::read_to_string(tmp.path().join("a.xmp")).unwrap(), "old");
    }

    /// Marks the photo in `tmp` for a move, while another app does `act` to its sidecar just before
    /// Cerno's new one gets its name.
    fn mark_while_another_app(
        tmp: &tempfile::TempDir,
        act: impl FnOnce(&Path) + 'static,
    ) -> io::Result<Option<Mark>> {
        let mut act = Some(act);
        let path = tmp.path().join("a.xmp");
        file::hooks::on_replace(move |_| {
            // Only once, since Cerno tries again with what it then finds.
            if let Some(act) = act.take() {
                act(&path);
            }
        });
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks")))
    }

    #[test]
    fn a_sidecar_saved_as_cerno_is_about_to_write_is_kept() {
        // The same size, and one app saves in place and keeps the time.
        let theirs = OTHER_APP.replace("RATING", "4");
        let saves: [fn(&Path, &str); 2] = [save_with_the_old_time, |path, text| {
            let new = path.with_extension("new");
            fs::write(&new, text).unwrap();
            fs::rename(&new, path).unwrap();
        }];
        for (save, swaps) in saves
            .iter()
            .flat_map(|&save| SWAPS.map(|swaps| (save, swaps)))
        {
            file::hooks::ONLY_LINKS.set(!swaps);
            let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
            let text = theirs.clone();
            mark_while_another_app(&tmp, move |path| save(path, &text)).unwrap();
            let now = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
            assert!(now.contains(r#"xmp:Rating="4""#), "{now}");
            assert_eq!(
                read_mark(&photo(tmp.path(), "a")).unwrap(),
                Some(moved("./picks"))
            );
            assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        }
    }

    #[test]
    fn a_sidecar_made_as_cerno_is_about_to_make_one_is_kept() {
        for (only_links, no_safe_rename) in [(false, false), (true, false), (false, true)] {
            file::hooks::ONLY_LINKS.set(only_links);
            file::hooks::NO_SAFE_RENAME.set(no_safe_rename);
            let tmp = folder(&[("a.jpg", "")]);
            let theirs = OTHER_APP.replace("RATING", "4");
            mark_while_another_app(&tmp, move |path| fs::write(path, theirs).unwrap()).unwrap();
            let now = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
            assert!(now.contains("harbour"), "{now}");
            assert_eq!(
                read_mark(&photo(tmp.path(), "a")).unwrap(),
                Some(moved("./picks"))
            );
            assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        }
    }

    #[test]
    fn a_sidecar_saved_while_the_old_one_is_aside_is_kept() {
        file::hooks::ONLY_LINKS.set(true);
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
        let mut theirs = Some(OTHER_APP.replace("RATING", "4"));
        file::hooks::on_hide(move |path| {
            if let Some(theirs) = theirs.take() {
                fs::write(path, theirs).unwrap();
            }
        });
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        let now = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(now.contains(r#"xmp:Rating="4""#), "{now}");
        assert_eq!(
            read_mark(&photo(tmp.path(), "a")).unwrap(),
            Some(moved("./picks"))
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_sidecar_read_while_a_write_has_it_aside_waits_for_it() {
        // With links the name is free for a moment. On a disk that D-210 describes, an empty file has it.
        for claims in [false, true] {
            file::hooks::ONLY_LINKS.set(!claims);
            file::hooks::NO_SAFE_RENAME.set(claims);
            let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
            let a = photo(tmp.path(), "a");
            let (tell, told) = std::sync::mpsc::channel();
            let reader = a.clone();
            let read_meanwhile = move |_: &Path| {
                let (reader, tell) = (reader.clone(), tell.clone());
                let (done, read) = std::sync::mpsc::channel();
                std::thread::spawn(move || {
                    let _ = tell.send(read_mark(&reader).unwrap());
                    let _ = done.send(());
                });
                // A read that doesn't wait ends at once, and finds no sidecar.
                let _ = read.recv_timeout(Duration::from_millis(200));
            };
            if claims {
                file::hooks::on_claim(read_meanwhile);
            } else {
                file::hooks::on_hide(read_meanwhile);
            }
            write_mark(&a, Some(&moved("./picks"))).unwrap();
            let read = told.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(read, Some(moved("./picks")));
        }
    }

    #[test]
    fn a_sidecar_saved_through_an_open_file_while_the_new_one_is_placed_is_kept() {
        file::hooks::ONLY_LINKS.set(true);
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
        let mut open = Some(
            fs::File::options()
                .write(true)
                .open(tmp.path().join("a.xmp"))
                .unwrap(),
        );
        file::hooks::on_copy(move |_| {
            if let Some(mut open) = open.take() {
                open.set_len(0).unwrap();
                let theirs = OTHER_APP.replace("RATING", "5");
                io::Write::write_all(&mut open, theirs.as_bytes()).unwrap();
            }
        });
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        let now = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(
            now.contains("picks") && now.contains(r#"Rating="5""#),
            "{now}"
        );
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_link_made_as_cerno_is_about_to_make_a_sidecar_stays_a_link() {
        for swaps in SWAPS {
            file::hooks::ONLY_LINKS.set(!swaps);
            let tmp = folder(&[("a.jpg", ""), ("real", &OTHER_APP.replace("RATING", "4"))]);
            let real = tmp.path().join("real");
            let to = real.clone();
            mark_while_another_app(&tmp, move |path| {
                std::os::unix::fs::symlink(to, path).unwrap();
            })
            .unwrap();
            assert!(tmp.path().join("a.xmp").is_symlink());
            let now = fs::read_to_string(&real).unwrap();
            assert!(now.contains("picks") && now.contains("harbour"), "{now}");
        }
    }

    #[test]
    fn a_sidecar_swapped_for_a_link_as_cerno_is_about_to_write_stays_a_link() {
        let old = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &old), ("real", &old)]);
        let real = tmp.path().join("real");
        let to = real.clone();
        mark_while_another_app(&tmp, move |path| {
            fs::remove_file(path).unwrap();
            std::os::unix::fs::symlink(to, path).unwrap();
        })
        .unwrap();
        assert!(tmp.path().join("a.xmp").is_symlink());
        assert!(fs::read_to_string(&real).unwrap().contains("picks"));
    }

    #[test]
    fn a_sidecar_made_read_only_as_cerno_is_about_to_write_is_left_alone() {
        for swaps in SWAPS {
            file::hooks::ONLY_LINKS.set(!swaps);
            let old = OTHER_APP.replace("RATING", "2");
            let tmp = folder(&[("a.jpg", ""), ("a.xmp", &old)]);
            let error = mark_while_another_app(&tmp, |path| set_mode(path, 0o444)).unwrap_err();
            assert_eq!(error.to_string(), "the sidecar is read-only");
            assert_eq!(fs::read_to_string(tmp.path().join("a.xmp")).unwrap(), old);
            assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
        }
    }

    #[test]
    fn a_sidecar_edited_while_the_new_one_is_looked_at_is_kept() {
        let tmp = folder(&[("a.xmp", "mine")]);
        let path = tmp.path().join("a.xmp");
        let old = read(&path).unwrap().unwrap();
        // An app that has had it open since before the delete.
        let open = fs::File::options().write(true).open(&path).unwrap();
        let look = || io::Write::write_all(&mut &open, b"ours");
        assert!(!remove_when(&path, &old, look).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "ours");
    }

    #[test]
    fn a_sidecar_saved_during_its_delete_is_kept() {
        let tmp = folder(&[("a.xmp", "old")]);
        let path = tmp.path().join("a.xmp");
        let old = read(&path).unwrap().unwrap();
        // Another app saves it after the first look. The second one is at a file nobody else can reach.
        let kept = file::remove_if(&path, |hidden| {
            fs::write(hidden, "saved just before the rename").unwrap();
            unchanged(hidden, Some(&old))
        });
        assert!(!kept.unwrap());
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(text, "saved just before the rename");
        // One saved under the old name while this one is away stays as well, and nothing is lost.
        let error = file::remove_if(&path, |_| {
            fs::write(&path, "newer").unwrap();
            Ok(false)
        });
        let error = error.unwrap_err().to_string();
        assert!(error.contains("it's now "), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "newer");
        assert_eq!(names(tmp.path()).len(), 2);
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

    #[test]
    fn a_huge_sidecar_is_an_error() {
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", "")]);
        // All holes, so it takes no space on the disk.
        let file = fs::File::create(tmp.path().join("a.xmp")).unwrap();
        file.set_len((64 << 20) + 1).unwrap();
        let err = read_orientation(&photo(tmp.path(), "a")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("too big"), "{err}");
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
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let a = photo(tmp.path(), "a");
        // A folder Cerno can't write to stops the temp file. Root can write anyway.
        set_mode(tmp.path(), 0o555);
        let result = write_mark(&a, Some(&Mark::Delete));
        set_mode(tmp.path(), 0o755);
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
        let a = photo(tmp.path(), "a");
        assert!(replace(&a, &own(&tmp.path().join("a.xmp")), Some(&old), b"new").is_err());
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_sidecar_that_changed_since_it_was_read_is_left_alone() {
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        let mut old = read(&path).unwrap().unwrap();
        old.text = OTHER_APP.replace("RATING", "4");
        assert!(!replace(&photo(tmp.path(), "a"), &own(&path), Some(&old), b"new").unwrap());
        assert!(!remove(&path, &old).unwrap());
        // A sidecar that appeared since Cerno found none.
        assert!(!replace(&photo(tmp.path(), "a"), &own(&path), None, b"new").unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_sidecar_made_read_only_since_it_was_read_is_left_alone() {
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        let old = read(&path).unwrap().unwrap();
        set_mode(&path, 0o444);
        assert!(!replace(&photo(tmp.path(), "a"), &own(&path), Some(&old), b"new").unwrap());
        assert!(!remove(&path, &old).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), original);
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

    // macOS disks usually ignore letter case, so these names would be one file there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sidecar_made_after_the_scan_is_the_one_a_scan_would_find() {
        let tmp = folder(&[("a.jpg", ""), ("b.jpg", "")]);
        let a = photo(tmp.path(), "a");
        let turned = |o| xmp::with_orientation(None, Some(o)).unwrap().unwrap();
        // A folder with the name isn't a sidecar, and nor is another photo's file.
        fs::create_dir(tmp.path().join("a.XMP")).unwrap();
        fs::write(tmp.path().join("b.xmp"), turned(8)).unwrap();
        fs::write(tmp.path().join("a.b.xmp"), turned(8)).unwrap();
        assert_eq!(read_orientation(&a).unwrap(), None);
        for (name, o) in [("a.xmp", 3), ("a.Xmp", 6)] {
            fs::write(tmp.path().join(name), turned(o)).unwrap();
            let scanned = photo(tmp.path(), "a");
            assert_eq!(on_disk(&a).unwrap().as_deref(), scanned.sidecar());
            assert_eq!(read_orientation(&a).unwrap(), Some(o), "{name}");
        }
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
        let original = OTHER_APP.replace("RATING", "2");
        let tmp = folder(&[("a.jpg", ""), ("a.xmp", &original)]);
        let path = tmp.path().join("a.xmp");
        set_mode(&path, 0o444);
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
        assert!(link.is_symlink());
        assert_eq!(
            read_mark(&photo(elsewhere.path(), "b")).unwrap(),
            Some(moved("./picks"))
        );

        // Cerno made the file, but clearing it through the link empties it instead.
        write_mark(&photo(tmp.path(), "a"), None).unwrap();
        assert!(link.is_symlink());
        assert_eq!(fs::read_to_string(&real).unwrap(), xmp::NEW_SIDECAR);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
    }

    #[test]
    fn a_sidecar_that_links_to_nothing_cant_be_read() {
        use std::os::unix::fs::symlink;
        // Before the scan and after it, with the extension in either letter case.
        for (name, scanned) in [("a.xmp", true), ("a.xmp", false), ("a.XMP", true)] {
            let tmp = folder(&[("a.jpg", ""), ("b.jpg", "")]);
            let (link, real) = (tmp.path().join(name), tmp.path().join("real"));
            let text = OTHER_APP.replace("RATING", "-1");
            fs::write(&real, &text).unwrap();
            symlink("real", &link).unwrap();
            let before = photo(tmp.path(), "a");
            assert_eq!(read_mark(&before).unwrap(), Some(Mark::Delete));
            fs::rename(&real, tmp.path().join("elsewhere")).unwrap();
            let a = if scanned {
                photo(tmp.path(), "a")
            } else {
                before
            };
            let err = read_sidecar(&a).unwrap_err();
            assert_eq!(
                err.to_string(),
                "the sidecar is a link to a file that isn't there"
            );
            // The link is never replaced, and no other sidecar is made beside it.
            let err = write_mark(&a, Some(&Mark::Delete)).unwrap_err();
            assert!(err.to_string().contains("a link to a file"), "{err}");
            assert!(link.is_symlink());
            assert_eq!(names(tmp.path()).len(), 4);
            // A photo with none at all has nothing to read.
            assert_eq!(
                read_sidecar(&photo(tmp.path(), "b")).unwrap(),
                Fields::default()
            );
            // It reads again once the file is back.
            fs::rename(tmp.path().join("elsewhere"), &real).unwrap();
            assert_eq!(read_mark(&a).unwrap(), Some(Mark::Delete));
            // A link that leads to itself can't be followed at all.
            fs::remove_file(&link).unwrap();
            symlink(name, &link).unwrap();
            assert!(read_sidecar(&a).is_err());
        }
    }

    #[test]
    fn a_sidecar_that_came_beside_a_link_to_nothing_is_read_and_written() {
        let tmp = folder(&[("a.jpg", ""), ("real", &OTHER_APP.replace("RATING", "2"))]);
        let link = tmp.path().join("a.XMP");
        std::os::unix::fs::symlink("real", &link).unwrap();
        let a = photo(tmp.path(), "a");
        assert_eq!(a.sidecar(), Some(link.as_path()));
        fs::remove_file(tmp.path().join("real")).unwrap();
        let path = tmp.path().join("a.xmp");
        if path.is_symlink() {
            // The disk ignores letter case, so there can't be two.
            return;
        }
        fs::write(&path, OTHER_APP.replace("RATING", "-1")).unwrap();
        assert_eq!(read_mark(&a).unwrap(), Some(Mark::Delete));
        write_mark(&a, Some(&moved("./picks"))).unwrap();
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
        assert!(link.is_symlink());
    }

    #[test]
    fn a_folder_that_took_the_sidecars_place_refuses_the_write() {
        let tmp = folder(&[("a.jpg", ""), ("a.XMP", &OTHER_APP.replace("RATING", "2"))]);
        let a = photo(tmp.path(), "a");
        let path = tmp.path().join("a.XMP");
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();
        write_mark(&a, Some(&Mark::Delete)).unwrap_err();
        let names = fs::read_dir(tmp.path()).unwrap().count();
        assert_eq!(names, 2, "a second sidecar was made beside the folder");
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

    /// Whether the tests run as root, which can write to any folder. A new file belongs to the
    /// user who made it, so its owner gives the user on both Linux and macOS.
    #[cfg(unix)]
    pub(crate) fn is_root() -> bool {
        use std::os::unix::fs::MetadataExt;
        let file = tempfile::tempfile().unwrap();
        file.metadata().unwrap().uid() == 0
    }

    #[test]
    fn a_sidecar_another_app_makes_after_cerno_deleted_its_own_keeps_its_fields() {
        let tmp = folder(&[("a.jpg", "")]);
        write_mark(&photo(tmp.path(), "a"), Some(&moved("./picks"))).unwrap();
        // Clearing the mark deletes the sidecar Cerno made (D-42). Then another app makes one.
        let before = write_mark_keeping(&photo(tmp.path(), "a"), None).unwrap();
        assert_eq!(names(tmp.path()), ["a.jpg"]);
        fs::write(tmp.path().join("a.xmp"), OTHER_APP.replace("RATING", "3")).unwrap();

        let a = photo(tmp.path(), "a");
        put_back(&a, &before).unwrap();
        assert_eq!(read_mark(&a).unwrap(), Some(moved("./picks")));
        let text = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
        assert!(
            text.contains("harbour") && text.contains(r#"xmp:Rating="3""#),
            "{text}"
        );
    }

    /// The write that waits holds a lock, which the other write mustn't want (#587).
    #[cfg(unix)]
    #[test]
    fn a_write_through_a_link_waits_for_one_to_the_same_sidecar() {
        let tmp = crate::watch::tests::shoot(&["shoot/a.jpg", "other/a.jpg", "other/a.xmp"]);
        let (shoot, other) = (tmp.path().join("shoot"), tmp.path().join("other"));
        fs::write(other.join("a.xmp"), OTHER_APP.replace("RATING", "3")).unwrap();
        std::os::unix::fs::symlink(other.join("a.xmp"), shoot.join("a.xmp")).unwrap();
        let (linked, own) = (photo(&shoot, "a"), photo(&other, "a"));
        let writing = lock(&own);
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(write_mark(&linked, Some(&Mark::Delete)).map(drop)));
        assert!(done.recv_timeout(Duration::from_millis(200)).is_err());
        drop(writing);
        let written = done.recv_timeout(Duration::from_secs(20));
        written.expect("it was never written").unwrap();
    }

    // macOS disks usually ignore letter case, so the two names would be one file there.
    #[cfg(target_os = "linux")]
    #[test]
    fn undo_leaves_a_link_by_another_spelling_alone() {
        let tmp = crate::watch::tests::shoot(&["shoot/a.jpg", "shoot/a.xmp", "away/a.xmp"]);
        let (shoot, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        fs::write(shoot.join("a.xmp"), OTHER_APP.replace("RATING", "3")).unwrap();
        let a = photo(&shoot, "a");
        // One that came since the scan, before the other in byte order.
        std::os::unix::fs::symlink(away.join("a.xmp"), shoot.join("a.XMP")).unwrap();
        let before = write_mark_keeping(&a, Some(&Mark::Delete)).unwrap();
        let nas = crate::test_drives::Drive::at(&away);
        nas.stop();
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(put_back(&a, &before)));
        let undone = done.recv_timeout(Duration::from_secs(20));
        undone.expect("it waits for the drive").unwrap();
    }

    #[test]
    fn a_write_that_waits_for_a_linked_drive_holds_up_no_write_elsewhere() {
        let tmp = crate::watch::tests::shoot(&["shoot/a.jpg", "shoot/b.jpg", "away/a.xmp"]);
        let (shoot, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        fs::write(away.join("a.xmp"), OTHER_APP.replace("RATING", "3")).unwrap();
        std::os::unix::fs::symlink(away.join("a.xmp"), shoot.join("a.xmp")).unwrap();
        // Scanned before the drive stops, since a scan follows links.
        let (a, b) = (photo(&shoot, "a"), photo(&shoot, "b"));
        let nas = crate::test_drives::Drive::at(&away);
        nas.stop();
        let waits = std::thread::spawn(move || write_mark(&a, Some(&Mark::Delete)).map(drop));
        let began = Instant::now();
        while nas.waiting() == 0 {
            assert!(began.elapsed() < Duration::from_secs(20), "nothing waits");
            std::thread::sleep(Duration::from_millis(1));
        }
        let (send, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || send.send(write_mark(&b, Some(&Mark::Delete)).map(drop)));
        let written = done.recv_timeout(Duration::from_secs(20));
        written.expect("b was never written").unwrap();
        nas.start();
        waits.join().unwrap().unwrap();
    }
}
