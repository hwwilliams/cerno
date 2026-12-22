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
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cerno_core::settings::TARGETS;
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

/// The keys for the move targets.
const TARGET_KEYS: [egui::Key; TARGETS] = {
    use egui::Key::*;
    [Num1, Num2, Num3, Num4, Num5, Num6, Num7, Num8, Num9]
};

/// What some digit keys type on keyboards that need Shift for a digit, such as 4 and 6 on a French
/// one. The others there type what egui has no key for, and it gives the digit for those itself.
const TYPED_BY_DIGITS: [egui::Key; 4] = {
    use egui::Key::*;
    [Quote, Minus, Exclamationmark, Plus]
};

fn is_digit(key: egui::Key) -> bool {
    key == egui::Key::Num0 || TARGET_KEYS.contains(&key)
}

impl MarkKey {
    /// What `key` stands for. `physical` is where it sits on a US keyboard. That counts only for the
    /// signs above, since the number pad without Num Lock has Home and the arrows on its digits.
    pub fn for_key(key: egui::Key, physical: Option<egui::Key>) -> Option<MarkKey> {
        let typed = TYPED_BY_DIGITS.contains(&key);
        match physical.filter(|&k| typed && is_digit(k)).unwrap_or(key) {
            egui::Key::X => Some(MarkKey::Delete),
            egui::Key::Num0 => Some(MarkKey::Clear),
            key => (TARGET_KEYS.iter().position(|&k| k == key)).map(MarkKey::Target),
        }
    }
}

/// The digit keys held down: where each one sits, and what it came down as. With Shift pressed or let
/// go in between, a key comes up as another one, such as a 1 as a !. egui would then hold on to the 1
/// and take the next one for a repeat.
#[derive(Default)]
pub struct HeldDigits(HashSet<(egui::Key, egui::Key)>);

impl HeldDigits {
    /// Lets go of the digit keys released this frame. Call it once a frame.
    pub fn update(&mut self, input: &mut egui::InputState) {
        for event in &input.events {
            let (key, physical, pressed) = match event {
                egui::Event::Key {
                    key,
                    physical_key: Some(physical),
                    pressed,
                    ..
                } if is_digit(*physical) => (*key, *physical, *pressed),
                // egui lets go of every key then.
                egui::Event::WindowFocused(false) => {
                    self.0.clear();
                    continue;
                }
                _ => continue,
            };
            if pressed {
                self.0.insert((physical, key));
                input.keys_down.insert(key);
            } else {
                for (_, down) in self.0.extract_if(|(sits, _)| *sits == physical) {
                    input.keys_down.remove(&down);
                }
            }
        }
    }
}

/// How long the worker reads before it sends back what it has, so a big folder wakes the window
/// a few times a second rather than once for each photo.
const BATCH: Duration = Duration::from_millis(50);

/// The marks of the photos in view.
pub struct Marks {
    shared: Arc<Shared>,
    done: mpsc::Receiver<Done>,
    /// Lets a test send what the worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    /// The photos asked for, by their row's key.
    asked: HashSet<PathBuf>,
    /// The marks read or made so far. A photo that isn't here hasn't been read yet.
    marks: HashMap<PathBuf, Held>,
    /// How many writes there have been. Each one's number tells it apart.
    writes: u64,
    /// The marks made since the window last started over, oldest first, for undo.
    changes: Vec<Change>,
    /// The last write before the window last started over. A mark read since then is newer.
    old_writes: u64,
    /// Goes up each time the window starts over, so marks asked for before are left out.
    generation: u64,
    worker: Option<JoinHandle<()>>,
}

/// A photo's mark, as far as the window knows.
struct Held {
    mark: Option<Mark>,
    /// The number of its last write, or 0 for a mark that was only read.
    write: u64,
}

