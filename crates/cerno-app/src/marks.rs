//! Reads the marks of the photos in view from their sidecars, in the background (D-05, D-16).
//!
//! The rows ask for their photos' marks each time they're rebuilt. Only photos not asked for
//! before are read, so a scan that streams in reads each photo once. One worker reads them in
//! order and sends them back in batches.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cerno_core::{Mark, Photo, read_mark};
use eframe::egui;

use crate::list::Row;

/// How long the worker reads before it sends back what it has, so a big folder wakes the window
/// a few times a second rather than once for each photo.
const BATCH: Duration = Duration::from_millis(50);

/// The marks of the photos in view.
pub struct Marks {
    jobs: Option<mpsc::Sender<Job>>,
    done: mpsc::Receiver<Done>,
    /// Lets a test send what the worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    /// The photos asked for, by their row's key.
    asked: HashSet<PathBuf>,
    /// The marks read so far. A photo read and unmarked isn't here.
    marks: HashMap<PathBuf, Mark>,
    /// Goes up each time the window starts over, so marks asked for before are left out.
    generation: u64,
    /// What the worker checks between photos, so it drops work no longer wanted.
    live: Arc<Live>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Live {
    /// The generation now asked for. A job from an older one is left unread.
    generation: AtomicU64,
    /// Set when the window closes.
    stop: AtomicBool,
}

struct Job {
    generation: u64,
    photos: Vec<(PathBuf, Photo)>,
}

struct Done {
    generation: u64,
    marks: Vec<(PathBuf, Option<Mark>)>,
}

impl Marks {
    pub fn new(ctx: &egui::Context) -> Marks {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (send, done) = mpsc::channel();
        let live = Arc::new(Live::default());
        let worker = {
            let (live, send, ctx) = (live.clone(), send.clone(), ctx.clone());
            thread::Builder::new()
                .name("marks".into())
                .spawn(move || work(&inbox, &live, &send, &ctx))
                .expect("a thread for marks")
        };
        Marks::with(jobs, send, done, live, Some(worker))
    }

    /// Marks with no worker, and the jobs it would get, for a test to look at.
    #[cfg(test)]
    fn without_worker() -> (Marks, mpsc::Receiver<Job>) {
        let (jobs, inbox) = mpsc::channel::<Job>();
        let (send, done) = mpsc::channel();
        (Marks::with(jobs, send, done, Arc::default(), None), inbox)
    }

    fn with(
        jobs: mpsc::Sender<Job>,
        #[cfg_attr(not(test), allow(unused_variables))] send: mpsc::Sender<Done>,
        done: mpsc::Receiver<Done>,
        live: Arc<Live>,
        worker: Option<JoinHandle<()>>,
    ) -> Marks {
        Marks {
            jobs: Some(jobs),
            done,
            #[cfg(test)]
            send,
            asked: HashSet::new(),
            marks: HashMap::new(),
            generation: 0,
            live,
            worker,
        }
    }

    /// Takes in the marks read since the last frame. Call it once a frame.
    pub fn poll(&mut self) {
        for Done { generation, marks } in self.done.try_iter() {
            if generation != self.generation {
                continue;
            }
            for (key, mark) in marks {
                match mark {
                    Some(mark) => self.marks.insert(key, mark),
                    None => self.marks.remove(&key),
                };
            }
        }
    }

