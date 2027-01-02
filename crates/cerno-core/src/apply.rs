//! Carries out a photo's mark (D-03). Nothing else in Cerno moves or deletes a photo.
//!
//! A photo's RAF, JPEG and sidecar go together. When one of them can't, those that went come back,
//! and the photo keeps its mark. No file ever takes the place of another. Each photo's files are
//! checked against what the plan showed just before they go, since another app, or another Cerno, may
//! have changed them since.

use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;

#[cfg(test)]
use crate::file::hooks;
use crate::file::{
    self, Before, Copied, Held, Id, Renamed, Seen, TempFile, Went, copy_beside, exists, folder_of,
    remove_when, rename_new, rename_only,
};
use crate::links::PATIENCE;
use crate::mounts::missing_disk;
use crate::pairing::{JPEGS, Photo, pairs_first};
use crate::settings::folder_problem;
use crate::sidecar::{self, Sidecar};
use crate::trash::{Trash, Trashed};
use crate::xmp::{self, Mark};

/// Puts the photo's files and its sidecar in the trash, for its delete mark. The sidecar goes as it is,
/// so a photo that is restored has its mark again.
///
/// After an error, the files are where they were, unless its text says otherwise.
pub fn trash_photo(photo: &Photo, trash: &Trash) -> io::Result<()> {
    let _writing = sidecar::lock(photo);
    trash_with(photo, |path| trash.put(path))
}

/// Does what `trash_photo` does, for a caller that holds the sidecar lock. `put` puts one file in the
/// trash. Another Cerno doesn't share the lock.
fn trash_with(photo: &Photo, mut put: impl FnMut(&Path) -> io::Result<Trashed>) -> io::Result<()> {
    let (sidecar_path, _) = check(photo, &Mark::Delete)?;
    // The sidecar goes last, so a crash partway leaves the mark with what is still there.
    let files = || photo.images().chain([sidecar_path.as_path()]);
    for path in files() {
        refuse_locked(path, &fs::symlink_metadata(path)?)?;
    }
    // Before the first one goes.
    let images = (photo.images())
        .map(|path| match Seen::at(path) {
            Ok(Seen::Other) => Err(about(path, not_a_file())),
            seen => seen.map_err(|e| about(path, e)),
        })
        .collect::<io::Result<Vec<Seen>>>()?;
    let link = match fs::read_link(&sidecar_path) {
        Ok(to) => {
            let file = fs::canonicalize(&sidecar_path).map_err(|e| about(&sidecar_path, e))?;
            Some(Link { to, file })
        }
        Err(_) => None,
    };
    let mut gone: Vec<Trashed> = Vec::new();
    // As they reached the trash, since a copy's time may not be as exact there.
    let mut arrived = Vec::new();
    for (n, path) in files().enumerate() {
        // The sidecar has none. Its mark is what counts.
        let before = images.get(n);
        // Another app may have changed the mark or a file while the last one was copied to the trash.
        let same = match before {
            None if link.is_some() => refuse_other_linked_mark(path).map_err(|e| about(path, e)),
            None => refuse_other_mark(path, &Mark::Delete).map_err(|e| about(path, e)),
            Some(before) => match Seen::at(path) {
                Ok(now) if now == *before => Ok(()),
                Ok(_) => Err(trashed_changed(path)),
                Err(e) => Err(about(path, e)),
            },
        };
        let trashed = match same.and_then(|()| put(path).map_err(|e| about(path, e))) {
            Ok(trashed) => trashed,
            Err(e) => return Err(put_back(&gone, e)),
        };
        // None when Cerno can't look at it there.
        let now = trashed.at().and_then(|at| Seen::at(at).ok());
        // Or while this one was on its way. One that was copied is known exactly.
        let same = match (before, trashed.copied(), &now) {
            (Some(before), Some(copied), _) => *before == Seen::File(copied),
            (Some(before), None, Some(now)) => before.went_to(now),
            _ => true,
        };
        gone.push(trashed);
        arrived.push(now);
        if !same {
            return Err(put_back(&gone, trashed_changed(path)));
        }
    }
    // Another app may have replaced the sidecar after the check, until it went.
    if let Some(at) = gone.last().and_then(Trashed::at)
        && let Err(e) = refuse_other_sidecar(at, link.as_ref())
    {
        return Err(put_back(&gone, about(&sidecar_path, e)));
    }
    // One that still has a file open can change it in the trash. A file that can't be looked at there has
    // been emptied from it, or macOS doesn't let Cerno in.
    let changed = (gone.iter().zip(&arrived)).find(|(trashed, arrived)| {
        let now = trashed.at().and_then(|at| Seen::at(at).ok());
        now.is_some() && now != **arrived
    });
    if let Some((trashed, _)) = changed {
        return Err(put_back(&gone, trashed_changed(trashed.from())));
    }
    // An app may have saved one again under its old name, and that one needs the others.
    if let Some(path) = files().find(|path| exists(path).unwrap_or(false)) {
        return Err(put_back(&gone, trashed_changed(path)));
    }
    Ok(())
}

fn trashed_changed(path: &Path) -> io::Error {
    about(
        path,
        io::Error::other("it changed while Cerno trashed the photo"),
    )
}

/// A sidecar that is a link.
struct Link {
    /// What the link says, which may lead nowhere from another folder.
    to: PathBuf,
    /// The file it led to from the photo's own folder.
    file: PathBuf,
}

/// An error when the sidecar at `at`, in the trash, isn't the one that was checked just before: one with a
/// delete mark, or a `link` to a file that still has one.
fn refuse_other_sidecar(at: &Path, link: Option<&Link>) -> io::Result<()> {
    // The mark was right just before, so not being let in is no reason to bring the photo back.
    let kept_out =
        |e: &io::Error| cfg!(target_os = "macos") && e.kind() == io::ErrorKind::PermissionDenied;
    let is_link = match fs::symlink_metadata(at) {
        Ok(meta) => meta.is_symlink(),
        // The user has emptied the trash.
        Err(e) if e.kind() == io::ErrorKind::NotFound || kept_out(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    if is_link || link.is_some() {
        let same = |link: &&Link| is_link && fs::read_link(at).is_ok_and(|to| to == link.to);
        let link = link.filter(same).ok_or_else(mark_changed)?;
        return refuse_other_linked_mark(&link.file);
    }
    match refuse_other_mark(at, &Mark::Delete) {
        Err(e) if kept_out(&e) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::NotFound && !exists(at).unwrap_or(true) => Ok(()),
        other => other,
    }
}

/// Looks for the delete mark again in the sidecar that a link at `path` leads to, once files are on
/// their way to the trash. Its drive may have stopped answering by then. The files have to come back
/// before whoever waits for the trash gives up on them, so this doesn't wait for as long as the drive
/// takes.
fn refuse_other_linked_mark(path: &Path) -> io::Result<()> {
    let (send, read) = mpsc::channel();
    let path = path.to_owned();
    thread::Builder::new()
        .name("sidecar".into())
        .spawn(move || send.send(refuse_other_mark(&path, &Mark::Delete)))?;
    read.recv_timeout(PATIENCE).unwrap_or_else(|_| {
        let why = "its drive doesn't answer";
        Err(io::Error::new(io::ErrorKind::TimedOut, why))
    })
}

/// An error when the sidecar at `path` no longer holds `mark`.
fn refuse_other_mark(path: &Path, mark: &Mark) -> io::Result<()> {
    match sidecar::read(path)? {
        Some(now) if xmp::mark(&now.text)?.as_ref() == Some(mark) => Ok(()),
        Some(_) => Err(mark_changed()),
        None => Err(io::Error::new(io::ErrorKind::NotFound, mark_changed())),
    }
}

/// Takes files back out of the trash after `error`, the last one first. Gives the error, with the files
/// that couldn't go back.
fn put_back(gone: &[Trashed], error: io::Error) -> io::Error {
    let stuck: Vec<String> = (gone.iter().rev())
        .filter_map(|trashed| {
            let e = trashed.put_back().err()?;
            Some(format!("{} is in the trash: {e}", name(trashed.from())))
        })
        .collect();
    with_stuck(error, &stuck)
}

/// Moves the photo's files to `to`, the folder its move mark holds, and takes the mark out of its
/// sidecar. A crop, a turn and what other apps wrote stay in it.
///
/// A folder that starts with `./` is inside the photo's own folder, and is made when it isn't there.
/// So is the last part of a full path, or of one from `home`, the user's home folder. Its other parts
/// have to be there, so that nothing is moved to the place of a disk that isn't connected.
///
/// Gives what couldn't be deleted from the old folder, and why. The photo is whole in the new one then.
/// After an error, the files are where they were, unless its text says otherwise.
pub fn move_photo(photo: &Photo, to: &str, home: Option<&Path>) -> io::Result<Option<String>> {
    let _writing = sidecar::lock(photo);
    move_locked(photo, to, home)
}

/// Does what `move_photo` does, for a caller that holds the sidecar lock. Another Cerno doesn't share
/// the lock, so this can't count on it to keep the files as they are.
fn move_locked(photo: &Photo, to: &str, home: Option<&Path>) -> io::Result<Option<String>> {
    let mark = Mark::Move(to.to_owned());
    let (sidecar_path, sidecar) = check(photo, &mark)?;
    // A link may hold a path that starts at its own folder, so it would lead nowhere from another.
    for path in photo.images().chain([sidecar_path.as_path()]) {
        let meta = fs::symlink_metadata(path)?;
        if meta.is_symlink() {
            let why = "it's a link to another file, and Cerno doesn't move links";
            return Err(about(path, io::Error::new(io::ErrorKind::Unsupported, why)));
        }
        refuse_locked(path, &meta)?;
    }
    if sidecar.permissions.readonly() {
        let why = io::Error::new(io::ErrorKind::PermissionDenied, "it's read-only");
        return Err(about(&sidecar_path, why));
    }
    let from = folder_of(&sidecar_path);
    let folder = target_folder(to, from, home)?;
    if let Some(disk) = missing_disk(&folder, from) {
        return Err(missing_folder(&disk, "connected"));
    }
    let made = make_folder(&folder, to.starts_with("./"))?;
    move_into(photo, &folder, &mark, (&sidecar_path, &sidecar)).inspect_err(|_| remove_made(&made))
}

fn refuse_locked(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    if is_locked(meta) {
        let why = io::Error::new(io::ErrorKind::PermissionDenied, "it's locked");
        return Err(about(path, why));
    }
    Ok(())
}

/// Whether the file is locked in the Finder, so that it can be copied but not deleted.
#[cfg(target_os = "macos")]
fn is_locked(meta: &fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    // `UF_IMMUTABLE` and `SF_IMMUTABLE`, set by the user and by the system.
    meta.st_flags() & 0x0002_0002 != 0
}

#[cfg(not(target_os = "macos"))]
fn is_locked(_meta: &fs::Metadata) -> bool {
    false
}

/// Moves the photo to `folder`, which is there. Gives what couldn't be deleted from the old one.
fn move_into(
    photo: &Photo,
    folder: &Path,
    mark: &Mark,
    sidecar: (&Path, &Sidecar),
) -> io::Result<Option<String>> {
    if fs::canonicalize(folder)? == fs::canonicalize(folder_of(sidecar.0))? {
        // It's there already.
        sidecar::write_locked(photo, |old| {
            if old.map_or(Ok(None), xmp::mark)?.as_ref() != Some(mark) {
                return Err(mark_changed());
            }
            xmp::with_mark(old, None)
        })?;
        return Ok(None);
    }
    refuse_company(photo, folder, &[])?;
    let text = xmp::with_mark(Some(&sidecar.1.text), None)?;
    let going = Going {
        photo,
        folder,
        sidecar,
        text: text.as_deref(),
    };
    let disk = |folder: &Path| fs::metadata(folder).map(|meta| meta.dev());
    if disk(folder)? == disk(folder_of(sidecar.0))? {
        match going.rename() {
            // One disk that is connected in two places can still refuse it.
            Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {}
            other => return other,
        }
    }
    going.copy()
}

/// An error when `folder` has a file with the photo's base name, besides the photo's `own` ones there. It
/// would pair up with this photo, or give it its sidecar.
fn refuse_company(photo: &Photo, folder: &Path, own: &[PathBuf]) -> io::Result<()> {
    let id = |path: &Path| fs::symlink_metadata(path).map(|meta| Id::of_meta(&meta));
    for ext in ["raf", "xmp"].into_iter().chain(JPEGS) {
        for path in sidecar::spellings(folder, photo.base(), ext) {
            if own.contains(&path) || !exists(&path)? {
                continue;
            }
            // A disk that ignores letter case has the photo's own files under every spelling.
            let found = id(&path)?;
            if !own.iter().any(|own| id(own).is_ok_and(|own| own == found)) {
                let why = format!("{} already has {}", folder.display(), name(&path));
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, why));
            }
        }
    }
    Ok(())
}