/// A mark made, and what undo needs to take it back.
struct Change {
    row: Row,
    /// The mark the photo had before, and the one it was given.
    before: Option<Mark>,
    after: Option<Mark>,
    /// The number of the write.
    write: u64,
    /// The number of the write that took it back. It's kept, since that write can still fail.
    undone: Option<u64>,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

#[derive(Default)]
struct Queue {
    writes: VecDeque<Write>,
    /// The photos to read, by their rows' keys.
    reads: VecDeque<(PathBuf, Photo)>,
    /// The generation that `reads` belongs to.
    generation: u64,
    /// Set when the window closes. The writes are still finished then.
    stop: bool,
}

/// A photo's new mark, to write to its sidecar.
struct Write {
    number: u64,
    key: PathBuf,
    photo: Photo,
    mark: Option<Mark>,
}

/// What the worker does next.
enum Job {
    Write(Write),
    Read {
        key: PathBuf,
        photo: Photo,
        generation: u64,
        /// No other photo is waiting to be read.
        last: bool,
    },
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
        let (mut marks, send) = Marks::without_worker();
        let (shared, ctx) = (marks.shared.clone(), ctx.clone());
        let worker = thread::Builder::new()
            .name("marks".into())
            .spawn(move || work(&shared, &send, &ctx))
            .expect("a thread for marks");
        marks.worker = Some(worker);
        marks
    }

    /// Marks with no worker yet, and where it sends what it has done.
    fn without_worker() -> (Marks, mpsc::Sender<Done>) {
        let (send, done) = mpsc::channel();
        let marks = Marks {
            shared: Arc::default(),
            done,
            #[cfg(test)]
            send: send.clone(),
            asked: HashSet::new(),
            marks: HashMap::new(),
            writes: 0,
            changes: Vec::new(),
            old_writes: 0,
            generation: 0,
            worker: None,
        };
        (marks, send)
    }

    /// Takes in the marks read since the last frame, and gives the writes that failed. Call it once
    /// a frame.
    pub fn poll(&mut self) -> Vec<Failed> {
        let mut failures = Vec::new();
        // Taken out first, since a failure can lead to another write.
        for done in self.done.try_iter().collect::<Vec<_>>() {
            match done {
                Done::Read { generation, marks } if generation == self.generation => {
                    for (key, mark) in marks {
                        let held = self.marks.get(&key);
                        // One made since it was read is newer.
                        if held.is_none_or(|held| held.write <= self.old_writes) {
                            self.marks.insert(key, Held { mark, write: 0 });
                        }
                    }
                }
                Done::Read { .. } => {}
                Done::Failed {
                    write,
                    error,
                    holds,
                } => {
                    // Unless a newer write of this photo is on its way, it shows what it has.
                    if let Some(held) = self.marks.get_mut(&write.key)
                        && held.write == write.number
                    {
                        held.mark = holds;
                    }
                    self.forget(write.number);
                    let photo = write.photo;
                    failures.push(Failed { photo, error });
                }
            }
        }
        failures
    }

    /// Asks for the marks of `rows`. Photos asked for before aren't read again.
    pub fn want(&mut self, rows: &[Row]) {
        let mut queue = lock(&self.shared);
        for row in rows {
            if !self.asked.contains(&row.key) {
                self.asked.insert(row.key.clone());
                queue.reads.push_back((row.key.clone(), row.photo.clone()));
            }
        }
        self.shared.wake.notify_one();
    }

    /// Gives `row`'s photo this mark, or none, in place of the one it has. It shows at once, and is
    /// written to the sidecar in the background. `poll` says when that fails.
    pub fn set(&mut self, row: &Row, mark: Option<Mark>) {
        let before = self.read_now(row);
        self.write(row, mark.clone());
        self.changes.push(Change {
            row: row.clone(),
            before,
            after: mark,
            write: self.writes,
            undone: None,
        });
    }

    /// Takes back the last mark made, or cleared, and gives the photo's row. None when there's
    /// nothing left to undo.
    pub fn undo(&mut self) -> Option<Row> {
        let at = self.changes.iter().rposition(|c| c.undone.is_none())?;
        self.take_back(at);
        Some(self.changes[at].row.clone())
    }

    /// Writes the mark that the photo had before change `at`.
    fn take_back(&mut self, at: usize) {
        let Change { row, before, .. } = &self.changes[at];
        let (row, before) = (row.clone(), before.clone());
        self.write(&row, before);
        self.changes[at].undone = Some(self.writes);
    }

