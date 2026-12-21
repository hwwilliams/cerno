//! Scans a folder tree on a background thread, so the list fills in while the scan runs (D-33).

use std::collections::HashMap;
use std::io;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use chrono::{DateTime, Utc};

use crate::capture::sort_time;
use crate::pairing::Photo;
use crate::scan::{Folder, walk};
use crate::view::View;

/// Sort times go out in batches of this many, so the receiver isn't woken for every photo.
const BATCH: usize = 64;

/// What a background scan sends, in this order: the folders, then the photos' sort times, then
/// `Done`.
#[derive(Debug)]
pub enum Update {
    /// A folder was read, with its own photos and no subfolders. The top folder comes first, and
    /// every folder comes before its subfolders.
    Folder(Folder),
    /// Sort times (D-32, D-76) for photos already sent, by the path of the photo's JPEG, or its
    /// RAF when it has no JPEG.
    Times(Vec<(PathBuf, DateTime<Utc>)>),
    /// The top folder couldn't be read. Nothing follows.
    Failed(io::Error),
    /// Everything has been sent.
    Done,
}

/// A scan running on a background thread. Dropping it cancels the scan.
pub struct Scan {
    updates: Receiver<Update>,
    cancel: Arc<AtomicBool>,
}

impl Scan {
    /// Starts scanning `root` and every folder under it. The scan's threads call `wake` after
    /// each update they send, so a UI can redraw.
    pub fn start(root: PathBuf, wake: impl Fn() + Send + Sync + 'static) -> Scan {
        let (tx, updates) = mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let out = Out {
            tx,
            wake: Arc::new(wake),
            cancel: cancel.clone(),
        };
        thread::Builder::new()
            .name("scan".into())
            .spawn(move || run(&root, &out))
            .expect("the scan thread starts");
        Scan { updates, cancel }
    }

    /// The updates sent since the last call, without waiting.
    pub fn updates(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.try_iter()
    }

    /// Every update, waiting for each, until the scan ends.
    pub fn wait(&self) -> impl Iterator<Item = Update> + '_ {
        self.updates.iter()
    }

    /// Stops the scan. Its threads stop at the next file. Updates sent before then can still be
    /// read.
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
    wake: Arc<dyn Fn() + Send + Sync>,
    cancel: Arc<AtomicBool>,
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
        (self.wake)();
        true
    }
}

