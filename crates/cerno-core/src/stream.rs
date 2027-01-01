//! Scans a folder tree on a background thread, so the list fills in while the scan runs (D-33). A
//! scan that watches the tree goes on after that, and sends what other apps change (D-103).

use std::collections::{HashMap, HashSet};
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;

use jiff::Timestamp;

use crate::capture::read_sort_time;
use crate::pairing::Photo;
use crate::scan::{Folder, walk};
use crate::view::{ExportFolder, View};
use crate::watch::{self, Change, Message, Unwatched};

/// Sort times go out in batches of this many, so the receiver isn't woken for every photo.
pub(crate) const BATCH: usize = 64;

/// What the scan's threads send, in this order: the folders, `Listed`, the photos' sort times,
/// then `Done`. A scan that watches the tree then sends any of them but `Folder`, `Listed` and `Done`,
/// as things change.
#[derive(Debug)]
pub(crate) enum Update {
    /// A folder was read, with its own photos and no subfolders. The top folder comes first, and
    /// every folder comes before its subfolders.
    Folder(Folder),
    /// Every folder has been sent.
    Listed,
    /// Sort times (D-32, D-76) for photos already sent, by the path of the photo's JPEG, or its
    /// RAF when it has no JPEG.
    Times(Vec<(PathBuf, Timestamp)>),
    /// The sort times of linked photos, which their drives read. One can come after the scan is
    /// done, and then the photos sort again.
    LinkedTimes(Vec<(PathBuf, Timestamp)>),
    /// The top folder couldn't be read. Nothing follows.
    Failed(io::Error),
    /// Everything has been sent.
    Done,
    /// A folder sent before is gone, with every folder under it.
    Gone(PathBuf),
    /// These folders are new or hold these photos now, and these photos are new, or their files or
    /// sidecars changed. Both come at once. Otherwise a window could see a new photo before it hears
    /// that it's new, and filter it by the mark of one that had its name before.
    Changed(Vec<Folder>, Vec<Change>),
    /// Something about these photos' files or sidecars other than what they hold changed, such as who may
    /// read them. They're given by their keys.
    Attributes(HashMap<PathBuf, Photo>),
    /// The files that may still be being written, in place of those sent before.
    Unsettled(HashSet<PathBuf>),
    /// Not every change can be seen. Sent once for each reason.
    Unwatched(Unwatched),
    /// The files that are still in hidden folders, as their paths there.
    LeftHidden(Vec<PathBuf>),
}

/// A scan running on a background thread, and what it has found so far. Dropping it cancels the
/// scan.
pub struct Scan {
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    /// Talks to the thread that watches the tree.
    watching: Option<Sender<Message>>,
    scanned: Scanned,
}

