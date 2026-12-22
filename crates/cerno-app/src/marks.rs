//! Reads the marks of the photos in view from their sidecars, and writes the ones that change, in
//! the background (D-05, D-16).
//!
//! The rows ask for their photos' marks each time they're rebuilt. Only photos not asked for
//! before are read, so a scan that streams in reads each photo once. One worker reads them in
//! order and sends them back in batches. It also writes, in the order the marks were made, and a
//! write goes before the reads still waiting.

use std::collections::{HashMap, HashSet, VecDeque};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cerno_core::{Mark, Photo, read_mark, write_mark};
use eframe::egui;

use crate::list::Row;

/// What a mark key marks the current photo for (D-28).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkKey {
    /// X.
    Delete,
    /// 1–9: a move target, counted from 0.
    Target(usize),
    /// 0: no mark.
    Clear,
}

impl MarkKey {
    pub fn for_key(key: egui::Key) -> Option<MarkKey> {
        use egui::Key::*;
        const TARGETS: [egui::Key; 9] = [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9];
        match key {
            X => Some(MarkKey::Delete),
            Num0 => Some(MarkKey::Clear),
            _ => (TARGETS.iter().position(|&k| k == key)).map(MarkKey::Target),
        }
    }
}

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
    /// The marks read or made so far. A photo that isn't here hasn't been read yet.
    marks: HashMap<PathBuf, Option<Mark>>,
    /// The last write of each photo written, by its row's key.
    writes: HashMap<PathBuf, u64>,
    /// How many writes there have been. Each one's number tells it apart.
    write_count: u64,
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
    /// Set when the window closes. Writes are still finished then.
    stop: AtomicBool,
}

enum Job {
    Read(Read),
    Write(Write),
}

/// Photos to read the marks of, by their rows' keys.
struct Read {
    generation: u64,
    photos: VecDeque<(PathBuf, Photo)>,
}

/// A photo's new mark, to write to its sidecar.
struct Write {
    number: u64,
    key: PathBuf,
    photo: Photo,
    mark: Option<Mark>,
}

enum Done {
    Read {
        generation: u64,
        marks: Vec<(PathBuf, Option<Mark>)>,
    },
    /// A write that failed, and the mark the sidecar holds. One that worked sends nothing.
    Failed {
        write: Write,
        error: io::Error,
        holds: Option<Mark>,
    },
}