/// Gives the photo's sidecar when its files and its mark are still as the plan has them.
fn check(photo: &Photo, mark: &Mark) -> io::Result<(PathBuf, Sidecar)> {
    sidecar::refuse_unmarkable(photo)?;
    for file in photo.images() {
        let meta = fs::symlink_metadata(file).map_err(|e| about(file, e))?;
        if !meta.is_file() && !meta.is_symlink() {
            return Err(about(file, not_a_file()));
        }
    }
    // A file that a new scan would pair instead, or as well, would be left behind. One that sorts after
    // the photo's own is a photo by itself (D-72).
    let folder = folder_of(photo.images().next().expect("a photo has a file"));
    for (own, extensions) in [(photo.raf(), &["raf"][..]), (photo.jpg(), &JPEGS)] {
        for ext in extensions {
            if let Some(found) = sidecar::file_named(folder, photo.base(), ext)?
                && own.is_none_or(|own| pairs_first(&found, own).is_lt())
            {
                let why = format!("{} has come since the plan was made", name(&found));
                return Err(io::Error::other(why));
            }
        }
    }
    let found = sidecar::find(photo)?;
    // One that a new scan would take in place of the one found.
    if let (Some(new), Some((path, _))) = (sidecar::on_disk(photo)?, &found)
        && new.file_name() != path.file_name()
    {
        let why = format!("{} has come since the plan was made", name(&new));
        return Err(io::Error::other(why));
    }
    match found {
        Some(found) if xmp::mark(&found.1.text)?.as_ref() == Some(mark) => Ok(found),
        _ => Err(mark_changed()),
    }
}

fn changed(path: &Path) -> io::Error {
    let why = "it changed while Cerno copied the photo";
    about(path, io::Error::other(why))
}

fn not_a_file() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "it isn't a file any more")
}

fn mark_changed() -> io::Error {
    io::Error::other("its mark has changed")
}

/// The folder a mark's `to` stands for, for a photo in the folder `from`.
pub fn target_folder(to: &str, from: &Path, home: Option<&Path>) -> io::Result<PathBuf> {
    if folder_problem(to).is_some() {
        let why = format!("photos can't be moved to the folder \"{to}\"");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    // A second `/` would make what's joined a full path of its own.
    let inside = |folder: &Path, rest: &str| folder.join(rest.trim_start_matches('/'));
    let folder = if let Some(rest) = to.strip_prefix("./") {
        inside(from, rest)
    } else if let Some(rest) = to.strip_prefix("~/") {
        let home = home.ok_or_else(|| io::Error::other("there is no home folder"))?;
        inside(home, rest)
    } else {
        PathBuf::from(to)
    };
    // Without the `.` parts, which can't be made as folders.
    Ok(folder.components().collect())
}

pub(crate) fn missing_folder(folder: &Path, why: &str) -> io::Error {
    let why = format!("{} isn't {why}", folder.display());
    io::Error::new(io::ErrorKind::NotFound, why)
}

/// Makes `folder` when it isn't there, and with `parents`, the folders it's in. Gives the ones it made,
/// each before those inside it.
pub(crate) fn make_folder(folder: &Path, parents: bool) -> io::Result<Vec<PathBuf>> {
    let missing: Vec<&Path> = (folder.ancestors())
        .take_while(|folder| !folder.is_dir())
        .collect();
    if !parents && let Some(parent) = missing.get(1) {
        return Err(missing_folder(parent, "there"));
    }
    let mut made = Vec::new();
    for folder in missing.into_iter().rev() {
        let there = match fs::create_dir(folder) {
            Ok(()) => {
                made.push(folder.to_owned());
                Ok(())
            }
            // Another Cerno made it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => Ok(()),
            Err(e) => Err(e),
        };
        // A crash could otherwise lose the folder, with the photo that is in it by then.
        if let Err(e) = there.and_then(|()| file::sync_names(folder)) {
            remove_made(&made);
            return Err(about(folder, e));
        }
    }
    Ok(made)
}

/// Takes away the folders that `make_folder` made. Only empty ones go.
fn remove_made(made: &[PathBuf]) {
    for folder in made.iter().rev() {
        let _ = fs::remove_dir(folder);
    }
}

/// A photo on its way to a folder.
struct Going<'a> {
    photo: &'a Photo,
    folder: &'a Path,
    /// The sidecar as it is now, and where.
    sidecar: (&'a Path, &'a Sidecar),
    /// The text of the new sidecar. None when nothing is left in it.
    text: Option<&'a str>,
}

impl Going<'_> {
    /// Moves the photo within its disk. Gives what couldn't be deleted from the old folder.
    fn rename(&self) -> io::Result<Option<String>> {
        let mut sidecar = self.new_sidecar()?;
        let mut steps = Steps::default();
        let gone = (self.add_sidecar(&mut steps, &mut sidecar))
            .and_then(|()| {
                (self.photo.images()).try_for_each(|file| steps.rename(file, &self.at(file)))
            })
            .and_then(|()| self.refuse_newcomers())
            .and_then(|()| self.sync());
        gone.map_err(|e| match self.went_elsewhere(&steps) {
            true => std::mem::take(&mut steps).stay(e, Vec::new()),
            false => steps.undo(e),
        })?;
        Ok(self.remove_sidecar(&steps))
    }

    /// Moves the photo to another disk. The copies are whole before the first one gets its name, and
    /// every one has its name before the first original is deleted.
    fn copy(&self) -> io::Result<Option<String>> {
        let mut sidecar = self.new_sidecar()?;
        let (mut copies, mut originals) = (Vec::new(), Vec::new());
        let mut steps = Steps::default();
        let copied = (self.copy_files(&mut copies, &mut originals))
            .and_then(|()| self.add_sidecar(&mut steps, &mut sidecar))
            .and_then(|()| self.place(&mut steps, &mut copies))
            .and_then(|()| self.refuse_newcomers())
            .and_then(|()| self.sync());
        if let Err(e) = copied {
            return Err(self.give_up(steps, sidecar, copies, &originals, e));
        }
        self.remove_originals(originals, steps)
    }

    /// Copies the photo's files to the new folder, under hidden names.
    fn copy_files<'p>(
        &'p self,
        copies: &mut Vec<(&'p Path, TempFile)>,
        originals: &mut Vec<(&'p Path, Held)>,
    ) -> io::Result<()> {
        // Before the first copy, so that a change to the JPEG while the RAF is copied shows too.
        let files = (self.photo.images())
            .map(|file| Ok((file, Before::of(file).map_err(|e| about(file, e))?)))
            .collect::<io::Result<Vec<(&Path, Before)>>>()?;
        for (file, before) in files {
            let Copied { temp, original } =
                copy_beside(file, self.folder).map_err(|e| about(file, e))?;
            copies.push((file, temp));
            let same = before.is(&original);
            originals.push((file, original));
            if !same.map_err(|e| about(file, e))? {
                return Err(changed(file));
            }
        }
        Ok(())
    }

    /// Gives the copies their names. One that can't have its name stays in `copies`, with those after it.
    fn place(&self, steps: &mut Steps, copies: &mut Vec<(&Path, TempFile)>) -> io::Result<()> {
        while let Some((file, copy)) = copies.first_mut() {
            steps.add(copy, file, &self.at(file), None)?;
            copies.remove(0);
        }
        Ok(())
    }

    /// Ends a move that failed with `error` before every copy had its name. The copies are deleted. But
    /// when one of the photo's originals is gone by now, its copy may be the last one, so then they all
    /// stay, with the sidecar.
    fn give_up(
        &self,
        mut steps: Steps,
        mut sidecar: Option<TempFile>,
        copies: Vec<(&Path, TempFile)>,
        originals: &[(&Path, Held)],
        error: io::Error,
    ) -> io::Error {
        let all_there = (copies.iter().map(|(file, _)| *file))
            .chain(steps.copied())
            .all(|file| exists(file).unwrap_or(false));
        if all_there && !one_went(originals) {
            return steps.undo(error);
        }
        let hidden =
            |e: io::Error, copy: TempFile| format!("{e}, so its copy is {}", copy.keep().display());
        let mut stuck = Vec::new();
        if let Err(e) = self.add_sidecar(&mut steps, &mut sidecar) {
            stuck.extend(sidecar.map(|copy| hidden(e, copy)));
        }
        for (file, mut copy) in copies {
            if let Err(e) = steps.add(&mut copy, file, &self.at(file), None) {
                stuck.push(hidden(e, copy));
            }
        }
        steps.stay(error, stuck)
    }

    /// Deletes the files whose copies are in place (`steps`), and then the old sidecar. Gives what
    /// couldn't be deleted.
    ///
    /// The copies are taken back only while every original is known to be there, the sidecar included.
    /// When one is gone, or its disk doesn't answer, its copy may be the last one.
    fn remove_originals(
        &self,
        originals: Vec<(&Path, Held)>,
        mut steps: Steps,
    ) -> io::Result<Option<String>> {
        let files: Vec<&Path> = (originals.iter().map(|(file, _)| *file))
            .chain([self.sidecar.0])
            .collect();
        let all_there = || files.iter().all(|file| exists(file).unwrap_or(false));
        // Once one is gone, another app may still save a file under its name.
        let mut gone = one_went(&originals);
        // A copy takes a while, so another app may have saved something since.
        if let Err(e) = self.refuse_changed(&originals) {
            if !gone && e.kind() != io::ErrorKind::NotFound && all_there() {
                return Err(steps.undo(e));
            }
            gone = true;
        }
        #[cfg(test)]
        hooks::run(&hooks::AFTER_CHECK, self.sidecar.0);
        let mut left = Vec::new();
        for (file, original) in originals {
            // Its copy is looked at once the original is hidden, since it may go until then.
            match remove_when(file, original, |_| steps.refuse_replaced(file)) {
                Ok(()) => gone = true,
                Err(e) if e.kind() == io::ErrorKind::NotFound => gone = true,
                Err(e) if !gone && all_there() => return Err(steps.undo(about(file, e))),
                Err(e) => left.push(about(file, e).to_string()),
            }
        }
        left.extend(self.remove_sidecar(&steps));
        Ok((!left.is_empty()).then(|| left.join("; ")))
    }

    /// An error when the sidecar or one of the photo's files isn't as it was when it was copied. It's
    /// `NotFound` when one of them is gone, whatever happened to the others.
    fn refuse_changed(&self, originals: &[(&Path, Held)]) -> io::Result<()> {
        let (path, old) = self.sidecar;
        let mut found = (!sidecar::unchanged(path, Some(old))?).then_some(path);
        if found.is_some() && !exists(path)? {
            return Err(about(path, io::ErrorKind::NotFound.into()));
        }
        for (n, (file, original)) in originals.iter().enumerate() {
            // The bytes of the first one are compared as it's deleted, when the rest can still stay.
            if !original.is_at(file)? || (n > 0 && !original.has_same_bytes(file)?) {
                found = Some(file);
            }
        }
        found.map_or(Ok(()), |path| Err(changed(path)))
    }

    /// Whether the files that haven't moved yet are all gone from the old folder, and the sidecar too.
    /// Another Cerno may have moved the whole photo. A file that goes back would then be a photo with no
    /// mark.
    fn went_elsewhere(&self, steps: &Steps) -> bool {
        let moved = |file: &Path| {
            let is_it = |step: &Step| matches!(step, Step::Renamed { from, .. } if from == file);
            steps.0.iter().any(is_it)
        };
        let mut left = self.photo.images().filter(|file| !moved(file)).peekable();
        let is_gone = |file: &Path| exists(file).is_ok_and(|there| !there);
        left.peek().is_some() && left.all(is_gone) && is_gone(self.sidecar.0)
    }

    /// An error when a file with the photo's base name has come to the new folder. Asked once the photo is
    /// there, so of two Cernos that each move one, at least one sees the other's.
    fn refuse_newcomers(&self) -> io::Result<()> {
        let sidecar = self.text.map(|_| self.sidecar.0);
        let own: Vec<PathBuf> = (self.photo.images().chain(sidecar))
            .map(|file| self.at(file))
            .collect();
        refuse_company(self.photo, self.folder, &own)
    }

    /// Makes sure the new folder keeps the photo through a crash, before anything of the old one is
    /// deleted.
    fn sync(&self) -> io::Result<()> {
        file::sync_names(&self.at(self.sidecar.0)).map_err(|e| about(self.folder, e))
    }

    /// Where `file` goes: it keeps its name.
    fn at(&self, file: &Path) -> PathBuf {
        self.folder.join(file.file_name().expect("a file's name"))
    }

    /// The new sidecar, written to the disk but without its name yet.
    fn new_sidecar(&self) -> io::Result<Option<TempFile>> {
        let (path, old) = self.sidecar;
        let permissions = Some(&old.permissions);
        let new = |text: &str| TempFile::holding(self.folder, permissions, text.as_bytes());
        self.text
            .map(new)
            .transpose()
            .map_err(|e| about(&self.at(path), e))
    }

    /// Gives the new sidecar its name. It comes first, so a photo never arrives without the crop or
    /// the turn in it.
    fn add_sidecar(&self, steps: &mut Steps, new: &mut Option<TempFile>) -> io::Result<()> {
        if let (Some(file), Some(text)) = (new.as_mut(), self.text) {
            let from = self.sidecar.0;
            steps.add(file, from, &self.at(from), Some(text))?;
            *new = None;
        }
        Ok(())
    }

    /// Deletes the old sidecar, now that the photo is elsewhere (`steps`). Gives why when it can't. It
    /// stays when the new one isn't there any more as it was made, since it may then be the last one.
    fn remove_sidecar(&self, steps: &Steps) -> Option<String> {
        let (path, old) = self.sidecar;
        let has_new = || steps.refuse_replaced(path);
        let removed = has_new().and_then(|()| sidecar::remove_when(path, old, has_new));
        let why = match removed {
            Ok(true) => return None,
            Ok(false) if exists(path).is_ok_and(|there| !there) => return None,
            Ok(false) => io::Error::other("it changed while Cerno moved the photo"),
            Err(e) => e,
        };
        // Its delete would have made sure of the renames there.
        file::sync_folder(path);
        Some(about(path, why).to_string())
    }
}