impl Scan {
    /// Starts scanning `root` and every folder under it. The scan's threads call `wake` after
    /// each update they send, and once more when they end, so a UI can redraw and call
    /// [`Scan::poll`].
    pub fn start(root: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Scan {
        Scan::spawn(wake, None, move |out| run(&root, out))
    }

    /// Scans as `start` does, and then keeps sending what other apps change in the tree (D-103).
    /// [`Scan::poll`] takes that in too, until the scan is dropped or cancelled.
    pub fn watch(root: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Scan {
        let (watching, heard) = mpsc::channel();
        let send = watching.clone();
        Scan::spawn(wake, Some(watching), move |out| {
            watch::run(&root, out, send, &heard);
        })
    }

    pub(crate) fn spawn(
        wake: impl Fn() + Send + Sync + 'static,
        watching: Option<Sender<Message>>,
        work: impl FnOnce(&Out) + Send + 'static,
    ) -> Scan {
        let (tx, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Out::new(tx, wake, cancel.clone());
        thread::Builder::new()
            .name("scan".into())
            .spawn(move || work(&out))
            .expect("the scan thread starts");
        Scan {
            updates,
            cancel,
            watching,
            scanned: Scanned::default(),
        }
    }

    /// What the scan has found so far.
    pub fn scanned(&self) -> &Scanned {
        &self.scanned
    }

    /// Takes in what the scan has sent since the last call, without waiting. Returns whether the
    /// photos, their order or how far the scan is changed, so a UI can rebuild its view only then.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.updates.try_recv() {
                Ok(update) => {
                    changed |= self.scanned.apply(update);
                }
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Disconnected) => return self.scanned.end() || changed,
            }
        }
    }

    /// The photos whose files or sidecars another app changed, as far as `poll` has taken that in. New
    /// photos are among them, since another photo may have had the same name.
    /// Each change is given once.
    pub fn take_changes(&mut self) -> Vec<Change> {
        std::mem::take(&mut self.scanned.changes)
    }

    /// The photos whose files or sidecars another app may have made readable, by their keys, as far as
    /// `poll` has taken that in. The system says only that a file's permissions, times or other attributes
    /// changed. A copy or a backup does that to a whole folder, so load again only what couldn't be read.
    /// Each is given once.
    pub fn take_maybe_readable(&mut self) -> HashMap<PathBuf, Photo> {
        std::mem::take(&mut self.scanned.attributes)
    }

    /// Asks a scan that watches the tree to read these folders again now, as after Cerno itself moved
    /// photos between them. It works for a folder that can't be watched too, and one that is new to
    /// the tree joins it. The files directly in them are taken as they are, so only call it once
    /// they're whole. Name each subfolder that changed too.
    pub fn read_again(&self, folders: Vec<PathBuf>) {
        if let Some(watching) = &self.watching {
            let _ = watching.send(Message::ReadAgain(folders));
        }
    }

    /// Why not every change can be seen, once for each reason.
    pub fn take_unwatched(&mut self) -> Option<Unwatched> {
        self.scanned.unwatched.take()
    }

    /// The files that a Cerno that was killed left in hidden folders, and that can't have their names
    /// back, as their paths there. Each is given once.
    pub fn take_left_hidden(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.scanned.left_hidden)
    }

    /// Waits for the scan's next update and takes it in. Returns false once the tree has been read,
    /// or the scan was cancelled.
    pub fn wait(&mut self) -> bool {
        if self.scanned.is_done() {
            return false;
        }
        match self.updates.recv() {
            Ok(update) => {
                self.scanned.apply(update);
                true
            }
            Err(_) => {
                self.scanned.end();
                false
            }
        }
    }

    /// Stops the scan. It stops after the folder it is reading, or at the next photo once it is
    /// reading times, and then wakes the UI one last time.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
        if let Some(watching) = &self.watching {
            let _ = watching.send(Message::Stop);
        }
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The sending end, shared by the scan's threads.
pub(crate) struct Out {
    tx: Sender<Update>,
    // Fields drop in order, so the last wake comes after `tx` is gone and `poll` sees the end.
    wake: Wake,
    cancel: Arc<AtomicBool>,
}

/// Wakes the UI, and once more when dropped, so a cancelled scan's end is seen too.
struct Wake(Box<dyn Fn() + Send + Sync>);

impl Drop for Wake {
    fn drop(&mut self) {
        (self.0)();
    }
}

impl Out {
    pub(crate) fn new(
        tx: Sender<Update>,
        wake: impl Fn() + Send + Sync + 'static,
        cancel: Arc<AtomicBool>,
    ) -> Out {
        let wake = Wake(Box::new(wake));
        Out { tx, wake, cancel }
    }

    pub(crate) fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Sends an update unless the scan was cancelled. Returns whether the scan should go on.
    pub(crate) fn send(&self, update: Update) -> bool {
        if self.cancelled() || self.tx.send(update).is_err() {
            return false;
        }
        (self.wake.0)();
        true
    }
}

/// Walks the tree and sends each folder, then reads and sends the sort times. Listing folders is
/// quick, so the whole tree and its counts arrive before the slower reads of each photo's EXIF.
fn run(root: &Path, out: &Out) {
    let mut photos = Vec::new();
    let mut folders = 0;
    let walked = walk(root, |folder| {
        folders += 1;
        photos.extend(folder.photos().iter().cloned());
        if out.send(Update::Folder(folder)) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    });
    if let Err(e) = walked {
        out.send(Update::Failed(e));
        return;
    }
    if !out.send(Update::Listed) {
        return;
    }
    // A tree with no subfolders keeps base-name order (D-32), so it needs no times.
    if folders > 1 && send_times(&photos, out).is_none() {
        return;
    }
    out.send(Update::Done);
}