/// A photo whose mark couldn't be written, and why.
pub struct Failed {
    pub photo: Photo,
    pub error: io::Error,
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
            writes: HashMap::new(),
            write_count: 0,
            generation: 0,
            live,
            worker,
        }
    }

    /// Takes in the marks read since the last frame, and gives the writes that failed. Call it once
    /// a frame.
    pub fn poll(&mut self) -> Vec<Failed> {
        let mut failures = Vec::new();
        for done in self.done.try_iter() {
            match done {
                Done::Read { generation, marks } if generation == self.generation => {
                    for (key, mark) in marks {
                        // One made since it was read is newer.
                        self.marks.entry(key).or_insert(mark);
                    }
                }
                Done::Read { .. } => {}
                Done::Failed {
                    write,
                    error,
                    holds,
                } => {
                    // Unless a newer write of this photo is on its way, it shows what it has.
                    if self.writes.get(&write.key) == Some(&write.number) {
                        self.marks.insert(write.key, holds);
                    }
                    let photo = write.photo;
                    failures.push(Failed { photo, error });
                }
            }
        }
        failures
    }

    /// Asks for the marks of `rows`. Photos asked for before aren't read again.
    pub fn want(&mut self, rows: &[Row]) {
        let photos: VecDeque<(PathBuf, Photo)> = rows
            .iter()
            .filter(|r| !self.asked.contains(&r.key))
            .map(|r| (r.key.clone(), r.photo.clone()))
            .collect();
        self.asked.extend(photos.iter().map(|(key, _)| key.clone()));
        if photos.is_empty() {
            return;
        }
        self.send(Job::Read(Read {
            generation: self.generation,
            photos,
        }));
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    /// Gives `row`'s photo this mark, or none, in place of the one it has. It shows at once, and is
    /// written to the sidecar in the background. `poll` says when that fails.
    pub fn set(&mut self, row: &Row, mark: Option<Mark>) {
        self.write_count += 1;
        self.marks.insert(row.key.clone(), mark.clone());
        self.writes.insert(row.key.clone(), self.write_count);
        self.send(Job::Write(Write {
            number: self.write_count,
            key: row.key.clone(),
            photo: row.photo.clone(),
            mark,
        }));
    }

    /// The mark of `row`'s photo, read now if it hasn't been yet. For a key that acts on the mark
    /// the photo has.
    pub fn read_now(&mut self, row: &Row) -> Option<Mark> {
        let read = || read(&row.photo);
        self.marks
            .entry(row.key.clone())
            .or_insert_with(read)
            .clone()
    }

    /// The photo's mark, by its row's key. None when it has none, or it hasn't been read yet.
    pub fn get(&self, key: &Path) -> Option<&Mark> {
        self.marks.get(key)?.as_ref()
    }

    /// Starts over, for a folder opened again, so marks changed since are read afresh.
    pub fn clear(&mut self) {
        self.asked.clear();
        self.marks.clear();
        self.writes.clear();
        self.generation += 1;
        self.live
            .generation
            .store(self.generation, Ordering::Relaxed);
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        // The worker leaves the photos still to read, and finishes its writes.
        self.live.stop.store(true, Ordering::Relaxed);
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The worker: writes and reads marks until the window stops, and finishes the writes even then.
/// Each write goes before the photos still to read.
fn work(inbox: &mpsc::Receiver<Job>, live: &Live, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    let mut reads: VecDeque<Read> = VecDeque::new();
    let mut marks = Vec::new();
    let mut since = Instant::now();
    loop {
        let job = if reads.is_empty() {
            match inbox.recv() {
                Ok(job) => Some(job),
                Err(_) => return,
            }
        } else {
            inbox.try_recv().ok()
        };
        match job {
            Some(Job::Write(write)) => {
                if let Err(error) = write_now(&write) {
                    let holds = read(&write.photo);
                    let _ = send.send(Done::Failed {
                        write,
                        error,
                        holds,
                    });
                    ctx.request_repaint();
                }
            }
            Some(Job::Read(read)) => reads.push_back(read),
            None => {
                let Some(Read { generation, photos }) = reads.front_mut() else {
                    continue;
                };
                let generation = *generation;
                let dropped = live.stop.load(Ordering::Relaxed)
                    || live.generation.load(Ordering::Relaxed) != generation;
                if dropped {
                    reads.pop_front();
                    marks.clear();
                    continue;
                }
                if marks.is_empty() {
                    since = Instant::now();
                }
                if let Some((key, photo)) = photos.pop_front() {
                    marks.push((key, read(&photo)));
                }
                if !photos.is_empty() && since.elapsed() < BATCH {
                    continue;
                }
                if photos.is_empty() {
                    reads.pop_front();
                }
                let marks = std::mem::take(&mut marks);
                // Photos with no mark change nothing shown, so they needn't wake the window.
                let shows = marks.iter().any(|(_, mark)| mark.is_some());
                let _ = send.send(Done::Read { generation, marks });
                if shows {
                    ctx.request_repaint();
                }
            }
        }
    }
}

/// The photo's mark. A sidecar that can't be read, or that panics the reader, counts as no mark.
fn read(photo: &Photo) -> Option<Mark> {
    catch_unwind(AssertUnwindSafe(|| read_mark(photo)))
        .ok()
        .and_then(Result::ok)
        .flatten()
}

fn write_now(write: &Write) -> io::Result<()> {
    catch_unwind(AssertUnwindSafe(|| {
        write_mark(&write.photo, write.mark.as_ref())
    }))
    .unwrap_or_else(|_| Err(io::Error::other("Cerno couldn't edit the sidecar")))
}

#[cfg(test)]
mod tests {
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
        let read = |job| match job {
            Job::Read(read) => read,
            Job::Write(_) => panic!("nothing was marked"),
        };
        let keys = |job| {
            let photos = read(job).photos.into_iter();
            photos.map(|(k, _)| k).collect::<Vec<_>>()
        };
        marks.want(&rows[..1]);
        assert_eq!(keys(jobs.try_recv().unwrap()), [rows[0].key.clone()]);
        marks.want(&rows);
        assert_eq!(keys(jobs.try_recv().unwrap()), [rows[1].key.clone()]);
        marks.want(&rows);
        assert!(jobs.try_recv().is_err(), "nothing new to read");
        // After clear() they're all read again, in a new generation.
        marks.clear();
        marks.want(&rows);
        let job = read(jobs.try_recv().unwrap());
        assert_eq!((job.generation, job.photos.len()), (1, 2));
    }

    #[test]
    fn clear_reads_them_afresh_and_drops_marks_asked_for_before() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let mut marks = Marks::new(&egui::Context::default());
        let stale = Done::Read {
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

    /// Whether the sidecar of `row`'s photo holds `mark`.
    fn holds(row: &Row, mark: Option<&Mark>) -> bool {
        read_mark(&row.photo).unwrap().as_ref() == mark
    }

    #[test]
    fn a_mark_shows_at_once_and_is_written_before_the_window_closes() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        let picks = Mark::Move("./picks".into());
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[0], Some(picks.clone()));
        marks.set(&rows[1], Some(Mark::Delete));
        marks.set(&rows[1], None);
        assert_eq!(marks.get(&rows[0].key), Some(&picks));
        assert_eq!(marks.get(&rows[1].key), None);
        drop(marks);
        assert!(holds(&rows[0], Some(&picks)));
        assert!(holds(&rows[1], None));
        assert!(!tmp.path().join("b.xmp").exists());
    }

    #[test]
    fn a_mark_read_late_doesnt_replace_one_made_since() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _jobs) = Marks::without_worker();
        marks.set(&rows[0], None);
        marks.set(&rows[1], Some(Mark::Delete));
        let late = Done::Read {
            generation: marks.generation,
            marks: vec![
                (rows[0].key.clone(), Some(Mark::Delete)),
                (rows[1].key.clone(), None),
            ],
        };
        marks.send.send(late).unwrap();
        assert!(marks.poll().is_empty());
        assert_eq!(marks.get(&rows[0].key), None);
        assert_eq!(marks.get(&rows[1].key), Some(&Mark::Delete));
    }

    #[test]
    fn a_mark_not_read_yet_is_read_when_a_key_needs_it() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        write_mark(&rows[0].photo, Some(&Mark::Delete)).unwrap();
        let (mut marks, _jobs) = Marks::without_worker();
        marks.want(&rows);
        assert_eq!(marks.get(&rows[0].key), None);
        assert_eq!(marks.read_now(&rows[0]), Some(Mark::Delete));
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
    }

    /// Polls until `count` writes have failed.
    fn failures(marks: &mut Marks, count: usize) -> Vec<Failed> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut failed = Vec::new();
        while failed.len() < count {
            assert!(Instant::now() < deadline, "the writes never failed");
            thread::sleep(Duration::from_millis(1));
            failed.extend(marks.poll());
        }
        failed
    }

    #[test]
    fn a_photo_whose_mark_cant_be_written_goes_back_to_what_its_sidecar_holds() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        write_mark(&rows[0].photo, Some(&Mark::Delete)).unwrap();
        let sidecar = tmp.path().join("a.xmp");
        let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&sidecar, permissions).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], Some(Mark::Move("./picks".into())));
        let failed = failures(&mut marks, 1);
        assert_eq!(failed[0].photo, rows[0].photo);
        assert_eq!(failed[0].error.to_string(), "the sidecar is read-only");
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
    }

    #[test]
    fn a_failed_write_leaves_a_newer_mark_and_another_folders_marks_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, jobs) = Marks::without_worker();
        let fail = |marks: &Marks| {
            let Ok(Job::Write(write)) = jobs.try_recv() else {
                panic!("nothing was written");
            };
            let error = io::Error::other("no");
            let holds = None;
            let failed = Done::Failed {
                write,
                error,
                holds,
            };
            marks.send.send(failed).unwrap();
        };
        marks.set(&rows[0], Some(Mark::Delete));
        fail(&marks);
        marks.set(&rows[0], Some(Mark::Move("./picks".into())));
        assert_eq!(marks.poll().len(), 1);
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Move("./picks".into())));
        fail(&marks);
        marks.clear();
        assert_eq!(marks.poll().len(), 1);
        // Still to be read, and not taken for a photo with no mark.
        assert!(marks.marks.is_empty());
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
        Job::Read(Read {
            generation,
            photos: rows
                .iter()
                .map(|r| (r.key.clone(), r.photo.clone()))
                .collect(),
        })
    }

    /// The photos read, in the order they were.
    fn read_keys(done: &[Done]) -> Vec<&PathBuf> {
        done.iter()
            .flat_map(|done| match done {
                Done::Read { marks, .. } => &marks[..],
                Done::Failed { .. } => &[],
            })
            .map(|(key, _)| key)
            .collect()
    }

    fn write(row: &Row, mark: Mark) -> Job {
        Job::Write(Write {
            number: 1,
            key: row.key.clone(),
            photo: row.photo.clone(),
            mark: Some(mark),
        })
    }

    #[test]
    fn a_write_goes_before_the_photos_still_to_read() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let jobs = vec![job(0, &rows), write(&rows[1], Mark::Delete)];
        let done = run(&Live::default(), jobs);
        let [Done::Read { marks, .. }] = &done[..] else {
            panic!("the reads come back together");
        };
        assert_eq!(marks[1], (rows[1].key.clone(), Some(Mark::Delete)));
    }

    #[test]
    fn the_worker_leaves_a_job_from_before_a_clear_unread() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let live = Live::default();
        live.generation.store(1, Ordering::Relaxed);
        let done = run(&live, vec![job(0, &rows), job(1, &rows[1..])]);
        assert_eq!(
            read_keys(&done),
            [&rows[1].key],
            "only the job in the generation asked for"
        );
    }

    #[test]
    fn the_worker_leaves_the_reads_but_not_the_writes_when_the_window_closes() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let live = Live::default();
        live.stop.store(true, Ordering::Relaxed);
        let jobs = vec![job(0, &rows), write(&rows[0], Mark::Delete)];
        assert!(run(&live, jobs).is_empty());
        assert!(holds(&rows[0], Some(&Mark::Delete)));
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