/// Whether one of the photo's files was gone once it was copied.
fn one_went(originals: &[(&Path, Held)]) -> bool {
    originals.iter().any(|(_, original)| original.gone)
}

/// The files of one photo that are in their new place so far.
#[derive(Default)]
struct Steps(Vec<Step>);

enum Step {
    Renamed {
        from: PathBuf,
        to: PathBuf,
        file: Renamed,
        went: Went,
    },
    /// A new file, made from the one at `from`. The sidecar comes with its `text`.
    Added {
        from: PathBuf,
        at: PathBuf,
        held: Held,
        text: Option<String>,
    },
}

impl Steps {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        let (went, file) = rename_new(from, to).map_err(|e| about(from, e))?;
        self.0.push(Step::Renamed {
            from: from.to_owned(),
            to: to.to_owned(),
            file,
            went,
        });
        Ok(())
    }

    fn add(
        &mut self,
        new: &mut TempFile,
        from: &Path,
        to: &Path,
        text: Option<&str>,
    ) -> io::Result<()> {
        let held = new.place(to).map_err(|e| about(to, e))?;
        self.0.push(Step::Added {
            from: from.to_owned(),
            at: to.to_owned(),
            held,
            text: text.map(str::to_owned),
        });
        Ok(())
    }

    /// The photo's files whose copies are in place, by where they were.
    fn copied(&self) -> impl Iterator<Item = &Path> {
        self.0.iter().filter_map(|step| match step {
            Step::Added {
                from, text: None, ..
            } => Some(from.as_path()),
            _ => None,
        })
    }

    /// An error when another app has replaced or changed the copy of `file`, so that the original may be
    /// the last one.
    fn refuse_replaced(&self, file: &Path) -> io::Result<()> {
        for step in &self.0 {
            if let Step::Added {
                from,
                at,
                held,
                text,
            } = step
                && from == file
                && !is_as_made(at, held, text.as_deref()).unwrap_or(false)
            {
                let why = format!("another app changed its copy at {}", at.display());
                return Err(io::Error::other(why));
            }
        }
        Ok(())
    }

    /// Leaves everything in the new folder after `error`. Gives the error, with where the files are,
    /// after what `stuck` says.
    fn stay(self, error: io::Error, mut stuck: Vec<String>) -> io::Error {
        for step in self.0 {
            let (Step::Added { at, .. } | Step::Renamed { to: at, .. }) = step;
            stuck.push(format!("{} is left there", at.display()));
        }
        with_stuck(error, &stuck)
    }

    /// Puts everything back after `error`, the last one first. Gives the error, with the files that
    /// couldn't go back and where they are.
    fn undo(&mut self, error: io::Error) -> io::Error {
        // Another Cerno may have moved the whole photo elsewhere. One file of it that goes back would be
        // a photo with no mark. If the user deleted that file, this may be the last one.
        let doubled =
            |step: &Step| matches!(step, Step::Renamed { went, .. } if *went == Went::Doubled);
        if self.0.iter().any(doubled) {
            return std::mem::take(self).stay(error, Vec::new());
        }
        let mut stuck = Vec::new();
        // Known before the first copy is deleted, since the photo's files stay together.
        let mut photo_stuck = self.0.iter().any(|step| match step {
            Step::Added {
                from,
                at,
                held,
                text: None,
            } => refuse_to_go(from, at, held, None).is_err(),
            _ => false,
        });
        for step in self.0.drain(..).rev() {
            match step {
                Step::Renamed { from, to, file, .. } => match rename_only(&to, &from, file.id) {
                    Ok(()) => {
                        file::sync_folder(&from);
                        file::sync_folder(&to);
                    }
                    Err(e) => {
                        photo_stuck = true;
                        stuck.push(format!("{} is left there: {e}", to.display()));
                    }
                },
                Step::Added {
                    from,
                    at,
                    held,
                    text,
                } => {
                    let gone = refuse_to_go(&from, &at, &held, text.as_deref());
                    // The photo's file that is left there needs its crop, its turn and its companions.
                    if gone.is_ok() && photo_stuck {
                        stuck.push(format!("{} is left with the photo", at.display()));
                        continue;
                    }
                    match gone.and_then(|()| remove_added(&from, &at, held, text.as_deref())) {
                        Ok(()) => file::sync_folder(&at),
                        Err(e) => {
                            photo_stuck = true;
                            stuck.push(format!("{} is left there: {e}", at.display()));
                        }
                    }
                }
            }
        }
        with_stuck(error, &stuck)
    }
}

/// `error`, with what is said in `stuck` about files that couldn't go back.
fn with_stuck(error: io::Error, stuck: &[String]) -> io::Error {
    if stuck.is_empty() {
        return error;
    }
    io::Error::other(format!("{error}. {}", stuck.join(". ")))
}

/// An error when the new file at `at` can't be deleted: the original at `from` is gone, so this may be
/// the last one, or another app has changed it.
fn refuse_to_go(from: &Path, at: &Path, held: &Held, text: Option<&str>) -> io::Result<()> {
    if !exists(from)? {
        return Err(io::Error::other("the original is gone"));
    }
    if !is_as_made(at, held, text)? {
        return Err(io::Error::other("it changed in the meantime"));
    }
    Ok(())
}

/// Whether the new file at `at` is still as Cerno made it. What it holds is compared too, since its time
/// alone wouldn't tell on a disk that keeps it to the second. For the sidecar, that's its `text`. It's only
/// read once it's known to be that file, since reading something else, such as a pipe, may never end.
fn is_as_made(at: &Path, held: &Held, text: Option<&str>) -> io::Result<bool> {
    match text {
        Some(_) => Ok(held.is_at(at)? && has_text(at, text)? && held.is_at(at)?),
        None => held.is_whole_at(at),
    }
}

fn has_text(sidecar: &Path, text: Option<&str>) -> io::Result<bool> {
    let Some(text) = text else {
        return Ok(true);
    };
    Ok(sidecar::read(sidecar)?.is_some_and(|now| now.text == text))
}

/// Deletes the new file at `at`, made from the one at `from`. What `refuse_to_go` looks at is looked at
/// again once other apps can't reach the file.
fn remove_added(from: &Path, at: &Path, held: Held, text: Option<&str>) -> io::Result<()> {
    remove_when(at, held, |hidden| {
        if !exists(from)? {
            return Err(io::Error::other("the original is gone"));
        }
        if !has_text(hidden, text)? {
            return Err(io::Error::other("it changed in the meantime"));
        }
        Ok(())
    })
}

/// `error` with the name of the file it's about.
fn about(path: &Path, error: io::Error) -> io::Error {
    io::Error::new(error.kind(), format!("{}: {error}", name(path)))
}

