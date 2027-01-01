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
use rayon::prelude::*;

use crate::file::{Id, Stamp, bring_back, touched_since};
use crate::links::Links;
use crate::network::is_network;
use crate::pairing::{FileType, Photo, file_type, pair};
use crate::scan::{Folder, Listing, is_hidden, list_with, readable, walk_files};
use crate::stream::{BATCH, Out, Update, send_times};

/// How long changes are gathered before the folders are read again. After a read that took long, as
/// of a huge folder, it's longer, so a copy into it doesn't keep a core busy.
const GATHER: Duration = Duration::from_millis(200);

/// A file that hasn't changed for this long counts as whole, and one missing for this long as gone.
/// Some apps save a file by deleting it and writing it again.
const SETTLE: Duration = Duration::from_secs(1);

/// The longest that changes are gathered.
const GATHER_MOST: Duration = Duration::from_secs(2);

/// How long until the folders that can't be read or watched are tried again. It doubles with each
/// try, up to `RETRY_MOST`, so one that stays locked costs next to nothing. After a try that took
/// long, as on a network drive that stopped answering, it's longer, so other changes still get their
/// turn.
const RETRY: Duration = Duration::from_secs(1);

/// The longest until the folders that can't be read or watched are tried again, unless a try takes
/// long.
const RETRY_MOST: Duration = Duration::from_secs(30);

/// How long until Cerno looks again whether the open folder's path still leads to the same folder.
/// It's longer after a look that took long, as on a network drive that stopped answering.
const CHECK: Duration = Duration::from_secs(5);

/// How far the clock of a file system may be behind, for telling what changed since the scan began.
const CLOCK_SLACK: Duration = Duration::from_secs(2);

/// A scan looks for half-written files only in folders where a file was added this lately. That
/// saves a look at each file of an older shoot.
const FILLED_LATELY: Duration = Duration::from_secs(600);

/// A photo that another app changed, or a new one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    /// The photo as it is now.
    pub photo: Photo,
    /// Its RAF, its JPEG or its view-only file changed, came or went, or the photo is new.
    /// Otherwise only its sidecar did.
    pub files: bool,
}

/// Why Cerno can't see every change in the tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unwatched {
    /// The tree is on a network drive. The system tells only what this computer changes there.
    Network,
    /// The system won't watch some or all of the folders, and why. Cerno tries them again by itself.
    Failed(String),
    /// The system won't watch some or all of the folders, and why. Cerno doesn't try them again.
    GaveUp(String),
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
    /// A file's or a folder's permissions, times or other attributes changed. That says nothing of
    /// what it holds.
    Attributes(PathBuf),
    /// The system lost count, so anything may have changed.
    Lost,
    /// Cerno itself changed what these folders hold, and is done.
    ReadAgain(Vec<PathBuf>),
    /// Drives have said more about the files that photos and sidecars link to.
    Answered,
    Stop,
}

/// Scans the tree under `root` as a plain scan does, then follows it until the scan is cancelled.
/// `send` is the other end of `heard`.
pub(crate) fn run(root: &Path, out: &Out, send: Sender<Message>, heard: &Receiver<Message>) {
    run_with(Watching::new(root, send), root, out, heard);
}

fn run_with(watching: Watching, root: &Path, out: &Out, heard: &Receiver<Message>) {
    let mut follower = Follower::new(root, out, watching);
    if follower.scan() {
        follower.follow(heard);
    }
}

/// The system's watch on the tree's folders.
struct Watching {
    root: PathBuf,
    watcher: Option<Box<dyn Watcher + Send>>,
    /// Why the first of the folders that fail can't be watched, or why Cerno watches no more folders.
    failed: Option<Unwatched>,
    /// The folders that can't be watched, each for a reason of its own.
    unwatched: Failing,
    /// Which folder was at each path when it was last listed.
    ids: HashMap<PathBuf, Id>,
    /// When something was last added to the top folder or taken out of it, as of then.
    root_saved: Option<SystemTime>,
    /// The numbers of the drives the tree is on, and whether each is a network drive.
    drives: HashMap<u64, bool>,
    /// The photo files and sidecars that are links, whose files the system says nothing about.
    links: Links,
}

impl Watching {
    fn new(root: &Path, send: Sender<Message>) -> Watching {
        let mut kinds = EventKindMask::CREATE
            | EventKindMask::REMOVE
            | EventKindMask::MODIFY_NAME
            | EventKindMask::MODIFY_META
            | EventKindMask::ACCESS_CLOSE;
        // Linux says when a file is closed, so it needn't tell of each write before that.
        if cfg!(target_os = "macos") {
            kinds |= EventKindMask::MODIFY_DATA;
        }
        let config = notify::Config::default()
            .with_event_kinds(kinds)
            .with_follow_symlinks(false);
        let root = root.to_path_buf();
        let top = root.clone();
        let looked = send.clone();
        let hear = move |event| {
            for message in messages(&top, event) {
                let _ = send.send(message);
            }
        };
        match RecommendedWatcher::new(hear, config) {
            Ok(watcher) => Watching::with(root, looked, Some(Box::new(watcher)), None),
            Err(e) => Watching::with(root, looked, None, failure(&e).map(Unwatched::GaveUp)),
        }
    }

    fn with(
        root: PathBuf,
        send: Sender<Message>,
        watcher: Option<Box<dyn Watcher + Send>>,
        failed: Option<Unwatched>,
    ) -> Watching {
        Watching {
            root,
            watcher,
            failed,
            unwatched: Failing::new(),
            ids: HashMap::new(),
            root_saved: None,
            drives: HashMap::new(),
            links: Links::new(move || _ = send.send(Message::Answered)),
        }
    }

    /// Watches `folder` and then lists it, so nothing that changes in between is missed.
    fn list(&mut self, folder: &Path) -> io::Result<Listing> {
        self.add(folder);
        self.list_watched(folder)
    }

    /// Lists `folder`, which `add` has seen to.
    fn list_watched(&mut self, folder: &Path) -> io::Result<Listing> {
        let listing = list_with(folder, |links| self.links.follow(folder, links));
        if listing.is_err() {
            self.links.remove(folder);
        }
        listing
    }

    /// The stamp of each file, or of the one it links to, in the same order. None when there's no
    /// file, or the drive of the link doesn't answer.
    fn stamps(&mut self, paths: &[PathBuf]) -> Vec<Option<Stamp>> {
        let mut links = Vec::new();
        // None for a link, until all of them are followed at once.
        let own: Vec<Option<Option<Stamp>>> = (paths.iter())
            .map(|path| match std::fs::symlink_metadata(path) {
                Ok(meta) if meta.is_symlink() => {
                    links.push(path.clone());
                    None
                }
                meta => Some(meta.ok().map(|meta| Stamp::of_meta(&meta))),
            })
            .collect();
        let mut followed = self.links.ask(&links).into_iter();
        let mut next = || followed.next()?.1.flatten().as_ref().map(Stamp::of_meta);
        own.into_iter()
            .map(|stamp| stamp.unwrap_or_else(&mut next))
            .collect()
    }

    /// Watches `folder`, and gives whether another folder had its place when it was last listed. One
    /// watched already may have lost its watch, by moving away and back.
    ///
    /// Linux watches one folder at a time, and leaving that to `notify` would hide which ones failed.
    /// On macOS, a watch on the top folder covers the whole tree. Asking for it again changes nothing
    /// while it's the same folder.
    fn add(&mut self, folder: &Path) -> bool {
        // Before the watch. If another folder takes its place in between, `check_root` finds that.
        let meta = std::fs::metadata(folder).ok();
        let covered = cfg!(target_os = "macos") && folder != self.root;
        // One that failed waits for `try_again`, which says that its changes have to be looked for.
        if !covered && !self.unwatched.folders.contains_key(folder) {
            self.watch(folder);
        }
        let Some(meta) = meta else {
            return false;
        };
        let id = Id::of_meta(&meta);
        (self.drives.entry(id.drive)).or_insert_with(|| is_network(folder));
        if folder == self.root {
            self.root_saved = meta.modified().ok();
        }
        let old = self.ids.insert(folder.to_path_buf(), id);
        old.is_some_and(|old| old != id)
    }

    /// Asks the system to watch `folder`, and keeps it to try again when that fails. Gives false
    /// then.
    fn watch(&mut self, folder: &Path) -> bool {
        // Once the system's limit is reached, no other folder can be watched either.
        let gave_up = self.gave_up();
        let Some(watcher) = self.watcher.as_mut().filter(|_| !gave_up) else {
            return false;
        };
        let mode = match cfg!(target_os = "macos") {
            true => RecursiveMode::Recursive,
            false => RecursiveMode::NonRecursive,
        };
        let Err(error) = watcher.watch(folder, mode) else {
            self.unwatched.remove(folder);
            return true;
        };
        let Some(why) = failure(&error) else {
            // One that's back already has to be tried again.
            let is_back = readable(folder).is_ok();
            match is_back {
                true => self.unwatched.insert(folder, error.to_string()),
                false => self.unwatched.remove(folder),
            }
            return !is_back;
        };
        if is_limit(&error) {
            self.unwatched = Failing::new();
            self.failed = Some(Unwatched::GaveUp(why));
        } else {
            // An earlier reason is over when no folder has failed since.
            if self.failed.is_none() || self.unwatched.folders.is_empty() {
                self.failed = Some(Unwatched::Failed(why.clone()));
            }
            self.unwatched.insert(folder, why);
        }
        false
    }

    /// Tries the folders that can't be watched again, when it's time. Gives those that no longer
    /// fail, since anything may have changed there meanwhile.
    fn try_again(&mut self) -> Vec<PathBuf> {
        if !self.unwatched.is_due() {
            return Vec::new();
        }
        let began = Instant::now();
        let mut folders: Vec<PathBuf> = self.unwatched.folders.keys().cloned().collect();
        folders.retain(|folder| self.watch(folder));
        self.unwatched.back_off(began.elapsed());
        folders
    }

    /// Whether Cerno watches no more folders, and tries none again.
    fn gave_up(&self) -> bool {
        matches!(self.failed, Some(Unwatched::GaveUp(_)))
    }

    /// Whether one of the drives is a network drive.
    fn network(&self) -> bool {
        self.drives.values().any(|&network| network)
    }

    fn remove(&mut self, folder: &Path) {
        self.ids.remove(folder);
        self.unwatched.remove(folder);
        self.links.remove(folder);
        self.unwatch(folder);
    }

    fn unwatch(&mut self, folder: &Path) {
        if let Some(watcher) = &mut self.watcher
            && (folder == self.root || !cfg!(target_os = "macos"))
        {
            // It fails when the watch went with its folder.
            let _ = watcher.unwatch(folder);
        }
    }

