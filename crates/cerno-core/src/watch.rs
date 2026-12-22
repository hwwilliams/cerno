//! Follows a folder tree after its scan, so what other apps add, remove or change shows (D-103).
//!
//! The system says which files something happened to, a few times for each. Those are gathered for a
//! moment, and then their folders are read again. That way it doesn't matter what the system says
//! happened, or in which order. A new file is held back until whatever writes it is done.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant, SystemTime};

use notify::event::{AccessKind, AccessMode, ModifyKind, RenameMode};
use notify::{Event, EventKind, EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};

use crate::file::Stamp;
use crate::network::is_network;
use crate::pairing::{FileType, Photo, file_type, pair};
use crate::scan::{Folder, is_hidden, list, walk_files};
use crate::stream::{Out, Update, key, send_times};

/// How long changes are gathered before the folders are read again. After a read that took long, as
/// of a huge folder, it's longer, so a copy into it doesn't keep a core busy.
const GATHER: Duration = Duration::from_millis(200);

/// A file that hasn't changed for this long counts as whole, and one missing for this long as gone.
/// Some apps save a file by deleting it and writing it again.
const SETTLE: Duration = Duration::from_secs(1);

/// A scan looks for half-written files only in folders where a file was added this lately. That
/// saves a look at each file of an older shoot.
const FILLED_LATELY: Duration = Duration::from_secs(600);

/// A photo that another app changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The photo as it is now.
    pub photo: Photo,
    /// Its RAF or its JPEG changed, came or went. Otherwise only its sidecar did.
    pub files: bool,
}

/// Why Cerno can't see every change in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwatched {
    /// The tree is on a network drive. The system tells only what this computer changes there.
    Network,
    /// The system won't watch some or all of the folders, and why.
    Failed(String),
}

/// What the thread that follows the tree hears.
#[derive(Debug)]
pub(crate) enum Message {
    /// Something happened to a file or a folder. `whole` says that a file there was closed after
    /// writing, or renamed into place.
    Seen {
        path: PathBuf,
        whole: bool,
    },
    /// The system lost count, so anything may have changed.
    Lost,
    /// Cerno itself changed what these folders hold, and is done.
    ReadAgain(Vec<PathBuf>),
    Stop,
}

/// Scans the tree under `root` as a plain scan does, then follows it until the scan is cancelled.
/// `send` is the other end of `heard`.
pub(crate) fn run(root: &Path, out: &Out, send: Sender<Message>, heard: &Receiver<Message>) {
    let mut follower = Follower::new(root, out, Watching::new(root, send));
    if follower.scan() {
        follower.follow(heard);
    }
}

/// The system's watch on the tree's folders.
struct Watching {
    watcher: Option<RecommendedWatcher>,
    failed: Option<String>,
}

impl Watching {
    fn new(root: &Path, send: Sender<Message>) -> Watching {
        let mut kinds = EventKindMask::CREATE
            | EventKindMask::REMOVE
            | EventKindMask::MODIFY_NAME
            | EventKindMask::ACCESS_CLOSE;
        // Linux says when a file is closed, so it needn't tell of each write before that.
        if cfg!(target_os = "macos") {
            kinds |= EventKindMask::MODIFY_DATA;
        }
        let config = notify::Config::default()
            .with_event_kinds(kinds)
            .with_follow_symlinks(false);
        let root = root.to_path_buf();
        let hear = move |event| {
            for message in messages(&root, event) {
                let _ = send.send(message);
            }
        };
        match RecommendedWatcher::new(hear, config) {
            Ok(watcher) => Watching {
                watcher: Some(watcher),
                failed: None,
            },
            Err(e) => Watching {
                watcher: None,
                failed: failure(&e),
            },
        }
    }

    /// Watches `folder`, before it's read, so nothing that changes in between is missed. Linux
    /// watches one folder at a time, and leaving that to `notify` would hide which ones failed. A
    /// watch on the top folder covers the whole tree on macOS.
    fn add(&mut self, folder: &Path, top: bool) {
        let mode = match cfg!(target_os = "macos") {
            true if !top => return,
            true => RecursiveMode::Recursive,
            false => RecursiveMode::NonRecursive,
        };
        // Once one failed, as when the system's limit is reached, the others would too.
        if self.failed.is_none()
            && let Some(watcher) = &mut self.watcher
            && let Err(e) = watcher.watch(folder, mode)
        {
            self.failed = failure(&e);
        }
    }