    /// Keeps the changes true to the sidecars once write `number` has failed.
    fn forget(&mut self, number: u64) {
        let undo = self.changes.iter_mut().find(|c| c.undone == Some(number));
        if let Some(change) = undo {
            // The photo still has the mark, so undo can try again.
            change.undone = None;
            return;
        }
        let Some(at) = self.changes.iter().position(|c| c.write == number) else {
            return;
        };
        let failed = self.changes.remove(at);
        // The photo's next change then came after what the photo had before the failed one.
        let same = |c: &Change| c.row.key == failed.row.key;
        let Some(next) = (at..self.changes.len()).find(|&i| same(&self.changes[i])) else {
            return;
        };
        self.changes[next].before = failed.before;
        let last = self.marks.get(&failed.row.key).map(|held| held.write);
        if last.is_some() && self.changes[next].undone == last {
            // Undo went back to the mark that failed, not to the one before it.
            self.take_back(next);
        }
        let Change { before, after, .. } = &self.changes[next];
        if before == after {
            self.changes.remove(next);
        }
    }

    fn write(&mut self, row: &Row, mark: Option<Mark>) {
        self.writes += 1;
        let held = Held {
            mark: mark.clone(),
            write: self.writes,
        };
        self.marks.insert(row.key.clone(), held);
        lock(&self.shared).writes.push_back(Write {
            number: self.writes,
            key: row.key.clone(),
            photo: row.photo.clone(),
            mark,
        });
        self.shared.wake.notify_one();
    }

    /// The mark of `row`'s photo, read now if it hasn't been yet. For a key that acts on the mark
    /// the photo has.
    pub fn read_now(&mut self, row: &Row) -> Option<Mark> {
        let held = self.marks.entry(row.key.clone()).or_insert_with(|| Held {
            mark: read(&row.photo),
            write: 0,
        });
        held.mark.clone()
    }

    /// The photo's mark, by its row's key. None when it has none, or it hasn't been read yet.
    pub fn get(&self, key: &Path) -> Option<&Mark> {
        self.marks.get(key)?.mark.as_ref()
    }

    /// Starts over, for a folder opened again, so marks changed since are read afresh. The writes
    /// still waiting go first, so the marks made show until they're read back. Undo doesn't go back
    /// past this.
    pub fn clear(&mut self) {
        self.changes.clear();
        self.asked.clear();
        self.marks.retain(|_, held| held.write > 0);
        self.old_writes = self.writes;
        self.generation += 1;
        let mut queue = lock(&self.shared);
        queue.reads.clear();
        queue.generation = self.generation;
    }
}

impl Drop for Marks {
    fn drop(&mut self) {
        {
            let mut queue = lock(&self.shared);
            queue.stop = true;
            queue.reads.clear();
        }
        self.shared.wake.notify_one();
        // The worker finishes its writes first.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        // The window is gone, so it can't say so.
        for Failed { photo, error } in self.poll() {
            let name = photo.base().to_string_lossy();
            eprintln!("cerno: can't change the mark of {name}: {error}");
        }
    }
}

impl Queue {
    /// Takes the next job. A write goes before every read.
    fn next(&mut self) -> Option<Job> {
        if let Some(write) = self.writes.pop_front() {
            return Some(Job::Write(write));
        }
        let (key, photo) = self.reads.pop_front()?;
        Some(Job::Read {
            key,
            photo,
            generation: self.generation,
            last: self.reads.is_empty(),
        })
    }
}

