//! Carries out a photo's mark (D-03). Nothing else in Cerno moves a photo.
//!
//! A photo's RAF, JPEG and sidecar go together. When one of them can't, those that went come back,
//! and the photo keeps its mark. No file ever takes the place of another. Each photo's files are
//! checked against what the plan showed just before they go, since another app, or another Cerno, may
//! have changed them since.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::file::{self, TempFile, folder_of, rename_new};
use crate::pairing::Photo;
use crate::settings::folder_problem;
use crate::sidecar::{self, Sidecar};
use crate::xmp::{self, Mark};

/// The extensions of a photo's files and its sidecar.
const RAF: &[&str] = &["raf"];
const JPG: &[&str] = &["jpg", "jpeg"];
const ALL: &[&str] = &["raf", "jpg", "jpeg", "xmp"];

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
    for path in photo.files().chain([sidecar_path.as_path()]) {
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
    make_folder(&folder, to.starts_with("./")).map_err(|e| about(&folder, e))?;
    if fs::canonicalize(&folder)? == fs::canonicalize(from)? {
        // It's there already.
        sidecar::write_locked(photo, |old| xmp::with_mark(old, None))?;
        return Ok(Moved { folder, left: None });
    }
    // One with the same base name would pair up with this photo, or give it its sidecar.
    if let Some(taken) = any_of(&folder, photo, ALL)? {
        return Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!("{} already has {}", folder.display(), name(&taken)),
        ));
    }
    let text = xmp::with_mark(Some(&sidecar.text), None)?;
    let going = Going {
        photo,
        folder: &folder,
        sidecar: (&sidecar_path, &sidecar),
        text: text.as_deref(),
    };
    let left = going.rename()?;
    Ok(Moved { folder, left })
}

/// Gives the photo's sidecar when its files and its mark are still as the plan has them.
fn check(photo: &Photo, mark: &Mark) -> io::Result<(PathBuf, Sidecar)> {
    sidecar::refuse_duplicate(photo)?;
    for file in photo.files() {
        fs::symlink_metadata(file).map_err(|e| about(file, e))?;
    }
    // The other file of a pair may have come since the scan, and would be left behind.
    let folder = folder_of(photo.files().next().expect("a photo has a file"));
    for (file, extensions) in [(photo.raf(), RAF), (photo.jpg(), JPG)] {
        if file.is_none()
            && let Some(new) = any_of(folder, photo, extensions)?
        {
            let why = format!("{} has come since the plan was made", name(&new));
            return Err(io::Error::other(why));
        }
    }
    let found = sidecar::find(photo)?;
    match found {
        Some(found) if xmp::mark(&found.1.text)?.as_ref() == Some(mark) => Ok(found),
        _ => Err(io::Error::other("its mark has changed")),
    }
}

/// What `folder` has with the photo's base name and one of these extensions, in any letter case.
fn any_of(folder: &Path, photo: &Photo, extensions: &[&str]) -> io::Result<Option<PathBuf>> {
    for ext in extensions {
        if let Some(path) = sidecar::any_case(folder, photo.base(), ext)? {
            return Ok(Some(path));
        }
    }
    Ok(None)
}

/// The folder a mark's `to` stands for, for a photo in the folder `from`.
fn target_folder(to: &str, from: &Path, home: Option<&Path>) -> io::Result<PathBuf> {
    if folder_problem(to).is_some() {
        let why = format!("photos can't be moved to the folder \"{to}\"");
        return Err(io::Error::new(io::ErrorKind::InvalidInput, why));
    }
    // A second `/` would make what's joined a full path of its own.
    let inside = |folder: &Path, rest: &str| folder.join(rest.trim_start_matches('/'));
    if let Some(rest) = to.strip_prefix("./") {
        Ok(inside(from, rest))
    } else if let Some(rest) = to.strip_prefix("~/") {
        let home = home.ok_or_else(|| io::Error::other("there is no home folder"))?;
        Ok(inside(home, rest))
    } else {
        Ok(PathBuf::from(to))
    }
}

/// Makes `folder` when it isn't there, and with `parents`, the folders it's in.
fn make_folder(folder: &Path, parents: bool) -> io::Result<()> {
    if fs::metadata(folder).is_ok_and(|meta| meta.is_dir()) {
        return Ok(());
    }
    if parents {
        fs::create_dir_all(folder)?;
    } else {
        match fs::create_dir(folder) {
            // Another Cerno made it.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && folder.is_dir() => {}
            other => other?,
        }
    }
    file::sync_folder(folder);
    Ok(())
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
        let gone = self.add_sidecar(&mut steps, sidecar).and_then(|()| {
            (self.photo.files()).try_for_each(|file| steps.rename(file, &self.at(file)))
        });
        gone.map_err(|e| steps.undo(e))?;
        file::sync_folder(&self.at(self.sidecar.0));
        Ok(self.remove_sidecar())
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
        new.map_or(Ok(()), |new| steps.add(new, &self.at(self.sidecar.0)))
    }

    /// Deletes the old sidecar, now that the photo is elsewhere. Gives why when it can't.
    fn remove_sidecar(&self) -> Option<String> {
        let (path, old) = self.sidecar;
        let why = match sidecar::remove(path, old) {
            Ok(true) => return None,
            Ok(false) => io::Error::other("it changed while Cerno moved the photo"),
            Err(e) => e,
        };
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
    },
    /// A new file. What it was made from is still there.
    Added(PathBuf),
}

impl Steps {
    fn rename(&mut self, from: &Path, to: &Path) -> io::Result<()> {
        rename_new(from, to).map_err(|e| about(from, e))?;
        self.0.push(Step::Renamed {
            from: from.to_owned(),
            to: to.to_owned(),
        });
        Ok(())
    }

    fn add(&mut self, new: TempFile, to: &Path) -> io::Result<()> {
        new.place(to).map_err(|e| about(to, e))?;
        self.0.push(Step::Added(to.to_owned()));
        Ok(())
    }

    /// Puts everything back after `error`, the last one first. Gives the error, with the files that
    /// couldn't go back and where they are.
    fn undo(&mut self, error: io::Error) -> io::Error {
        let mut stuck = Vec::new();
        for step in self.0.drain(..).rev() {
            let (at, back) = match &step {
                Step::Renamed { from, to } => (to, rename_new(to, from)),
                Step::Added(at) => (at, fs::remove_file(at)),
            };
            match back {
                Ok(()) => file::sync_folder(at),
                Err(e) => stuck.push(format!("{} is left there: {e}", at.display())),
            }
        }
        if stuck.is_empty() {
            return error;
        }
        io::Error::other(format!("{error}. {}", stuck.join(". ")))
    }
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
    fn a_photo_whose_other_file_came_since_the_plan_stays() {
        for (first, second) in [("a.raf", "a.JPG"), ("a.jpg", "a.raf")] {
            let tmp = folder(&[(first, "")]);
            mark(tmp.path(), "./picks");
            let a = photo(tmp.path(), "a");
            fs::write(tmp.path().join(second), "").unwrap();
            let error = fails(tmp.path(), &a, "./picks");
            assert!(error.to_string().contains("has come since"), "{error}");
        }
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
}