    fn remove(&mut self, folder: &Path) {
        if let Some(watcher) = &mut self.watcher
            && !cfg!(target_os = "macos")
        {
            // It fails when the watch went with its folder.
            let _ = watcher.unwatch(folder);
        }
    }
}

/// Why folders can't be watched. None for a folder that is gone or can't be opened, since the tree
/// shows that already.
fn failure(error: &notify::Error) -> Option<String> {
    use io::ErrorKind::{NotFound, PermissionDenied};
    match &error.kind {
        notify::ErrorKind::PathNotFound => None,
        notify::ErrorKind::Io(e) if matches!(e.kind(), NotFound | PermissionDenied) => None,
        notify::ErrorKind::Io(e) => Some(e.to_string()),
        notify::ErrorKind::MaxFilesWatch => {
            Some("the system's limit on watched folders is reached".to_owned())
        }
        _ => Some(error.to_string()),
    }
}

/// What an event says, without the hidden files and folders (D-73, D-74).
fn messages(root: &Path, event: notify::Result<Event>) -> Vec<Message> {
    let event = match event {
        Ok(event) if !event.need_rescan() => event,
        _ => return vec![Message::Lost],
    };
    let whole = match event.kind {
        // Its two halves come on their own too.
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => return Vec::new(),
        EventKind::Modify(ModifyKind::Name(_))
        | EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        _ => false,
    };
    let shown = |path: &PathBuf| {
        path.strip_prefix(root)
            .is_ok_and(|under| !under.iter().any(is_hidden))
    };
    let paths = event.paths.into_iter().filter(shown);
    paths.map(|path| Message::Seen { path, whole }).collect()
}

/// Whether `time` is less than `within` away from now. A network drive's clock may be ahead.
fn is_recent(time: Option<SystemTime>, within: Duration) -> bool {
    let away = |time| match SystemTime::now().duration_since(time) {
        Ok(ago) => ago,
        Err(ahead) => ahead.duration(),
    };
    time.is_some_and(|time| away(time) < within)
}

/// A file that something happened to, until it's whole or gone.
struct Unsettled {
    /// The file as last looked at. None when it's missing.
    stamp: Option<Stamp>,
    /// When it was first seen like that.
    since: Instant,
    /// Whatever wrote it closed it, or renamed it into place.
    whole: bool,
    /// It changed after the scan read its folder. Otherwise it was only new enough at the time that
    /// it might.
    changed: bool,
}

impl Unsettled {
    fn new(path: &Path, whole: bool, changed: bool) -> Unsettled {
        Unsettled {
            stamp: Stamp::of(path),
            since: Instant::now(),
            whole,
            changed,
        }
    }

    /// Looks at the file again.
    fn look(&mut self, path: &Path) {
        let stamp = Stamp::of(path);
        if stamp != self.stamp {
            self.stamp = stamp;
            self.since = Instant::now();
            self.changed = true;
        }
    }

    fn is_settled(&self) -> bool {
        self.whole && self.stamp.is_some() || self.since.elapsed() >= SETTLE
    }
}

/// The files and folders that a pass takes as they are.
struct Whole {
    settled: HashMap<PathBuf, Unsettled>,
    /// The folders Cerno asked to read again.
    folders: Vec<PathBuf>,
}

impl Whole {
    fn has(&self, path: &Path) -> bool {
        self.settled.contains_key(path) || self.folders.iter().any(|f| path.starts_with(f))
    }
}

/// The files that may still be being written.
#[derive(Default)]
struct Files(HashMap<PathBuf, Unsettled>);

impl Files {
    /// Whether the new file at `path` has to wait until it's whole.
    fn holds(&mut self, path: &Path) -> bool {
        if self.0.contains_key(path) {
            return true;
        }
        // Written so lately that word of it may still be on its way.
        let file = Unsettled::new(path, false, true);
        let recent = is_recent(file.stamp.and_then(|stamp| stamp.modified), SETTLE);
        if recent {
            self.0.insert(path.to_path_buf(), file);
        }
        recent
    }

    /// Keeps an eye on those of a scanned folder's files that were written just now.
    fn note(&mut self, folder: &Path, files: &[PathBuf]) {
        let filled = Stamp::of(folder).and_then(|stamp| stamp.modified);
        if !is_recent(filled, FILLED_LATELY) {
            return;
        }
        for path in files.iter().filter(|path| file_type(path).is_some()) {
            let file = Unsettled::new(path, false, false);
            if is_recent(file.stamp.and_then(|stamp| stamp.modified), SETTLE) {
                // One heard of already keeps what was heard.
                self.0.entry(path.clone()).or_insert(file);
            }
        }
    }
}