/// The worker: writes and reads marks until the window stops.
fn work(shared: &Shared, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    // The marks read and not sent yet, the generation they were read for, and since when.
    let (mut marks, mut read_for, mut since) = (Vec::new(), 0, Instant::now());
    loop {
        let job = {
            let mut queue = lock(shared);
            loop {
                if let Some(job) = queue.next() {
                    break job;
                }
                if queue.stop {
                    return;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        match job {
            Job::Write(write) => {
                if let Err(error) = write_now(&write) {
                    let holds = read(&write.photo);
                    let failed = Done::Failed {
                        write,
                        error,
                        holds,
                    };
                    let _ = send.send(failed);
                    ctx.request_repaint();
                }
            }
            Job::Read {
                key,
                photo,
                generation,
                last,
            } => {
                if read_for != generation {
                    marks.clear();
                    read_for = generation;
                }
                if marks.is_empty() {
                    since = Instant::now();
                }
                marks.push((key, read(&photo)));
                if !last && since.elapsed() < BATCH {
                    continue;
                }
                let marks = std::mem::take(&mut marks);
                let _ = send.send(Done::Read { generation, marks });
                // Even for photos with no mark, since one of them may still show an old one.
                ctx.request_repaint();
            }
        }
    }
}

/// The photo's mark. A sidecar that can't be read counts as no mark.
fn read(photo: &Photo) -> Option<Mark> {
    try_read(photo).ok().flatten()
}

/// The photo's mark, or why its sidecar can't be read.
pub fn try_read(photo: &Photo) -> io::Result<Option<Mark>> {
    catch_unwind(AssertUnwindSafe(|| read_mark(photo)))
        .unwrap_or_else(|_| Err(io::Error::other("Cerno couldn't read the sidecar")))
}

fn write_now(write: &Write) -> io::Result<()> {
    catch_unwind(AssertUnwindSafe(|| {
        write_mark(&write.photo, write.mark.as_ref())
    }))
    .unwrap_or_else(|_| Err(io::Error::other("Cerno couldn't edit the sidecar")))
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    // The queue is whole between any two lines that change it, so a panic leaves it usable.
    shared.queue.lock().unwrap_or_else(|e| e.into_inner())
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
        let (mut marks, _send) = Marks::without_worker();
        // The photos to read, taken off the queue.
        let taken = |marks: &Marks| {
            let reads = std::mem::take(&mut lock(&marks.shared).reads);
            reads.into_iter().map(|(key, _)| key).collect::<Vec<_>>()
        };
        marks.want(&rows[..1]);
        assert_eq!(taken(&marks), [rows[0].key.clone()]);
        marks.want(&rows);
        assert_eq!(taken(&marks), [rows[1].key.clone()]);
        marks.want(&rows);
        assert!(taken(&marks).is_empty(), "nothing new to read");
        // After clear() they're all read again, in a new generation, and only once.
        marks.clear();
        marks.want(&rows);
        marks.clear();
        marks.want(&rows);
        assert_eq!(lock(&marks.shared).generation, 2);
        assert_eq!(taken(&marks).len(), 2);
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
        let (mut marks, _send) = Marks::without_worker();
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
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        assert_eq!(marks.get(&rows[0].key), None);
        assert_eq!(marks.read_now(&rows[0]), Some(Mark::Delete));
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
    }

    #[test]
    fn undo_takes_back_each_mark_in_turn_and_no_mark_too() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let picks = Mark::Move("./picks".into());
        // Made before, and not read yet.
        write_mark(&rows[0].photo, Some(&picks)).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[1], Some(Mark::Delete));
        marks.set(&rows[0], None);
        let mut held = Vec::new();
        while let Some(row) = marks.undo() {
            held.push((row.name, marks.get(&row.key).cloned()));
        }
        let expected = [
            ("a", Some(Mark::Delete)),
            ("b", None),
            ("a", Some(picks.clone())),
        ];
        assert_eq!(held, expected.map(|(name, mark)| (name.to_owned(), mark)));
        drop(marks);
        assert!(holds(&rows[0], Some(&picks)));
        assert!(holds(&rows[1], None));
        assert!(!tmp.path().join("b.xmp").exists());
    }

    /// Fails the oldest write still waiting, of a photo whose sidecar holds `holds`.
    fn fail(marks: &mut Marks, holds: Option<Mark>) {
        let write = lock(&marks.shared).writes.pop_front().unwrap();
        let error = io::Error::other("no");
        let failed = Done::Failed {
            write,
            error,
            holds,
        };
        marks.send.send(failed).unwrap();
        assert_eq!(marks.poll().len(), 1);
    }

    /// The marks still waiting to be written, oldest first. They count as written.
    fn written(marks: &Marks) -> Vec<Option<Mark>> {
        let writes = std::mem::take(&mut lock(&marks.shared).writes);
        writes.into_iter().map(|write| write.mark).collect()
    }

    #[test]
    fn an_undo_that_cant_be_written_can_be_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[1], Some(Mark::Delete));
        written(&marks);
        assert_eq!(marks.undo().unwrap().name, "b");
        fail(&mut marks, Some(Mark::Delete));
        assert_eq!(marks.get(&rows[1].key), Some(&Mark::Delete));
        assert_eq!(marks.undo().unwrap().name, "b");
        assert_eq!(marks.undo().unwrap().name, "a");
        assert!(marks.undo().is_none());
        assert_eq!(written(&marks), [None, None]);
    }

    #[test]
    fn a_mark_that_failed_with_its_undo_leaves_nothing_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.set(&rows[0], Some(Mark::Delete));
        assert!(marks.undo().is_some());
        fail(&mut marks, None);
        fail(&mut marks, None);
        assert!(marks.undo().is_none());
    }

    #[test]
    fn clearing_a_mark_that_was_never_written_leaves_nothing_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[0], None);
        fail(&mut marks, None);
        assert!(marks.undo().is_none());
    }

    #[test]
    fn an_undo_to_a_mark_that_was_never_written_goes_back_past_it() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        let picks = Mark::Move("./picks".into());
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[0], Some(picks.clone()));
        assert!(marks.undo().is_some());
        fail(&mut marks, None);
        assert_eq!(marks.get(&rows[0].key), None);
        assert_eq!(written(&marks), [Some(picks), Some(Mark::Delete), None]);
        assert!(marks.undo().is_none());
    }

    #[test]
    fn undo_skips_a_mark_that_was_never_written() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        for mark in [Mark::Delete, Mark::Move("./picks".into())] {
            marks.set(&rows[0], Some(mark));
        }
        // The first one failed, so there was no delete mark to go back to.
        fail(&mut marks, None);
        assert!(marks.undo().is_some());
        assert_eq!(marks.get(&rows[0].key), None);
        assert!(marks.undo().is_none());
        // Another folder starts with nothing to undo.
        marks.set(&rows[1], Some(Mark::Delete));
        marks.clear();
        assert!(marks.undo().is_none());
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
        let (mut marks, send) = Marks::without_worker();
        let fail = |marks: &Marks| {
            let write = lock(&marks.shared).writes.pop_front().unwrap();
            let error = io::Error::other("no");
            let holds = None;
            let failed = Done::Failed {
                write,
                error,
                holds,
            };
            send.send(failed).unwrap();
        };
        marks.set(&rows[0], Some(Mark::Delete));
        fail(&marks);
        marks.set(&rows[0], Some(Mark::Move("./picks".into())));
        assert_eq!(marks.poll().len(), 1);
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Move("./picks".into())));
        fail(&marks);
        marks.clear();
        assert_eq!(marks.poll().len(), 1);
        assert_eq!(marks.get(&rows[0].key), None);
    }

    #[test]
    fn a_mark_on_its_way_to_the_sidecar_shows_in_a_folder_opened_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, send) = Marks::without_worker();
        marks.set(&rows[0], Some(Mark::Delete));
        marks.clear();
        assert_eq!(marks.read_now(&rows[0]), Some(Mark::Delete));
        // Read once it was written, and another app changed it since.
        let read = Done::Read {
            generation: marks.generation,
            marks: vec![(rows[0].key.clone(), None)],
        };
        send.send(read).unwrap();
        marks.poll();
        assert_eq!(marks.get(&rows[0].key), None);
    }

    #[test]
    fn a_mark_gone_from_its_sidecar_wakes_the_window() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let ctx = egui::Context::default();
        let (woke, wakes) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = woke.send(());
        });
        let mut marks = Marks::new(&ctx);
        marks.set(&rows[0], Some(Mark::Delete));
        let deadline = Instant::now() + Duration::from_secs(10);
        while read_mark(&rows[0].photo).unwrap().is_none() {
            assert!(Instant::now() < deadline, "the mark was never written");
            thread::sleep(Duration::from_millis(1));
        }
        // Another app takes it away, and the folder is opened again.
        write_mark(&rows[0].photo, None).unwrap();
        marks.clear();
        marks.want(&rows);
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        marks.poll();
        assert_eq!(marks.get(&rows[0].key), None);
    }

    #[test]
    fn a_write_goes_before_the_photos_still_to_read() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        marks.set(&rows[1], Some(Mark::Delete));
        let mut queue = lock(&marks.shared);
        let mut next = || match queue.next().unwrap() {
            Job::Write(write) => (write.key, None),
            Job::Read { key, last, .. } => (key, Some(last)),
        };
        assert_eq!(next(), (rows[1].key.clone(), None));
        assert_eq!(next(), (rows[0].key.clone(), Some(false)));
        assert_eq!(next(), (rows[1].key.clone(), Some(true)));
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
