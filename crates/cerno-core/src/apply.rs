//! Carries out a photo's mark (D-03). Nothing else in Cerno moves a photo.
//!
//! A photo's RAF, JPEG and sidecar go together. When one of them can't, those that went come back,
//! and the photo keeps its mark. No file ever takes the place of another. Each photo's files are
//! checked against what the plan showed just before they go, since another app, or another Cerno, may
//! have changed them since.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::file::{
    self, Held, Id, Renamed, TempFile, Went, exists, folder_of, remove_when, rename_new,
    rename_only,
};
use crate::mounts::missing_disk;
use crate::pairing::Photo;
use crate::settings::folder_problem;
use crate::sidecar::{self, Sidecar};
use crate::xmp::{self, Mark};

/// A photo that was moved.
#[derive(Debug)]
pub struct Moved {
    /// The folder it's in now.
    pub folder: PathBuf,
    /// What couldn't be deleted from its old folder, and why. The photo is whole in the new one.
    pub left: Option<String>,
}

/// Moves the photo's files to `to`, the folder its move mark holds, and takes the mark out of its
/// sidecar. A crop, a turn and what other apps wrote stay in it.
///
/// A folder that starts with `./` is inside the photo's own folder, and is made when it isn't there.
/// So is the last part of a full path, or of one from `home`, the user's home folder. Its other parts
/// have to be there, so that nothing is moved to the place of a disk that isn't connected.
///
/// After an error, the files are where they were, unless its text says otherwise.
pub fn move_photo(photo: &Photo, to: &str, home: Option<&Path>) -> io::Result<Moved> {
    let _writing = sidecar::lock();
    move_locked(photo, to, home)
}