fn name(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::tests::{save_with_the_old_time, set_mode};
    use crate::sidecar::tests::{OTHER_APP, folder, is_root, names, photo};
    use crate::sidecar::write_mark;

    /// A folder with the photo `a`, a RAF and a JPEG that hold their own names, marked to move `to`.
    fn marked(to: &str) -> (tempfile::TempDir, Photo) {
        let tmp = folder(&[("a.raf", "a.raf"), ("a.jpg", "a.jpg")]);
        mark(tmp.path(), to);
        let a = photo(tmp.path(), "a");
        (tmp, a)
    }

    fn mark(dir: &Path, to: &str) {
        write_mark(&photo(dir, "a"), Some(&Mark::Move(to.into()))).unwrap();
    }

    /// Every file under `dir`, by its path from there, and what it holds. Hidden ones too, so a temp
    /// file left behind shows.
    fn all(dir: &Path) -> Vec<(String, String)> {
        fn add(top: &Path, dir: &Path, found: &mut Vec<(String, String)>) {
            for name in names(dir) {
                let path = dir.join(name);
                if path.is_dir() {
                    add(top, &path, found);
                } else {
                    let inside = path.strip_prefix(top).unwrap().to_str().unwrap();
                    found.push((inside.into(), fs::read_to_string(&path).unwrap()));
                }
            }
        }
        let mut found = Vec::new();
        add(dir, dir, &mut found);
        found
    }

    /// The paths of `all`.
    fn paths(dir: &Path) -> Vec<String> {
        all(dir).into_iter().map(|(path, _)| path).collect()
    }

    /// Tries the move, and checks that it fails and changes no file. Gives the error.
    fn fails(top: &Path, a: &Photo, to: &str) -> io::Error {
        let before = all(top);
        let error = move_photo(a, to, None).unwrap_err();
        assert_eq!(all(top), before, "{error}");
        error
    }

    /// What `move_photo` hands the photo's files over with.
    fn going<T>(a: &Photo, to: &Path, then: impl FnOnce(Going) -> T) -> T {
        let (path, old) = sidecar::find(a).unwrap().unwrap();
        let text = xmp::with_mark(Some(&old.text), None).unwrap();
        then(Going {
            photo: a,
            folder: to,
            sidecar: (&path, &old),
            text: text.as_deref(),
        })
    }

    #[test]
    fn a_pair_moves_whole_and_a_sidecar_with_nothing_left_goes() {
        let (tmp, a) = marked("./picks");
        assert_eq!(move_photo(&a, "./picks", None).unwrap(), None);
        let file = |name: &str| (format!("picks/{name}"), name.to_owned());
        assert_eq!(all(tmp.path()), [file("a.jpg"), file("a.raf")]);
    }

    #[test]
    fn the_sidecar_goes_along_and_loses_only_its_mark() {
        let theirs = OTHER_APP.replace("RATING", "3");
        let theirs = xmp::with_orientation(Some(&theirs), Some(6))
            .unwrap()
            .unwrap();
        let crop = crate::Crop::new([0.1, 0.2, 0.9, 0.8]);
        let theirs = xmp::with_crop(Some(&theirs), crop).unwrap().unwrap();
        let tmp = folder(&[("a.raf", ""), ("a.XMP", &theirs)]);
        mark(tmp.path(), "./picks");
        move_photo(&photo(tmp.path(), "a"), "./picks", None).unwrap();
        assert_eq!(paths(tmp.path()), ["picks/a.XMP", "picks/a.raf"]);
        let now = fs::read_to_string(tmp.path().join("picks/a.XMP")).unwrap();
        assert_eq!(now, theirs);
    }

    /// Cerno deletes a sidecar of its own once nothing is left in it, but a crop is something.
    #[test]
    fn a_crop_goes_along_in_a_sidecar_that_cerno_made() {
        let (tmp, a) = marked("./picks");
        let crop = crate::Crop::new([0.1, 0.2, 0.9, 0.8]);
        sidecar::write_crop(&a, crop).unwrap();
        move_photo(&a, "./picks", None).unwrap();
        assert_eq!(
            paths(tmp.path()),
            ["picks/a.jpg", "picks/a.raf", "picks/a.xmp"]
        );
        let there = photo(&tmp.path().join("picks"), "a");
        let read = sidecar::read_sidecar(&there).unwrap();
        assert_eq!(read.mark, None);
        assert_eq!(read.crop, crop.map(crate::SavedCrop::Straight));
    }

    #[test]
    fn a_folder_is_inside_the_photos_own_or_from_home_or_a_full_path() {
        let elsewhere = tempfile::tempdir().unwrap();
        let there = elsewhere.path();
        let full = there.join("full");
        for (to, folder) in [
            ("./new/deep/", None),
            // It would be `/etc` when joined as it is.
            (".//etc", None),
            ("~/best", Some(there.join("best"))),
            ("~//top", Some(there.join("top"))),
            (full.to_str().unwrap(), Some(full.clone())),
            ("./dots/.", None),
            ("~/./dots/.", Some(there.join("dots"))),
        ] {
            let (tmp, a) = marked(to);
            move_photo(&a, to, Some(there)).unwrap();
            let folder = folder.unwrap_or_else(|| {
                let inside = to.trim_start_matches(['.', '/']);
                tmp.path().join(inside)
            });
            assert_eq!(names(&folder), ["a.jpg", "a.raf"], "{to}");
        }
    }

    #[test]
    fn a_folder_that_cant_be_used_moves_nothing() {
        let elsewhere = tempfile::tempdir().unwrap();
        // The folder of a disk that isn't connected, so neither part is there.
        let missing = elsewhere.path().join("disk/picks");
        fs::write(elsewhere.path().join("file"), "").unwrap();
        let file = elsewhere.path().join("file");
        for (to, kind) in [
            (missing.to_str().unwrap(), io::ErrorKind::NotFound),
            (file.to_str().unwrap(), io::ErrorKind::AlreadyExists),
            ("picks", io::ErrorKind::InvalidInput),
            ("./../picks", io::ErrorKind::InvalidInput),
            // There's no home folder in this test.
            ("~/picks", io::ErrorKind::Other),
        ] {
            let (tmp, a) = marked(to);
            assert_eq!(fails(tmp.path(), &a, to).kind(), kind, "{to}");
        }
        assert_eq!(names(elsewhere.path()), ["file"]);
    }

    #[test]
    fn a_photo_thats_there_already_only_loses_its_mark() {
        let tmp = folder(&[("a.raf", "a.raf")]);
        let to = tmp.path().join(".").to_str().unwrap().to_owned();
        mark(tmp.path(), &to);
        let left = move_photo(&photo(tmp.path(), "a"), &to, None).unwrap();
        assert_eq!(left, None);
        assert_eq!(names(tmp.path()), ["a.raf"]);
    }

    #[test]
    fn a_taken_name_moves_nothing_and_overwrites_nothing() {
        for taken in [
            "a.raf", "a.jpg", "a.xmp", "a.RAF", "a.jpeg", "a.Xmp", "a.jpe", "a.JFIF",
        ] {
            let (tmp, a) = marked("./picks");
            fs::create_dir(tmp.path().join("picks")).unwrap();
            fs::write(tmp.path().join("picks").join(taken), "old").unwrap();
            let error = fails(tmp.path(), &a, "./picks");
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{taken}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_move_that_fails_takes_away_the_folder_it_made() {
        use std::os::unix::fs::PermissionsExt;
        if crate::sidecar::tests::is_root() {
            return;
        }
        let elsewhere = tempfile::tempdir().unwrap();
        let to = elsewhere.path().join("new");
        let (tmp, a) = marked(to.to_str().unwrap());
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let result = move_photo(&a, to.to_str().unwrap(), None);
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert!(names(elsewhere.path()).is_empty());
    }

    #[test]
    fn a_folder_that_a_crash_could_lose_takes_no_photo() {
        let (tmp, a) = marked("./picks");
        hooks::NO_SYNC.set(true);
        // One that Cerno makes, and one that's there.
        let error = fails(tmp.path(), &a, "./picks").to_string();
        assert!(error.starts_with("picks: "), "{error}");
        make_folder(&tmp.path().join("picks"), true).unwrap_err();
        assert!(!exists(&tmp.path().join("picks")).unwrap());
        fs::create_dir(tmp.path().join("picks")).unwrap();
        let error = fails(tmp.path(), &a, "./picks").to_string();
        assert!(error.starts_with("picks: "), "{error}");
    }

    /// Two photos to Cerno (D-71), also on a disk that ignores letter case, where one's name finds the
    /// other's file.
    #[test]
    fn a_photo_named_the_same_in_another_letter_case_is_another_photo() {
        let tmp = folder(&[("a.raf", ""), ("A.jpg", "")]);
        mark(tmp.path(), "./picks");
        move_photo(&photo(tmp.path(), "a"), "./picks", None).unwrap();
        assert_eq!(names(tmp.path()), ["A.jpg", "picks"]);
        assert_eq!(names(&tmp.path().join("picks")), ["a.raf"]);
    }

    #[test]
    fn other_photos_in_the_folder_dont_matter() {
        let (tmp, a) = marked("./picks");
        fs::create_dir(tmp.path().join("picks")).unwrap();
        for other in ["ab.raf", "b.jpg", "a.png"] {
            fs::write(tmp.path().join("picks").join(other), "").unwrap();
        }
        move_photo(&a, "./picks", None).unwrap();
        assert_eq!(names(&tmp.path().join("picks")).len(), 5);
    }

    #[test]
    fn a_photo_that_changed_since_the_plan_stays() {
        type Change = fn(&Path);
        let changes: [(&str, Change); 5] = [
            ("the JPEG is gone", |dir| {
                fs::remove_file(dir.join("a.jpg")).unwrap();
            }),
            ("the photo is gone", |dir| {
                fs::remove_file(dir.join("a.raf")).unwrap();
                fs::remove_file(dir.join("a.jpg")).unwrap();
            }),
            ("the mark is gone", |dir| {
                fs::remove_file(dir.join("a.xmp")).unwrap();
            }),
            ("it's marked for another folder", |dir| mark(dir, "./best")),
            ("it's marked for the trash", |dir| {
                write_mark(&photo(dir, "a"), Some(&Mark::Delete)).unwrap();
            }),
        ];
        for (what, change) in changes {
            let (tmp, a) = marked("./picks");
            change(tmp.path());
            fails(tmp.path(), &a, "./picks");
            assert!(!tmp.path().join("picks").exists(), "{what}");
        }
    }

    #[test]
    fn a_folder_in_the_place_of_a_file_never_moves() {
        let (tmp, a) = marked("./picks");
        fs::remove_file(tmp.path().join("a.raf")).unwrap();
        fs::create_dir(tmp.path().join("a.raf")).unwrap();
        fs::write(tmp.path().join("a.raf/theirs"), "theirs").unwrap();
        let error = fails(tmp.path(), &a, "./picks");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
    }

    // macOS disks usually ignore letter case, so these names would be one file there.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_sidecar_that_a_new_scan_would_take_instead_keeps_the_photo() {
        let (tmp, a) = marked("./picks");
        fs::copy(tmp.path().join("a.xmp"), tmp.path().join("a.XMP")).unwrap();
        let error = fails(tmp.path(), &a, "./picks");
        assert!(
            error.to_string().contains("a.XMP has come since"),
            "{error}"
        );
    }

    #[test]
    fn a_photo_whose_other_file_came_since_the_plan_stays() {
        // A scan would pair the last one in place of the JPEG that is there.
        for (first, second) in [
            ("a.raf", "a.JPG"),
            ("a.jpg", "a.raf"),
            ("a.jpg", "a.jpeg"),
            ("a.jfif", "a.jpg"),
            ("a.jpe", "a.JFIF"),
        ] {
            let tmp = folder(&[(first, "")]);
            mark(tmp.path(), "./picks");
            let a = photo(tmp.path(), "a");
            fs::write(tmp.path().join(second), "").unwrap();
            let error = fails(tmp.path(), &a, "./picks");
            assert!(error.to_string().contains("has come since"), "{error}");
        }
    }

    #[test]
    fn a_mark_that_changed_since_the_check_is_never_cleared() {
        let tmp = folder(&[("a.raf", "")]);
        mark(tmp.path(), "./best");
        let a = photo(tmp.path(), "a");
        let (path, old) = sidecar::find(&a).unwrap().unwrap();
        let planned = Mark::Move("./picks".into());
        move_into(&a, tmp.path(), &planned, (&path, &old)).unwrap_err();
        let now = sidecar::read_mark(&a).unwrap();
        assert_eq!(now, Some(Mark::Move("./best".into())));
    }

    #[test]
    fn a_duplicate_stays_when_its_photo_moves() {
        let tmp = folder(&[("a.jpg", "a.jpg"), ("a.jpeg", "a.jpeg")]);
        mark(tmp.path(), "./picks");
        move_photo(&photo(tmp.path(), "a"), "./picks", None).unwrap();
        assert_eq!(paths(tmp.path()), ["a.jpg", "picks/a.jpeg"]);
    }

    #[test]
    fn a_gif_stays_when_the_photo_with_its_name_moves() {
        let tmp = folder(&[("a.jpg", "a.jpg"), ("a.gif", "a.gif")]);
        mark(tmp.path(), "./picks");
        let photos = crate::scan_folder(tmp.path()).unwrap();
        fails(tmp.path(), &photos[1], "./picks");
        move_photo(&photos[0], "./picks", None).unwrap();
        assert_eq!(paths(tmp.path()), ["a.gif", "picks/a.jpg"]);
    }

    #[test]
    fn a_duplicate_never_moves() {
        let tmp = folder(&[("a.jpg", ""), ("a.jpeg", "")]);
        mark(tmp.path(), "./picks");
        let photos = crate::scan_folder(tmp.path()).unwrap();
        let duplicate = photos.iter().find(|p| p.is_duplicate()).unwrap();
        fails(tmp.path(), duplicate, "./picks");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_locked_file_keeps_the_photo_where_it_is() {
        for locked in ["a.raf", "a.jpg", "a.xmp"] {
            let (tmp, a) = marked("./picks");
            let chflags = |flag: &str| {
                let status = std::process::Command::new("chflags")
                    .arg(flag)
                    .arg(tmp.path().join(locked))
                    .status();
                assert!(status.unwrap().success());
            };
            chflags("uchg");
            let error = fails(tmp.path(), &a, "./picks");
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied, "{locked}");
            // So that the temp folder can be deleted.
            chflags("nouchg");
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_and_read_only_sidecars_stay() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        for linked in ["a.raf", "a.jpg", "a.xmp"] {
            let (tmp, a) = marked("./picks");
            fs::rename(tmp.path().join(linked), tmp.path().join("real")).unwrap();
            symlink("real", tmp.path().join(linked)).unwrap();
            let error = fails(tmp.path(), &a, "./picks");
            assert_eq!(error.kind(), io::ErrorKind::Unsupported, "{linked}");
        }
        let (tmp, a) = marked("./picks");
        let read_only = fs::Permissions::from_mode(0o444);
        fs::set_permissions(tmp.path().join("a.xmp"), read_only).unwrap();
        let error = fails(tmp.path(), &a, "./picks");
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    type Way = fn(&Going) -> io::Result<Option<String>>;

    /// Both ways a photo goes: within a disk, and to another one.
    const WAYS: &[Way] = &[|going| going.rename(), |going| going.copy()];

    #[test]
    fn each_way_moves_the_whole_photo() {
        for way in WAYS {
            let tmp = folder(&[
                ("a.raf", "a.raf"),
                ("a.jpg", "a.jpg"),
                ("a.xmp", &OTHER_APP.replace("RATING", "2")),
            ]);
            mark(tmp.path(), "./picks");
            let to = tempfile::tempdir().unwrap();
            let left = going(&photo(tmp.path(), "a"), to.path(), |going| way(&going)).unwrap();
            assert_eq!(left, None);
            assert!(names(tmp.path()).is_empty());
            assert_eq!(names(to.path()), ["a.jpg", "a.raf", "a.xmp"]);
            for file in ["a.raf", "a.jpg"] {
                assert_eq!(fs::read_to_string(to.path().join(file)).unwrap(), file);
            }
            assert_eq!(sidecar::read_mark(&photo(to.path(), "a")).unwrap(), None);
        }
    }

    #[test]
    fn a_file_that_cant_follow_brings_the_others_back() {
        for way in WAYS {
            // A name taken after the check, by a file of each kind.
            for taken in ["a.raf", "a.jpg", "a.xmp"] {
                let tmp = folder(&[
                    ("a.raf", "a.raf"),
                    ("a.jpg", "a.jpg"),
                    ("a.xmp", &OTHER_APP.replace("RATING", "2")),
                ]);
                mark(tmp.path(), "./picks");
                let to = folder(&[(taken, "old")]);
                let before = all(tmp.path());
                let a = photo(tmp.path(), "a");
                let error = going(&a, to.path(), |going| way(&going)).unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::AlreadyExists, "{taken}");
                assert_eq!(all(tmp.path()), before, "{taken}");
                assert_eq!(all(to.path()), [(taken.to_owned(), "old".to_owned())]);
            }
            // The JPEG vanished after the check.
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            fs::remove_file(tmp.path().join("a.jpg")).unwrap();
            let error = going(&a, to.path(), |going| way(&going)).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound);
            assert_eq!(names(tmp.path()), ["a.raf", "a.xmp"]);
            assert!(names(to.path()).is_empty());
        }
    }

    #[test]
    fn a_raf_that_cant_go_back_keeps_the_sidecar_it_came_with() {
        let tmp = folder(&[
            ("a.raf", "a.raf"),
            ("a.xmp", &OTHER_APP.replace("RATING", "2")),
        ]);
        mark(tmp.path(), "./picks");
        let to = tempfile::tempdir().unwrap();
        let a = photo(tmp.path(), "a");
        let error = going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            going
                .add_sidecar(&mut steps, &mut going.new_sidecar().unwrap())
                .unwrap();
            let raf = a.raf().unwrap();
            steps.rename(raf, &going.at(raf)).unwrap();
            // Another app took the old name in the meantime.
            fs::write(raf, "theirs").unwrap();
            steps.undo(io::Error::other("no room")).to_string()
        });
        assert!(
            error.contains("a.raf") && error.contains("a.xmp"),
            "{error}"
        );
        assert_eq!(names(to.path()), ["a.raf", "a.xmp"]);
    }

    #[test]
    fn an_undo_never_deletes_what_another_app_wrote() {
        let tmp = folder(&[("a.raf", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
        mark(tmp.path(), "./picks");
        let to = tempfile::tempdir().unwrap();
        going(&photo(tmp.path(), "a"), to.path(), |going| {
            let mut steps = Steps::default();
            going
                .add_sidecar(&mut steps, &mut going.new_sidecar().unwrap())
                .unwrap();
            // An edit of the same length, on a disk that doesn't tell the time apart.
            let path = to.path().join("a.xmp");
            let saved = fs::metadata(&path).unwrap().modified().unwrap();
            let theirs = fs::read_to_string(&path)
                .unwrap()
                .replace("harbour", "HARBOUR");
            fs::write(&path, theirs).unwrap();
            let file = fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(saved).unwrap();
            let error = steps.undo(io::Error::other("no room")).to_string();
            assert!(error.contains("a.xmp is left there"), "{error}");
        });
        let now = fs::read_to_string(to.path().join("a.xmp")).unwrap();
        assert!(now.contains("HARBOUR"), "{now}");
    }

    #[test]
    fn a_file_that_cant_go_back_is_named_in_the_error() {
        let (from, to) = (folder(&[("a.raf", "new")]), tempfile::tempdir().unwrap());
        let (old, new) = (from.path().join("a.raf"), to.path().join("a.raf"));
        let mut steps = Steps::default();
        steps.rename(&old, &new).unwrap();
        // Another app took the old name in the meantime.
        fs::write(&old, "theirs").unwrap();
        let error = steps.undo(io::Error::other("no room")).to_string();
        assert!(error.starts_with("no room. "), "{error}");
        assert!(error.contains(new.to_str().unwrap()), "{error}");
        assert_eq!(fs::read_to_string(&old).unwrap(), "theirs");
        assert_eq!(fs::read_to_string(&new).unwrap(), "new");
    }

    /// Copies the photo to a new folder as `Going::copy` does, and runs `meanwhile` on its own folder
    /// just before the originals go.
    fn copied_while(
        tmp: &Path,
        a: &Photo,
        meanwhile: impl FnOnce(&Path),
    ) -> (tempfile::TempDir, io::Result<Option<String>>) {
        let to = tempfile::tempdir().unwrap();
        let result = going(a, to.path(), |going| {
            let mut steps = Steps::default();
            let mut sidecar = going.new_sidecar().unwrap();
            going.add_sidecar(&mut steps, &mut sidecar).unwrap();
            let mut originals = Vec::new();
            for file in a.images() {
                let mut copy = copy_beside(file, to.path()).unwrap();
                steps
                    .add(&mut copy.temp, file, &going.at(file), None)
                    .unwrap();
                originals.push((file, copy.original));
            }
            meanwhile(tmp);
            going.remove_originals(originals, steps)
        });
        (to, result)
    }

    #[test]
    fn a_photo_that_changed_during_its_copy_stays() {
        for changed in ["a.raf", "a.jpg", "a.xmp"] {
            let (tmp, a) = marked("./picks");
            let (to, result) = copied_while(tmp.path(), &a, |dir| {
                fs::write(dir.join(changed), "changed since").unwrap();
            });
            assert!(result.unwrap_err().to_string().contains(changed));
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            let now = fs::read_to_string(tmp.path().join(changed)).unwrap();
            assert_eq!(now, "changed since");
            assert!(names(to.path()).is_empty());
        }
    }

    #[test]
    fn a_jpeg_saved_while_the_raf_is_copied_keeps_the_photo() {
        for (new_file, old_time) in [(false, false), (false, true), (true, true)] {
            let (tmp, a) = marked("./picks");
            let (to, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
            let (jpg, new) = (tmp.path().join("a.jpg"), other.path().join("new"));
            hooks::on_read(move |read| {
                if read.extension().unwrap() != "raf" {
                } else if new_file {
                    // Another file, with the same size and time.
                    let saved = fs::metadata(&jpg).unwrap().modified().unwrap();
                    fs::write(&new, "other").unwrap();
                    let file = fs::File::options().write(true).open(&new).unwrap();
                    file.set_modified(saved).unwrap();
                    fs::rename(&new, &jpg).unwrap();
                } else if old_time {
                    save_with_the_old_time(&jpg, "other");
                } else {
                    fs::write(&jpg, "changed since").unwrap();
                }
            });
            let error = going(&a, to.path(), |going| going.copy()).unwrap_err();
            assert!(error.to_string().contains("a.jpg"), "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            assert_ne!(fs::read_to_string(a.jpg().unwrap()).unwrap(), "a.jpg");
            assert!(names(to.path()).is_empty());
        }
    }

    #[test]
    fn a_copy_that_is_now_a_pipe_isnt_read() {
        let (tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        let copy = to.path().join("a.raf");
        let (done, ended) = std::sync::mpsc::channel();
        // Reading the pipe would never end, so that happens in a thread of its own.
        std::thread::spawn(move || {
            hooks::on_hide(move |path| {
                if path.ends_with("a.raf") && !path.starts_with(copy.parent().unwrap()) {
                    fs::remove_file(&copy).unwrap();
                    let made = std::process::Command::new("mkfifo").arg(&copy).status();
                    assert!(made.unwrap().success());
                }
            });
            let error = going(&a, to.path(), |going| going.copy()).unwrap_err();
            done.send((to, error.to_string())).unwrap();
        });
        let (_to, error) =
            (ended.recv_timeout(std::time::Duration::from_secs(20))).expect("the move ends");
        assert!(error.contains("a.raf"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
    }

    #[test]
    fn a_copy_that_may_be_the_last_one_is_kept() {
        let (tmp, a) = marked("./picks");
        // Another app takes the RAF away, and saves the JPEG again.
        let (to, result) = copied_while(tmp.path(), &a, |dir| {
            fs::remove_file(dir.join("a.raf")).unwrap();
            fs::write(dir.join("a.jpg"), "changed since").unwrap();
        });
        assert!(result.unwrap().unwrap().contains("a.jpg"));
        assert_eq!(names(tmp.path()), ["a.jpg"]);
        assert_eq!(names(to.path()), ["a.jpg", "a.raf"]);
    }

    /// The pair `a` with a sidecar that keeps more than its mark, so it goes along.
    fn marked_with_more() -> (tempfile::TempDir, Photo) {
        let tmp = folder(&[
            ("a.raf", "a.raf"),
            ("a.jpg", "a.jpg"),
            ("a.xmp", &OTHER_APP.replace("RATING", "2")),
        ]);
        mark(tmp.path(), "./picks");
        let a = photo(tmp.path(), "a");
        (tmp, a)
    }

    #[test]
    fn the_last_copy_of_a_sidecar_is_kept() {
        // Its original goes while the photo is copied. The photo then goes on to its new folder.
        let (tmp, a) = marked_with_more();
        let (to, result) = copied_while(tmp.path(), &a, |dir| {
            fs::remove_file(dir.join("a.xmp")).unwrap();
        });
        assert_eq!(result.unwrap(), None);
        assert!(names(tmp.path()).is_empty());
        assert_eq!(names(to.path()), ["a.jpg", "a.raf", "a.xmp"]);

        // It goes just before the move fails.
        let (tmp, a) = marked_with_more();
        let to = tempfile::tempdir().unwrap();
        going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            let mut sidecar = going.new_sidecar().unwrap();
            going.add_sidecar(&mut steps, &mut sidecar).unwrap();
            fs::remove_file(tmp.path().join("a.xmp")).unwrap();
            let error = steps.undo(io::Error::other("no room")).to_string();
            assert!(error.contains("a.xmp is left there"), "{error}");
        });
        assert_eq!(names(to.path()), ["a.xmp"]);
    }

    /// The new sidecar is edited in place, to a text that is as long, and its time is put back.
    #[test]
    fn a_sidecar_stays_when_its_new_one_was_edited() {
        for way in WAYS {
            let (tmp, a) = marked_with_more();
            let to = tempfile::tempdir().unwrap();
            let new = to.path().join("a.xmp");
            let at = new.clone();
            hooks::on_hide(move |path| {
                if path.extension().is_some_and(|ext| ext == "xmp") {
                    let saved = fs::metadata(&at).unwrap().modified().unwrap();
                    let text = fs::read_to_string(&at).unwrap();
                    fs::write(&at, text.replace("\"2\"", "\"4\"").replace(">2<", ">4<")).unwrap();
                    let file = fs::File::options().write(true).open(&at).unwrap();
                    file.set_modified(saved).unwrap();
                }
            });
            let left = going(&a, to.path(), |going| way(&going).unwrap());
            assert!(left.unwrap().starts_with("a.xmp: "));
            assert_eq!(names(tmp.path()), ["a.xmp"]);
            assert!(new.exists());
        }
    }

    #[test]
    fn a_copy_that_goes_as_its_original_is_deleted_keeps_the_original() {
        for lost in ["a.raf", "a.jpg"] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            let copy = to.path().join(lost);
            hooks::on_hide(move |path| {
                if path.file_name() == copy.file_name() {
                    let _ = fs::remove_file(&copy);
                }
            });
            // The RAF is the first to go, so the photo can still stay. After it, the JPEG is left.
            let _ = going(&a, to.path(), |going| going.copy());
            let kept = fs::read_to_string(tmp.path().join(lost));
            assert_eq!(kept.unwrap(), lost);
        }
    }

    #[test]
    fn a_file_that_goes_and_comes_back_never_costs_its_last_copy() {
        let (tmp, a) = marked("./picks");
        let raf = a.raf().unwrap().to_owned();
        let to = tempfile::tempdir().unwrap();
        let gone = raf.clone();
        going(&a, to.path(), |going| {
            let (mut copies, mut originals) = (Vec::new(), Vec::new());
            let mut steps = Steps::default();
            going.copy_files(&mut copies, &mut originals).unwrap();
            going.place(&mut steps, &mut copies).unwrap();
            fs::remove_file(&gone).unwrap();
            hooks::on_check(move |_| fs::write(&raf, "another one").unwrap());
            let left = going.remove_originals(originals, steps).unwrap();
            assert!(left.unwrap().starts_with("a.raf: "));
        });
        assert_eq!(names(tmp.path()), ["a.raf"]);
        let copy = fs::read_to_string(to.path().join("a.raf")).unwrap();
        assert_eq!(copy, "a.raf");
    }

    /// The file goes while it's copied, and has another one in its place before the next one is copied.
    #[test]
    fn a_file_that_comes_back_during_the_copy_never_costs_its_last_copy() {
        for fails in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            let raf = a.raf().unwrap().to_owned();
            hooks::on_read(move |read| match read.extension().unwrap() == "raf" {
                true => fs::remove_file(read).unwrap(),
                false => fs::write(&raf, "another one").unwrap(),
            });
            hooks::NO_SYNC.set(fails);
            let result = going(&a, to.path(), |going| going.copy());
            assert_eq!(result.is_err(), fails);
            let raf = fs::read_to_string(tmp.path().join("a.raf")).unwrap();
            assert_eq!(raf, "another one");
            assert_eq!(all(to.path())[1], ("a.raf".into(), "a.raf".into()));
        }
    }

    #[test]
    fn an_edit_that_keeps_the_size_and_the_time_keeps_the_photo() {
        for changed in ["a.raf", "a.jpg"] {
            let (tmp, a) = marked("./picks");
            let (to, result) = copied_while(tmp.path(), &a, |dir| {
                save_with_the_old_time(&dir.join(changed), "EDITS");
            });
            assert!(result.unwrap_err().to_string().contains(changed));
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            let now = fs::read_to_string(tmp.path().join(changed)).unwrap();
            assert_eq!(now, "EDITS");
            assert!(names(to.path()).is_empty());
        }
    }

    /// The copy is edited, and its size and time stay the same.
    #[test]
    fn an_edited_copy_keeps_the_original_and_the_other_copies() {
        let (tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        let copy = to.path().join("a.raf");
        hooks::on_check(move |_| save_with_the_old_time(&copy, "EDITS"));
        let error = going(&a, to.path(), |going| going.copy().unwrap_err());
        assert!(error.to_string().contains("a.raf"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert_eq!(
            fs::read_to_string(tmp.path().join("a.raf")).unwrap(),
            "a.raf"
        );
        assert_eq!(names(to.path()), ["a.jpg", "a.raf"]);
    }

    #[test]
    fn a_folder_that_a_crash_could_lose_takes_no_copy() {
        let (tmp, a) = marked_with_more();
        let (to, before) = (tempfile::tempdir().unwrap(), all(tmp.path()));
        hooks::NO_SYNC.set(true);
        going(&a, to.path(), |going| going.copy().unwrap_err());
        assert_eq!(all(tmp.path()), before);
        assert!(names(to.path()).is_empty());
    }

    #[test]
    fn a_sidecar_stays_when_its_new_one_is_gone() {
        let (tmp, a) = marked_with_more();
        let to = tempfile::tempdir().unwrap();
        going(&a, to.path(), |going| {
            let (mut copies, mut originals) = (Vec::new(), Vec::new());
            let mut steps = Steps::default();
            going.copy_files(&mut copies, &mut originals).unwrap();
            let mut sidecar = going.new_sidecar().unwrap();
            going.add_sidecar(&mut steps, &mut sidecar).unwrap();
            going.place(&mut steps, &mut copies).unwrap();
            fs::remove_file(to.path().join("a.xmp")).unwrap();
            let left = going.remove_originals(originals, steps).unwrap();
            assert!(left.unwrap().starts_with("a.xmp: "));
        });
        assert_eq!(names(tmp.path()), ["a.xmp"]);
        assert_eq!(names(to.path()), ["a.jpg", "a.raf"]);
    }

    #[test]
    fn a_file_that_goes_while_its_copied_arrives_with_the_photo() {
        let (tmp, a) = marked_with_more();
        let to = tempfile::tempdir().unwrap();
        hooks::on_read(|read| {
            if read.extension().is_some_and(|ext| ext == "raf") {
                fs::remove_file(read).unwrap();
            }
        });
        let left = going(&a, to.path(), |going| going.copy().unwrap());
        assert_eq!(left, None);
        assert!(names(tmp.path()).is_empty());
        assert_eq!(names(to.path()), ["a.jpg", "a.raf", "a.xmp"]);
    }

    #[test]
    fn a_raf_that_goes_after_its_copy_keeps_the_copy_of_its_jpeg_too() {
        let (tmp, a) = marked_with_more();
        let to = tempfile::tempdir().unwrap();
        let (raf, taken) = (tmp.path().join("a.raf"), to.path().join("a.jpg"));
        hooks::on_read(move |read| {
            if read.extension().is_some_and(|ext| ext == "jpg") {
                fs::remove_file(&raf).unwrap();
                fs::write(&taken, "theirs").unwrap();
            }
        });
        let error = going(&a, to.path(), |going| going.copy().unwrap_err()).to_string();
        let there = names(to.path());
        assert!(there[0].starts_with(".cerno-"), "{there:?}");
        assert_eq!(there[1..], ["a.jpg", "a.raf", "a.xmp"]);
        assert!(error.contains(&there[0]), "{error}");
        let jpeg = fs::read_to_string(to.path().join(&there[0])).unwrap();
        assert_eq!(jpeg, "a.jpg");
    }

    #[test]
    fn a_copy_that_cant_go_keeps_the_rest_of_the_photo_with_it() {
        for edited in ["a.jpg", "a.raf"] {
            let (tmp, a) = marked_with_more();
            let before = all(tmp.path());
            let to = tempfile::tempdir().unwrap();
            going(&a, to.path(), |going| {
                let mut steps = Steps::default();
                let mut sidecar = going.new_sidecar().unwrap();
                going.add_sidecar(&mut steps, &mut sidecar).unwrap();
                for file in a.images() {
                    let mut copy = copy_beside(file, to.path()).unwrap();
                    steps
                        .add(&mut copy.temp, file, &going.at(file), None)
                        .unwrap();
                }
                fs::write(to.path().join(edited), "edited there").unwrap();
                let error = steps.undo(io::Error::other("no room")).to_string();
                assert!(
                    error.contains(&format!("{edited} is left there")),
                    "{error}"
                );
            });
            assert_eq!(all(tmp.path()), before);
            assert_eq!(names(to.path()), ["a.jpg", "a.raf", "a.xmp"]);
        }
    }

    /// Ends a move with an error once the photo's files are copied, but not named yet. `meanwhile` runs
    /// just before, on the photo's own folder and the new one. Gives the new folder and the error.
    fn given_up(
        (tmp, a): &(tempfile::TempDir, Photo),
        meanwhile: impl FnOnce(&Path, &Path),
    ) -> (tempfile::TempDir, String) {
        let to = tempfile::tempdir().unwrap();
        let error = going(a, to.path(), |going| {
            let (mut copies, mut originals) = (Vec::new(), Vec::new());
            let sidecar = going.new_sidecar().unwrap();
            going.copy_files(&mut copies, &mut originals).unwrap();
            meanwhile(tmp.path(), to.path());
            let error = io::Error::other("no room");
            going.give_up(Steps::default(), sidecar, copies, &originals, error)
        });
        (to, error.to_string())
    }

    #[test]
    fn copies_without_a_name_stay_only_when_one_may_be_the_last() {
        let photo = marked_with_more();
        let (to, error) = given_up(&photo, |_, _| ());
        assert_eq!(error, "no room");
        assert!(names(to.path()).is_empty());

        let (to, error) = given_up(&photo, |from, _| {
            fs::remove_file(from.join("a.raf")).unwrap();
        });
        assert!(error.contains("a.raf is left there"), "{error}");
        assert_eq!(names(to.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert_eq!(names(photo.0.path()), ["a.jpg", "a.xmp"]);

        // Its name is taken there, so it stays under the hidden one, which the error gives.
        let photo = marked_with_more();
        let (to, error) = given_up(&photo, |from, to| {
            fs::remove_file(from.join("a.raf")).unwrap();
            fs::write(to.join("a.raf"), "theirs").unwrap();
        });
        let hidden = names(to.path()).remove(0);
        assert!(hidden.starts_with(".cerno-"), "{hidden}");
        assert!(error.contains(&hidden), "{error}");
        let kept = |name: &str| fs::read_to_string(to.path().join(name)).unwrap();
        assert_eq!([kept(&hidden), kept("a.raf")], ["a.raf", "theirs"]);
    }

    #[test]
    fn an_original_stays_when_its_copy_was_replaced() {
        for also_gone in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            let result = going(&a, to.path(), |going| {
                let (mut copies, mut originals) = (Vec::new(), Vec::new());
                let mut steps = Steps::default();
                going.copy_files(&mut copies, &mut originals).unwrap();
                going.place(&mut steps, &mut copies).unwrap();
                fs::write(to.path().join("new"), "theirs").unwrap();
                fs::rename(to.path().join("new"), to.path().join("a.raf")).unwrap();
                if also_gone {
                    fs::remove_file(tmp.path().join("a.jpg")).unwrap();
                }
                going.remove_originals(originals, steps)
            });
            let said = match result {
                Ok(left) => left.unwrap(),
                Err(e) => e.to_string(),
            };
            assert!(said.contains("a.raf"), "{said}");
            let raf = |folder: &Path| fs::read_to_string(folder.join("a.raf")).unwrap();
            assert_eq!([raf(tmp.path()), raf(to.path())], ["a.raf", "theirs"]);
        }
    }

    /// Another app saves each file again as soon as it goes, so its name is there but not its bytes.
    #[test]
    fn copies_stay_once_an_original_is_deleted() {
        for round in 0..200 {
            let (tmp, a) = marked_with_more();
            let raf = tmp.path().join("a.raf");
            let done = std::sync::atomic::AtomicBool::new(false);
            let (to, result) = std::thread::scope(|s| {
                s.spawn(|| {
                    while !done.load(std::sync::atomic::Ordering::Relaxed) {
                        if !raf.exists() {
                            // The JPEG then can't go.
                            let _ = fs::write(tmp.path().join("a.jpg"), "changed since");
                            let _ = fs::write(&raf, "theirs");
                            return;
                        }
                    }
                });
                let moved = copied_while(tmp.path(), &a, |_| ());
                done.store(true, std::sync::atomic::Ordering::Relaxed);
                moved
            });
            let held = fs::read_to_string(to.path().join("a.raf"));
            assert_eq!(held.unwrap(), "a.raf", "round {round}, {result:?}");
        }
    }

    #[test]
    fn a_sidecar_that_changed_during_the_move_is_left_and_named() {
        let (tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        let left = going(&a, to.path(), |going| {
            fs::write(tmp.path().join("a.xmp"), "theirs").unwrap();
            going.rename()
        });
        assert!(left.unwrap().unwrap().contains("a.xmp"));
        assert_eq!(names(tmp.path()), ["a.xmp"]);
        assert_eq!(names(to.path()), ["a.jpg", "a.raf"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_cant_be_written_to_keeps_its_photo() {
        use std::os::unix::fs::PermissionsExt;
        if crate::sidecar::tests::is_root() {
            return;
        }
        for way in WAYS {
            // First the photo's own folder, so its files can be copied but not taken away. Then the
            // one it goes to.
            for locked in [0, 1] {
                let (tmp, a) = marked("./picks");
                let to = tempfile::tempdir().unwrap();
                let before = all(tmp.path());
                let locked = [tmp.path(), to.path()][locked];
                fs::set_permissions(locked, fs::Permissions::from_mode(0o555)).unwrap();
                let result = going(&a, to.path(), |going| way(&going));
                fs::set_permissions(locked, fs::Permissions::from_mode(0o755)).unwrap();
                let error = result.unwrap_err();
                assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
                assert_eq!(all(tmp.path()), before);
                assert!(names(to.path()).is_empty());
            }
        }
    }

    /// Two Cernos that apply the same plan at the same moment. They share no lock, so neither do these
    /// threads.
    #[test]
    fn two_cernos_never_split_or_lose_a_photo() {
        for round in 0..200 {
            let (tmp, a) = marked("./picks");
            let to = [0, 1].map(|_| tempfile::tempdir().unwrap());
            let start = std::sync::Barrier::new(2);
            // Each pair of ways in turn, and now and then the whole move to one and the same folder.
            let won = std::thread::scope(|s| {
                let moves = [0, 1].map(|i| {
                    let (a, to, start) = (&a, &to[i], &start);
                    s.spawn(move || {
                        start.wait();
                        if round % 5 == 4 {
                            return move_locked(a, "./picks", None).is_ok();
                        }
                        let Ok((path, old)) = check(a, &Mark::Move("./picks".into())) else {
                            return false;
                        };
                        let going = Going {
                            photo: a,
                            folder: to.path(),
                            sidecar: (&path, &old),
                            text: None,
                        };
                        WAYS[(round >> i) % WAYS.len()](&going).is_ok()
                    })
                });
                moves.map(|m| m.join().unwrap())
            });
            // Either one may give way, but the photo is whole somewhere, and never split.
            let picks = tmp.path().join("picks");
            let places = [tmp.path(), &picks, to[0].path(), to[1].path()];
            let files = |dir: &Path| {
                let both = ["a.raf", "a.jpg"].map(|f| dir.join(f));
                both.into_iter().filter(|f| f.is_file()).count()
            };
            let held = places.map(files);
            let whole = held.iter().filter(|held| **held == 2).count();
            let what = format!("round {round}, {won:?}, {held:?}");
            if round % 5 == 4 || (round & 3) == 0 {
                // Only renames.
                assert_eq!((whole, held.iter().sum()), (1, 2), "{what}");
                assert!(won != [true, true], "{what}");
            } else {
                // One that copies can't tell whether the other took a file away or deleted it, so it
                // keeps its copy. The photo may then be in both folders, or one of its files, which
                // the error names. The one that renames puts its RAF back when the other one deleted
                // the JPEG, so the old folder can keep a RAF too.
                assert!(whole >= 1 && held[1] == 0, "{what}");
                for (won, held) in won.iter().zip(&held[2..]) {
                    assert!(held % 2 == 0 || !won, "{what}");
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_photo_moves_to_another_disk() {
        let disk = crate::file::tests::folder_on_another_disk();
        let to = disk.path().join("picks").to_str().unwrap().to_owned();
        let (tmp, a) = marked(&to);
        // A rename alone can't do it, and says so in a way the move goes by.
        let before = all(tmp.path());
        let error = going(&a, disk.path(), |going| going.rename()).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::CrossesDevices);
        assert_eq!(all(tmp.path()), before);
        assert_eq!(move_photo(&a, &to, None).unwrap(), None);
        assert!(names(tmp.path()).is_empty());
        assert_eq!(paths(disk.path()), ["picks/a.jpg", "picks/a.raf"]);

        let (tmp, a) = marked(&to);
        let error = fails(tmp.path(), &a, &to);
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(names(&disk.path().join("picks")), ["a.jpg", "a.raf"]);
    }

    /// Runs `on_a_full_disk` again with a small disk of its own, which takes a user namespace. Some
    /// systems don't allow one.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_disk_that_fills_up_partway_keeps_the_photo_where_it_was() {
        crate::file::tests::on_small_disk("apply::tests::on_a_full_disk");
    }

    #[cfg(target_os = "linux")]
    #[test]
    #[ignore = "run by a_disk_that_fills_up_partway_keeps_the_photo_where_it_was"]
    fn on_a_full_disk() {
        let Some(disk) = crate::file::tests::small_disk() else {
            return;
        };
        let to = disk.join("picks").to_str().unwrap().to_owned();
        // The first fills it with the RAF, the second with the JPEG after the RAF fit.
        for (raf, jpg) in [(1_500_000, 10), (700_000, 700_000)] {
            let tmp = folder(&[("a.raf", &"r".repeat(raf)), ("a.jpg", &"j".repeat(jpg))]);
            mark(tmp.path(), &to);
            let error = fails(tmp.path(), &photo(tmp.path(), "a"), &to);
            assert_eq!(error.kind(), io::ErrorKind::StorageFull, "{error}");
            // The folder made for it is gone too.
            assert!(names(&disk).is_empty());
        }
    }

    /// A folder with the pair `a`, marked for delete, and a trash of the test's own.
    fn deleted() -> (tempfile::TempDir, Photo, tempfile::TempDir) {
        let tmp = folder(&[("a.raf", "a.raf"), ("a.jpg", "a.jpg")]);
        write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
        let a = photo(tmp.path(), "a");
        (tmp, a, tempfile::tempdir().unwrap())
    }

    /// A folder for a trash. With `across`, one on another disk, so each file is copied there. Only
    /// Linux has such a disk for the tests.
    fn trash_folder(across: bool) -> tempfile::TempDir {
        #[cfg(target_os = "linux")]
        if across {
            return crate::file::tests::folder_on_another_disk();
        }
        let _ = across;
        tempfile::tempdir().unwrap()
    }

    #[test]
    fn a_photo_goes_to_the_trash_with_its_sidecar() {
        let (tmp, a, bin) = deleted();
        trash_photo(&a, &Trash::in_folder(bin.path().to_owned())).unwrap();
        assert!(names(tmp.path()).is_empty());
        let files = bin.path().join("files");
        assert_eq!(names(&files), ["a.jpg", "a.raf", "a.xmp"]);
        // Restored, it's the same photo with its mark.
        let restored = photo(&files, "a");
        assert_eq!(sidecar::read_mark(&restored).unwrap(), Some(Mark::Delete));
    }

    #[test]
    fn a_photo_whose_mark_or_files_changed_isnt_trashed() {
        type Change = fn(&Path);
        let changes: [Change; 4] = [
            |dir| mark(dir, "./picks"),
            |dir| {
                write_mark(&photo(dir, "a"), None).unwrap();
            },
            |dir| fs::remove_file(dir.join("a.jpg")).unwrap(),
            |dir| fs::write(dir.join("a.jpeg"), "").unwrap(),
        ];
        for change in changes {
            let (tmp, a, bin) = deleted();
            change(tmp.path());
            let before = all(tmp.path());
            trash_photo(&a, &Trash::in_folder(bin.path().to_owned())).unwrap_err();
            assert_eq!(all(tmp.path()), before);
            assert!(all(bin.path()).is_empty());
        }
    }

    #[test]
    fn a_trash_that_takes_no_file_keeps_the_photo() {
        let (tmp, a, bin) = deleted();
        fs::write(bin.path().join("files"), "in the way").unwrap();
        let before = all(tmp.path());
        trash_photo(&a, &Trash::in_folder(bin.path().to_owned())).unwrap_err();
        assert_eq!(all(tmp.path()), before);
    }

    #[test]
    fn a_mark_that_changes_partway_brings_the_files_back() {
        let (tmp, a, bin) = deleted();
        let trash = Trash::in_folder(bin.path().to_owned());
        let error = trash_with(&a, |path| {
            if path == a.jpg().unwrap() {
                // As another Cerno does, which doesn't share the lock.
                mark(tmp.path(), "./picks");
            }
            trash.put(path)
        });
        assert!(error.unwrap_err().to_string().contains("mark has changed"));
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert_eq!(
            sidecar::read_mark(&a).unwrap(),
            Some(Mark::Move("./picks".into()))
        );
        assert!(all(bin.path()).is_empty());
    }

    #[test]
    fn a_file_that_changes_partway_brings_the_others_back() {
        let (tmp, a, bin) = deleted();
        let trash = Trash::in_folder(bin.path().to_owned());
        let error = trash_with(&a, |path| {
            let trashed = trash.put(path);
            if path == a.raf().unwrap() {
                // As another app does while a big RAF is copied.
                fs::write(a.jpg().unwrap(), "changed since").unwrap();
            }
            trashed
        });
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("a.jpg: it changed"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert!(all(bin.path()).is_empty());
    }

    /// Another app gets to a file right before it goes, after Cerno looked at it.
    #[test]
    fn a_file_that_changes_as_it_goes_comes_back() {
        let changes: [fn(&Path); 2] = [
            |path| fs::write(path, "edited").unwrap(),
            |path| {
                fs::remove_file(path).unwrap();
                fs::create_dir(path).unwrap();
                fs::write(path.join("theirs"), "").unwrap();
            },
        ];
        for (change, across) in [(changes[0], false), (changes[0], true), (changes[1], false)] {
            let (tmp, a, _) = deleted();
            let bin = trash_folder(across);
            let trash = Trash::in_folder(bin.path().to_owned());
            let jpg = a.jpg().unwrap();
            let error = trash_with(&a, |path| {
                if path == jpg {
                    change(path);
                }
                trash.put(path)
            });
            let error = error.unwrap_err().to_string();
            assert!(error.starts_with("a.jpg: it changed"), "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            assert!(all(bin.path()).is_empty());
        }
    }

    /// Puts another file at `path`, as an app does that saves a new one over it. It holds `text`, and has
    /// the old one's time.
    fn put_another_at(path: &Path, text: &str) {
        let new = path.with_extension("new");
        fs::write(&new, text).unwrap();
        let saved = fs::metadata(path).unwrap().modified().unwrap();
        (fs::File::options().write(true).open(&new))
            .and_then(|file| file.set_modified(saved))
            .unwrap();
        fs::rename(&new, path).unwrap();
    }

    #[test]
    fn another_file_with_the_same_size_and_time_doesnt_go() {
        // While the RAF goes, or right before the JPEG goes. Once the JPEG went, only Linux can tell.
        for (when, across) in [("raf", false), ("raf", true), ("jpg", true), ("jpg", false)] {
            if when == "jpg" && !cfg!(target_os = "linux") {
                continue;
            }
            let (tmp, a, _) = deleted();
            let bin = trash_folder(across);
            let trash = Trash::in_folder(bin.path().to_owned());
            let error = trash_with(&a, |path| {
                if path.extension().unwrap() == when {
                    put_another_at(a.jpg().unwrap(), "other");
                }
                // One that came before its turn never goes, not even for a moment.
                assert!(when == "jpg" || path != a.jpg().unwrap());
                trash.put(path)
            });
            let error = error.unwrap_err().to_string();
            assert!(error.starts_with("a.jpg: it changed"), "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            let jpg = fs::read_to_string(a.jpg().unwrap()).unwrap();
            assert_eq!(jpg, "other", "{when} {across}");
            assert!(all(bin.path()).is_empty());
        }
    }

    #[test]
    fn a_raf_saved_again_while_the_photo_goes_gets_its_other_files_back() {
        let (tmp, a, bin) = deleted();
        let trash = Trash::in_folder(bin.path().to_owned());
        let raf = a.raf().unwrap();
        let error = trash_with(&a, |path| {
            if path == a.jpg().unwrap() {
                fs::write(raf, "edited").unwrap();
            }
            trash.put(path)
        });
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("a.raf: it changed"), "{error}");
        assert!(error.contains("a.raf is in the trash"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert_eq!(fs::read_to_string(raf).unwrap(), "edited");
        let old = fs::read_to_string(bin.path().join("files/a.raf")).unwrap();
        assert_eq!(old, "a.raf");
    }

    /// As a FAT disk does, which keeps the time to two seconds.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_trash_that_keeps_no_exact_time_takes_a_photo() {
        let (tmp, a, _) = deleted();
        let bin = trash_folder(true);
        let trash = Trash::in_folder(bin.path().to_owned());
        let result = trash_with(&a, |path| {
            let trashed = trash.put(path)?;
            let file = fs::File::options()
                .write(true)
                .open(trashed.at().unwrap())?;
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)?;
            Ok(trashed)
        });
        result.unwrap();
        assert!(names(tmp.path()).is_empty());
    }

    #[test]
    fn a_photo_that_is_a_link_goes_only_while_it_leads_to_the_same_place() {
        for changed in [None, Some("elsewhere"), Some("")] {
            let (tmp, a, bin) = deleted();
            let trash = Trash::in_folder(bin.path().to_owned());
            let jpg = a.jpg().unwrap();
            fs::create_dir(tmp.path().join("own")).unwrap();
            fs::rename(jpg, tmp.path().join("own/a.jpg")).unwrap();
            std::os::unix::fs::symlink("own/a.jpg", jpg).unwrap();
            let result = trash_with(&a, |path| {
                // What another app put there never goes, not even for a moment.
                assert!(changed.is_none() || path != jpg);
                let trashed = trash.put(path);
                if let Some(to) = changed.filter(|_| path == a.raf().unwrap()) {
                    fs::remove_file(jpg).unwrap();
                    match to {
                        "" => fs::create_dir(jpg).unwrap(),
                        to => std::os::unix::fs::symlink(to, jpg).unwrap(),
                    }
                }
                trashed
            });
            assert_eq!(result.is_ok(), changed.is_none());
            if let Err(e) = result {
                assert!(e.to_string().starts_with("a.jpg: it changed"), "{e}");
                assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp", "own"]);
                assert!(all(bin.path()).is_empty());
            }
        }
    }

    #[test]
    fn a_file_that_another_app_still_writes_in_the_trash_comes_back() {
        use std::io::Write;
        let (tmp, a, bin) = deleted();
        let trash = Trash::in_folder(bin.path().to_owned());
        // An editor has the RAF open, and saves into it once it's in the trash.
        let raf = a.raf().unwrap();
        let mut open = fs::File::options().append(true).open(raf).unwrap();
        let error = trash_with(&a, |path| {
            if path == a.jpg().unwrap() {
                open.write_all(b", edited").unwrap();
            }
            trash.put(path)
        });
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("a.raf: it changed"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert_eq!(fs::read_to_string(raf).unwrap(), "a.raf, edited");
        assert!(all(bin.path()).is_empty());
    }

    #[test]
    fn a_mark_that_changes_behind_a_link_brings_the_photo_back() {
        let (tmp, _, bin) = deleted();
        let at = |name: &str| tmp.path().join(name);
        fs::create_dir(at("sidecars")).unwrap();
        fs::rename(at("a.xmp"), at("sidecars/a.xmp")).unwrap();
        std::os::unix::fs::symlink("sidecars/a.xmp", at("a.xmp")).unwrap();
        let a = photo(tmp.path(), "a");
        let trash = Trash::in_folder(bin.path().to_owned());
        let error = trash_with(&a, |path| {
            if path == at("a.xmp") {
                fs::write(at("sidecars/a.xmp"), xmp::NEW_SIDECAR).unwrap();
            }
            trash.put(path)
        });
        let error = error.unwrap_err().to_string();
        assert!(error.starts_with("a.xmp: its mark has changed"), "{error}");
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp", "sidecars"]);
        assert!(all(bin.path()).is_empty());
    }

    #[test]
    fn a_linked_sidecars_drive_that_stops_partway_brings_the_files_back() {
        // Before the sidecar goes, and while it goes.
        for stops_at in ["a.jpg", "a.xmp"] {
            let (tmp, _, bin) = deleted();
            let at = |name: &str| tmp.path().join(name);
            fs::create_dir(at("sidecars")).unwrap();
            fs::rename(at("a.xmp"), at("sidecars/a.xmp")).unwrap();
            std::os::unix::fs::symlink("sidecars/a.xmp", at("a.xmp")).unwrap();
            let a = photo(tmp.path(), "a");
            let nas = crate::test_drives::Drive::at(&at("sidecars"));
            let trash = Trash::in_folder(bin.path().to_owned());
            let error = trash_with(&a, |path| {
                if path == at(stops_at) {
                    nas.stop();
                }
                trash.put(path)
            });
            let error = error.unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::TimedOut, "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp", "sidecars"]);
            assert!(all(bin.path()).is_empty());
        }
    }

    #[test]
    fn a_sidecar_that_becomes_a_link_as_it_goes_brings_the_files_back() {
        let (tmp, a, bin) = deleted();
        let trash = Trash::in_folder(bin.path().to_owned());
        let error = trash_with(&a, |path| {
            if path.extension().is_some_and(|ext| ext == "xmp") {
                fs::remove_file(path).unwrap();
                std::os::unix::fs::symlink("nowhere", path).unwrap();
            }
            trash.put(path)
        });
        assert!(error.unwrap_err().to_string().starts_with("a.xmp: "));
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
        assert!(all(bin.path()).is_empty());
    }

    #[test]
    fn a_sidecar_in_the_trash_is_the_one_that_was_checked_or_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let at = |name: &str| tmp.path().join(name);
        let deleted = xmp::with_mark(None, Some(&Mark::Delete)).unwrap().unwrap();
        fs::write(at("a.xmp"), deleted).unwrap();
        std::os::unix::fs::symlink("a.xmp", at("link.xmp")).unwrap();
        let link = |to: &str| Link {
            to: to.into(),
            file: at("a.xmp"),
        };
        refuse_other_sidecar(&at("a.xmp"), None).unwrap();
        refuse_other_sidecar(&at("link.xmp"), Some(&link("a.xmp"))).unwrap();
        // The user has emptied the trash.
        refuse_other_sidecar(&at("gone.xmp"), None).unwrap();
        // Each of these leads to a delete mark too, but it isn't the sidecar that was checked.
        refuse_other_sidecar(&at("link.xmp"), None).unwrap_err();
        refuse_other_sidecar(&at("link.xmp"), Some(&link("b.xmp"))).unwrap_err();
        refuse_other_sidecar(&at("a.xmp"), Some(&link("a.xmp"))).unwrap_err();
        refuse_other_sidecar(&at("a.xmp/b"), None).unwrap_err();
    }

    /// macOS may not let Cerno look into the trash. Elsewhere, that's an error.
    #[test]
    fn a_trash_that_cant_be_looked_at_is_an_error_except_on_a_mac() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        set_mode(tmp.path(), 0);
        let refused = refuse_other_sidecar(&tmp.path().join("a.xmp"), None);
        set_mode(tmp.path(), 0o700);
        assert_eq!(refused.is_ok(), cfg!(target_os = "macos"), "{refused:?}");
    }

    #[test]
    fn a_sidecar_that_is_a_link_goes_to_the_trash_as_one() {
        let (tmp, _, bin) = deleted();
        let at = |name: &str| tmp.path().join(name);
        fs::create_dir(at("sidecars")).unwrap();
        fs::rename(at("a.xmp"), at("sidecars/a.xmp")).unwrap();
        // From the trash, this leads nowhere.
        std::os::unix::fs::symlink("sidecars/a.xmp", at("a.xmp")).unwrap();
        let a = photo(tmp.path(), "a");
        trash_photo(&a, &Trash::in_folder(bin.path().to_owned())).unwrap();
        assert_eq!(names(tmp.path()), ["sidecars"]);
        assert_eq!(
            names(&bin.path().join("files")),
            ["a.jpg", "a.raf", "a.xmp"]
        );
        assert!(at("sidecars/a.xmp").exists());
    }

    #[test]
    fn a_mark_that_changes_as_the_sidecar_goes_brings_the_files_back() {
        let picks = Mark::Move("./picks".into());
        let other = xmp::with_mark(None, Some(&picks)).unwrap().unwrap();
        // The second one can't be read.
        for (text, holds) in [(&*other, true), ("not XMP", false)] {
            let (tmp, a, bin) = deleted();
            let trash = Trash::in_folder(bin.path().to_owned());
            let error = trash_with(&a, |path| {
                if path.extension().is_some_and(|ext| ext == "xmp") {
                    // After the last check, as another app does.
                    fs::write(path, text).unwrap();
                }
                trash.put(path)
            });
            let error = error.unwrap_err().to_string();
            assert!(error.starts_with("a.xmp: "), "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.raf", "a.xmp"]);
            assert_eq!(sidecar::read_mark(&a).is_ok(), holds);
            assert!(all(bin.path()).is_empty());
        }
    }

    /// On a disk of its own, the photo is copied to the trash.
    #[cfg(target_os = "linux")]
    #[test]
    fn two_cernos_that_trash_one_photo_leave_none_of_it_behind() {
        let mut disks = vec![std::env::temp_dir()];
        disks.extend(Some(PathBuf::from("/dev/shm")).filter(|shm| shm.is_dir()));
        for round in 0..200 {
            let tmp = tempfile::tempdir_in(&disks[round % disks.len()]).unwrap();
            for name in ["a.raf", "a.jpg"] {
                fs::write(tmp.path().join(name), name).unwrap();
            }
            write_mark(&photo(tmp.path(), "a"), Some(&Mark::Delete)).unwrap();
            let a = photo(tmp.path(), "a");
            let bin = tempfile::tempdir().unwrap();
            let trash = Trash::in_folder(bin.path().to_owned());
            let start = std::sync::Barrier::new(2);
            let won = std::thread::scope(|s| {
                let runs = [0, 1].map(|_| {
                    s.spawn(|| {
                        start.wait();
                        trash_with(&a, |path| trash.put(path)).is_ok()
                    })
                });
                runs.map(|run| run.join().unwrap())
            });
            let held = names(&bin.path().join("files"));
            let what = format!("round {round}, {won:?}, {held:?}");
            assert_eq!(won.iter().filter(|won| **won).count(), 1, "{what}");
            assert!(names(tmp.path()).is_empty(), "{what}");
            // The name may be `a.2.raf`, when the other one had taken the first.
            let texts: Vec<String> = (held.iter())
                .map(|name| fs::read_to_string(bin.path().join("files").join(name)).unwrap())
                .collect();
            for text in ["a.raf", "a.jpg", "<x:xmpmeta"] {
                assert!(texts.iter().any(|held| held.contains(text)), "{what}");
            }
            // A trash shows only the files with a note.
            assert_eq!(names(&bin.path().join("info")).len(), held.len(), "{what}");
        }
    }

    #[test]
    fn files_that_reached_the_trash_come_back_after_an_error() {
        let (tmp, a, bin) = deleted();
        let before = all(tmp.path());
        let trash = Trash::in_folder(bin.path().to_owned());
        let gone = [
            trash.put(a.raf().unwrap()).unwrap(),
            trash.put(a.jpg().unwrap()).unwrap(),
        ];
        let error = put_back(&gone, io::Error::other("no room"));
        assert_eq!(error.to_string(), "no room");
        assert_eq!(all(tmp.path()), before);
        assert!(all(bin.path()).is_empty());

        // One whose old name was taken in the meantime stays in the trash, and is named.
        let gone = [trash.put(a.raf().unwrap()).unwrap()];
        fs::write(a.raf().unwrap(), "theirs").unwrap();
        let error = put_back(&gone, io::Error::other("no room")).to_string();
        assert!(error.contains("a.raf is in the trash"), "{error}");
        assert_eq!(paths(bin.path()), ["files/a.raf", "info/a.raf.trashinfo"]);
    }

    /// A RAF and a JPEG with one base name, from two folders, moved to one folder by two Cernos.
    #[test]
    fn two_cernos_never_make_a_pair_of_two_photos() {
        for round in 0..200 {
            let from = [folder(&[("a.raf", "one")]), folder(&[("a.jpg", "two")])];
            let to = tempfile::tempdir().unwrap();
            let start = std::sync::Barrier::new(2);
            let won = std::thread::scope(|s| {
                let moves = from.each_ref().map(|from| {
                    mark(from.path(), to.path().to_str().unwrap());
                    let (start, to) = (&start, to.path().to_str().unwrap());
                    s.spawn(move || {
                        let a = photo(from.path(), "a");
                        start.wait();
                        move_locked(&a, to, None).is_ok()
                    })
                });
                moves.map(|m| m.join().unwrap())
            });
            for (won, (from, name)) in won.iter().zip(from.iter().zip(["a.raf", "a.jpg"])) {
                assert_eq!(to.path().join(name).exists(), *won, "round {round}");
                assert_eq!(from.path().join(name).exists(), !won, "round {round}");
            }
            assert!(won != [true, true], "round {round}");
        }
    }

    #[test]
    fn a_file_with_the_same_name_that_comes_during_the_move_sends_the_photo_back() {
        for newcomer in ["a.xmp", "a.JPG", "a.RAF"] {
            let tmp = folder(&[("a.jpeg", "a.jpeg")]);
            mark(tmp.path(), "./picks");
            let to = tempfile::tempdir().unwrap();
            let a = photo(tmp.path(), "a");
            let before = all(tmp.path());
            fs::write(to.path().join(newcomer), "theirs").unwrap();
            // The first look at the folder is `move_into`'s, so this is as if it came after that.
            for way in WAYS {
                let error = going(&a, to.path(), |going| way(&going).unwrap_err());
                // A disk that ignores letter case may give another spelling.
                let error = error.to_string().to_lowercase();
                assert!(error.contains(&newcomer.to_lowercase()), "{error}");
                assert_eq!(all(tmp.path()), before);
                assert_eq!(paths(to.path()), [newcomer]);
            }
        }
    }

    /// Another app gets to the new name right after the RAF does, and then the JPEG can't follow.
    #[test]
    fn a_file_that_comes_right_after_a_rename_is_never_taken_for_the_photos() {
        for no_safe_rename in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            hooks::NO_SAFE_RENAME.set(no_safe_rename);
            let (theirs, jpg) = (tmp.path().join("theirs"), to.path().join("a.jpg"));
            fs::write(&theirs, "theirs").unwrap();
            hooks::on_rename(move |raf| {
                fs::rename(&theirs, raf).unwrap();
                fs::write(&jpg, "taken").unwrap();
            });
            let error = going(&a, to.path(), |going| going.rename().unwrap_err());
            assert!(error.to_string().contains("a.raf is left there"), "{error}");
            assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
            assert_eq!(all(to.path())[1], ("a.raf".into(), "theirs".into()));
        }
    }

    /// Another Cerno moves the photo, with its sidecar, just before this one saves a crop in it. A
    /// sidecar left there would give its mark to a duplicate, or to a later photo with the same name.
    #[test]
    fn a_write_that_loses_to_a_move_leaves_no_sidecar_behind() {
        let (tmp, a) = marked("./picks");
        let old = OTHER_APP.replace("RATING", "2");
        let old = xmp::with_mark(Some(&old), Some(&Mark::Move("./picks".into())));
        let old = old.unwrap().unwrap();
        fs::write(tmp.path().join("a.xmp"), &old).unwrap();
        let other = a.clone();
        let mut moved = false;
        hooks::on_replace(move |_| {
            if !std::mem::replace(&mut moved, true) {
                assert!(move_locked(&other, "./picks", None).unwrap().is_none());
            }
        });
        let crop = crate::crop::Crop::new([0.1, 0.1, 0.5, 0.5]);
        let error = sidecar::write_crop(&a, crop).unwrap_err();
        assert_eq!(error.to_string(), "the photo isn't there any more");
        let picks = tmp.path().join("picks");
        assert_eq!(names(&picks), ["a.jpg", "a.raf", "a.xmp"]);
        let without_mark = xmp::with_mark(Some(&old), None).unwrap();
        let there = fs::read_to_string(picks.join("a.xmp")).unwrap();
        assert_eq!(Some(there), without_mark);
        assert_eq!(names(tmp.path()), ["picks"]);
    }

    /// Two copies of Cerno link one RAF into two folders. The other one then moves the rest.
    #[test]
    fn an_undo_never_brings_back_a_part_of_a_photo_that_went_elsewhere() {
        let (tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        hooks::ONLY_LINKS.set(true);
        let from = tmp.path().to_owned();
        hooks::on_copy(move |_| {
            for name in ["a.raf", "a.jpg", "a.xmp"] {
                fs::remove_file(from.join(name)).unwrap();
            }
        });
        let error = going(&a, to.path(), |going| going.rename().unwrap_err());
        assert!(error.to_string().contains("a.raf is left there"), "{error}");
        assert!(names(tmp.path()).is_empty());
        assert_eq!(names(to.path()), ["a.raf"]);
    }

    /// As the test above, but the other Cerno only sees that the RAF is gone after this one took it.
    #[test]
    fn a_raf_stays_in_the_new_folder_when_the_rest_went_elsewhere() {
        for keeps_sidecar in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            let from = tmp.path().to_owned();
            hooks::on_rename(move |_| {
                fs::remove_file(from.join("a.jpg")).unwrap();
                if !keeps_sidecar {
                    fs::remove_file(from.join("a.xmp")).unwrap();
                }
            });
            let error = going(&a, to.path(), |going| going.rename().unwrap_err()).to_string();
            assert_eq!(
                error.contains("a.raf is left there"),
                !keeps_sidecar,
                "{error}"
            );
            let there = names(tmp.path());
            assert_eq!(
                there,
                [vec![], vec!["a.raf", "a.xmp"]][usize::from(keeps_sidecar)]
            );
        }
    }

    #[test]
    fn a_raf_goes_back_to_its_jpeg_when_only_the_sidecar_went() {
        let (tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        let (sidecar, taken) = (tmp.path().join("a.xmp"), to.path().join("a.jpg"));
        hooks::on_rename(move |_| {
            fs::remove_file(&sidecar).unwrap();
            fs::write(&taken, "theirs").unwrap();
        });
        let error = going(&a, to.path(), |going| going.rename().unwrap_err());
        assert_eq!(names(tmp.path()), ["a.jpg", "a.raf"], "{error}");
    }

    /// Many disks give a new file the number of one that was just deleted.
    #[test]
    fn an_undo_never_moves_a_new_file_with_the_old_number() {
        let (_tmp, a) = marked("./picks");
        let to = tempfile::tempdir().unwrap();
        going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            let raf = a.raf().unwrap();
            steps.rename(raf, &going.at(raf)).unwrap();
            fs::remove_file(going.at(raf)).unwrap();
            fs::write(going.at(raf), "theirs").unwrap();
            let error = steps.undo(io::Error::other("no room")).to_string();
            assert!(error.contains("a.raf is left there"), "{error}");
            assert_eq!(fs::read_to_string(going.at(raf)).unwrap(), "theirs");
        });
    }

    #[test]
    fn an_undo_never_moves_a_file_that_another_app_put_there() {
        for no_safe_rename in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            hooks::NO_SAFE_RENAME.set(no_safe_rename);
            going(&a, to.path(), |going| {
                let mut steps = Steps::default();
                for file in a.images() {
                    steps.rename(file, &going.at(file)).unwrap();
                }
                let theirs = tmp.path().join("theirs");
                fs::write(&theirs, "theirs").unwrap();
                fs::rename(&theirs, to.path().join("a.raf")).unwrap();
                let error = steps.undo(io::Error::other("no room")).to_string();
                assert!(error.contains("a.raf is left there"), "{error}");
            });
            assert_eq!(names(tmp.path()), ["a.jpg", "a.xmp"]);
            assert_eq!(all(to.path()), [("a.raf".into(), "theirs".into())]);
        }
    }

    #[test]
    fn an_undo_reads_the_new_sidecar_again_once_its_hidden() {
        let tmp = folder(&[("a.raf", ""), ("a.xmp", &OTHER_APP.replace("RATING", "2"))]);
        mark(tmp.path(), "./picks");
        let a = photo(tmp.path(), "a");
        let to = tempfile::tempdir().unwrap();
        going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            going
                .add_sidecar(&mut steps, &mut going.new_sidecar().unwrap())
                .unwrap();
            // As long as before and with the same time, by an app that has the file open.
            let mut open = fs::File::options()
                .write(true)
                .open(to.path().join("a.xmp"))
                .unwrap();
            let new = going.text.unwrap().replace("\"2\"", "\"4\"");
            hooks::on_hide(move |_| {
                let saved = open.metadata().unwrap().modified().unwrap();
                std::io::Write::write_all(&mut open, new.as_bytes()).unwrap();
                open.set_modified(saved).unwrap();
            });
            let error = steps.undo(io::Error::other("no room")).to_string();
            assert!(error.contains("a.xmp is left there"), "{error}");
        });
        let text = fs::read_to_string(to.path().join("a.xmp")).unwrap();
        assert!(text.contains("\"4\""));
    }

    #[test]
    fn a_sidecar_goes_again_when_a_move_with_no_safe_rename_fails() {
        let tmp = folder(&[
            ("a.raf", "a.raf"),
            ("a.xmp", &OTHER_APP.replace("RATING", "2")),
        ]);
        mark(tmp.path(), "./picks");
        let a = photo(tmp.path(), "a");
        let (to, before) = (tempfile::tempdir().unwrap(), all(tmp.path()));
        hooks::NO_SAFE_RENAME.set(true);
        going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            going
                .add_sidecar(&mut steps, &mut going.new_sidecar().unwrap())
                .unwrap();
            steps
                .rename(a.raf().unwrap(), &going.at(a.raf().unwrap()))
                .unwrap();
            assert_eq!(names(to.path()), ["a.raf", "a.xmp"]);
            let error = steps.undo(io::Error::other("no room"));
            assert_eq!(error.to_string(), "no room");
        });
        assert!(names(to.path()).is_empty());
        assert_eq!(all(tmp.path()), before);
    }
}