/// Walks the tree and sends each folder, then reads and sends the sort times. Listing folders is
/// quick, so the whole tree and its counts arrive before the slower reads of each photo's EXIF.
fn run(root: &Path, out: &Out) {
    let mut photos = Vec::new();
    let walked = walk(root, |folder| {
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
    if !out.cancelled() && read_times(&photos, out) {
        out.send(Update::Done);
    }
}

/// Reads the photos' sort times on several threads, since most of the time goes to waiting on
/// the disk. Returns false when the scan was cancelled.
fn read_times(photos: &[Photo], out: &Out) -> bool {
    let next = AtomicUsize::new(0);
    let threads = thread::available_parallelism()
        .map_or(4, |n| n.get())
        .min(photos.len().max(1));
    thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut batch = Vec::with_capacity(BATCH);
                while !out.cancelled() {
                    let Some(photo) = photos.get(next.fetch_add(1, Ordering::Relaxed)) else {
                        break;
                    };
                    if let Some(key) = key(photo) {
                        batch.push((key.to_path_buf(), sort_time(photo)));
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

/// What a scan has sent so far, put together.
#[derive(Debug, Default)]
pub struct Scanned {
    tree: Option<Folder>,
    times: HashMap<PathBuf, DateTime<Utc>>,
    error: Option<io::Error>,
    done: bool,
}

impl Scanned {
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Folder(folder) => match &mut self.tree {
                None => self.tree = Some(folder),
                Some(tree) => {
                    let added = tree.insert(folder);
                    debug_assert!(added.is_ok(), "the scan sends parents first");
                }
            },
            Update::Times(times) => self.times.extend(times),
            Update::Failed(e) => {
                self.error = Some(e);
                self.done = true;
            }
            Update::Done => self.done = true,
        }
    }

    /// The tree read so far. Until the scan is done, folders are still arriving and the counts
    /// still grow.
    pub fn tree(&self) -> Option<&Folder> {
        self.tree.as_ref()
    }

    /// Why the top folder couldn't be read.
    pub fn error(&self) -> Option<&io::Error> {
        self.error.as_ref()
    }

    pub fn is_done(&self) -> bool {
        self.done
    }

    /// The photo's sort time, once the scan has read it.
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

    /// Photo files with no EXIF, so each sorts by its modified time, given in minutes.
    fn shoot(files: &[(&str, i64)]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for (rel, minute) in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            let when = DateTime::UNIX_EPOCH + chrono::TimeDelta::minutes(*minute);
            File::create(&path)
                .unwrap()
                .set_modified(when.into())
                .unwrap();
        }
        tmp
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
            wake: Arc::new(wake),
            cancel: cancel.clone(),
        };
        (out, rx)
    }

    #[test]
    fn a_scan_sends_the_folders_then_the_times_then_done() {
        let tmp = shoot(&[
            ("c.jpg", 2),
            ("a/b.jpg", 3),
            ("a/x/d.raf", 1),
            ("e/f.jpg", 4),
        ]);
        let woken = Arc::new(AtomicUsize::new(0));
        let w = woken.clone();
        let scan = Scan::start(tmp.path().to_path_buf(), move || {
            w.fetch_add(1, Ordering::Relaxed);
        });
        let updates: Vec<Update> = scan.wait().collect();
        let folders: Vec<_> = updates
            .iter()
            .map_while(|u| match u {
                Update::Folder(f) => Some(f.path().strip_prefix(tmp.path()).unwrap().to_owned()),
                _ => None,
            })
            .collect();
        assert_eq!(folders, ["", "a", "a/x", "e"].map(PathBuf::from));
        assert!(matches!(updates.last(), Some(Update::Done)));
        assert_eq!(woken.load(Ordering::Relaxed), updates.len());

        let mut scanned = Scanned::default();
        for u in updates {
            scanned.apply(u);
        }
        assert!(scanned.is_done());
        assert_eq!(scanned.tree().unwrap().total_photos(), 4);
        let view = scanned.view(tmp.path()).unwrap();
        assert_eq!(bases(&view), ["d", "c", "b", "f"]);
        let a = scanned.view(&tmp.path().join("a")).unwrap();
        assert_eq!(bases(&a), ["d", "b"]);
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
        scanned.apply(Update::Times(vec![(
            tmp.path().join("a/z.jpg"),
            DateTime::UNIX_EPOCH,
        )]));
        let view = scanned.view(tmp.path()).unwrap();
        assert_eq!(bases(&view), ["z", "x", "y"]);
        assert!(!scanned.is_done());
    }

    #[test]
    fn a_missing_top_folder_fails_the_scan() {
        let tmp = tempfile::tempdir().unwrap();
        let scan = Scan::start(tmp.path().join("gone"), || {});
        let mut scanned = Scanned::default();
        for u in scan.wait() {
            scanned.apply(u);
        }
        assert!(scanned.is_done());
        assert_eq!(scanned.error().unwrap().kind(), io::ErrorKind::NotFound);
        assert!(scanned.tree().is_none());
    }

    #[test]
    fn a_cancelled_scan_sends_nothing_more() {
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
    fn cancelling_during_the_times_stops_them() {
        let files: Vec<(String, i64)> = (0..500).map(|i| (format!("{i:03}.jpg"), i)).collect();
        let refs: Vec<(&str, i64)> = files.iter().map(|(n, m)| (n.as_str(), *m)).collect();
        let tmp = shoot(&refs);
        let cancel = Arc::new(AtomicBool::new(false));
        let sent = Arc::new(AtomicUsize::new(0));
        // Cancel after the folder and the first batch of times.
        let (c, s) = (cancel.clone(), sent.clone());
        let (out, rx) = out(&cancel, move || {
            if s.fetch_add(1, Ordering::Relaxed) == 1 {
                c.store(true, Ordering::Relaxed);
            }
        });
        run(tmp.path(), &out);
        drop(out);
        let times: usize = rx
            .iter()
            .map(|u| match u {
                Update::Times(t) => t.len(),
                Update::Done => panic!("a cancelled scan isn't done"),
                _ => 0,
            })
            .sum();
        assert!(times < 500, "{times} times were sent");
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