/// Keeps the window's tree true to the disk.
struct Follower<'a> {
    root: &'a Path,
    out: &'a Out,
    watching: Watching,
    /// The photos of each folder, as sent.
    folders: BTreeMap<PathBuf, Vec<Photo>>,
    /// What was heard since the last pass, and whether a file there is whole.
    seen: HashMap<PathBuf, bool>,
    /// Everything has to be looked at again.
    lost: bool,
    /// The folders Cerno asked to read again since the last pass.
    again: Vec<PathBuf>,
    /// The folders to read again.
    dirty: BTreeSet<PathBuf>,
    files: Files,
    /// The unsettled files, as sent.
    unsettled: HashSet<PathBuf>,
    /// The photos' sort times have been sent. A tree of one folder needs none (D-32).
    timed: bool,
    /// The window knows that not every change can be seen.
    said: bool,
}

impl<'a> Follower<'a> {
    fn new(root: &'a Path, out: &'a Out, watching: Watching) -> Follower<'a> {
        Follower {
            root,
            out,
            watching,
            folders: BTreeMap::new(),
            seen: HashMap::new(),
            lost: false,
            again: Vec::new(),
            dirty: BTreeSet::new(),
            files: Files::default(),
            unsettled: HashSet::new(),
            timed: false,
            said: false,
        }
    }

    /// Reads the whole tree, and sends what a plain scan does. Returns false when the scan was
    /// cancelled or the top folder can't be read.
    fn scan(&mut self) -> bool {
        let (root, out) = (self.root, self.out);
        let (watching, folders) = (&mut self.watching, &mut self.folders);
        let (unsettled, sent) = (&mut self.files, &mut self.unsettled);
        let add_and_list = |folder: &Path| {
            watching.add(folder, folder == root);
            list(folder)
        };
        let walked = walk_files(root, add_and_list, |path, files| {
            if let Ok(files) = &files {
                unsettled.note(&path, files);
                // Before the photos, so none is taken for damaged.
                if unsettled.0.len() != sent.len() {
                    *sent = unsettled.0.keys().cloned().collect();
                    out.send(Update::Unsettled(sent.clone()));
                }
            }
            let folder = read_folder(path, files.map(pair), folders);
            match out.send(Update::Folder(folder)) {
                true => ControlFlow::Continue(()),
                false => ControlFlow::Break(()),
            }
        });
        if let Err(e) = walked {
            out.send(Update::Failed(e));
            return false;
        }
        self.out.send(Update::Listed)
            && self.say_unwatched(is_network(root))
            && self.send_times(Vec::new())
            && self.out.send(Update::Done)
    }

    /// Takes in what is heard, until the scan is cancelled.
    fn follow(&mut self, heard: &Receiver<Message>) {
        let mut gather = GATHER;
        loop {
            // With no file to look at again, nothing needs doing until something happens.
            if self.files.0.is_empty() && !heard.recv().is_ok_and(|message| self.hear(message)) {
                return;
            }
            let until = Instant::now() + gather;
            while let Some(left) = until.checked_duration_since(Instant::now()) {
                match heard.recv_timeout(left) {
                    Ok(message) => {
                        if !self.hear(message) {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => break,
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            let began = Instant::now();
            if !self.pass() {
                return;
            }
            gather = GATHER.max(4 * began.elapsed());
        }
    }

    /// Returns false when it's time to stop.
    fn hear(&mut self, message: Message) -> bool {
        match message {
            // The last word on a file counts, since it may be written again.
            Message::Seen { path, whole } => _ = self.seen.insert(path, whole),
            Message::Lost => self.lost = true,
            Message::ReadAgain(folders) => self.again.extend(folders),
            Message::Stop => return false,
        }
        true
    }

    /// Looks at what was heard of, and sends what changed. Returns false when the scan was cancelled.
    fn pass(&mut self) -> bool {
        self.sort_seen();
        for (path, file) in &mut self.files.0 {
            file.look(path);
        }
        let mut whole = Whole {
            settled: HashMap::new(),
            folders: std::mem::take(&mut self.again),
        };
        let settled = (self.files.0).extract_if(|path, file| file.is_settled() || whole.has(path));
        whole.settled = settled.collect();
        for path in whole.settled.keys() {
            // Those held back can join their folder now.
            self.dirty.extend(self.known(path));
        }

        let mut reread = Vec::new();
        let (mut gone, mut new) = (Vec::new(), Vec::new());
        for folder in std::mem::take(&mut self.dirty) {
            let old = &self.folders[&folder];
            let subfolders = self.subfolders(&folder);
            match list(&folder) {
                Ok(listing) => {
                    let now: HashSet<_> = listing.dirs.iter().collect();
                    gone.extend(subfolders.iter().filter(|sub| !now.contains(sub)).cloned());
                    let known: HashSet<_> = subfolders.iter().collect();
                    new.extend(
                        (listing.dirs.iter())
                            .filter(|sub| !known.contains(sub))
                            .cloned(),
                    );
                    let files = taken_in(&mut self.files, old, listing.files, &whole);
                    reread.push((folder, Ok(pair(files))));
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && folder != self.root => {
                    gone.push(folder);
                }
                Err(e) => {
                    gone.extend(subfolders);
                    reread.push((folder, Err(e)));
                }
            }
        }

        // Those gone first. One that was renamed is still the same folder to the system, and
        // watching it by its old name would go on under the new one.
        for folder in gone {
            self.forget(&folder);
            if !self.out.send(Update::Gone(folder)) {
                return false;
            }
        }
        let mut added = Vec::new();
        for folder in new {
            self.add(&folder, &whole, &mut added);
        }
        let mut updates = Vec::new();
        // The photos that weren't there before, or have other files than before.
        let mut photos: Vec<Photo> = added.iter().flat_map(Folder::photos).cloned().collect();
        updates.extend(added.into_iter().map(Update::Folder));
        for (folder, now) in reread {
            // Gone meanwhile, with a folder over it.
            let Some(old) = self.folders.get(&folder) else {
                continue;
            };
            if let Ok(now) = &now {
                if now == old && !old.is_empty() {
                    continue;
                }
                let before: HashMap<_, _> = old.iter().map(|photo| (key(photo), photo)).collect();
                let is_new = |photo: &&Photo| before.get(&key(photo)) != Some(photo);
                photos.extend(now.iter().filter(is_new).cloned());
            }
            let folder = read_folder(folder, now, &mut self.folders);
            updates.push(Update::Reread(folder));
        }
        let changes = self.changes(&whole.settled);
        photos.extend(changes.iter().filter(|c| c.files).map(|c| c.photo.clone()));

        // The times first, so each photo goes straight to its place.
        self.send_times(photos)
            && updates.into_iter().all(|update| self.out.send(update))
            && (changes.is_empty() || self.out.send(Update::Changed(changes)))
            && self.send_unsettled()
            && self.say_unwatched(false)
    }

    /// Sorts what was heard into files to look at and folders to read again.
    fn sort_seen(&mut self) {
        if std::mem::take(&mut self.lost) {
            let photos = self.folders.values().flatten();
            let files = photos.flat_map(|p| [p.jpg(), p.raf(), p.sidecar()]);
            for file in files.flatten() {
                self.seen.entry(file.to_path_buf()).or_insert(false);
            }
            self.dirty.extend(self.folders.keys().cloned());
        }
        for folder in &self.again {
            let over = |folder| Some(folder).filter(|f| self.folders.contains_key(*f));
            // A new one comes in with the folder that holds it.
            self.dirty
                .extend(over(folder).cloned().or_else(|| self.known(folder)));
        }
        for (path, whole) in std::mem::take(&mut self.seen) {
            let is_known = self.folders.contains_key(&path);
            if is_known || std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                if is_known {
                    // It may be another folder by the same name, which isn't watched yet.
                    self.watching.add(&path, path == self.root);
                    self.dirty.insert(path.clone());
                }
                self.dirty.extend(self.known(&path));
            } else if file_type(&path).is_some() {
                self.dirty.extend(self.known(&path));
                match self.files.0.get_mut(&path) {
                    Some(file) => {
                        file.whole = whole;
                        file.changed = true;
                    }
                    None => {
                        let file = Unsettled::new(&path, whole, true);
                        self.files.0.insert(path, file);
                    }
                }
            }
        }
    }

    /// The nearest folder over `path` that the window has.
    fn known(&self, path: &Path) -> Option<PathBuf> {
        let mut over = path.ancestors().skip(1);
        over.find(|folder| self.folders.contains_key(*folder))
            .map(Path::to_path_buf)
    }

    /// The folders directly in `folder` that the window has.
    fn subfolders(&self, folder: &Path) -> Vec<PathBuf> {
        let under = self.under(folder);
        under
            .filter(|path| path.parent() == Some(folder))
            .cloned()
            .collect()
    }

    /// `folder` and every folder under it that the window has.
    fn under<'b>(&'b self, folder: &'b Path) -> impl Iterator<Item = &'b PathBuf> {
        // Paths sort by their parts, so these come one after another.
        self.folders
            .range(folder.to_path_buf()..)
            .map(|(path, _)| path)
            .take_while(move |path| path.starts_with(folder))
    }

    /// Drops `folder` and every folder under it.
    fn forget(&mut self, folder: &Path) {
        let under: Vec<_> = self.under(folder).cloned().collect();
        for path in under {
            self.watching.remove(&path);
            self.folders.remove(&path);
        }
    }

    /// Reads a new folder and every folder under it.
    fn add(&mut self, folder: &Path, whole: &Whole, added: &mut Vec<Folder>) {
        let (watching, folders) = (&mut self.watching, &mut self.folders);
        let unsettled = &mut self.files;
        let add_and_list = |folder: &Path| {
            watching.add(folder, false);
            list(folder)
        };
        let walked = walk_files(folder, add_and_list, |path, files| {
            let photos = files.map(|files| pair(taken_in(unsettled, &[], files, whole)));
            added.push(read_folder(path, photos, folders));
            ControlFlow::Continue(())
        });
        match walked {
            // It's gone already.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => added.push(read_folder(folder.to_path_buf(), Err(e), folders)),
            Ok(()) => {}
        }
    }

    /// The photos that the settled files belong to.
    fn changes(&self, settled: &HashMap<PathBuf, Unsettled>) -> Vec<Change> {
        let mut changes: BTreeMap<&Path, Change> = BTreeMap::new();
        for (path, _) in settled.iter().filter(|(_, file)| file.changed) {
            let photos = path.parent().and_then(|folder| self.folders.get(folder));
            let (Some(photos), Some(base)) = (photos, path.file_stem()) else {
                continue;
            };
            let files = !matches!(file_type(path), Some(FileType::Xmp));
            for photo in named(photos, base) {
                if let Some(key) = key(photo) {
                    let photo = photo.clone();
                    let change = Change {
                        photo,
                        files: false,
                    };
                    changes.entry(key).or_insert(change).files |= files;
                }
            }
        }
        changes.into_values().collect()
    }

    /// Sends the sort times of `photos`, or of every photo when none has been sent. Returns false
    /// when the scan was cancelled.
    fn send_times(&mut self, mut photos: Vec<Photo>) -> bool {
        if self.folders.len() < 2 {
            // Read afresh if a second folder comes.
            self.timed = false;
            return !self.out.cancelled();
        }
        if !std::mem::replace(&mut self.timed, true) {
            photos = self.folders.values().flatten().cloned().collect();
        }
        send_times(&photos, self.out)
    }

    fn send_unsettled(&mut self) -> bool {
        let now: HashSet<PathBuf> = self.files.0.keys().cloned().collect();
        if now == self.unsettled {
            return true;
        }
        self.unsettled = now.clone();
        self.out.send(Update::Unsettled(now))
    }

    /// Says, once, that not every change can be seen.
    fn say_unwatched(&mut self, network: bool) -> bool {
        let failed = self.watching.failed.clone().map(Unwatched::Failed);
        let Some(why) = failed.or(network.then_some(Unwatched::Network)) else {
            return true;
        };
        std::mem::replace(&mut self.said, true) || self.out.send(Update::Unwatched(why))
    }
}

/// The photos with this base name. `photos` are in the order `pair` gives them.
fn named<'a>(photos: &'a [Photo], base: &OsStr) -> &'a [Photo] {
    let start = photos.partition_point(|photo| photo.base() < base);
    let end = photos.partition_point(|photo| photo.base() <= base);
    &photos[start..end]
}

/// The folder to send for `path`, with its photos or why it can't be read. Keeps the photos in
/// `folders`.
fn read_folder(
    path: PathBuf,
    photos: io::Result<Vec<Photo>>,
    folders: &mut BTreeMap<PathBuf, Vec<Photo>>,
) -> Folder {
    let (photos, error) = match photos {
        Ok(photos) => (photos, None),
        Err(e) => (Vec::new(), Some(e)),
    };
    folders.insert(path.clone(), photos.clone());
    match error {
        None => Folder::new(path, photos),
        Some(e) => Folder::unreadable(path, e),
    }
}

/// The files of a folder that make up its photos now. A new file that may be only half there is left
/// out, and one that went missing just now is still in.
fn taken_in(
    unsettled: &mut Files,
    old: &[Photo],
    mut listed: Vec<PathBuf>,
    whole: &Whole,
) -> Vec<PathBuf> {
    let files = old.iter().flat_map(|p| [p.jpg(), p.raf(), p.sidecar()]);
    let mut old: HashSet<&Path> = files.flatten().collect();
    listed.retain(|path| {
        // Taken out of the old ones, which leaves those that went missing.
        let is_old = old.remove(path.as_path());
        file_type(path).is_some() && (is_old || whole.has(path) || !unsettled.holds(path))
    });
    let missing = old
        .into_iter()
        .filter(|path| unsettled.0.contains_key(*path));
    listed.extend(missing.map(Path::to_path_buf));
    listed
}

#[cfg(test)]
mod tests {
    use std::fs::{self, File};
    use std::io::Write;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::stream::{Scan, Scanned};

    /// A folder holding these files, saved long enough ago to count as whole.
    fn shoot(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for file in files {
            add(tmp.path(), file);
        }
        tmp
    }

    /// Moves a file into place as a file manager does, saved a day ago.
    fn add(root: &Path, file: &str) {
        let path = root.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let hidden = root.join(".moving");
        let day = Duration::from_secs(86_400);
        let made = File::create(&hidden).unwrap();
        made.set_modified(SystemTime::now() - day).unwrap();
        fs::rename(hidden, path).unwrap();
    }

    fn watch(root: &Path) -> Scan {
        let mut scan = Scan::watch(root.to_path_buf(), || {});
        while scan.wait() {}
        scan
    }

    /// Polls until `there` holds.
    fn until(scan: &mut Scan, there: impl Fn(&Scanned) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !there(scan.scanned()) {
            assert!(Instant::now() < deadline, "it never came");
            thread::sleep(Duration::from_millis(5));
            scan.poll();
        }
    }

    /// The photos under `root` in view order, such as "a/x RafJpg".
    fn photos(scanned: &Scanned, root: &Path) -> Vec<String> {
        let view = scanned.view(root).unwrap();
        let photos = view.entries().iter().map(|e| {
            let folder = view.subfolder_of(e).unwrap_or(Path::new(""));
            let name = folder.join(e.photo().base());
            format!("{} {:?}", name.display(), e.photo().kind())
        });
        photos.collect()
    }

    /// Polls until a change comes for the photo with this base name.
    fn change(scan: &mut Scan, base: &str) -> Change {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            assert!(Instant::now() < deadline, "no change came");
            scan.poll();
            let mut changes = scan.take_changes().into_iter();
            if let Some(change) = changes.find(|c| c.photo.base() == base) {
                return change;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn photos_and_folders_that_come_join_the_tree_and_a_pair_is_completed() {
        let tmp = shoot(&["b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        add(root, "a.jpg");
        add(root, "b.raf");
        add(root, "notes.txt");
        until(&mut scan, |s| photos(s, root) == ["a Jpg", "b RafJpg"]);
        // A whole folder comes, with one in it, and then more photos in both.
        add(root, ".elsewhere/x/c.jpg");
        fs::rename(root.join(".elsewhere"), root.join("new")).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
        add(root, "new/d.jpg");
        add(root, "new/x/e.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 5);
        assert_eq!(scan.scanned().tree().unwrap().total_subfolders(), 2);
    }

    #[test]
    fn a_new_photo_comes_with_its_time_so_it_goes_straight_to_its_place() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        // The first subfolder, so the photo there already needs its time too.
        add(root, "sub/b.jpg");
        let timed = |s: &Scanned| {
            let photos = s.view(root).unwrap();
            let mut photos = photos.entries().iter().map(|e| e.photo());
            photos.all(|photo| s.time(photo).is_some())
        };
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 2);
        assert!(timed(scan.scanned()));
        add(root, "c.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
        assert!(timed(scan.scanned()));
    }

    #[test]
    fn photos_and_folders_that_go_leave_the_tree() {
        let tmp = shoot(&[
            "a.jpg",
            "b.raf",
            "b.jpg",
            "c.jpg",
            "sub/d.jpg",
            "sub/x/e.jpg",
        ]);
        let root = tmp.path();
        let mut scan = watch(root);
        fs::remove_file(root.join("a.jpg")).unwrap();
        fs::remove_file(root.join("b.jpg")).unwrap();
        fs::rename(root.join("sub/x"), root.join("y")).unwrap();
        fs::rename(root.join("c.jpg"), root.join(".c.jpg")).unwrap();
        until(&mut scan, |s| {
            photos(s, root).len() == 3 && photos(s, &root.join("y")) == ["e Jpg"]
        });
        assert!(photos(scan.scanned(), root).contains(&"b Raf".to_owned()));
        // The renamed folder is watched by its new name.
        add(root, "y/f.jpg");
        until(&mut scan, |s| photos(s, &root.join("y")).len() == 2);
        fs::remove_dir_all(root.join("sub")).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_subfolders() == 1);
        // The top folder itself.
        fs::remove_dir_all(root).unwrap();
        until(&mut scan, |s| s.tree().unwrap().error().is_some());
        assert_eq!(scan.scanned().tree().unwrap().total_photos(), 0);
    }

    #[test]
    fn a_file_still_being_written_waits_until_its_whole() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        let mut file = File::create(root.join("b.jpg")).unwrap();
        let began = Instant::now();
        while began.elapsed() < SETTLE + 3 * GATHER {
            file.write_all(b"more").unwrap();
            scan.poll();
            assert_eq!(photos(scan.scanned(), root), ["a Jpg"]);
            thread::sleep(Duration::from_millis(20));
        }
        drop(file);
        until(&mut scan, |s| photos(s, root) == ["a Jpg", "b Jpg"]);
        assert!(change(&mut scan, "b").files);
    }

    #[test]
    fn a_file_written_as_the_folder_is_scanned_is_unsettled_for_a_moment() {
        let tmp = shoot(&["old.jpg"]);
        let root = tmp.path();
        File::create(root.join("new.jpg")).unwrap();
        let mut scan = watch(root);
        let is_unsettled = |s: &Scanned, name: &str| {
            let photos = s.tree().unwrap().photos();
            let photo = photos.iter().find(|p| p.base() == name).unwrap();
            s.is_unsettled(photo)
        };
        assert!(is_unsettled(scan.scanned(), "new"));
        assert!(!is_unsettled(scan.scanned(), "old"));
        until(&mut scan, |s| !is_unsettled(s, "new"));
        assert_eq!(scan.take_changes(), [], "nothing wrote it since");
    }

    #[test]
    fn changed_files_and_sidecars_are_told_apart() {
        let tmp = shoot(&["a.raf", "a.jpg", "a.xmp", "b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        fs::write(root.join("a.xmp"), b"other").unwrap();
        assert!(!change(&mut scan, "a").files);
        fs::write(root.join("a.raf"), b"other").unwrap();
        assert!(change(&mut scan, "a").files);
        fs::write(root.join("b.xmp"), b"new").unwrap();
        let b = change(&mut scan, "b");
        assert!(!b.files);
        assert_eq!(b.photo.sidecar(), Some(root.join("b.xmp").as_path()));
        fs::remove_file(root.join("b.xmp")).unwrap();
        assert_eq!(change(&mut scan, "b").photo.sidecar(), None);
    }

    #[test]
    fn a_file_deleted_and_written_again_never_leaves() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        fs::remove_file(root.join("a.jpg")).unwrap();
        let removed = Instant::now();
        while removed.elapsed() < 2 * GATHER {
            scan.poll();
            assert_eq!(photos(scan.scanned(), root).len(), 2);
            thread::sleep(Duration::from_millis(5));
        }
        fs::write(root.join("a.jpg"), b"again").unwrap();
        assert!(change(&mut scan, "a").files);
        assert_eq!(photos(scan.scanned(), root).len(), 2);
    }

    /// A follower whose watch failed, which has scanned `root`. Gives what it sent too.
    fn unwatched(root: &Path, test: impl FnOnce(&mut Follower, &Receiver<Update>)) {
        let (tx, sent) = mpsc::channel();
        let out = Out::new(tx, || {}, Arc::new(AtomicBool::new(false)));
        let watching = Watching {
            watcher: None,
            failed: Some("no more".to_owned()),
        };
        let mut follower = Follower::new(root, &out, watching);
        assert!(follower.scan());
        test(&mut follower, &sent);
    }

    #[test]
    fn a_tree_that_cant_be_watched_says_so_once_and_can_be_read_again() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        unwatched(root, |follower, sent| {
            let said = |update: &Update| matches!(update, Update::Unwatched(Unwatched::Failed(why)) if why == "no more");
            assert_eq!(sent.try_iter().filter(said).count(), 1);
            // Cerno moves a photo to a new folder, and writes its sidecar there.
            fs::create_dir(root.join("sub/picks")).unwrap();
            fs::rename(root.join("a.jpg"), root.join("sub/picks/a.jpg")).unwrap();
            fs::write(root.join("sub/picks/a.xmp"), b"").unwrap();
            follower.hear(Message::ReadAgain(vec![
                root.to_path_buf(),
                root.join("sub/picks"),
            ]));
            assert!(follower.pass());
            assert!(follower.folders[root].is_empty());
            let moved = &follower.folders[&root.join("sub/picks")];
            assert_eq!(moved.len(), 1);
            assert!(moved[0].sidecar().is_some(), "it isn't held back");
            assert!(!sent.try_iter().any(|update| said(&update)));
        });
    }

    #[test]
    fn when_the_system_loses_count_everything_is_looked_at_again() {
        let tmp = shoot(&["a.jpg", "sub/b.raf", "sub/b.xmp"]);
        let root = tmp.path();
        unwatched(root, |follower, sent| {
            add(root, "sub/c.jpg");
            follower.hear(Message::Lost);
            assert!(follower.pass());
            assert_eq!(follower.folders[&root.join("sub")].len(), 2);
            thread::sleep(SETTLE);
            assert!(follower.pass());
            let changes = sent.try_iter().filter_map(|update| match update {
                Update::Changed(changes) => Some(changes),
                _ => None,
            });
            let changes: Vec<_> = changes.flatten().collect();
            assert_eq!(changes.len(), 2);
            assert!(changes.iter().all(|change| change.files));
        });
    }

    #[test]
    fn hidden_files_and_halves_of_a_rename_are_left_out() {
        let seen = |kind, paths: &[&str]| {
            let mut event = Event::new(kind);
            event.paths = paths.iter().map(PathBuf::from).collect();
            let seen = messages(Path::new("/.top/s"), Ok(event)).into_iter();
            seen.map(|message| match message {
                Message::Seen { path, whole } => (path.display().to_string(), whole),
                other => panic!("{other:?}"),
            })
            .collect::<Vec<_>>()
        };
        let name = |mode| EventKind::Modify(ModifyKind::Name(mode));
        let hidden = ["/.top/s/.cerno-1-0.tmp", "/.top/s/.Trash-1/a.jpg"];
        assert_eq!(seen(name(RenameMode::To), &hidden), []);
        let both = ["/.top/s/a.jpg", "/.top/s/b.jpg"];
        assert_eq!(seen(name(RenameMode::Both), &both), []);
        let to = seen(name(RenameMode::To), &both[..1]);
        assert_eq!(to, [("/.top/s/a.jpg".to_owned(), true)]);
        let any = seen(EventKind::Any, &["/.top/s"]);
        assert_eq!(any, [("/.top/s".to_owned(), false)]);
        let lost = messages(Path::new("/s"), Err(notify::Error::generic("no")));
        assert!(matches!(lost[..], [Message::Lost]));
    }

    #[test]
    fn a_folder_that_is_gone_or_locked_isnt_said_to_be_unwatched() {
        let error = notify::Error::new;
        let io = |kind| error(notify::ErrorKind::Io(io::Error::from(kind)));
        assert_eq!(failure(&error(notify::ErrorKind::PathNotFound)), None);
        assert_eq!(failure(&io(io::ErrorKind::NotFound)), None);
        assert_eq!(failure(&io(io::ErrorKind::PermissionDenied)), None);
        assert!(failure(&error(notify::ErrorKind::MaxFilesWatch)).is_some());
        assert!(failure(&io(io::ErrorKind::Other)).is_some());
    }

    #[test]
    fn a_dropped_scan_stops_watching() {
        let tmp = shoot(&["a.jpg"]);
        let (tx, rx) = mpsc::channel::<()>();
        // The scan's thread drops this when it ends.
        let mut scan = Scan::watch(tmp.path().to_path_buf(), move || _ = &tx);
        while scan.wait() {}
        drop(scan);
        let ended = rx.recv_timeout(Duration::from_secs(20));
        assert_eq!(ended, Err(RecvTimeoutError::Disconnected));
    }
}