    /// Asks for the marks of `rows`. Photos asked for before aren't read again.
    pub fn want(&mut self, rows: &[Row]) {
        let photos: Vec<(PathBuf, Photo)> = rows
            .iter()
            .filter(|r| !self.asked.contains(&r.key))
            .map(|r| (r.key.clone(), r.photo.clone()))
            .collect();
        self.asked.extend(photos.iter().map(|(key, _)| key.clone()));
        if photos.is_empty() {
            return;
        }
        let job = Job {
            generation: self.generation,
            photos,
        };
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    /// The photo's mark, by its row's key. None when it has none, or it hasn't been read yet.
    pub fn get(&self, key: &Path) -> Option<&Mark> {
        self.marks.get(key)
    }

    /// Starts over, for a folder opened again, so marks changed since are read afresh.
    pub fn clear(&mut self) {
        self.asked.clear();
        self.marks.clear();
        self.generation += 1;
        self.live
            .generation
            .store(self.generation, Ordering::Relaxed);
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        // The worker stops at its next photo.
        self.live.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The worker: reads each job's marks in order until the window stops. A sidecar that can't be
/// read, or that panics the reader, counts as no mark.
fn work(inbox: &mpsc::Receiver<Job>, live: &Live, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    for Job { generation, photos } in inbox {
        let mut marks = Vec::new();
        let mut since = Instant::now();
        let count = photos.len();
        for (i, (key, photo)) in photos.into_iter().enumerate() {
            if live.stop.load(Ordering::Relaxed) {
                return;
            }
            if live.generation.load(Ordering::Relaxed) != generation {
                break;
            }
            let mark = catch_unwind(AssertUnwindSafe(|| read_mark(&photo)))
                .ok()
                .and_then(Result::ok)
                .flatten();
            marks.push((key, mark));
            if i + 1 < count && since.elapsed() < BATCH {
                continue;
            }
            let marks = std::mem::take(&mut marks);
            // Photos with no mark change nothing shown, so they needn't wake the window.
            let shows = marks.iter().any(|(_, mark)| mark.is_some());
            if send.send(Done { generation, marks }).is_err() {
                return;
            }
            if shows {
                ctx.request_repaint();
            }
            since = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use cerno_core::write_mark;

    use super::*;

    /// One empty JPEG per name under `root`, as rows.
    fn rows(root: &Path, names: &[&str]) -> Vec<Row> {
        names
            .iter()
            .map(|n| {
                let key = root.join(format!("{n}.jpg"));
                std::fs::write(&key, b"").unwrap();
                Row {
                    photo: cerno_core::pair([key.clone()]).remove(0),
                    key,
                    name: n.to_string(),
                    kind: cerno_core::Kind::Jpg,
                    subfolder: None,
                    duplicate: false,
                }
            })
            .collect()
    }

    /// Polls until every row's mark has been read.
    fn settle(marks: &mut Marks, rows: &[Row], expect: usize) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while rows.iter().filter(|r| marks.get(&r.key).is_some()).count() < expect {
            assert!(Instant::now() < deadline, "the marks never came");
            thread::sleep(Duration::from_millis(1));
            marks.poll();
        }
    }

    #[test]
    fn reads_each_photos_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        write_mark(&rows[0].photo, Some(&Mark::Delete)).unwrap();
        write_mark(&rows[2].photo, Some(&Mark::Move("./picks".into()))).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        settle(&mut marks, &rows, 2);
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
        assert_eq!(marks.get(&rows[1].key), None);
        assert_eq!(marks.get(&rows[2].key), Some(&Mark::Move("./picks".into())));
    }

    #[test]
    fn a_photo_asked_for_again_isnt_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, jobs) = Marks::without_worker();
        let keys = |job: Job| job.photos.into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        marks.want(&rows[..1]);
        assert_eq!(keys(jobs.try_recv().unwrap()), [rows[0].key.clone()]);
        marks.want(&rows);
        assert_eq!(keys(jobs.try_recv().unwrap()), [rows[1].key.clone()]);
        marks.want(&rows);
        assert!(jobs.try_recv().is_err(), "nothing new to read");
        // After clear() they're all read again, in a new generation.
        marks.clear();
        marks.want(&rows);
        let job = jobs.try_recv().unwrap();
        assert_eq!(job.generation, 1);
        assert_eq!(keys(job).len(), 2);
    }

    #[test]
    fn clear_reads_them_afresh_and_drops_marks_asked_for_before() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let mut marks = Marks::new(&egui::Context::default());
        let stale = Done {
            generation: marks.generation,
            marks: vec![(rows[0].key.clone(), Some(Mark::Delete))],
        };
        marks.clear();
        marks.send.send(stale).unwrap();
        marks.poll();
        assert_eq!(
            marks.get(&rows[0].key),
            None,
            "a mark from before is dropped"
        );
        write_mark(&rows[0].photo, Some(&Mark::Move("./picks".into()))).unwrap();
        marks.want(&rows);
        settle(&mut marks, &rows, 1);
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Move("./picks".into())));
    }

    #[test]
    fn a_mark_read_as_none_clears_one_held() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let mut marks = Marks::new(&egui::Context::default());
        let key = rows[0].key.clone();
        let generation = marks.generation;
        let send = |mark| Done {
            generation,
            marks: vec![(key.clone(), mark)],
        };
        marks.send.send(send(Some(Mark::Delete))).unwrap();
        marks.poll();
        assert_eq!(marks.get(&key), Some(&Mark::Delete));
        marks.send.send(send(None)).unwrap();
        marks.poll();
        assert_eq!(marks.get(&key), None);
    }

    /// Runs the worker on `jobs` until they're done, and gives what it sent back.
    fn run(live: &Live, jobs: Vec<Job>) -> Vec<Done> {
        let (send_job, inbox) = mpsc::channel();
        for job in jobs {
            send_job.send(job).unwrap();
        }
        drop(send_job);
        let (send, done) = mpsc::channel();
        work(&inbox, live, &send, &egui::Context::default());
        done.try_iter().collect()
    }

    fn job(generation: u64, rows: &[Row]) -> Job {
        Job {
            generation,
            photos: rows
                .iter()
                .map(|r| (r.key.clone(), r.photo.clone()))
                .collect(),
        }
    }

    #[test]
    fn the_worker_leaves_a_job_from_before_a_clear_unread() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let live = Live::default();
        live.generation.store(1, Ordering::Relaxed);
        let done = run(&live, vec![job(0, &rows), job(1, &rows[1..])]);
        let read: Vec<_> = done.iter().flat_map(|d| &d.marks).map(|(k, _)| k).collect();
        assert_eq!(
            read,
            [&rows[1].key],
            "only the job in the generation asked for"
        );
    }

    #[test]
    fn the_worker_stops_when_the_window_closes() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let live = Live::default();
        live.stop.store(true, Ordering::Relaxed);
        assert!(run(&live, vec![job(0, &rows)]).is_empty());
    }

    #[test]
    fn many_photos_all_come_back() {
        let tmp = tempfile::tempdir().unwrap();
        let names: Vec<String> = (0..200).map(|i| format!("p{i:03}")).collect();
        let rows = rows(
            tmp.path(),
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        for row in &rows {
            write_mark(&row.photo, Some(&Mark::Delete)).unwrap();
        }
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        settle(&mut marks, &rows, 200);
        assert!(
            rows.iter()
                .all(|r| marks.get(&r.key) == Some(&Mark::Delete))
        );
    }
}