/// Reads the photos' sort times and sends them. Gives the keys of those with a file that can't be read
/// for lack of permission, or None when the scan was cancelled.
pub(crate) fn send_times(photos: &[Photo], out: &Out) -> Option<Vec<PathBuf>> {
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    read_times(photos, out, threads, read_sort_time)
}

/// Reads the photos' sort times with `time` on up to `threads` threads, since most of the time
/// goes to waiting on the disk. `time` also says whether the photo was refused. Gives what `send_times`
/// does.
fn read_times(
    photos: &[Photo],
    out: &Out,
    threads: usize,
    time: impl Fn(&Photo) -> (Timestamp, bool) + Sync,
) -> Option<Vec<PathBuf>> {
    let next = AtomicUsize::new(0);
    let refused = Mutex::new(Vec::new());
    thread::scope(|s| {
        for _ in 0..threads.min(photos.len()) {
            s.spawn(|| {
                let mut batch = Vec::with_capacity(BATCH);
                while !out.cancelled() {
                    let Some(photo) = photos.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Some(key) = photo.key() {
                        let (time, was_refused) = time(photo);
                        if was_refused {
                            let mut refused = refused.lock().unwrap_or_else(|e| e.into_inner());
                            refused.push(key.to_path_buf());
                        }
                        batch.push((key.to_path_buf(), time));
                    }
                    if batch.len() == BATCH && !out.send(Update::Times(std::mem::take(&mut batch)))
                    {
                        return;
                    }
                }
                if !batch.is_empty() {
                    out.send(Update::Times(batch));
                }
            });
        }
    });
    let refused = refused.into_inner().unwrap_or_else(|e| e.into_inner());
    (!out.cancelled()).then_some(refused)
}

/// What a scan has found so far.
#[derive(Debug, Default)]
pub struct Scanned {
    tree: Option<Folder>,
    listed: bool,
    times: HashMap<PathBuf, Timestamp>,
    error: Option<io::Error>,
    done: bool,
    unsettled: HashSet<PathBuf>,
    changes: Vec<Change>,
    attributes: HashMap<PathBuf, Photo>,
    unwatched: Option<Unwatched>,
    left_hidden: Vec<PathBuf>,
}

impl Scanned {
    /// Returns whether the photos, their order or how far the scan is changed.
    fn apply(&mut self, update: Update) -> bool {
        match update {
            Update::Folder(folder) => return self.put(folder),
            Update::Listed => self.listed = true,
            Update::Times(times) => {
                // Once the scan is done, the photos they belong to come after them. Only a time read
                // again moves a photo that's there already.
                let mut moved = false;
                for (key, time) in times {
                    moved |= self.times.insert(key, time).is_some_and(|was| was != time);
                }
                return !self.done || moved;
            }
            Update::LinkedTimes(times) => self.times.extend(times),
            Update::Failed(e) => {
                self.error = Some(e);
                self.done = true;
            }
            Update::Done => self.done = true,
            Update::Gone(path) => {
                if let Some(tree) = &mut self.tree {
                    tree.remove(&path);
                }
            }
            Update::Changed(folders, changes) => {
                // A photo saved again may have another time.
                let mut differs = changes.iter().any(|change| change.files);
                self.changes.extend(changes);
                for folder in folders {
                    differs |= self.put(folder);
                }
                return differs;
            }
            Update::Attributes(photos) => {
                self.attributes.extend(photos);
                return false;
            }
            Update::Unsettled(files) => {
                self.unsettled = files;
                return false;
            }
            Update::Unwatched(why) => {
                self.unwatched = Some(why);
                return false;
            }
            Update::LeftHidden(files) => {
                self.left_hidden = files;
                return false;
            }
        }
        true
    }

    /// Takes in what a folder holds now. Returns whether anything but sidecars differs from before.
    fn put(&mut self, folder: Folder) -> bool {
        let Some(tree) = &mut self.tree else {
            self.tree = Some(folder);
            return true;
        };
        let differs = tree.put(folder);
        debug_assert!(differs.is_ok(), "the scan sends parents first");
        // A view shows nothing of the sidecars, and a mark's first one is common.
        differs.unwrap_or(true)
    }

    /// Marks the scan as ended when its threads stopped without saying so, as after a cancel.
    /// Returns whether that changed anything.
    fn end(&mut self) -> bool {
        !std::mem::replace(&mut self.done, true)
    }