/// Does what `move_photo` does, for a caller that holds the sidecar lock. Another Cerno doesn't share
/// the lock, so this can't count on it to keep the files as they are.
fn move_locked(photo: &Photo, to: &str, home: Option<&Path>) -> io::Result<Moved> {
    let mark = Mark::Move(to.to_owned());
    let (sidecar_path, sidecar) = check(photo, &mark)?;
    // A link may hold a path that starts at its own folder, so it would lead nowhere from another.
    for path in photo.images().chain([sidecar_path.as_path()]) {
        if fs::symlink_metadata(path)?.is_symlink() {
            let why = "it's a link to another file, and Cerno doesn't move links";
            return Err(about(path, io::Error::new(io::ErrorKind::Unsupported, why)));
        }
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
    let left = move_into(photo, &folder, &mark, (&sidecar_path, &sidecar))
        .inspect_err(|_| remove_made(&made))?;
    Ok(Moved { folder, left })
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
    going.rename()
}

/// An error when `folder` has a file with the photo's base name, besides the photo's `own` ones there. It
/// would pair up with this photo, or give it its sidecar.
fn refuse_company(photo: &Photo, folder: &Path, own: &[PathBuf]) -> io::Result<()> {
    let id = |path: &Path| fs::symlink_metadata(path).map(|meta| Id::of_meta(&meta));
    for ext in ["raf", "jpg", "jpeg", "xmp"] {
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
    sidecar::refuse_duplicate(photo)?;
    for file in photo.images() {
        let meta = fs::symlink_metadata(file).map_err(|e| about(file, e))?;
        if !meta.is_file() && !meta.is_symlink() {
            let why = io::Error::new(io::ErrorKind::InvalidInput, "it isn't a file any more");
            return Err(about(file, why));
        }
    }
    // A file that a new scan would pair instead, or as well, would be left behind. One that sorts after
    // the photo's own is a photo by itself (D-72).
    let folder = folder_of(photo.images().next().expect("a photo has a file"));
    for (own, extensions) in [(photo.raf(), &["raf"][..]), (photo.jpg(), &["jpg", "jpeg"])] {
        for ext in extensions {
            if let Some(found) = sidecar::file_named(folder, photo.base(), ext)?
                && own.is_none_or(|own| found.file_name() < own.file_name())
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

fn mark_changed() -> io::Error {
    io::Error::other("its mark has changed")
}

/// The folder a mark's `to` stands for, for a photo in the folder `from`.
fn target_folder(to: &str, from: &Path, home: Option<&Path>) -> io::Result<PathBuf> {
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

fn missing_folder(folder: &Path, why: &str) -> io::Error {
    let why = format!("{} isn't {why}", folder.display());
    io::Error::new(io::ErrorKind::NotFound, why)
}

/// Makes `folder` when it isn't there, and with `parents`, the folders it's in. Gives the ones it made,
/// each before those inside it.
fn make_folder(folder: &Path, parents: bool) -> io::Result<Vec<PathBuf>> {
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
        let sidecar = self.new_sidecar()?;
        let mut steps = Steps::default();
        let gone = (self.add_sidecar(&mut steps, sidecar))
            .and_then(|()| {
                (self.photo.images()).try_for_each(|file| steps.rename(file, &self.at(file)))
            })
            .and_then(|()| self.refuse_newcomers())
            .and_then(|()| self.sync());
        gone.map_err(|e| match self.went_elsewhere(&steps) {
            true => std::mem::take(&mut steps).stay(e, Vec::new()),
            false => steps.undo(e),
        })?;
        Ok(self.remove_sidecar())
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
    fn add_sidecar(&self, steps: &mut Steps, new: Option<TempFile>) -> io::Result<()> {
        match (new, self.text) {
            (Some(new), Some(text)) => steps.add(new, &self.at(self.sidecar.0), text),
            _ => Ok(()),
        }
    }

    /// Deletes the old sidecar, now that the photo is elsewhere. Gives why when it can't.
    fn remove_sidecar(&self) -> Option<String> {
        let (path, old) = self.sidecar;
        let why = match sidecar::remove(path, old) {
            Ok(true) => return None,
            Ok(false) => io::Error::other("it changed while Cerno moved the photo"),
            Err(e) => e,
        };
        // Its delete would have made sure of the renames there.
        file::sync_folder(path);
        Some(about(path, why).to_string())
    }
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
    /// The new sidecar, which holds `text`. The old one is still there.
    Added {
        at: PathBuf,
        held: Held,
        text: String,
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

    fn add(&mut self, new: TempFile, to: &Path, text: &str) -> io::Result<()> {
        let held = new.place(to).map_err(|e| about(to, e))?;
        self.0.push(Step::Added {
            at: to.to_owned(),
            held,
            text: text.to_owned(),
        });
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
        let mut photo_stuck = false;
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
                // The photo's file that is left there needs its crop and its turn.
                Step::Added { at, .. } if photo_stuck => {
                    stuck.push(format!("{} is left with it", at.display()));
                }
                Step::Added { at, held, text } => match remove_added(&at, held, &text) {
                    Ok(()) => file::sync_folder(&at),
                    Err(e) => stuck.push(format!("{} is left there: {e}", at.display())),
                },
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

/// Deletes the new sidecar at `path`, as long as no other app has changed it. Its time alone wouldn't
/// tell on a disk that keeps it to the second.
fn remove_added(path: &Path, held: Held, text: &str) -> io::Result<()> {
    let same = |path: &Path| match sidecar::read(path)? {
        Some(now) if now.text != text => Err(io::Error::other("it changed in the meantime")),
        _ => Ok(()),
    };
    same(path)?;
    remove_when(path, held, same)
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
    use crate::file::hooks;
    use crate::sidecar::tests::{OTHER_APP, folder, names, photo};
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
        let moved = move_photo(&a, "./picks", None).unwrap();
        assert_eq!(moved.folder, tmp.path().join("picks"));
        assert_eq!(moved.left, None);
        let file = |name: &str| (format!("picks/{name}"), name.to_owned());
        assert_eq!(all(tmp.path()), [file("a.jpg"), file("a.raf")]);
    }

    #[test]
    fn the_sidecar_goes_along_and_loses_only_its_mark() {
        let theirs = OTHER_APP.replace("RATING", "3");
        let theirs = xmp::with_orientation(Some(&theirs), Some(6))
            .unwrap()
            .unwrap();
        let tmp = folder(&[("a.raf", ""), ("a.XMP", &theirs)]);
        mark(tmp.path(), "./picks");
        move_photo(&photo(tmp.path(), "a"), "./picks", None).unwrap();
        assert_eq!(paths(tmp.path()), ["picks/a.XMP", "picks/a.raf"]);
        let now = fs::read_to_string(tmp.path().join("picks/a.XMP")).unwrap();
        assert_eq!(now, theirs);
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
            let moved = move_photo(&a, to, Some(there)).unwrap();
            let folder = folder.unwrap_or_else(|| {
                let inside = to.trim_start_matches(['.', '/']);
                tmp.path().join(inside)
            });
            assert_eq!(moved.folder, folder, "{to}");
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
        let moved = move_photo(&photo(tmp.path(), "a"), &to, None).unwrap();
        assert_eq!(moved.left, None);
        assert_eq!(names(tmp.path()), ["a.raf"]);
    }

    #[test]
    fn a_taken_name_moves_nothing_and_overwrites_nothing() {
        for taken in ["a.raf", "a.jpg", "a.xmp", "a.RAF", "a.jpeg", "a.Xmp"] {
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
        for (first, second) in [("a.raf", "a.JPG"), ("a.jpg", "a.raf"), ("a.jpg", "a.jpeg")] {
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
    fn a_duplicate_never_moves() {
        let tmp = folder(&[("a.jpg", ""), ("a.jpeg", "")]);
        mark(tmp.path(), "./picks");
        let photos = crate::scan_folder(tmp.path()).unwrap();
        let duplicate = photos.iter().find(|p| p.is_duplicate()).unwrap();
        fails(tmp.path(), duplicate, "./picks");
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

    /// The ways a photo goes.
    const WAYS: &[Way] = &[|going| going.rename()];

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
                .add_sidecar(&mut steps, going.new_sidecar().unwrap())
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
                .add_sidecar(&mut steps, going.new_sidecar().unwrap())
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
            // Either one may give way, but the photo is whole in one place, and only there.
            let picks = tmp.path().join("picks");
            let places = [tmp.path(), &picks, to[0].path(), to[1].path()];
            let files = |dir: &Path| {
                let both = ["a.raf", "a.jpg"].map(|f| dir.join(f));
                both.into_iter().filter(|f| f.is_file()).count()
            };
            let mut held: Vec<usize> = places.map(files).to_vec();
            held.sort();
            assert_eq!(held, [0, 0, 0, 2], "round {round}, {won:?}");
            assert!(won.iter().filter(|won| **won).count() <= 1, "round {round}");
        }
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
        for only_copies in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            hooks::ONLY_COPIES.set(only_copies);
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
        for only_copies in [false, true] {
            let (tmp, a) = marked("./picks");
            let to = tempfile::tempdir().unwrap();
            hooks::ONLY_COPIES.set(only_copies);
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
                .add_sidecar(&mut steps, going.new_sidecar().unwrap())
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

    /// As on a disk that can only copy, where the new sidecar isn't the file it was written as.
    #[test]
    fn a_copied_sidecar_goes_again_when_the_move_fails() {
        let tmp = folder(&[
            ("a.raf", "a.raf"),
            ("a.xmp", &OTHER_APP.replace("RATING", "2")),
        ]);
        mark(tmp.path(), "./picks");
        let a = photo(tmp.path(), "a");
        let (to, before) = (tempfile::tempdir().unwrap(), all(tmp.path()));
        hooks::ONLY_COPIES.set(true);
        going(&a, to.path(), |going| {
            let mut steps = Steps::default();
            going
                .add_sidecar(&mut steps, going.new_sidecar().unwrap())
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
