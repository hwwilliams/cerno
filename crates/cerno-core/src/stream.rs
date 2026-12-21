//! Scans a folder tree on a background thread, so the list fills in while the scan runs (D-33).

use std::collections::HashMap;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::thread;

use chrono::{DateTime, Utc};

use crate::capture::sort_time;
use crate::pairing::Photo;
use crate::scan::{Folder, walk};
use crate::view::View;

/// Sort times go out in batches of this many, so the receiver isn't woken for every photo.
const BATCH: usize = 64;

/// What the scan's threads send, in this order: the folders, `Listed`, the photos' sort times,
/// then `Done`.
#[derive(Debug)]
enum Update {
    /// A folder was read, with its own photos and no subfolders. The top folder comes first, and
    /// every folder comes before its subfolders.
    Folder(Folder),
    /// Every folder has been sent.
    Listed,
    /// Sort times (D-32, D-76) for photos already sent, by the path of the photo's JPEG, or its
    /// RAF when it has no JPEG.
    Times(Vec<(PathBuf, DateTime<Utc>)>),
    /// The top folder couldn't be read. Nothing follows.
    Failed(io::Error),
    /// Everything has been sent.
    Done,
}

/// A scan running on a background thread, and what it has found so far. Dropping it cancels the
/// scan.
pub struct Scan {
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
    scanned: Scanned,
}

impl Scan {
    /// Starts scanning `root` and every folder under it. The scan's threads call `wake` after
    /// each update they send, and once more when they end, so a UI can redraw and call
    /// [`Scan::poll`].
    pub fn start(root: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Scan {
        let (tx, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Out {
            tx,
            wake: Wake(Box::new(wake)),
            cancel: cancel.clone(),
        };
        thread::Builder::new()
            .name("scan".into())
            .spawn(move || run(&root, &out))
            .expect("the scan thread starts");
        Scan {
            updates,
            cancel,
            scanned: Scanned::default(),
        }
    }

    /// What the scan has found so far.
    pub fn scanned(&self) -> &Scanned {
        &self.scanned
    }

    /// Takes in what the scan has sent since the last call, without waiting. Returns whether
    /// anything changed, so a UI can rebuild its view only then.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.updates.try_recv() {
                Ok(update) => {
                    self.scanned.apply(update);
                    changed = true;
                }
                Err(TryRecvError::Empty) => return changed,
                Err(TryRecvError::Disconnected) => return self.scanned.end() || changed,
            }
        }
    }

    /// Waits for the scan's next update and takes it in. Returns false once the scan has ended
    /// and nothing more will come.
    pub fn wait(&mut self) -> bool {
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
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The sending end, shared by the scan's threads.
struct Out {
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
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Sends an update unless the scan was cancelled. Returns whether the scan should go on.
    fn send(&self, update: Update) -> bool {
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
    let threads = thread::available_parallelism().map_or(4, |n| n.get());
    if folders > 1 && !read_times(&photos, out, threads, sort_time) {
        return;
    }
    out.send(Update::Done);
}

/// Reads the photos' sort times with `time` on up to `threads` threads, since most of the time
/// goes to waiting on the disk. Returns false when the scan was cancelled.
fn read_times(
    photos: &[Photo],
    out: &Out,
    threads: usize,
    time: impl Fn(&Photo) -> DateTime<Utc> + Sync,
) -> bool {
    let next = AtomicUsize::new(0);
    thread::scope(|s| {
        for _ in 0..threads.min(photos.len()) {
            s.spawn(|| {
                let mut batch = Vec::with_capacity(BATCH);
                while !out.cancelled() {
                    let Some(photo) = photos.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Some(key) = key(photo) {
                        batch.push((key.to_path_buf(), time(photo)));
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
    !out.cancelled()
}

/// The path a photo's sort time is filed under: its JPEG, or its RAF when it has no JPEG.
fn key(photo: &Photo) -> Option<&Path> {
    photo.jpg().or(photo.raf())
}

/// What a scan has found so far.
#[derive(Debug, Default)]
pub struct Scanned {
    tree: Option<Folder>,
    listed: bool,
    times: HashMap<PathBuf, DateTime<Utc>>,
    error: Option<io::Error>,
    done: bool,
}

impl Scanned {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Folder(folder) => match &mut self.tree {
                None => self.tree = Some(folder),
                Some(tree) => {
                    let added = tree.insert(folder);
                    debug_assert!(added.is_ok(), "the scan sends parents first");
                }
            },
            Update::Listed => self.listed = true,
            Update::Times(times) => self.times.extend(times),
            Update::Failed(e) => {
                self.error = Some(e);
                self.done = true;
            }
            Update::Done => self.done = true,
        }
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
    pub fn time(&self, photo: &Photo) -> Option<DateTime<Utc>> {
        self.times.get(key(photo)?).copied()
    }

    /// The view of the folder at `path`, sorted by the times read so far. Photos whose time
    /// hasn't been read yet go at the end, by name.
    pub fn view(&self, path: &Path) -> Option<View<'_>> {
        let folder = self.tree.as_ref()?.find(path)?;
        Some(View::new(folder, |p| {
            self.time(p).unwrap_or(DateTime::<Utc>::MAX_UTC)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::{self, File};
    use std::time::{Duration, Instant};

    /// Photo files with no EXIF, so each sorts by its modified time, given in minutes.
    fn shoot(files: &[(&str, i64)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (rel, minute) in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(&path)
                .unwrap()
                .set_modified(at(*minute).into())
                .unwrap();
        }
        tmp
    }

    fn at(minute: i64) -> DateTime<Utc> {
        DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(minute)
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
        let out = Out {
            tx,
            wake: Wake(Box::new(wake)),
            cancel: cancel.clone(),
        };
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while woken.load(Ordering::Relaxed) < updates + 1 {
            assert!(Instant::now() < deadline, "no wake at the end");
            thread::sleep(Duration::from_millis(1));
        }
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
        let deadline = Instant::now() + Duration::from_secs(10);
        while !scan.scanned().is_done() {
            assert!(Instant::now() < deadline, "the scan never ended");
            scan.poll();
            thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(bases(&scan.scanned().view(tmp.path()).unwrap()), ["b", "a"]);
        assert!(!scan.poll());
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
    fn an_empty_folder_scans_to_an_empty_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let mut scan = Scan::start(tmp.path().to_path_buf(), || {});
        finish(&mut scan);
        let scanned = scan.scanned();
        assert!(scanned.is_done() && scanned.error().is_none());
        assert_eq!(scanned.tree().unwrap().total_photos(), 0);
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
            at(0)
        });
        drop(out);
        assert!(!finished);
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