    /// The tree read so far. Until [`Scanned::is_listed`], folders are still arriving and the
    /// counts still grow.
    pub fn tree(&self) -> Option<&Folder> {
        self.tree.as_ref()
    }

    /// Whether every folder has been read, so the tree and its counts are final.
    pub fn is_listed(&self) -> bool {
        self.listed
    }

    /// Whether another app may still be writing one of the photo's files, so it may be only half there.
    pub fn is_unsettled(&self, photo: &Photo) -> bool {
        !self.unsettled.is_empty() && (photo.images()).any(|file| self.unsettled.contains(file))
    }

    /// Why the top folder couldn't be read.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    /// Whether the scan has ended: finished, failed or cancelled.
    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The photo's sort time, once the scan has read it. A tree with no subfolders never sorts
    /// by time, so its times aren't read.
    pub fn time(&self, photo: &Photo) -> Option<Timestamp> {
        self.times.get(photo.key()?).copied()
    }

    /// The view of the folder at `path`, sorted by the times read so far. Photos whose time
    /// hasn't been read yet go at the end, by name.
    pub fn view(&self, path: &Path) -> Option<View<'_>> {
        self.view_leaving_out(path, &ExportFolder::None)
    }

    /// The view of the folder at `path`, as `view` gives it, without the photos in the export
    /// folders under it (D-31).
    pub fn view_leaving_out(&self, path: &Path, export: &ExportFolder) -> Option<View<'_>> {
        let folder = self.tree.as_ref()?.find(path)?;
        Some(View::leaving_out(folder, export, |p| {
            self.time(p).unwrap_or(Timestamp::MAX)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::watch::tests::wait_for;
    use std::fs::{self, File};
    use std::time::Duration;

    /// Photo files with no EXIF, so each sorts by its modified time, given in minutes.
    fn shoot(files: &[(&str, i64)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (rel, minute) in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(&path)
                .unwrap()
                .set_modified(at(*minute).try_into().unwrap())
                .unwrap();
        }
        tmp
    }

    fn at(minute: i64) -> Timestamp {
        Timestamp::UNIX_EPOCH + jiff::SignedDuration::from_mins(minute)
    }

    fn bases(view: &View) -> Vec<String> {
        view.entries()
            .iter()
            .map(|e| e.photo().base().to_string_lossy().into_owned())
            .collect()
    }

    fn out(
        cancel: &Arc<AtomicBool>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> (Out, Receiver<Update>) {
        let (tx, rx) = mpsc::channel();
        let out = Out::new(tx, wake, cancel.clone());
        (out, rx)
    }

    /// Runs a scan to its end through `wait`, and counts the updates.
    fn finish(scan: &mut Scan) -> usize {
        let mut n = 0;
        while scan.wait() {
            n += 1;
        }
        n
    }

    #[test]
    fn times_that_come_after_the_scan_is_done_sort_the_photos_again() {
        let mut scanned = Scanned::default();
        assert!(scanned.apply(Update::Done));
        let photo = PathBuf::from("a.jpg");
        assert!(scanned.apply(Update::LinkedTimes(vec![(photo.clone(), at(1))])));
        assert_eq!(scanned.times.get(&photo), Some(&at(1)));
    }

    #[test]
    fn the_scan_sends_folders_then_times_then_done() {
        let tmp = shoot(&[
            ("c.jpg", 2),
            ("a/b.jpg", 3),
            ("a/x/d.raf", 1),
            ("e/f.jpg", 4),
        ]);
        let (out, rx) = out(&Arc::new(AtomicBool::new(false)), || {});
        run(tmp.path(), &out);
        drop(out);
        let updates: Vec<Update> = rx.iter().collect();
        let folders: Vec<_> = updates
            .iter()
            .map_while(|u| match u {
                Update::Folder(f) => Some(f.path().strip_prefix(tmp.path()).unwrap().to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(folders, ["", "a", "a/x", "e"].map(PathBuf::from));
        assert!(matches!(updates[4], Update::Listed));
        let times: usize = updates[5..updates.len() - 1]
            .iter()
            .map(|u| match u {
                Update::Times(t) => t.len(),
                other => panic!("expected times, got {other:?}"),
            })
            .sum();
        assert_eq!(times, 4);
        assert!(matches!(updates.last(), Some(Update::Done)));
    }

    #[test]
    fn a_scan_builds_the_tree_and_sorts_its_views() {
        let tmp = shoot(&[
            ("c.jpg", 2),
            ("a/b.jpg", 3),
            ("a/x/d.raf", 1),
            ("e/f.jpg", 4),
        ]);
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let mut scan = Scan::start(tmp.path().to_path_buf(), move || {
            w.fetch_add(1, Ordering::Relaxed);
        });
        let updates = finish(&mut scan);
        // One wake for each update, and one when the scan's threads end, just after `wait` sees
        // the end.
        wait_for(|| (woken.load(Ordering::Relaxed) > updates).then_some(()));
        assert_eq!(woken.load(Ordering::Relaxed), updates + 1);
        let scanned = scan.scanned();
        assert!(scanned.is_done() && scanned.is_listed());
        assert!(scanned.error().is_none());
        assert_eq!(scanned.tree().unwrap().total_photos(), 4);
        assert_eq!(
            bases(&scanned.view(tmp.path()).unwrap()),
            ["d", "c", "b", "f"]
        );
        let a = scanned.view(&tmp.path().join("a")).unwrap();
        assert_eq!(bases(&a), ["d", "b"]);
    }

    #[test]
    fn poll_takes_in_updates_until_the_scan_ends() {
        let tmp = shoot(&[("a.jpg", 2), ("x/b.jpg", 1)]);
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        wait_for(|| {
            scan.poll();
            scan.scanned().is_done().then_some(())
        });
        assert_eq!(bases(&scan.scanned().view(tmp.path()).unwrap()), ["b", "a"]);
        assert!(!scan.poll());
    }

    #[test]
    fn a_photo_that_joins_the_tree_is_said_to_be_new_in_the_same_update() {
        let tmp = shoot(&[("a.jpg", 1), ("x/.b.jpg", 2)]);
        let mut scan = Scan::watch(tmp.path().to_path_buf(), || {});
        finish(&mut scan);
        fs::rename(tmp.path().join("x/.b.jpg"), tmp.path().join("x/b.jpg")).unwrap();
        // One at a time, as for a window that looks after each one.
        while scan.scanned().tree().unwrap().total_photos() < 2 {
            scan.take_changes();
            let update = scan.updates.recv_timeout(Duration::from_secs(20)).unwrap();
            scan.scanned.apply(update);
        }
        let changes = scan.take_changes();
        assert!(changes.iter().any(|c| c.files && c.photo.base() == "b"));
    }

    #[test]
    fn a_pair_takes_the_time_of_its_jpeg() {
        let tmp = shoot(&[("a/x.raf", 1), ("a/x.jpg", 5), ("b/y.jpg", 3)]);
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        finish(&mut scan);
        let scanned = scan.scanned();
        let x = &scanned.tree().unwrap().children()[0].photos()[0];
        assert_eq!(scanned.time(x), Some(at(5)));
        assert_eq!(bases(&scanned.view(tmp.path()).unwrap()), ["y", "x"]);
    }

    #[test]
    fn a_folder_with_no_subfolders_reads_no_times() {
        let tmp = shoot(&[("a.jpg", 2), ("b.jpg", 1)]);
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        finish(&mut scan);
        let scanned = scan.scanned();
        assert!(scanned.is_done());
        let photos = scanned.tree().unwrap().photos();
        assert!(photos.iter().all(|p| scanned.time(p).is_none()));
        assert_eq!(bases(&scanned.view(tmp.path()).unwrap()), ["a", "b"]);
    }

    #[test]
    fn once_the_scan_is_done_only_a_photo_that_moves_counts_as_a_change() {
        let mut scanned = Scanned::default();
        let mut takes = |times: &[(&str, i64)], done: bool| {
            let times = times.iter().map(|&(key, minute)| (key.into(), at(minute)));
            let changed = scanned.apply(Update::Times(times.collect()));
            if done {
                scanned.apply(Update::Done);
            }
            changed
        };
        assert!(takes(&[("a", 1), ("b", 2)], false));
        // The first scan's times all count, also one that's the same as before.
        assert!(takes(&[("a", 1)], true));
        assert!(!takes(&[("a", 1), ("b", 2)], true));
        // A photo that comes later shows with the update that brings it.
        assert!(!takes(&[("c", 3)], true));
        assert!(takes(&[("a", 4), ("b", 2)], true));
    }

    #[test]
    fn photos_without_a_time_yet_go_at_the_end() {
        let tmp = shoot(&[("a/z.jpg", 1), ("b/y.jpg", 2), ("b/x.jpg", 3)]);
        let mut scanned = Scanned::default();
        walk(tmp.path(), |f| {
            scanned.apply(Update::Folder(f));
            ControlFlow::Continue(())
        })
        .unwrap();
        let view = scanned.view(tmp.path()).unwrap();
        assert_eq!(bases(&view), ["x", "y", "z"]);
        scanned.apply(Update::Times(vec![(tmp.path().join("a/z.jpg"), at(0))]));
        let view = scanned.view(tmp.path()).unwrap();
        assert_eq!(bases(&view), ["z", "x", "y"]);
        assert!(!scanned.is_done());
    }

    #[test]
    fn a_missing_top_folder_fails_the_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let mut scan = Scan::start(tmp.path().join("gone"), || {});
        finish(&mut scan);
        let scanned = scan.scanned();
        assert!(scanned.is_done());
        assert_eq!(scanned.error().unwrap().kind(), io::ErrorKind::NotFound);
        assert!(scanned.tree().is_none());
    }

    #[test]
    fn a_cancelled_walk_sends_nothing_more() {
        let tmp = shoot(&[("a.jpg", 1), ("x/b.jpg", 2), ("y/c.jpg", 3)]);
        let cancel = Arc::new(AtomicBool::new(false));
        // Cancel as soon as the first update is sent, as a user leaving the folder would.
        let c = cancel.clone();
        let (out, rx) = out(&cancel, move || c.store(true, Ordering::Relaxed));
        run(tmp.path(), &out);
        drop(out);
        let updates: Vec<Update> = rx.iter().collect();
        assert_eq!(updates.len(), 1);
        assert!(matches!(&updates[0], Update::Folder(f) if f.path() == tmp.path()));
    }

    #[test]
    fn cancelling_during_the_times_stops_reading_them() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..3 * BATCH {
            File::create(tmp.path().join(format!("{i:03}.jpg"))).unwrap();
        }
        let photos = crate::scan_folder(tmp.path()).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        // Cancel when the first batch is sent.
        let c = cancel.clone();
        let (out, rx) = out(&cancel, move || c.store(true, Ordering::Relaxed));
        let reads = AtomicUsize::new(0);
        let finished = read_times(&photos, &out, 1, |_| {
            reads.fetch_add(1, Ordering::Relaxed);
            (at(0), false)
        });
        drop(out);
        assert!(finished.is_none());
        assert_eq!(reads.load(Ordering::Relaxed), BATCH);
        let sent: Vec<Update> = rx.iter().collect();
        assert!(matches!(&sent[..], [Update::Times(t)] if t.len() == BATCH));
    }

    #[test]
    fn a_cancelled_scan_ends() {
        let tmp = shoot(&[("a.jpg", 1), ("x/b.jpg", 2)]);
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        scan.cancel();
        finish(&mut scan);
        assert!(scan.scanned().is_done());
        assert!(!scan.poll());
    }

    #[test]
    fn the_scan_wakes_the_ui_once_more_after_it_stops_sending() {
        // A cancelled scan sends nothing more, so without this wake the UI would never poll
        // again to see that it ended.
        let (tx, rx) = mpsc::channel::<Update>();
        let rx = std::sync::Mutex::new(rx);
        let woken_after_end = Arc::new(AtomicUsize::new(0));
        let w = woken_after_end.clone();
        let out = Out {
            tx,
            wake: Wake(Box::new(move || {
                if let Err(TryRecvError::Disconnected) = rx.lock().unwrap().try_recv() {
                    w.fetch_add(1, Ordering::Relaxed);
                }
            })),
            cancel: Arc::new(AtomicBool::new(true)),
        };
        assert!(!out.send(Update::Listed));
        drop(out);
        assert_eq!(woken_after_end.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn dropping_a_scan_cancels_it() {
        let tmp = tempfile::tempdir().unwrap();
        let scan = Scan::start(tmp.path().to_path_buf(), || {});
        let cancel = scan.cancel.clone();
        drop(scan);
        assert!(cancel.load(Ordering::Relaxed));
    }
}