    /// Forgets the whole tree, which has these `folders`, since the top folder's path leads to another
    /// folder now, or to none.
    fn start_over<'a>(&mut self, folders: impl Iterator<Item = &'a PathBuf>) {
        folders.for_each(|folder| self.unwatch(folder));
        self.ids.clear();
        self.drives.clear();
        self.links.clear();
        self.unwatched = Failing::new();
        // Its watches are free again, but without a watcher there are none.
        if self.watcher.is_some() {
            self.failed = None;
        }
    }

    /// Whether the top folder's path leads to another folder than when it was last listed, or to none.
    /// When that can't be told, as on a drive that doesn't answer, it's the same one.
    fn is_root_other(&self) -> bool {
        use io::ErrorKind::{NotADirectory, NotFound};
        let meta = match std::fs::metadata(&self.root) {
            Ok(meta) => meta,
            Err(e) => return matches!(e.kind(), NotFound | NotADirectory),
        };
        let now = Id::of_meta(&meta);
        let Some(old) = self.ids.get(&self.root) else {
            return true;
        };
        // Some file systems give a folder a new number now and then. Another folder was also last
        // changed at another time. On a network drive, other computers change that too.
        let is_network = self.drives.get(&now.drive).is_some_and(|&network| network);
        let is_same = is_network || meta.modified().ok() == self.root_saved;
        old.drive != now.drive || *old != now && !is_same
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

/// Whether the system's limit on watched folders is reached. On Linux, `notify` makes this of the
/// system's "no space left" (ENOSPC).
fn is_limit(error: &notify::Error) -> bool {
    matches!(error.kind, notify::ErrorKind::MaxFilesWatch)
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
        // From macOS, which goes on telling of a rename for a while after it.
        EventKind::Modify(ModifyKind::Name(RenameMode::Any)) => false,
        EventKind::Modify(ModifyKind::Name(_))
        | EventKind::Access(AccessKind::Close(AccessMode::Write)) => true,
        _ => false,
    };
    let shown = |path: &PathBuf| {
        path.strip_prefix(root)
            .is_ok_and(|under| !under.iter().any(is_hidden))
    };
    let paths = event.paths.into_iter().filter(shown);
    match event.kind {
        EventKind::Modify(ModifyKind::Metadata(_)) => paths.map(Message::Attributes).collect(),
        _ => paths.map(|path| Message::Seen { path, whole }).collect(),
    }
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
    fn new(stamp: Option<Stamp>, whole: bool, changed: bool) -> Unsettled {
        Unsettled {
            stamp,
            since: Instant::now(),
            whole,
            changed,
        }
    }

    /// Takes in the file as it is now.
    fn look(&mut self, stamp: Option<Stamp>) {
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

/// What reading folders again found.
#[derive(Default)]
struct Read {
    /// Those that hold other photos than before, or can't be read any more, and whether another folder
    /// took the place of the one before.
    again: Vec<(Folder, bool)>,
    gone: BTreeSet<PathBuf>,
    new: Vec<PathBuf>,
}

/// The files and folders that a pass takes as they are.
struct Whole {
    settled: HashMap<PathBuf, Unsettled>,
    /// The folders Cerno asked to read again. That goes for the files directly in them.
    folders: HashSet<PathBuf>,
}

impl Whole {
    fn has(&self, path: &Path) -> bool {
        self.settled.contains_key(path) || is_in(path, &self.folders)
    }
}

/// Whether the file at `path` is directly in one of `folders`.
fn is_in(path: &Path, folders: &HashSet<PathBuf>) -> bool {
    path.parent().is_some_and(|folder| folders.contains(folder))
}

/// The files that may still be being written.
#[derive(Default)]
struct Files {
    held: HashMap<PathBuf, Unsettled>,
    /// Their paths, as last sent.
    sent: HashSet<PathBuf>,
}

impl Files {
    /// Whether the new file at `path` has to wait until it's whole.
    fn holds(&mut self, path: &Path, stamp: impl FnOnce() -> Option<Stamp>) -> bool {
        if self.held.contains_key(path) {
            return true;
        }
        // Written so lately that word of it may still be on its way.
        let file = Unsettled::new(stamp(), false, true);
        let recent = file.stamp.is_some_and(|stamp| stamp.is_recent(SETTLE));
        if recent {
            self.held.insert(path.to_path_buf(), file);
        }
        recent
    }

    /// Keeps an eye on those of a scanned folder's files that were written just now.
    fn note(&mut self, folder: &Path, listing: &Listing) {
        if !Stamp::of(folder).is_some_and(|stamp| stamp.is_recent(FILLED_LATELY)) {
            return;
        }
        // Side by side, since a network drive answers slowly.
        let files = listing.files.par_iter();
        let files = files.filter(|path| file_type(path).is_some());
        let recent = files.filter_map(|path| {
            let file = Unsettled::new(listing.stamp(path), false, false);
            let recent = file.stamp.is_some_and(|stamp| stamp.is_recent(SETTLE));
            recent.then(|| (path.clone(), file))
        });
        self.held.extend(recent.collect::<Vec<_>>());
    }

    /// Sends the paths when they aren't those sent last. Returns false when the scan was cancelled.
    fn send(&mut self, out: &Out) -> bool {
        let same = self.held.len() == self.sent.len()
            && self.held.keys().all(|path| self.sent.contains(path));
        if same {
            return true;
        }
        self.sent = self.held.keys().cloned().collect();
        out.send(Update::Unsettled(self.sent.clone()))
    }
}

/// The folders that can't be read, or those that can't be watched. Nothing may be heard when they can
/// be again, so they're tried again after a while, all at once.
struct Failing {
    /// Why each fails.
    folders: HashMap<PathBuf, String>,
    /// When they're next tried.
    at: Instant,
    /// How long the wait for that is.
    wait: Duration,
}

impl Failing {
    fn new() -> Failing {
        Failing {
            folders: HashMap::new(),
            at: Instant::now(),
            wait: RETRY,
        }
    }

    /// Takes in how reading `folder` went. Only the top folder comes here when it's gone, and that one
    /// may come back.
    fn note(&mut self, folder: &Folder) {
        match folder.error() {
            Some(e) => self.insert(folder.path(), e.to_string()),
            None => self.remove(folder.path()),
        }
    }

    fn insert(&mut self, folder: &Path, why: String) {
        let others = self.due();
        if self.folders.insert(folder.to_path_buf(), why).is_none() {
            self.wait_for(RETRY);
            // The others don't wait longer because of this one.
            self.at = others.map_or(self.at, |at| at.min(self.at));
        }
    }

    fn remove(&mut self, folder: &Path) {
        self.folders.remove(folder);
    }

    /// Waits longer than the last time, after a try that took this long.
    fn back_off(&mut self, took: Duration) {
        self.wait_for((2 * self.wait).min(RETRY_MOST).max(4 * took));
    }

    /// When to try again. None when no folder fails.
    fn due(&self) -> Option<Instant> {
        (!self.folders.is_empty()).then_some(self.at)
    }

    fn is_due(&self) -> bool {
        self.due().is_some_and(|at| at <= Instant::now())
    }

    fn wait_for(&mut self, wait: Duration) {
        self.wait = wait;
        self.at = Instant::now() + wait;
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
    /// The files and folders whose attributes changed since the last pass.
    attributes: HashSet<PathBuf>,
    /// Everything has to be looked at again.
    lost: bool,
    /// When the scan began, by the clock of the slowest file system.
    began: SystemTime,
    /// The folders Cerno asked to read again since the last pass.
    again: HashSet<PathBuf>,
    /// The folders to read again.
    dirty: BTreeSet<PathBuf>,
    /// The folders that can't be read, and why, as sent.
    unread: Failing,
    /// When to look again whether the top folder's path leads to the same folder.
    check_at: Instant,
    files: Files,
    /// The photos whose sort times have been sent, by their keys.
    timed: HashSet<PathBuf>,
    /// The keys of the photos whose sort time was read while a file of theirs couldn't be, for lack of
    /// permission. It's read again when their files' permissions change.
    untimed: HashSet<PathBuf>,
    /// What the window was last told about changes that can't be seen.
    said: Option<Unwatched>,
}

impl<'a> Follower<'a> {
    fn new(root: &'a Path, out: &'a Out, watching: Watching) -> Follower<'a> {
        Follower {
            root,
            out,
            watching,
            folders: BTreeMap::new(),
            seen: HashMap::new(),
            attributes: HashSet::new(),
            lost: false,
            began: SystemTime::now() - CLOCK_SLACK,
            again: HashSet::new(),
            dirty: BTreeSet::new(),
            unread: Failing::new(),
            check_at: Instant::now() + CHECK,
            files: Files::default(),
            timed: HashSet::new(),
            untimed: HashSet::new(),
            said: None,
        }
    }

    /// Reads the whole tree, and sends what a plain scan does. Returns false when the scan was
    /// cancelled or the top folder can't be read.
    fn scan(&mut self) -> bool {
        let out = self.out;
        let (watching, folders, held) = (&mut self.watching, &mut self.folders, &mut self.files);
        let unread = &mut self.unread;
        let mut left_hidden = Vec::new();
        let walked = walk_files(
            self.root,
            |folder| {
                let listing = watching.list(folder)?;
                // Before the folder is shown, so it shows with what a kill left hidden in it (#548).
                match bring_back(&listing.hidden_rooms, &mut left_hidden) {
                    true => watching.list_watched(folder),
                    false => Ok(listing),
                }
            },
            |path, listing| {
                if let Ok(listing) = &listing {
                    held.note(&path, listing);
                }
                let folder = Folder::read(path, listing.map(|listing| pair(listing.files)));
                folders.insert(folder.path().to_path_buf(), folder.photos().to_vec());
                unread.note(&folder);
                // The unsettled files before the photos, so none is taken for damaged.
                match held.send(out) && out.send(Update::Folder(folder)) {
                    true => ControlFlow::Continue(()),
                    false => ControlFlow::Break(()),
                }
            },
        );
        if let Err(e) = walked {
            out.send(Update::Failed(e));
            return false;
        }
        (left_hidden.is_empty() || out.send(Update::LeftHidden(left_hidden)))
            && out.send(Update::Listed)
            && self.say_unwatched()
            && self.send_times()
            && out.send(Update::Done)
    }

    /// Takes in what is heard, until the scan is cancelled.
    fn follow(&mut self, heard: &Receiver<Message>) {
        let mut gather = GATHER;
        loop {
            // With no file to look at again, nothing needs doing until something happens, or until
            // it's time to try the folders that can't be read or watched, to check the top folder, or to
            // look at the files that links lead to.
            if self.files.held.is_empty() {
                let due = [
                    self.unread.due(),
                    self.watching.unwatched.due(),
                    self.check_due(),
                    self.watching.links.due(),
                ];
                match next(heard, due.into_iter().flatten().min(), &mut gather) {
                    Ok(message) => {
                        if !self.hear(message) {
                            return;
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
            let until = Instant::now() + gather;
            // What Cerno asks for is done at once.
            while self.again.is_empty()
                && let Some(left) = until.checked_duration_since(Instant::now())
            {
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
            gather = (4 * began.elapsed()).clamp(GATHER, GATHER_MOST);
        }
    }

    /// Returns false when it's time to stop.
    fn hear(&mut self, message: Message) -> bool {
        match message {
            // The last word on a file counts, since it may be written again.
            Message::Seen { path, whole } => _ = self.seen.insert(path, whole),
            Message::Attributes(path) => _ = self.attributes.insert(path),
            Message::Lost => self.lost = true,
            Message::ReadAgain(folders) => self.again.extend(folders),
            // `pass` takes in what they said.
            Message::Answered => {}
            Message::Stop => return false,
        }
        true
    }

    /// Looks at what was heard of, and sends what changed. Returns false when the scan was cancelled.
    fn pass(&mut self) -> bool {
        self.check_root();
        self.watching.links.look();
        // As if the links themselves had changed.
        for link in self.watching.links.take_changed() {
            self.seen.entry(link).or_insert(false);
        }
        if !self.send_linked_times() {
            return false;
        }
        self.sort_seen();
        let held: Vec<PathBuf> = self.files.held.keys().cloned().collect();
        for (path, stamp) in held.iter().zip(self.watching.stamps(&held)) {
            if let Some(file) = self.files.held.get_mut(path) {
                file.look(stamp);
            }
        }
        let folders = std::mem::take(&mut self.again);
        let is_whole =
            |path: &PathBuf, file: &mut Unsettled| file.is_settled() || is_in(path, &folders);
        let settled = self.files.held.extract_if(is_whole).collect();
        let whole = Whole { settled, folders };
        for path in whole.settled.keys().chain(&whole.folders) {
            self.dirty.extend(self.known(path));
        }
        let retry = self.unread.is_due();
        if retry {
            self.dirty.extend(self.unread.folders.keys().cloned());
        }
        let began = Instant::now();
        let read = self.read_dirty(&whole);
        if retry {
            self.unread.back_off(began.elapsed());
        }

        // Those gone first. One that was renamed is still the same folder to the system, and
        // watching it by its old name would go on under the new one.
        for folder in read.gone {
            self.forget(&folder);
            if !self.out.send(Update::Gone(folder)) {
                return false;
            }
        }
        let mut new = Vec::new();
        for folder in read.new {
            // Not one in a folder that's gone meanwhile.
            if folder
                .parent()
                .is_some_and(|p| self.folders.contains_key(p))
            {
                self.add(&folder, &whole, &mut new);
            }
        }
        // Not one that's gone meanwhile, with a folder over it.
        let mut again = read.again;
        again.retain(|(folder, _)| self.folders.contains_key(folder.path()));
        let mut changes = BTreeMap::new();
        let mut read_again = Vec::new();
        for (folder, other) in again.into_iter().chain(new) {
            self.keep(&folder, other, &mut changes);
            read_again.push(folder);
        }
        self.add_changes(&whole.settled, &mut changes);
        let changes: Vec<Change> = changes.into_values().collect();
        for change in changes.iter().filter(|change| change.files) {
            change.photo.key().map(|key| self.timed.remove(key));
        }
        let nothing_new = read_again.is_empty() && changes.is_empty();

        // The times first, so each photo goes straight to its place.
        (nothing_new || self.send_times() && self.out.send(Update::Changed(read_again, changes)))
            && self.send_attributes()
            && self.files.send(self.out)
            && self.say_unwatched()
    }

    /// When to check the top folder. None while it can't be read, since it's tried again then anyway.
    fn check_due(&self) -> Option<Instant> {
        (!self.unread.folders.contains_key(self.root)).then_some(self.check_at)
    }

    /// Looks, when it's time, whether the top folder's path still leads to the same folder, and has the
    /// whole tree read again when it doesn't. The system doesn't say when a drive is mounted over the
    /// folder, or when a folder above it is renamed.
    fn check_root(&mut self) {
        if self.check_due().is_none_or(|at| at > Instant::now()) {
            return;
        }
        let began = Instant::now();
        // `read_dirty` does the rest.
        if self.watching.is_root_other() {
            self.dirty.insert(self.root.to_path_buf());
        }
        self.check_at = Instant::now() + CHECK.max(4 * began.elapsed());
    }

    /// Finds what changed in the folders where it wasn't heard: all of them when the system lost
    /// count, or else those that can be watched again.
    fn find_unheard(&mut self) {
        let mut unheard = self.watching.try_again();
        // Another folder may have taken the place of one under them.
        let under = unheard.iter().flat_map(|folder| self.under(folder));
        let mut under: Vec<PathBuf> = under.cloned().collect();
        // On macOS, one watch covers the whole tree.
        let is_all = cfg!(target_os = "macos") && !unheard.is_empty();
        if std::mem::take(&mut self.lost) || is_all {
            under = self.folders.keys().cloned().collect();
            unheard.clone_from(&under);
        }
        // One may have gone before it was ever read.
        let photos = unheard.iter().filter_map(|path| self.folders.get(path));
        let photos: Vec<&Photo> = photos.flatten().collect();
        let files = photos.par_iter().flat_map_iter(|photo| photo.files());
        let changed = files.filter(|file| touched_since(file, self.began));
        let changed: Vec<_> = changed.map(Path::to_path_buf).collect();
        for file in changed {
            self.seen.entry(file).or_insert(false);
        }
        self.dirty.extend(under);
    }

    /// Sorts what was heard into files to look at and folders to read again.
    fn sort_seen(&mut self) {
        self.find_unheard();
        let mut files = Vec::new();
        for (path, whole) in std::mem::take(&mut self.seen) {
            if self.folders.contains_key(&path) {
                // It may be another folder by the same name, and then those under it are too.
                self.dirty.extend(path.parent().and_then(|p| self.known(p)));
                let under: Vec<_> = self.under(&path).cloned().collect();
                self.dirty.extend(under);
            } else if std::fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_dir()) {
                self.dirty.extend(self.known(&path));
            } else if file_type(&path).is_some() {
                files.push((path, whole));
            }
        }
        // Their folders are read again once they have settled. Those not held yet are stamped
        // together.
        let new: Vec<PathBuf> = (files.iter().map(|(path, _)| path))
            .filter(|path| !self.files.held.contains_key(*path))
            .cloned()
            .collect();
        let stamps = self.watching.stamps(&new);
        for (path, stamp) in new.into_iter().zip(stamps) {
            let file = Unsettled::new(stamp, false, true);
            self.files.held.insert(path, file);
        }
        for (path, whole) in files {
            if let Some(file) = self.files.held.get_mut(&path) {
                file.whole = whole;
                file.changed = true;
            }
        }
    }

    /// Reads the folders in `dirty` again.
    fn read_dirty(&mut self, whole: &Whole) -> Read {
        let mut read = Read::default();
        // With another top folder, every folder under it is another one too.
        let all_other = self.dirty.contains(self.root) && self.watching.is_root_other();
        if all_other {
            self.watching.start_over(self.folders.keys());
            self.dirty.extend(self.folders.keys().cloned());
        }
        for folder in std::mem::take(&mut self.dirty) {
            if self.out.cancelled() {
                break;
            }
            // A file or a link may have taken its place, and the news of that may never come.
            let is_other = |meta: std::fs::Metadata| !meta.is_dir();
            if folder != self.root && std::fs::symlink_metadata(&folder).is_ok_and(is_other) {
                read.gone.insert(folder);
                continue;
            }
            // Tried before it's watched. One unlocked between the two would never be watched.
            if let Some(why) = self.unread.folders.get(&folder)
                && readable(&folder).is_err_and(|e| e.to_string() == *why)
            {
                continue;
            }
            let known = self.subfolders(&folder);
            let other = self.watching.add(&folder) || all_other;
            let photos = match self.watching.list_watched(&folder) {
                Ok(mut listing) => {
                    let dirs = std::mem::take(&mut listing.dirs);
                    let now: HashSet<PathBuf> = dirs.into_iter().collect();
                    read.gone.extend(known.difference(&now).cloned());
                    read.new.extend(now.difference(&known).cloned());
                    let old = &self.folders[&folder];
                    let before = if other { &[][..] } else { old };
                    let photos = pair(taken_in(&mut self.files, before, listing, whole));
                    // An empty one may have been unreadable before.
                    if photos == *old && !old.is_empty() && !other {
                        continue;
                    }
                    Ok(photos)
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound && folder != self.root => {
                    read.gone.insert(folder);
                    continue;
                }
                Err(e) => {
                    // Its watch went with it, or followed it to another place.
                    if e.kind() == io::ErrorKind::NotFound {
                        self.watching.remove(&folder);
                    }
                    read.gone.extend(known);
                    Err(e)
                }
            };
            read.again.push((Folder::read(folder, photos), other));
        }
        read
    }

    /// The nearest folder the window has: `path` itself, or one over it.
    fn known(&self, path: &Path) -> Option<PathBuf> {
        let mut near = path.ancestors();
        near.find(|folder| self.folders.contains_key(*folder))
            .map(Path::to_path_buf)
    }

    /// The folders directly in `folder` that the window has.
    fn subfolders(&self, folder: &Path) -> HashSet<PathBuf> {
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
            self.unread.remove(&path);
            // Another folder may come by this name, with photos taken at other times.
            for photo in self.folders.remove(&path).into_iter().flatten() {
                photo.key().map(|key| self.timed.remove(key));
            }
        }
    }

    /// Reads a new folder and every folder under it into `added`.
    fn add(&mut self, folder: &Path, whole: &Whole, added: &mut Vec<(Folder, bool)>) {
        let (watching, held, out) = (&mut self.watching, &mut self.files, self.out);
        let walked = walk_files(
            folder,
            |folder| watching.list(folder),
            |path, listing| {
                let photos = listing.map(|listing| pair(taken_in(held, &[], listing, whole)));
                added.push((Folder::read(path, photos), false));
                match out.cancelled() {
                    true => ControlFlow::Break(()),
                    false => ControlFlow::Continue(()),
                }
            },
        );
        match walked {
            // It's gone already.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => added.push((Folder::read(folder.to_path_buf(), Err(e)), false)),
            Ok(()) => {}
        }
    }

    /// Keeps what a folder holds now, and adds the photos that are new or have other files to
    /// `changes`. All of them are new when it's another folder than before.
    fn keep(&mut self, folder: &Folder, other: bool, changes: &mut BTreeMap<PathBuf, Change>) {
        self.unread.note(folder);
        let now = folder.photos();
        let old = (self.folders).insert(folder.path().to_path_buf(), now.to_vec());
        let old = old.unwrap_or_default();
        let keyed = |photo| Some((Photo::key(photo)?, photo));
        let mut left: HashMap<&Path, &Photo> = old.iter().filter_map(keyed).collect();
        for (key, photo) in now.iter().filter_map(keyed) {
            let before = left.remove(key).filter(|_| !other);
            if before != Some(photo) {
                let files = !before.is_some_and(|before| before.has_same_files(photo));
                let photo = photo.clone();
                changes.insert(key.to_path_buf(), Change { photo, files });
            }
        }
        // Another photo may come by the same name.
        for key in left.into_keys() {
            self.timed.remove(key);
        }
    }

    /// Adds the photos that the settled files belong to.
    fn add_changes(
        &self,
        settled: &HashMap<PathBuf, Unsettled>,
        changes: &mut BTreeMap<PathBuf, Change>,
    ) {
        for (path, _) in settled.iter().filter(|(_, file)| file.changed) {
            let files = !matches!(file_type(path), Some(FileType::Xmp));
            for photo in self.photos_with(path) {
                if let Some(key) = photo.key() {
                    let photo = photo.clone();
                    let change = Change {
                        photo,
                        files: false,
                    };
                    changes.entry(key.to_path_buf()).or_insert(change).files |= files;
                }
            }
        }
    }

    /// The photos that the file at `path` belongs to. A view-only file is a photo apart from the others
    /// with its name (D-180).
    fn photos_with<'b>(&'b self, path: &'b Path) -> impl Iterator<Item = &'b Photo> {
        let photos = path.parent().and_then(|folder| self.folders.get(folder));
        let alone = matches!(file_type(path), Some(FileType::ViewOnly(_))).then_some(path);
        (photos.zip(path.file_stem()).into_iter())
            .flat_map(|(photos, base)| named(photos, base))
            .filter(move |photo| photo.view_only_file() == alone)
    }

    /// Sends the photos whose files or sidecars had their attributes changed, and those anywhere under a
    /// folder that had. Returns false when the scan was cancelled.
    fn send_attributes(&mut self) -> bool {
        let mut heard = HashMap::new();
        let by_key = |photo: &Photo| Some((photo.key()?.to_path_buf(), photo.clone()));
        for path in std::mem::take(&mut self.attributes) {
            if self.folders.contains_key(&path) {
                // A folder that can't be entered keeps everything under it from being read.
                let photos = self.under(&path).flat_map(|folder| &self.folders[folder]);
                heard.extend(photos.filter_map(by_key));
            } else {
                let photos = self.photos_with(&path);
                let photos = photos.filter(|photo| photo.files().any(|file| file == path));
                heard.extend(photos.filter_map(by_key));
            }
        }
        // A time read without one of the photo's files is read again. The others stay as they are.
        let mut again = false;
        for key in heard.keys().filter(|key| self.untimed.contains(*key)) {
            again |= self.timed.remove(key);
        }
        (heard.is_empty() || self.out.send(Update::Attributes(heard)))
            && (!again || self.send_times())
    }

    /// Sends the sort times that drives have given for linked photos. Returns false when the scan
    /// was cancelled.
    fn send_linked_times(&mut self) -> bool {
        let (times, refused) = self.watching.links.take_times();
        self.untimed.extend(refused);
        times.is_empty() || self.out.send(Update::LinkedTimes(times))
    }

    /// Sends the sort times that haven't been sent. A tree of one folder needs none (D-32). Returns
    /// false when the scan was cancelled.
    fn send_times(&mut self) -> bool {
        if self.folders.len() < 2 {
            return !self.out.cancelled();
        }
        let mut photos = Vec::new();
        // Those with a linked file, which its drive reads.
        let mut linked = Vec::new();
        for photo in self.folders.values().flatten() {
            if let Some(key) = photo.key().filter(|key| !self.timed.contains(*key)) {
                self.timed.insert(key.to_path_buf());
                self.untimed.remove(key);
                match self.watching.links.link_of(photo) {
                    Some(link) => linked.push((link, photo.clone())),
                    None => photos.push(photo.clone()),
                }
            }
        }
        let Some(refused) = send_times(&photos, self.out) else {
            return false;
        };
        self.untimed.extend(refused);
        for batch in linked.chunks(BATCH) {
            if self.out.cancelled() {
                return false;
            }
            self.watching.links.read_times(batch);
            if !self.send_linked_times() {
                return false;
            }
        }
        !self.out.cancelled()
    }

    /// Says that not every change can be seen, once for each reason to say so. That a folder will be
    /// tried again matters least, since on a network drive changes still don't show after that.
    fn say_unwatched(&mut self) -> bool {
        let failed = self.watching.failed.clone();
        let why = match self.watching.network() && !self.watching.gave_up() {
            true => Some(Unwatched::Network),
            false => failed,
        };
        if why == self.said {
            return true;
        }
        self.said.clone_from(&why);
        why.is_none_or(|why| self.out.send(Update::Unwatched(why)))
    }
}

/// Waits for the next message, up to `until` when that's given. `gather` starts over when nothing was
/// said during the last read. Otherwise a copy is still going on, and it stays as long as that read
/// made it.
fn next(
    heard: &Receiver<Message>,
    until: Option<Instant>,
    gather: &mut Duration,
) -> Result<Message, RecvTimeoutError> {
    if let Ok(message) = heard.try_recv() {
        return Ok(message);
    }
    *gather = GATHER;
    match until {
        Some(until) => heard.recv_timeout(until.saturating_duration_since(Instant::now())),
        None => heard.recv().map_err(|_| RecvTimeoutError::Disconnected),
    }
}

/// The photos with this base name. `photos` are in the order `pair` gives them.
fn named<'a>(photos: &'a [Photo], base: &OsStr) -> &'a [Photo] {
    let start = photos.partition_point(|photo| photo.base() < base);
    let end = photos.partition_point(|photo| photo.base() <= base);
    &photos[start..end]
}

/// The files of a folder that make up its photos now. A new file that may be only half there is left
/// out, and one that went missing just now is still in.
fn taken_in(files: &mut Files, old: &[Photo], mut listing: Listing, whole: &Whole) -> Vec<PathBuf> {
    let mut old: HashSet<&Path> = old.iter().flat_map(Photo::files).collect();
    let mut listed = std::mem::take(&mut listing.files);
    listed.retain(|path| {
        // Taken out of the old ones, which leaves those that went missing.
        let is_old = old.remove(path.as_path());
        file_type(path).is_some()
            && (is_old || whole.has(path) || !files.holds(path, || listing.stamp(path)))
    });
    for path in old.into_iter().filter(|path| !whole.has(path)) {
        // It may have gone too lately to be heard of.
        let new = || Unsettled::new(listing.stamp(path), false, true);
        files.held.entry(path.to_path_buf()).or_insert_with(new);
        listed.push(path.to_path_buf());
    }
    listed
}

#[cfg(test)]
pub(crate) mod tests {
    use std::fs::{self, File};
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread;

    use jiff::Timestamp;

    use super::*;
    use crate::export::Found;
    use crate::links::test_drives::Drive;
    use crate::pairing::Kind;
    use crate::sidecar::tests::is_root;
    use crate::stream::{Scan, Scanned};

    /// A folder holding these files, saved long enough ago to count as whole.
    pub(crate) fn shoot(files: &[&str]) -> tempfile::TempDir {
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

    /// Makes `folder` one that was last changed a day ago, as another one that comes in its place
    /// would hardly be.
    fn age(folder: &Path) {
        let day = Duration::from_secs(86_400);
        let folder = File::open(folder).unwrap();
        folder.set_modified(SystemTime::now() - day).unwrap();
    }

    pub(crate) fn watch(root: &Path) -> Scan {
        let mut scan = Scan::watch(root.to_path_buf(), || {});
        while scan.wait() {}
        scan
    }

    /// Waits until macOS has told what happened a moment before `scan` began. It counts as changes.
    fn let_late_news_pass(scan: &mut Scan) {
        if cfg!(target_os = "macos") {
            thread::sleep(3 * SETTLE);
            scan.poll();
            scan.take_changes();
        }
    }

    /// Tries `look` again and again until it gives something.
    #[track_caller]
    pub(crate) fn wait_for<T>(mut look: impl FnMut() -> Option<T>) -> T {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            if let Some(found) = look() {
                return found;
            }
            assert!(Instant::now() < deadline, "it never came");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Polls until `there` holds.
    #[track_caller]
    fn until(scan: &mut Scan, there: impl Fn(&Scanned) -> bool) {
        wait_for(|| {
            scan.poll();
            there(scan.scanned()).then_some(())
        });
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

    /// The sort time of the first photo under `root`.
    fn time(scanned: &Scanned, root: &Path) -> Option<Timestamp> {
        scanned.time(scanned.view(root).unwrap().entries()[0].photo())
    }

    /// Polls until a change comes for the photo with this base name.
    #[track_caller]
    fn change(scan: &mut Scan, base: &str) -> Change {
        wait_for(|| {
            scan.poll();
            let mut changes = scan.take_changes().into_iter();
            changes.find(|c| c.photo.base() == base)
        })
    }

    #[test]
    fn a_file_that_cant_have_its_name_back_is_told() {
        // The other hidden folder has a name that no room of Cerno's has.
        let tmp = shoot(&["a.jpg", ".cerno-1-x.tmp/c.jpg"]);
        let room = tmp.path().join(".cerno-1-2.tmp");
        fs::create_dir(&room).unwrap();
        fs::write(room.join("a.jpg"), "left").unwrap();
        // This one can have its name back, and the scan then shows it.
        fs::write(room.join("b.jpg"), "left").unwrap();
        let mut scan = watch(tmp.path());
        assert_eq!(photos(scan.scanned(), tmp.path()), ["a Jpg", "b Jpg"]);
        assert!(tmp.path().join(".cerno-1-x.tmp/c.jpg").exists());
        assert_eq!(scan.take_left_hidden(), [room.join("a.jpg")]);
        assert_eq!(
            scan.take_left_hidden(),
            Vec::<PathBuf>::new(),
            "it's told once"
        );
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
    }

    #[test]
    fn a_folder_opened_through_a_link_is_followed_too() {
        let tmp = shoot(&["shoot/a.jpg"]);
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(tmp.path().join("shoot"), &link).unwrap();
        let mut scan = watch(&link);
        add(tmp.path(), "shoot/b.jpg");
        until(&mut scan, |s| photos(s, &link).len() == 2);
    }

    #[test]
    fn a_folder_that_takes_the_place_of_another_brings_its_own_times() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        let sub = root.join("sub");
        let old = time(scan.scanned(), &sub).unwrap();
        fs::rename(&sub, root.join(".sub")).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_subfolders() == 0);
        let photo = File::open(root.join(".sub/b.jpg")).unwrap();
        photo.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        fs::rename(root.join(".sub"), &sub).unwrap();
        // The photo may come after the folder, since a file heard of just now is held back.
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 2);
        assert_ne!(time(scan.scanned(), &sub).unwrap(), old);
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
        // macOS also tells what happened a moment before.
        if !cfg!(target_os = "macos") {
            assert_eq!(scan.take_changes(), [], "nothing wrote it since");
        }
    }

    #[test]
    fn changed_files_and_sidecars_are_told_apart() {
        let tmp = shoot(&["a.raf", "a.jpg", "a.xmp", "b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        let_late_news_pass(&mut scan);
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

    #[cfg(unix)]
    #[test]
    fn a_change_of_permissions_alone_isnt_a_change_to_the_photo() {
        use crate::file::tests::set_mode;
        let tmp = shoot(&[
            "a.raf",
            "a.jpg",
            "a.gif",
            "a.xmp",
            "a.jpeg",
            "x/b.jpg",
            "x/y/c.jpg",
        ]);
        let root = tmp.path();
        let mut scan = watch(root);
        let_late_news_pass(&mut scan);
        scan.take_maybe_readable();
        let mut told = |touched: &str, mode, keys: &[&str]| {
            set_mode(&root.join(touched), mode);
            let keys: HashSet<PathBuf> = keys.iter().map(|key| root.join(key)).collect();
            let deadline = Instant::now() + Duration::from_secs(20);
            let mut heard = HashSet::new();
            while !heard.is_superset(&keys) {
                assert!(Instant::now() < deadline, "{touched}: only {heard:?}");
                thread::sleep(Duration::from_millis(5));
                scan.poll();
                heard.extend(scan.take_maybe_readable().into_keys());
            }
            // On macOS, the news of a file goes on telling what happened to it before.
            if cfg!(target_os = "linux") {
                assert_eq!(heard, keys, "{touched}");
                assert_eq!(scan.take_changes(), []);
            }
        };
        told("a.raf", 0o600, &["a.jpeg"]);
        // The sidecar is that of one of the three photos named `a`.
        told("a.xmp", 0o600, &["a.jpeg"]);
        told("a.gif", 0o600, &["a.gif"]);
        told("a.jpg", 0o600, &["a.jpg"]);
        // The system tells of this folder alone, and it also kept the one under it from being read.
        told("x", 0o700, &["x/b.jpg", "x/y/c.jpg"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_sort_time_is_read_again_once_its_file_can_be() {
        use crate::file::tests::set_mode;
        // Root can read any file.
        if is_root() {
            return;
        }
        let tmp = shoot(&["sub/b.jpg"]);
        let root = tmp.path();
        // Both were taken on 2026-12-20, and saved after b, which has no time of its own.
        let [a, c] = ["a.jpg", "sub/c.jpg"].map(|name| root.join(name));
        for path in [&a, &c] {
            fs::write(path, cerno_test_files::camera_jpeg()).unwrap();
            let file = File::options().write(true).open(path).unwrap();
            let half_a_day = Duration::from_secs(43_200);
            file.set_modified(SystemTime::now() - half_a_day).unwrap();
        }
        let b = root.join("sub/b.jpg");
        for path in [&a, &b, &c] {
            set_mode(path, 0o000);
        }
        let mut scan = watch(root);
        let mut order = |names: [&str; 3]| until(&mut scan, |s| photos(s, root) == names);
        order(["sub/b Jpg", "a Jpg", "sub/c Jpg"]);

        set_mode(&b, 0o600);
        set_mode(&a, 0o600);
        order(["a Jpg", "sub/b Jpg", "sub/c Jpg"]);
        // b's time is read in full now, so a new one isn't looked for. macOS may tell of this as a
        // write, which is a reason to look.
        if cfg!(target_os = "linux") {
            let time = SystemTime::now() - Duration::from_secs(365 * 86_400);
            let times = fs::FileTimes::new().set_accessed(time).set_modified(time);
            File::open(&b).unwrap().set_times(times).unwrap();
        }
        // c comes after b's news, so b has been heard of once c has moved.
        set_mode(&c, 0o600);
        order(["a Jpg", "sub/c Jpg", "sub/b Jpg"]);
    }

    #[test]
    fn view_only_files_and_the_photo_with_their_name_change_apart() {
        let tmp = shoot(&["a.jpg", "a.gif", "a.png"]);
        let mut scan = watch(tmp.path());
        let_late_news_pass(&mut scan);
        for file in ["a.gif", "a.png", "a.jpg", "a.gif"] {
            let path = tmp.path().join(file);
            fs::write(&path, b"other").unwrap();
            let change = change(&mut scan, "a");
            assert!(change.files);
            assert_eq!(change.photo.key(), Some(&*path));
        }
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
        let failed = Some(Unwatched::GaveUp("no more".to_owned()));
        let (send, _heard) = mpsc::channel();
        let watching = Watching::with(root.to_path_buf(), send, None, failed);
        let mut follower = Follower::new(root, &out, watching);
        assert!(follower.scan());
        test(&mut follower, &sent);
    }

    #[test]
    fn a_tree_that_cant_be_watched_says_so_once_and_can_be_read_again() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        unwatched(root, |follower, sent| {
            let said = |update: &Update| matches!(update, Update::Unwatched(Unwatched::GaveUp(why)) if why == "no more");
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

    #[cfg(unix)]
    #[test]
    fn a_change_of_permissions_has_the_sort_time_read_at_once() {
        use crate::file::tests::set_mode;
        // Root can read any file.
        if is_root() {
            return;
        }
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let a = root.join("a.jpg");
        set_mode(&a, 0o000);
        unwatched(root, |follower, sent| {
            sent.try_iter().for_each(drop);
            set_mode(&a, 0o600);
            follower.hear(Message::Attributes(a.clone()));
            assert!(follower.send_attributes());
            let read = |update| matches!(update, Update::Times(times) if times[0].0 == a);
            assert!(sent.try_iter().any(read));
        });
    }

    /// The system's watcher, which fails for one folder as long as `why` gives an error.
    struct Refusing {
        watcher: Box<dyn Watcher + Send>,
        folder: PathBuf,
        why: Why,
    }

    /// Makes the error, since one can't be cloned.
    type Why = Arc<Mutex<Option<fn() -> notify::ErrorKind>>>;

    impl Refusing {
        /// Has `watching` fail for `folder` as long as what this gives has an error.
        fn put_in(watching: &mut Watching, folder: &Path) -> Why {
            let why: Why = Arc::new(Mutex::new(Some(drive_error)));
            watching.watcher = Some(Box::new(Refusing {
                watcher: watching.watcher.take().unwrap(),
                folder: folder.to_path_buf(),
                why: why.clone(),
            }));
            why
        }
    }

    impl Watcher for Refusing {
        fn new<F: notify::EventHandler>(_: F, _: notify::Config) -> notify::Result<Self> {
            unreachable!("the tests make it")
        }

        fn watch(&mut self, path: &Path, mode: RecursiveMode) -> notify::Result<()> {
            match *self.why.lock().unwrap() {
                Some(why) if path == self.folder => Err(notify::Error::new(why())),
                _ => self.watcher.watch(path, mode),
            }
        }

        fn unwatch(&mut self, path: &Path) -> notify::Result<()> {
            self.watcher.unwatch(path)
        }

        fn kind() -> notify::WatcherKind {
            RecommendedWatcher::kind()
        }
    }

    /// A drive error, as the system gives it.
    fn drive_error() -> notify::ErrorKind {
        notify::ErrorKind::Io(io::Error::from_raw_os_error(5))
    }

    /// Scans `root` and follows it as `watch` does, but `folder` can't be watched until what this
    /// gives is None.
    fn watch_refusing(root: &Path, folder: &Path) -> (Scan, Why) {
        let (send, heard) = mpsc::channel();
        let mut watching = Watching::new(root, send.clone());
        let why = Refusing::put_in(&mut watching, folder);
        let root = root.to_path_buf();
        let work = move |out: &Out| run_with(watching, &root, out, &heard);
        let mut scan = Scan::spawn(|| {}, Some(send), work);
        while scan.wait() {}
        (scan, why)
    }

    // A Mac watches the whole tree at once, so no folder there fails on its own.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_that_cant_be_watched_doesnt_stop_the_others() {
        let tmp = shoot(&["a/a.jpg", "b/b.jpg", "c/c.jpg"]);
        let root = tmp.path();
        let (mut scan, why) = watch_refusing(root, &root.join("b"));
        assert!(matches!(scan.take_unwatched(), Some(Unwatched::Failed(_))));
        add(root, "c/new.jpg");
        until(&mut scan, |s| photos(s, &root.join("c")).len() == 2);
        // A new folder is watched too.
        add(root, "d/d.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 5);
        add(root, "d/new.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 6);
        // What changed in the folder meanwhile shows once it can be watched, and so does what comes
        // after.
        add(root, "b/new.jpg");
        fs::write(root.join("b/b.jpg"), b"other").unwrap();
        *why.lock().unwrap() = None;
        assert!(change(&mut scan, "b").files);
        until(&mut scan, |s| photos(s, &root.join("b")).len() == 2);
        add(root, "b/newer.jpg");
        until(&mut scan, |s| photos(s, &root.join("b")).len() == 3);
        assert_eq!(scan.take_unwatched(), None, "it's said once");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn photos_under_a_folder_that_can_be_watched_again_dont_change_twice() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let (mut scan, why) = watch_refusing(root, root);
        fs::write(root.join("sub/b.jpg"), b"other").unwrap();
        assert!(change(&mut scan, "b").files);
        fs::write(root.join("a.jpg"), b"other").unwrap();
        *why.lock().unwrap() = None;
        // They'd come together.
        let changes = wait_for(|| {
            scan.poll();
            Some(scan.take_changes()).filter(|changes| !changes.is_empty())
        });
        let bases: Vec<_> = changes.iter().map(|change| change.photo.base()).collect();
        assert_eq!(bases, ["a"]);
    }

    #[test]
    fn an_open_folder_that_cant_be_watched_at_first_is_followed_later() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let (mut scan, why) = watch_refusing(root, root);
        assert!(scan.take_unwatched().is_some());
        add(root, "sub/c.jpg");
        add(root, "d.jpg");
        *why.lock().unwrap() = None;
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 4);
        add(root, "sub/e.jpg");
        add(root, "f.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 6);
        assert_eq!(scan.take_unwatched(), None, "it's said once");
    }

    #[test]
    fn once_the_systems_limit_is_reached_no_folder_is_tried_again() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let (send, _heard) = mpsc::channel();
        let mut watching = Watching::new(root, send);
        let why = Refusing::put_in(&mut watching, root);
        watching.add(root);
        assert!(matches!(watching.failed, Some(Unwatched::Failed(_))));
        assert!(watching.unwatched.due().is_some());
        *why.lock().unwrap() = Some(|| notify::ErrorKind::MaxFilesWatch);
        watching.unwatched.at = Instant::now();
        assert!(watching.try_again().is_empty());
        assert_eq!(watching.unwatched.due(), None);
        *why.lock().unwrap() = None;
        assert!(!watching.watch(root));
        // The watches of a tree that's gone are free again.
        assert!(matches!(watching.failed, Some(Unwatched::GaveUp(_))));
        watching.start_over([root.to_path_buf()].iter());
        assert!(watching.watch(root));
        assert_eq!(watching.failed, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_limit_reached_after_another_failure_is_said_too() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let (mut scan, why) = watch_refusing(root, &root.join("sub"));
        assert!(matches!(scan.take_unwatched(), Some(Unwatched::Failed(_))));
        *why.lock().unwrap() = Some(|| notify::ErrorKind::MaxFilesWatch);
        let said = wait_for(|| {
            scan.poll();
            scan.take_unwatched()
        });
        let limit = "the system's limit on watched folders is reached".to_owned();
        assert_eq!(said, Unwatched::GaveUp(limit));
    }

    #[test]
    fn another_folder_in_place_of_the_open_one_shows_by_itself() {
        // What happens is above the open folder, where the system says nothing of it, as when a drive
        // is mounted over the open one.
        let tmp = shoot(&["a/open/same.jpg", "a/open/old.jpg", "a/open/sub/c.jpg"]);
        for file in ["same.jpg", "new.jpg", "sub/d.jpg", "more/e.jpg"] {
            add(&tmp.path().join("b/open"), file);
        }
        let root = tmp.path().join("a/open");
        age(&root);
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        fs::rename(tmp.path().join("a"), tmp.path().join("z")).unwrap();
        fs::rename(tmp.path().join("b"), tmp.path().join("a")).unwrap();
        assert!(change(&mut scan, "same").files);
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 4);
        let all = ["more/e Jpg", "new Jpg", "same Jpg", "sub/d Jpg"];
        let mut shown = photos(scan.scanned(), &root);
        shown.sort();
        assert_eq!(shown, all);
        // The one there now is watched.
        add(&root, "later.jpg");
        add(&root, "sub/later.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 6);
    }

    #[test]
    fn a_top_folder_with_another_number_is_another_one_only_when_more_differs() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let (send, _heard) = mpsc::channel();
        let mut watching = Watching::new(root, send);
        watching.add(root);
        let now = watching.ids[root];
        // Whatever this computer's temp folder is on.
        watching.drives.insert(now.drive, false);
        assert!(!watching.is_root_other());
        // Another number, as some file systems give the same folder.
        fs::create_dir(root.join("other")).unwrap();
        let other = Id::of(&root.join("other")).unwrap();
        watching.root_saved = fs::metadata(root).unwrap().modified().ok();
        watching.ids.insert(root.to_path_buf(), other);
        assert!(!watching.is_root_other());
        // Changed at another time too.
        watching.root_saved = Some(SystemTime::UNIX_EPOCH);
        assert!(watching.is_root_other());
        // A network drive somewhere else in the tree makes no difference.
        watching.drives.insert(now.drive + 1, true);
        assert!(watching.is_root_other());
        watching.drives.insert(now.drive, true);
        assert!(!watching.is_root_other());
        // Another drive.
        let mut elsewhere = now;
        elsewhere.drive += 1;
        watching.ids.insert(root.to_path_buf(), elsewhere);
        assert!(watching.is_root_other());
    }

    #[test]
    fn another_top_folder_found_early_is_read_whole() {
        let tmp = shoot(&["a/open/a.jpg", "a/open/sub/b.jpg"]);
        add(&tmp.path().join("b/open"), "a.jpg");
        add(&tmp.path().join("b/open"), "sub/c.jpg");
        let root = tmp.path().join("a/open");
        age(&root);
        unwatched(&root, |follower, _sent| {
            fs::rename(tmp.path().join("a"), tmp.path().join("z")).unwrap();
            fs::rename(tmp.path().join("b"), tmp.path().join("a")).unwrap();
            // Cerno asks for the top folder before the next check.
            follower.hear(Message::ReadAgain(vec![root.clone()]));
            assert!(follower.pass());
            let sub = &follower.folders[&root.join("sub")];
            assert_eq!(sub[0].base(), "c");
        });
    }

    #[test]
    fn a_folder_that_came_back_while_it_was_being_watched_is_tried_again() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let (send, _heard) = mpsc::channel();
        let mut watching = Watching::new(root, send);
        let why = Refusing::put_in(&mut watching, root);
        *why.lock().unwrap() = Some(|| notify::ErrorKind::PathNotFound);
        watching.add(root);
        assert_eq!(watching.failed, None, "nothing to say yet");
        assert!(watching.unwatched.due().is_some());
        *why.lock().unwrap() = None;
        watching.unwatched.at = Instant::now();
        assert_eq!(watching.try_again(), [root]);
    }

    #[test]
    fn a_later_failure_has_its_own_reason_once_the_first_is_over() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        let (send, _heard) = mpsc::channel();
        let mut watching = Watching::new(root, send);
        let why = Refusing::put_in(&mut watching, root);
        watching.add(root);
        let first = watching.failed.clone();
        assert!(matches!(first, Some(Unwatched::Failed(_))));
        let other = || notify::ErrorKind::Generic("other".to_owned());
        *why.lock().unwrap() = Some(other);
        watching.unwatched.at = Instant::now();
        assert!(watching.try_again().is_empty());
        assert_eq!(watching.failed, first, "it still fails");
        *why.lock().unwrap() = None;
        watching.unwatched.at = Instant::now();
        assert_eq!(watching.try_again(), [root]);
        *why.lock().unwrap() = Some(other);
        watching.add(root);
        assert_eq!(watching.failed, Some(Unwatched::Failed("other".to_owned())));
    }

    #[test]
    fn a_network_drive_is_said_before_a_folder_thats_tried_again() {
        let tmp = shoot(&["a.jpg"]);
        unwatched(tmp.path(), |follower, sent| {
            sent.try_iter().for_each(drop);
            let mut says = |failed: Unwatched| {
                follower.watching.failed = Some(failed);
                follower.watching.drives.insert(0, true);
                assert!(follower.say_unwatched());
                sent.try_iter().next()
            };
            let failed = says(Unwatched::Failed("why".to_owned()));
            assert!(matches!(
                failed,
                Some(Update::Unwatched(Unwatched::Network))
            ));
            let gave_up = says(Unwatched::GaveUp("why".to_owned()));
            assert!(matches!(
                gave_up,
                Some(Update::Unwatched(Unwatched::GaveUp(_)))
            ));
        });
    }

    #[test]
    fn an_open_folder_is_gone_while_one_above_it_has_another_name() {
        let tmp = shoot(&["a/open/a.jpg", "a/open/sub/b.jpg"]);
        let root = tmp.path().join("a/open");
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        fs::rename(tmp.path().join("a"), tmp.path().join("z")).unwrap();
        let gone = |s: &Scanned| s.tree().unwrap().error().map(io::Error::kind);
        until(&mut scan, |s| gone(s) == Some(io::ErrorKind::NotFound));
        assert_eq!(scan.scanned().tree().unwrap().total_photos(), 0);
        fs::rename(tmp.path().join("z"), tmp.path().join("a")).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 2);
        add(&root, "sub/later.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
    }

    #[test]
    fn a_change_to_a_sidecar_alone_leaves_the_photos_as_they_are() {
        let tmp = shoot(&["a.jpg", "a.xmp", "sub/b.jpg"]);
        let root = tmp.path();
        let mut scan = watch(root);
        let_late_news_pass(&mut scan);
        // Polls until the change comes, and gives whether the photos changed by then.
        let mut write = |name: &str| {
            fs::write(root.join(name), b"other").unwrap();
            let mut changed = false;
            wait_for(|| {
                changed |= scan.poll();
                (!scan.take_changes().is_empty()).then_some(changed)
            })
        };
        assert!(!write("a.xmp"));
        assert!(!write("sub/b.xmp"), "a new one");
        assert!(write("a.jpg"));
    }

    /// A link to a file that another app writes again is news, as the file itself would be (#510).
    #[test]
    fn a_change_to_the_file_a_photo_links_to_is_found() {
        let tmp = shoot(&["shoot/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away/a.jpg"));
        std::os::unix::fs::symlink(&away, root.join("a.jpg")).unwrap();
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        fs::write(&away, b"other").unwrap();
        assert!(change(&mut scan, "a").files);
    }

    /// A link to a file in a folder that can't be entered is left out. It comes once the folder can be,
    /// and a change of the file's own permissions is news too.
    #[cfg(unix)]
    #[test]
    fn a_change_of_the_permissions_behind_a_photo_link_is_found() {
        use crate::file::tests::set_mode;
        if is_root() {
            return;
        }
        let tmp = shoot(&["shoot/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        std::os::unix::fs::symlink(away.join("a.jpg"), root.join("a.jpg")).unwrap();
        set_mode(&away, 0o000);
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        let before = photos(scan.scanned(), &root);
        set_mode(&away, 0o700);
        assert_eq!(before, ["b Jpg"]);
        until(&mut scan, |s| photos(s, &root) == ["a Jpg", "b Jpg"]);
        scan.take_changes();
        set_mode(&away.join("a.jpg"), 0o000);
        assert!(change(&mut scan, "a").files);
    }

    /// A link from `root/name` to the file of that name in `to`.
    fn link(root: &Path, name: &str, to: &Path) {
        std::os::unix::fs::symlink(to.join(name), root.join(name)).unwrap();
    }

    /// The names of the photos under `root`, by name.
    fn names(scanned: &Scanned, root: &Path) -> Vec<String> {
        let mut names = photos(scanned, root);
        names.sort();
        names
    }

    #[test]
    fn a_drive_that_doesnt_answer_holds_up_no_other_news() {
        let tmp = shoot(&["shoot/a.raf", "shoot/sub/c.jpg", "away/a.jpg", "away/d.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        link(&root, "a.jpg", &away);
        let drive = Drive::at(&away);
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        drive.stop();
        // A new photo in the folder that holds the link, which has that folder read again.
        add(&root, "b.jpg");
        until(&mut scan, |s| {
            names(s, &root) == ["a RafJpg", "b Jpg", "sub/c Jpg"]
        });
        // A new link to that drive, and a new time for the pair whose JPEG is there.
        link(&root, "d.jpg", &away);
        fs::write(root.join("a.raf"), b"other").unwrap();
        assert!(change(&mut scan, "a").files);
        fs::write(root.join("sub/c.jpg"), b"other").unwrap();
        assert!(change(&mut scan, "c").files);
        drive.start();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 4);
    }

    #[test]
    fn a_folder_opens_while_the_drive_of_a_link_doesnt_answer() {
        let tmp = shoot(&["shoot/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        link(&root, "a.jpg", &away);
        let drive = Drive::at(&away);
        drive.stop();
        let mut scan = Scan::watch(root.clone(), || {});
        until(&mut scan, Scanned::is_done);
        assert_eq!(names(scan.scanned(), &root), ["b Jpg"]);
        drive.start();
        until(&mut scan, |s| names(s, &root) == ["a Jpg", "b Jpg"]);
    }

    #[test]
    fn a_photo_keeps_every_file_while_the_drive_of_a_link_doesnt_answer() {
        let tmp = shoot(&[
            "shoot/a.raf",
            "shoot/b.jpg",
            "away/a.jpg",
            "away/b.xmp",
            "away/c.jpg",
        ]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        for name in ["a.jpg", "b.xmp", "c.jpg"] {
            link(&root, name, &away);
        }
        // A link to nothing counts too, until its drive says so.
        add(&root, "d.raf");
        std::os::unix::fs::symlink(away.join("none"), root.join("d.jpg")).unwrap();
        let drive = Drive::at(&away);
        drive.stop();
        let mut scan = Scan::watch(root.clone(), || {});
        until(&mut scan, Scanned::is_done);
        // `c` has no file that is here, so it's left out.
        assert_eq!(
            names(scan.scanned(), &root),
            ["a RafJpg", "b Jpg", "d RafJpg"]
        );
        let view = scan.scanned().view(&root).unwrap();
        let b = view.entries().iter().find(|e| e.photo().base() == "b");
        let sidecar = root.join("b.xmp");
        assert_eq!(b.unwrap().photo().sidecar(), Some(sidecar.as_path()));
        drive.start();
        until(&mut scan, |s| {
            names(s, &root) == ["a RafJpg", "b Jpg", "c Jpg", "d Raf"]
        });
    }

    /// The photos whose times were sent since the last call, with whether theirs are linked ones.
    fn times_sent(sent: &Receiver<Update>) -> Vec<(bool, PathBuf)> {
        let times = sent.try_iter().filter_map(|update| match update {
            Update::Times(times) => Some((false, times)),
            Update::LinkedTimes(times) => Some((true, times)),
            _ => None,
        });
        let photos =
            times.flat_map(|(late, times)| times.into_iter().map(move |(key, _)| (late, key)));
        let mut photos: Vec<_> = photos.collect();
        photos.sort();
        photos
    }

    #[test]
    fn the_time_of_a_linked_photo_comes_late_when_its_drive_doesnt_answer() {
        let tmp = shoot(&["shoot/sub/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        link(&root, "a.jpg", &away);
        let drive = Drive::at(&away);
        let (a, b) = (root.join("a.jpg"), root.join("sub/b.jpg"));
        unwatched(&root, |follower, sent| {
            // The time of a linked photo sorts the photos again, whenever it comes.
            assert_eq!(times_sent(sent), [(false, b.clone()), (true, a.clone())]);
            drive.stop();
            follower.timed.clear();
            assert!(follower.send_times());
            assert_eq!(times_sent(sent), [(false, b.clone())]);
            drive.start();
            let late = wait_for(|| {
                assert!(follower.pass());
                Some(times_sent(sent)).filter(|times| !times.is_empty())
            });
            assert_eq!(late, [(true, a.clone())]);
        });
    }

    #[test]
    fn a_held_link_is_stamped_by_its_file_and_a_folder_that_cant_be_listed_has_none() {
        let tmp = shoot(&["shoot/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        link(&root, "a.jpg", &away);
        let (send, _heard) = mpsc::channel();
        let mut watching = Watching::with(root.clone(), send, None, None);
        watching.list_watched(&root).unwrap();
        let stamps = watching.stamps(&[root.join("b.jpg"), root.join("a.jpg"), root.join("c.jpg")]);
        let file = |path: PathBuf| Stamp::of(&path);
        assert!(stamps[1].is_some());
        assert!(stamps == [file(root.join("b.jpg")), file(away.join("a.jpg")), None]);

        assert!(watching.links.due().is_some());
        fs::remove_dir_all(&root).unwrap();
        fs::write(&root, b"").unwrap();
        assert!(watching.list_watched(&root).is_err());
        assert_eq!(watching.links.due(), None);
    }

    /// Word of it that keeps coming doesn't put off the moment it counts as whole.
    #[test]
    fn a_file_held_already_keeps_the_time_it_last_changed() {
        let tmp = shoot(&["a.jpg"]);
        let root = tmp.path();
        unwatched(root, |follower, _| {
            let path = root.join("b.jpg");
            fs::write(&path, b"new").unwrap();
            let seen = || Message::Seen {
                path: path.clone(),
                whole: false,
            };
            follower.hear(seen());
            assert!(follower.pass());
            let since = follower.files.held[&path].since;
            follower.hear(seen());
            assert!(follower.pass());
            assert_eq!(follower.files.held[&path].since, since);
        });
    }

    #[test]
    fn linked_files_on_other_drives_are_still_looked_at() {
        let tmp = shoot(&["shoot/a.jpg", "shoot/b.jpg", "one/a.xmp", "two/b.xmp"]);
        let path = |name| tmp.path().join(name);
        let (root, one, two) = (path("shoot"), path("one"), path("two"));
        link(&root, "a.xmp", &one);
        link(&root, "b.xmp", &two);
        let (one, _two) = (Drive::at(&one), Drive::at(&two));
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        one.stop();
        fs::write(path("two/b.xmp"), b"other").unwrap();
        assert!(!change(&mut scan, "b").files);
    }

    #[test]
    fn a_sidecar_that_is_a_link_to_nothing_shows_as_a_change() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        let mut scan = watch(tmp.path());
        let_late_news_pass(&mut scan);
        std::os::unix::fs::symlink("nowhere", tmp.path().join("a.xmp")).unwrap();
        let change = change(&mut scan, "a");
        assert!(!change.files);
        assert!(crate::read_sidecar(&change.photo).is_err());
    }

    #[test]
    fn a_change_to_the_file_a_sidecar_links_to_is_found() {
        let photos = ["a", "b", "c", "d", "e", "f", "still", "apart/error"];
        let photos = photos.map(|name| format!("shoot/{name}.jpg"));
        let tmp = shoot(&photos.each_ref().map(String::as_str));
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        for file in ["a.xmp", "b.xmp", "d.xmp", "error.xmp", "still.xmp"] {
            add(&away, file);
        }
        add(&root, "sub/other.xmp");
        let link = |to: &Path, name: &str| {
            std::os::unix::fs::symlink(to, root.join(name)).unwrap();
        };
        link(&away.join("a.xmp"), "a.xmp");
        // Through another link.
        std::os::unix::fs::symlink("b.xmp", away.join("link.xmp")).unwrap();
        link(&away.join("link.xmp"), "b.xmp");
        // To nothing yet.
        link(&away.join("c.xmp"), "c.xmp");
        link(&away.join("d.xmp"), "d.xmp");
        // To a file in a folder that's watched, by another name than the photo's.
        link(Path::new("sub/other.xmp"), "e.xmp");
        link(&away.join("error.xmp"), "apart/error.xmp");
        link(&away.join("still.xmp"), "still.xmp");
        fs::write(away.join("f.xmp"), b"older").unwrap();
        link(&away.join("f.xmp"), "f.xmp");
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);

        // By an app that keeps the time it was saved. The clock of a file system moves in steps of a few
        // milliseconds, so this goes on until the change is in a later step than the file.
        let f = away.join("f.xmp");
        let before = Found::at(&f).unwrap();
        let saved = fs::metadata(&f).unwrap().modified().unwrap();
        wait_for(|| {
            let mut kept = File::options().write(true).open(&f).unwrap();
            kept.write_all(b"other").unwrap();
            kept.set_modified(saved).unwrap();
            (Found::at(&f).unwrap() != before).then_some(())
        });
        for file in ["a.xmp", "b.xmp", "c.xmp"] {
            fs::write(away.join(file), b"other").unwrap();
        }
        fs::remove_file(away.join("d.xmp")).unwrap();
        // A link to itself gives an error, as a drive that doesn't answer does. It's in a folder of its own,
        // since the others have theirs read again.
        fs::remove_file(away.join("error.xmp")).unwrap();
        std::os::unix::fs::symlink("error.xmp", away.join("error.xmp")).unwrap();
        fs::write(root.join("sub/other.xmp"), b"other").unwrap();
        let mut changed = BTreeMap::new();
        let deadline = Instant::now() + Duration::from_secs(20);
        while changed.len() < 6 {
            assert!(Instant::now() < deadline, "only these came: {changed:?}");
            thread::sleep(Duration::from_millis(5));
            scan.poll();
            for change in scan.take_changes() {
                assert!(!change.files);
                let base = change.photo.base().to_string_lossy().into_owned();
                changed.insert(base, change.photo.sidecar().is_some());
            }
        }
        let expected = [
            ("a", true),
            ("b", true),
            ("c", true),
            ("d", false),
            ("e", true),
            ("f", true),
        ];
        assert_eq!(
            changed,
            expected.map(|(base, has)| (base.to_owned(), has)).into()
        );
    }

    /// The photos that the updates sent so far say changed, by their base names.
    fn changed(sent: &Receiver<Update>) -> Vec<String> {
        let changes = sent.try_iter().filter_map(|update| match update {
            Update::Changed(_, changes) => Some(changes),
            _ => None,
        });
        let changes = changes.flatten().inspect(|change| assert!(change.files));
        let name = |change: Change| change.photo.base().to_string_lossy().into_owned();
        changes.map(name).collect()
    }

    #[test]
    fn when_the_system_loses_count_what_changed_is_still_found() {
        let tmp = shoot(&["a.jpg", "sub/b.raf", "sub/b.xmp", "sub/d.jpg"]);
        let root = tmp.path();
        // File systems keep this time in whole seconds here.
        thread::sleep(Duration::from_millis(1100));
        unwatched(root, |follower, sent| {
            // The time a file written now gets. The file system's clock can be a few milliseconds
            // behind SystemTime::now. So just after a second starts, a file written after `now`
            // can get a time in the second before.
            let mark = tempfile::NamedTempFile::new().unwrap();
            follower.began = crate::file::touched(mark.path()).unwrap();
            add(root, "sub/c.jpg");
            fs::write(root.join("sub/b.raf"), b"other").unwrap();
            fs::remove_file(root.join("sub/d.jpg")).unwrap();
            follower.hear(Message::Lost);
            assert!(follower.pass());
            let sub = root.join("sub");
            assert_eq!(follower.folders[&sub].len(), 3, "d may be written again");
            thread::sleep(SETTLE);
            assert!(follower.pass());
            assert_eq!(follower.folders[&sub].len(), 2);
            assert_eq!(changed(sent), ["c", "b"], "a didn't change");
        });
    }

    #[test]
    fn an_old_file_that_joins_or_leaves_a_photo_unheard_of_changes_it() {
        let tmp = shoot(&["a.raf", "b.raf"]);
        let root = tmp.path();
        unwatched(root, |follower, sent| {
            // The files made above don't count as written since.
            follower.began = SystemTime::now() + Duration::from_secs(3600);
            let mut changes = |message| {
                follower.hear(message);
                assert!(follower.pass());
                let changes = sent.try_iter().filter_map(|update| match update {
                    Update::Changed(_, changes) => Some(changes),
                    _ => None,
                });
                let change = |c: Change| (c.photo.sidecar().is_some(), c.photo.kind(), c.files);
                changes.flatten().map(change).collect::<Vec<_>>()
            };
            let again = || Message::ReadAgain(vec![root.to_path_buf()]);
            add(root, "a.xmp");
            assert_eq!(changes(Message::Lost), [(true, Kind::Raf, false)]);
            add(root, "a.jpg");
            assert_eq!(changes(again()), [(true, Kind::RafJpg, true)]);
            fs::remove_file(root.join("a.xmp")).unwrap();
            assert_eq!(changes(again()), [(false, Kind::RafJpg, false)]);
            assert_eq!(changes(again()), []);
        });
    }

    #[test]
    fn changes_are_gathered_for_longer_as_long_as_more_come() {
        let (send, heard) = mpsc::channel();
        let mut gather = GATHER_MOST;
        send.send(Message::Lost).unwrap();
        assert!(next(&heard, None, &mut gather).is_ok());
        assert_eq!(gather, GATHER_MOST);
        let no_more = next(&heard, Some(Instant::now()), &mut gather);
        assert_eq!(no_more.unwrap_err(), RecvTimeoutError::Timeout);
        assert_eq!(gather, GATHER);
        drop(send);
        let ended = next(&heard, None, &mut gather);
        assert_eq!(ended.unwrap_err(), RecvTimeoutError::Disconnected);
    }

    #[test]
    fn a_folder_made_again_while_the_system_lost_count_is_watched() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let (tx, _sent) = mpsc::channel();
        let out = Out::new(tx, || {}, Arc::new(AtomicBool::new(false)));
        let (send, heard) = mpsc::channel();
        let mut follower = Follower::new(root, &out, Watching::new(root, send));
        assert!(follower.scan());
        fs::remove_dir_all(root.join("sub")).unwrap();
        add(root, "sub/b.jpg");
        // What was said about it is lost.
        while heard.recv_timeout(SETTLE).is_ok() {}
        follower.hear(Message::Lost);
        assert!(follower.pass());
        add(root, "sub/c.jpg");
        let deadline = Instant::now() + Duration::from_secs(20);
        let is_c = |message| matches!(message, Message::Seen { path, .. } if path == root.join("sub/c.jpg"));
        while !is_c(heard.recv_timeout(Duration::from_secs(20)).unwrap()) {
            assert!(Instant::now() < deadline);
        }
    }

    #[test]
    fn a_folder_swapped_for_another_is_read_and_watched_to_its_depth() {
        let tmp = shoot(&["a.jpg", "sub/x/e.jpg", ".other/x/e.jpg"]);
        let root = tmp.path();
        let photo = File::open(root.join(".other/x/e.jpg")).unwrap();
        photo.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let mut scan = watch(root);
        let x = root.join("sub/x");
        let old = time(scan.scanned(), &x);
        fs::rename(root.join("sub"), root.join(".old")).unwrap();
        fs::rename(root.join(".other"), root.join("sub")).unwrap();
        assert!(change(&mut scan, "e").files);
        assert_ne!(time(scan.scanned(), &x), old);
        add(root, "sub/x/f.jpg");
        until(&mut scan, |s| photos(s, &x).len() == 2);
        // Away and straight back.
        fs::rename(root.join("sub"), root.join(".sub")).unwrap();
        fs::rename(root.join(".sub"), root.join("sub")).unwrap();
        thread::sleep(3 * GATHER);
        add(root, "sub/x/g.jpg");
        until(&mut scan, |s| photos(s, &x).len() == 3);
    }

    #[test]
    fn a_photo_read_again_under_the_name_of_one_that_left_is_new() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        unwatched(root, |follower, sent| {
            let again = || Message::ReadAgain(vec![root.to_path_buf()]);
            fs::rename(root.join("a.jpg"), root.join(".a.jpg")).unwrap();
            follower.hear(again());
            assert!(follower.pass());
            assert_eq!(changed(sent), [""; 0]);
            fs::rename(root.join(".a.jpg"), root.join("a.jpg")).unwrap();
            follower.hear(again());
            assert!(follower.pass());
            let updates: Vec<Update> = sent.try_iter().collect();
            let has = |is: fn(&Update) -> bool| updates.iter().any(is);
            assert!(has(
                |u| matches!(u, Update::Times(times) if times.len() == 1)
            ));
            assert!(has(
                |u| matches!(u, Update::Changed(_, changes) if changes.len() == 1)
            ));
        });
    }

    #[test]
    fn reading_a_folder_again_leaves_half_written_files_under_it_out() {
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        unwatched(root, |follower, _| {
            for name in ["c.jpg", "sub/d.jpg"] {
                fs::write(root.join(name), b"half").unwrap();
                let path = root.join(name);
                follower.hear(Message::Seen { path, whole: false });
            }
            follower.hear(Message::ReadAgain(vec![root.to_path_buf()]));
            assert!(follower.pass());
            assert_eq!(follower.folders[root].len(), 2);
            assert_eq!(follower.folders[&root.join("sub")].len(), 1);
        });
    }

    #[test]
    fn a_cancelled_scan_stops_reading_a_new_folder() {
        let tmp = shoot(&["a.jpg", ".new/b.jpg", ".new/x/c.jpg"]);
        let root = tmp.path();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, _sent) = mpsc::channel();
        let out = Out::new(tx, || {}, cancel.clone());
        let (send, _heard) = mpsc::channel();
        let watching = Watching::with(root.to_path_buf(), send, None, None);
        let mut follower = Follower::new(root, &out, watching);
        assert!(follower.scan());
        let whole = Whole {
            settled: HashMap::new(),
            folders: HashSet::new(),
        };
        cancel.store(true, Ordering::Relaxed);
        let mut added = Vec::new();
        follower.add(&root.join(".new"), &whole, &mut added);
        assert_eq!(added.len(), 1);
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
        let to = seen(name(RenameMode::Any), &both[..1]);
        assert_eq!(to, [("/.top/s/a.jpg".to_owned(), false)], "from macOS");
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

    /// A folder that can't be listed until this is dropped. The files in it can be looked at all the
    /// while.
    struct Locked(PathBuf);

    impl Locked {
        fn new(folder: PathBuf) -> Locked {
            fs::set_permissions(&folder, fs::Permissions::from_mode(0o300)).unwrap();
            Locked(folder)
        }
    }

    impl Drop for Locked {
        fn drop(&mut self) {
            let _ = fs::set_permissions(&self.0, fs::Permissions::from_mode(0o700));
        }
    }

    #[test]
    fn a_folder_that_couldnt_be_read_as_a_photo_came_is_read_again_by_itself() {
        if is_root() {
            return;
        }
        let tmp = shoot(&["a.jpg", "sub/b.jpg", "sub/x/c.jpg"]);
        let root = tmp.path();
        let sub = root.join("sub");
        let mut scan = watch(root);
        let_late_news_pass(&mut scan);
        let error = |s: &Scanned| s.tree().unwrap().find(&sub).unwrap().error().is_some();
        let locked = Locked::new(sub.clone());
        fs::write(sub.join("new.jpg"), b"whole").unwrap();
        until(&mut scan, error);
        assert_eq!(photos(scan.scanned(), root), ["a Jpg"]);
        drop(locked);
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 4);
        assert!(!error(scan.scanned()));
    }

    #[test]
    fn a_folder_locked_as_its_scanned_or_as_it_comes_shows_once_it_can_be_read() {
        if is_root() {
            return;
        }
        let tmp = shoot(&["a.jpg", "sub/b.jpg", ".new/c.jpg"]);
        let root = tmp.path();
        let sub = Locked::new(root.join("sub"));
        let mut new = Locked::new(root.join(".new"));
        let mut scan = watch(root);
        fs::rename(root.join(".new"), root.join("new")).unwrap();
        new.0 = root.join("new");
        until(&mut scan, |s| {
            let folders = s.tree().unwrap().children();
            folders.len() == 2 && folders.iter().all(|f| f.error().is_some())
        });
        drop((sub, new));
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
        // They're watched from then on.
        add(root, "sub/d.jpg");
        add(root, "new/e.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 5);
    }

    #[test]
    fn an_open_folder_that_goes_and_comes_back_shows_its_photos_again() {
        let tmp = shoot(&["shoot/a.jpg", "shoot/sub/b.jpg"]);
        let root = tmp.path().join("shoot");
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        let old = time(scan.scanned(), &root.join("sub")).unwrap();
        let error = |s: &Scanned| s.tree().unwrap().error().map(io::Error::kind);
        fs::remove_dir_all(&root).unwrap();
        until(&mut scan, |s| error(s) == Some(io::ErrorKind::NotFound));
        assert_eq!(scan.scanned().tree().unwrap().total_photos(), 0);
        // Its files are looked at once more after a moment, and that would find the folder too.
        thread::sleep(2 * SETTLE);
        // Another folder by the same name, with a photo taken at another time.
        add(tmp.path(), "other/sub/b.jpg");
        let photo = File::open(tmp.path().join("other/sub/b.jpg")).unwrap();
        photo.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        fs::rename(tmp.path().join("other"), &root).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 1);
        assert_eq!(error(scan.scanned()), None);
        assert_ne!(time(scan.scanned(), &root.join("sub")).unwrap(), old);
        // It's watched from then on, with the folders in it.
        add(&root, "c.jpg");
        add(&root, "sub/d.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
    }

    #[test]
    fn an_open_folder_swapped_for_another_is_followed_too() {
        let tmp = shoot(&["shoot/a.jpg", "other/b.jpg", "other/sub/c.jpg"]);
        let root = tmp.path().join("shoot");
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        // So fast that Cerno never sees it missing.
        fs::rename(&root, tmp.path().join("old")).unwrap();
        fs::rename(tmp.path().join("other"), &root).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 2);
        thread::sleep(2 * SETTLE);
        add(&root, "d.jpg");
        add(&root, "sub/e.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 4);
    }

    #[test]
    fn an_open_folder_that_moves_away_and_back_is_followed_again() {
        let tmp = shoot(&["shoot/a.jpg", "shoot/sub/b.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        let mut scan = watch(&root);
        let_late_news_pass(&mut scan);
        fs::rename(&root, &away).unwrap();
        until(&mut scan, |s| s.tree().unwrap().error().is_some());
        add(&away, "c.jpg");
        // What is heard of the photo is dealt with before the folder is back.
        thread::sleep(2 * SETTLE);
        fs::rename(&away, &root).unwrap();
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 3);
        add(&root, "d.jpg");
        add(&root, "sub/e.jpg");
        until(&mut scan, |s| s.tree().unwrap().total_photos() == 5);
    }

    #[test]
    fn an_open_folder_that_stays_away_is_tried_ever_less_often_and_sent_once() {
        let tmp = shoot(&["shoot/a.jpg", "shoot/sub/b.jpg"]);
        let root = tmp.path().join("shoot");
        unwatched(&root, |follower, sent| {
            fs::remove_dir_all(&root).unwrap();
            follower.hear(Message::ReadAgain(vec![root.clone()]));
            assert!(follower.pass());
            assert!(sent.try_iter().count() > 0);
            assert_tried_ever_less_often(follower, sent);
        });
    }

    /// Has the folder that can't be read tried seven times, each time once it's due.
    fn assert_tried_ever_less_often(follower: &mut Follower, sent: &Receiver<Update>) {
        let mut waits = Vec::new();
        for _ in 0..7 {
            waits.push(follower.unread.wait.as_secs());
            follower.unread.at = Instant::now();
            assert!(follower.pass());
            assert!(follower.unread.due().unwrap() > Instant::now());
        }
        assert_eq!(waits, [1, 2, 4, 8, 16, 30, 30]);
        assert_eq!(sent.try_iter().count(), 0, "the window knows");
    }

    #[test]
    fn a_folder_that_stays_locked_is_tried_ever_less_often_and_sent_once() {
        if is_root() {
            return;
        }
        let tmp = shoot(&["a.jpg", "sub/b.jpg"]);
        let root = tmp.path();
        let sub = root.join("sub");
        let locked = Locked::new(sub.clone());
        unwatched(root, |follower, sent| {
            sent.try_iter().for_each(drop);
            assert_tried_ever_less_often(follower, sent);
            drop(locked);
            assert!(follower.pass());
            assert!(follower.folders[&sub].is_empty(), "it isn't time yet");
            follower.unread.at = Instant::now();
            assert!(follower.pass());
            assert_eq!(follower.folders[&sub].len(), 1);
            assert_eq!(follower.unread.due(), None);
        });
    }

    #[test]
    fn a_folder_that_cant_be_read_and_goes_isnt_tried_again() {
        if is_root() {
            return;
        }
        let tmp = shoot(&["a.jpg", "sub/b.jpg", ".other/c.jpg"]);
        let root = tmp.path();
        let (sub, gone) = (root.join("sub"), root.join(".sub"));
        type Replace = fn(&Path);
        let replacements: [(Replace, bool); 3] = [
            (|sub| fs::write(sub, b"a file").unwrap(), false),
            (
                |sub| std::os::unix::fs::symlink(".other", sub).unwrap(),
                false,
            ),
            // The folder over it says so.
            (|_| {}, true),
        ];
        for (replace, is_heard) in replacements {
            let mut locked = Locked::new(sub.clone());
            unwatched(root, |follower, _| {
                assert!(follower.folders.contains_key(&sub));
                fs::rename(&sub, &gone).unwrap();
                locked.0 = gone.clone();
                replace(&sub);
                match is_heard {
                    true => _ = follower.hear(Message::ReadAgain(vec![root.to_path_buf()])),
                    false => follower.unread.at = Instant::now(),
                }
                assert!(follower.pass());
                assert!(!follower.folders.contains_key(&sub));
                assert_eq!(follower.unread.due(), None);
            });
            drop(locked);
            let _ = fs::remove_file(&sub);
            fs::rename(&gone, &sub).unwrap();
        }
    }

    #[test]
    fn a_folder_that_cant_be_read_doesnt_keep_the_others_waiting() {
        let failed = |path: &str| {
            let error = io::Error::from(io::ErrorKind::PermissionDenied);
            Folder::read(PathBuf::from(path), Err(error))
        };
        let mut unread = Failing::new();
        unread.note(&failed("a"));
        let first = unread.due();
        unread.note(&failed("b"));
        assert_eq!(unread.due(), first);
        // The new one is tried soon, however long the others waited.
        unread.back_off(Duration::ZERO);
        unread.back_off(Duration::ZERO);
        let late = unread.due();
        unread.note(&failed("c"));
        assert!(unread.due() < late);
        assert_eq!(unread.wait, RETRY);
        // A drive that takes a minute to say no gets a longer wait.
        unread.back_off(Duration::from_secs(60));
        assert_eq!(unread.wait, Duration::from_secs(240));
        unread.back_off(Duration::ZERO);
        assert_eq!(unread.wait, RETRY_MOST);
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
