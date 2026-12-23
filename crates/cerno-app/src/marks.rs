//! Reads the marks of the photos in view from their sidecars, and writes the marks and turns that
//! change, in the background (D-05, D-16, D-105).
//!
//! The rows ask for their photos' marks each time they're rebuilt. Only photos not asked for
//! before are read, so a scan that streams in reads each photo once. One worker reads them in
//! order and sends them back in batches. It also writes, in the order the keys were pressed, and a
//! write goes before the reads still waiting.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use cerno_core::settings::TARGETS;
use cerno_core::{Mark, Photo, Turn, read_mark, turn_photo, write_mark};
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

/// Whether `key` is one of the keys that turn a photo.
fn is_bracket(key: egui::Key) -> bool {
    matches!(key, egui::Key::OpenBracket | egui::Key::CloseBracket)
}

/// Whether this is a [ or ] typed with Option, which many keyboards on a Mac need for it. Some need
/// Shift as well. Elsewhere AltGr types them, and egui doesn't count that as a modifier.
pub fn typed_with_option(key: egui::Key, modifiers: egui::Modifiers) -> bool {
    let command = modifiers.ctrl || modifiers.command;
    cfg!(target_os = "macos") && is_bracket(key) && modifiers.alt && !command
}

/// The digit keys and the [ and ] held down: where each one sits, and what it came down as. With Shift
/// pressed or let go in between, a key comes up as another one, such as a 1 as a !. egui would then
/// hold on to the 1 and take the next one for a repeat. AltGr and Option do the same to a ] on
/// keyboards that need them for it.
#[derive(Default)]
pub struct HeldKeys(HashSet<(egui::Key, egui::Key)>);

impl HeldKeys {
    /// Lets go of the keys released this frame. Call it once a frame.
    pub fn update(&mut self, input: &mut egui::InputState) {
        for event in &input.events {
            let (key, physical, pressed) = match event {
                egui::Event::Key {
                    key,
                    physical_key: Some(physical),
                    pressed,
                    ..
                } => (*key, *physical, *pressed),
                // egui lets go of every key then.
                egui::Event::WindowFocused(false) => {
                    self.0.clear();
                    continue;
                }
                _ => continue,
            };
            if pressed {
                if is_digit(physical) || is_bracket(key) {
                    self.0.insert((physical, key));
                    input.keys_down.insert(key);
                }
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
    /// The photos asked for, by their row's key, and the number of the last time each one was.
    asked: HashMap<PathBuf, u64>,
    asks: u64,
    /// The marks read or made so far. A photo that isn't here hasn't been read yet.
    marks: HashMap<PathBuf, Held>,
    /// How many writes there have been. Each one's number tells it apart.
    writes: u64,
    /// The marks made since the window last started over, oldest first, for undo.
    changes: Vec<Change>,
    /// The photos with a turn still to be written, by their rows' keys, once for each turn.
    turning: Vec<PathBuf>,
    /// The photos turned since `take_turned` last gave them, by their rows' keys.
    turned: Vec<PathBuf>,
    /// The last write before the window last started over. A mark read since then is newer.
    old_writes: u64,
    /// Goes up each time the window starts over, so marks asked for before are left out.
    generation: u64,
    /// Goes up when what `known` gives may have changed.
    version: u64,
    worker: Option<JoinHandle<()>>,
}

/// What a photo's sidecar holds: its mark, or none. An error when it can't be read.
type Reading = Result<Option<Mark>, Unreadable>;

/// A photo's sidecar can't be read, so its mark isn't known.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Unreadable;

/// A photo's mark, as far as the window knows.
struct Held {
    mark: Reading,
    /// The number of its last write, or 0 for a mark that was only read.
    write: u64,
    /// That write isn't waiting any more, whether it worked or not.
    done: bool,
}

impl Held {
    /// A mark that was only read.
    fn read(mark: Reading) -> Held {
        Held {
            mark,
            write: 0,
            done: false,
        }
    }
}

/// A mark made, for undo. The worker knows whether it was written, and what the sidecar held before.
struct Change {
    row: Row,
    /// The mark the photo showed before. It shows again until the worker says what the sidecar holds.
    before: Option<Mark>,
    /// The number of the write.
    write: u64,
    /// Taken back. It's kept until that has been written, since that can still fail.
    undone: bool,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

#[derive(Default)]
struct Queue {
    edits: VecDeque<Edit>,
    /// The photos to read, by their rows' keys, with the numbers they were asked for by.
    reads: VecDeque<(PathBuf, u64, Photo)>,
    /// The generation that `reads` belongs to.
    generation: u64,
    /// Set when the window closes. The writes are still finished then.
    stop: bool,
}

/// A change to a photo's sidecar.
enum Edit {
    Mark(Write),
    Turn {
        key: PathBuf,
        photo: Photo,
        turn: Turn,
    },
    /// Says when every edit queued before it is done.
    Tell(mpsc::Sender<()>),
}

/// A mark to write to a photo's sidecar.
struct Write {
    number: u64,
    key: PathBuf,
    photo: Photo,
    what: What,
    /// The last write that undo can't go back past any more.
    old_writes: u64,
}

enum What {
    Mark(Option<Mark>),
    /// What the sidecar held before the write with this number.
    Undo(u64),
}

/// What the worker does next.
enum Job {
    Edit(Edit),
    Read {
        key: PathBuf,
        ask: u64,
        photo: Photo,
        generation: u64,
        /// No other photo is waiting to be read.
        last: bool,
    },
}

enum Done {
    Read {
        generation: u64,
        /// Each photo's key, the number it was asked for by, and what was read.
        marks: Vec<(PathBuf, u64, Reading)>,
    },
    /// A write, what came of it, and the mark the sidecar holds now.
    Wrote {
        write: Write,
        result: io::Result<Written>,
        holds: Reading,
    },
    /// A turn, and whether it was written.
    Turned {
        key: PathBuf,
        photo: Photo,
        result: io::Result<()>,
    },
}

enum Written {
    /// The photo has another mark now. This is the one it had before.
    Changed(Option<Mark>),
    /// The photo already had this mark.
    Same,
    Undone,
}

/// A mark or a turn that couldn't be written.
pub struct Failed {
    photo: Photo,
    /// What Cerno can't do, up to the photo's name.
    action: &'static str,
    error: io::Error,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = self.photo.base().to_string_lossy();
        write!(f, "Can't {} {name}: {}", self.action, self.error)
    }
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
            asked: HashMap::new(),
            asks: 0,
            marks: HashMap::new(),
            writes: 0,
            changes: Vec::new(),
            turning: Vec::new(),
            turned: Vec::new(),
            old_writes: 0,
            generation: 0,
            version: 0,
            worker: None,
        };
        (marks, send)
    }

    /// Takes in the marks read since the last frame, and gives the writes that failed. Call it once
    /// a frame.
    pub fn poll(&mut self) -> Vec<Failed> {
        let mut failures = Vec::new();
        for done in self.done.try_iter() {
            match done {
                Done::Read { generation, marks } if generation == self.generation => {
                    for (key, ask, mark) in marks {
                        // Forgotten since, and perhaps asked for again.
                        if self.asked.get(&key) != Some(&ask) {
                            continue;
                        }
                        let held = self.marks.get(&key);
                        // One made since it was read is newer.
                        if held.is_none_or(|held| held.write <= self.old_writes) {
                            self.marks.insert(key, Held::read(mark));
                        }
                    }
                    self.version += 1;
                }
                Done::Read { .. } => {}
                Done::Wrote {
                    write,
                    result,
                    holds,
                } => {
                    // Unless a newer write of this photo is on its way, it shows what it has.
                    if let Some(held) = self.marks.get_mut(&write.key)
                        && held.write == write.number
                    {
                        held.done = true;
                        if held.mark != holds {
                            held.mark = holds;
                            self.version += 1;
                        }
                    }
                    let photo = write.photo.clone();
                    if let Err(error) = settle(&mut self.changes, &write, result) {
                        failures.push(Failed {
                            photo,
                            action: "change the mark of",
                            error,
                        });
                    }
                }
                Done::Turned { key, photo, result } => {
                    if let Some(i) = self.turning.iter().position(|k| *k == key) {
                        self.turning.swap_remove(i);
                    }
                    match result {
                        Ok(()) => self.turned.push(key),
                        Err(error) => failures.push(Failed {
                            photo,
                            action: "turn",
                            error,
                        }),
                    }
                }
            }
        }
        failures
    }

    /// Asks for the marks of `rows`. Photos asked for before aren't read again.
    pub fn want(&mut self, rows: &[Row]) {
        let mut queue = lock(&self.shared);
        for row in rows {
            if !self.asked.contains_key(&row.key) {
                self.asks += 1;
                self.asked.insert(row.key.clone(), self.asks);
                let read = (row.key.clone(), self.asks, row.photo.clone());
                queue.reads.push_back(read);
            }
        }
        self.shared.wake.notify_one();
    }

    /// Gives `row`'s photo this mark, or none, in place of the one it has. It shows at once, and is
    /// written to the sidecar in the background. `poll` says when that fails.
    pub fn set(&mut self, row: &Row, mark: Option<Mark>) {
        let before = self.read_now(row);
        self.write(row, mark.clone(), What::Mark(mark));
        self.changes.push(Change {
            row: row.clone(),
            before,
            write: self.writes,
            undone: false,
        });
    }

    /// Takes back the last mark made, or cleared, and gives the photo's row. None when there's
    /// nothing left to undo.
    pub fn undo(&mut self) -> Option<Row> {
        let change = self.changes.iter_mut().rfind(|change| !change.undone)?;
        change.undone = true;
        let (row, before) = (change.row.clone(), change.before.clone());
        let what = What::Undo(change.write);
        self.write(&row, before, what);
        Some(row)
    }

    /// Turns `row`'s photo 90°, in the background. `take_turned` gives it once that's written, and
    /// `poll` says when it fails.
    pub fn turn(&mut self, row: &Row, turn: Turn) {
        self.turning.push(row.key.clone());
        self.queue(Edit::Turn {
            key: row.key.clone(),
            photo: row.photo.clone(),
            turn,
        });
    }

    /// Whether a turn of the photo is still to be written, by its row's key.
    pub fn is_turning(&self, key: &Path) -> bool {
        self.turning.iter().any(|turning| turning == key)
    }

    /// The photos turned since the last call, by their rows' keys.
    pub fn take_turned(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.turned)
    }

    /// Queues a write for `row`'s photo, which shows `mark` until the worker says what its sidecar
    /// holds.
    fn write(&mut self, row: &Row, mark: Option<Mark>, what: What) {
        self.writes += 1;
        let write = self.writes;
        let held = Held {
            mark: Ok(mark),
            write,
            done: false,
        };
        self.marks.insert(row.key.clone(), held);
        self.version += 1;
        self.queue(Edit::Mark(Write {
            number: write,
            key: row.key.clone(),
            photo: row.photo.clone(),
            what,
            old_writes: self.old_writes,
        }));
    }

    fn queue(&self, edit: Edit) {
        lock(&self.shared).edits.push_back(edit);
        self.shared.wake.notify_one();
    }

    /// The mark of `row`'s photo, read now if it hasn't been yet, or not since the window last started
    /// over. One still on its way to the sidecar counts as it is. For a key that acts on the mark the
    /// photo has.
    pub fn read_now(&mut self, row: &Row) -> Option<Mark> {
        let old = |held: &Held| held.done && held.write <= self.old_writes;
        if self.marks.get(&row.key).is_none_or(old) {
            let held = Held::read(read(&row.photo));
            self.marks.insert(row.key.clone(), held);
            self.version += 1;
        }
        self.get(&row.key).cloned()
    }

    /// The photo's mark, by its row's key. None when it has none, when it hasn't been read yet, and
    /// when it can't be. `is_known` tells those apart.
    pub fn get(&self, key: &Path) -> Option<&Mark> {
        self.marks.get(key)?.mark.as_ref().ok()?.as_ref()
    }

    /// Whether the photo's sidecar has been read, so that `get` can say that it has no mark.
    pub fn is_known(&self, key: &Path) -> bool {
        self.marks.get(key).is_some_and(|held| held.mark.is_ok())
    }

    /// What the photo's sidecar holds, by its row's key: its mark, none, or that it can't be read.
    /// None when it hasn't been read yet, or not since the window last started over.
    pub fn known(&self, key: &Path) -> Option<Result<Option<&Mark>, Unreadable>> {
        let held = self.marks.get(key)?;
        let read_since = held.write == 0 || held.write > self.old_writes;
        let mark = held.mark.as_ref().map(Option::as_ref);
        read_since.then_some(mark.map_err(|error| *error))
    }

    /// A number that goes up when what `known` gives may have changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Gives what to wait on, off the window's thread, until every mark and turn made so far has been
    /// written, or has failed. `recv` gives an error when the window has closed, and they're done then
    /// too.
    pub fn when_written(&self) -> mpsc::Receiver<()> {
        let (tell, written) = mpsc::channel();
        self.queue(Edit::Tell(tell));
        written
    }

    /// Lets go of the photos with these rows' keys, which have left their folder. Undo skips them, as a
    /// sidecar written now would be left on its own. One that comes back is read afresh.
    pub fn forget(&mut self, keys: &HashSet<PathBuf>) {
        self.changes
            .retain(|change| !keys.contains(&change.row.key));
        self.asked.retain(|key, _| !keys.contains(key));
        self.marks.retain(|key, _| !keys.contains(key));
        self.version += 1;
    }

    /// Has the next `want` read every sidecar again, as some may have changed on the disk. What's known
    /// shows until then, and undo stays. Only for when no mark is waiting to be written.
    pub fn read_again(&mut self) {
        self.asked.clear();
        for held in self.marks.values_mut() {
            held.write = 0;
            // For `read_now`, which then doesn't wait for `want`.
            held.done = true;
        }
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
        self.version += 1;
        let mut queue = lock(&self.shared);
        queue.reads.clear();
        queue.generation = self.generation;
    }
}

/// Keeps the changes true to the sidecars once `write` is done. Gives the error when it failed.
fn settle(changes: &mut Vec<Change>, write: &Write, result: io::Result<Written>) -> io::Result<()> {
    let number = match write.what {
        What::Mark(_) => write.number,
        What::Undo(number) => number,
    };
    let at = changes.iter().position(|change| change.write == number);
    match (&write.what, result) {
        (_, Ok(Written::Changed(before))) => {
            if let Some(at) = at {
                changes[at].before = before;
            }
        }
        // The sidecar went back to before this change, and so to before the photo's later ones.
        (_, Ok(Written::Undone)) => changes.retain(|change| {
            let undone = (number..write.number).contains(&change.write);
            !undone || change.row.key != write.key
        }),
        // It left the sidecar as it was, so there's nothing to take back.
        (What::Mark(_), result) => {
            at.map(|at| changes.remove(at));
            return result.map(|_| ());
        }
        // The photo still has the mark, so undo can try again.
        (What::Undo(_), result) => {
            if let Some(at) = at {
                changes[at].undone = false;
            }
            return result.map(|_| ());
        }
    }
    Ok(())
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
        for failed in self.poll() {
            eprintln!("cerno: {failed}");
        }
    }
}

impl Queue {
    /// Takes the next job. A write goes before every read.
    fn next(&mut self) -> Option<Job> {
        if let Some(edit) = self.edits.pop_front() {
            return Some(Job::Edit(edit));
        }
        let (key, ask, photo) = self.reads.pop_front()?;
        Some(Job::Read {
            key,
            ask,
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
    let mut writer = Writer::default();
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
            Job::Edit(edit) => {
                let _ = send.send(match edit {
                    Edit::Tell(tell) => {
                        let _ = tell.send(());
                        continue;
                    }
                    Edit::Mark(write) => writer.write(write),
                    Edit::Turn { key, photo, turn } => {
                        let result = guarded(|| turn_photo(&photo, turn));
                        Done::Turned { key, photo, result }
                    }
                });
                ctx.request_repaint();
            }
            Job::Read {
                key,
                ask,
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
                marks.push((key, ask, read(&photo)));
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

/// Writes marks, and keeps what each sidecar held before, so undo goes back to that whichever of the
/// writes failed.
#[derive(Default)]
struct Writer {
    /// By the number of the write that changed it: the photo's key, and its mark before.
    before: BTreeMap<u64, (PathBuf, Option<Mark>)>,
}

impl Writer {
    fn write(&mut self, write: Write) -> Done {
        while let Some(oldest) = self.before.first_entry()
            && *oldest.key() <= write.old_writes
        {
            oldest.remove();
        }
        let result = match &write.what {
            What::Mark(mark) => self.mark(&write, mark.as_ref()),
            What::Undo(number) => self.undo(&write, *number),
        };
        let (result, holds) = match result {
            Ok((written, holds)) => (Ok(written), holds),
            Err(error) => (Err(error), read(&write.photo)),
        };
        Done::Wrote {
            write,
            result,
            holds,
        }
    }

    /// Gives what came of it, and the mark the photo has now.
    fn mark(&mut self, write: &Write, mark: Option<&Mark>) -> io::Result<(Written, Reading)> {
        let before = write_now(&write.photo, mark)?;
        if before.as_ref() == mark {
            return Ok((Written::Same, Ok(before)));
        }
        let kept = (write.key.clone(), before.clone());
        self.before.insert(write.number, kept);
        Ok((Written::Changed(before), Ok(mark.cloned())))
    }

    /// Gives what came of it, and the mark the photo has now.
    fn undo(&mut self, write: &Write, number: u64) -> io::Result<(Written, Reading)> {
        // When that one was never written, a later one still can be, if its own undo failed.
        let mut since = self.before.range(number..).map(|(_, before)| before);
        let Some((_, before)) = since.find(|(key, _)| *key == write.key) else {
            return Ok((Written::Undone, read(&write.photo)));
        };
        let before = before.clone();
        write_now(&write.photo, before.as_ref())?;
        // The photo's later changes went with it.
        self.before
            .retain(|&later, (key, _)| later < number || *key != write.key);
        Ok((Written::Undone, Ok(before)))
    }
}

fn read(photo: &Photo) -> Reading {
    try_read(photo).map_err(|_| Unreadable)
}

/// The photo's mark, or why its sidecar can't be read.
pub fn try_read(photo: &Photo) -> io::Result<Option<Mark>> {
    catch_unwind(AssertUnwindSafe(|| read_mark(photo)))
        .unwrap_or_else(|_| Err(io::Error::other("Cerno couldn't read the sidecar")))
}

/// Writes the mark, and gives the one the photo had before.
fn write_now(photo: &Photo, mark: Option<&Mark>) -> io::Result<Option<Mark>> {
    guarded(|| write_mark(photo, mark))
}

/// Changes a sidecar. A panic fails this change, and the worker goes on to the next.
fn guarded<T>(change: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(change))
        .unwrap_or_else(|_| Err(io::Error::other("Cerno couldn't edit the sidecar")))
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    // The queue is whole between any two lines that change it, so a panic leaves it usable.
    shared.queue.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// One empty JPEG per name under `root`, as rows.
    pub fn rows(root: &Path, names: &[&str]) -> Vec<Row> {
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

    /// What the worker sends when it has read `mark` for the photo, as it was asked for last.
    fn late(marks: &Marks, row: &Row, mark: Option<Mark>) -> (PathBuf, u64, Reading) {
        (row.key.clone(), marks.asked[&row.key], Ok(mark))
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
            reads.into_iter().map(|(key, ..)| key).collect::<Vec<_>>()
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
    fn the_marks_made_so_far_can_be_waited_for() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let mut marks = Marks::new(&egui::Context::default());
        for row in &rows {
            marks.set(row, Some(Mark::Delete));
        }
        let written = marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        for row in &rows {
            assert_eq!(read_mark(&row.photo).unwrap(), Some(Mark::Delete));
        }
        // Closing the window finishes the writes, and the wait with them.
        marks.set(&rows[0], None);
        let written = marks.when_written();
        drop(marks);
        let _ = written.recv_timeout(Duration::from_secs(10));
        assert_eq!(read_mark(&rows[0].photo).unwrap(), None);
    }

    #[test]
    fn undo_skips_the_photos_that_left() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[1], Some(Mark::Delete));
        let written = marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        let sidecar = rows[1].key.with_extension("xmp");
        for file in [&rows[1].key, &sidecar] {
            std::fs::remove_file(file).unwrap();
        }
        marks.forget(&HashSet::from([rows[1].key.clone()]));
        assert_eq!(marks.known(&rows[1].key), None);
        assert_eq!(marks.undo().unwrap().key, rows[0].key);
        assert!(marks.undo().is_none());
        let written = marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(marks.poll().is_empty());
        assert!(!sidecar.exists());

        // Put back, it's read as if for the first time.
        std::fs::write(&rows[1].key, b"").unwrap();
        write_mark(&rows[1].photo, move_to("./picks").as_ref()).unwrap();
        marks.want(&rows);
        settle(&mut marks, &rows, 1);
        assert_eq!(marks.get(&rows[1].key), move_to("./picks").as_ref());
    }

    #[test]
    fn a_mark_read_again_is_the_one_on_the_disk_and_undo_stays() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[1], Some(Mark::Delete));
        let written = marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        write_mark(&rows[0].photo, move_to("./picks").as_ref()).unwrap();
        marks.read_again();
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
        marks.want(&rows);
        let deadline = Instant::now() + Duration::from_secs(10);
        while marks.get(&rows[0].key) != move_to("./picks").as_ref() {
            assert!(Instant::now() < deadline, "the new mark never came");
            thread::sleep(Duration::from_millis(1));
            assert!(marks.poll().is_empty());
        }
        assert_eq!(marks.get(&rows[1].key), Some(&Mark::Delete));
        assert_eq!(marks.undo().unwrap().key, rows[1].key);
        let written = marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(cerno_core::read_mark(&rows[1].photo).unwrap(), None);
    }

    #[test]
    fn a_key_reads_a_mark_again_after_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        assert_eq!(marks.read_now(&rows[0]), None);
        marks.set(&rows[1], delete());
        write_next(&marks, &mut Writer::default(), false);
        marks.poll();
        // Another app marks one and takes the other's mark away.
        write_mark(&rows[0].photo, delete().as_ref()).unwrap();
        write_mark(&rows[1].photo, None).unwrap();
        marks.read_again();
        assert_eq!(marks.read_now(&rows[0]), delete());
        assert_eq!(marks.read_now(&rows[1]), None);
    }

    #[test]
    fn what_was_read_before_a_photo_left_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, send) = Marks::without_worker();
        let key = &rows[0].key;
        let ask = |marks: &mut Marks| {
            marks.want(&rows);
            lock(&marks.shared).reads.pop_back().unwrap().1
        };
        let read = |ask, mark| {
            let marks = vec![(key.clone(), ask, Ok(mark))];
            send.send(Done::Read {
                generation: 0,
                marks,
            })
            .unwrap();
        };
        let before = ask(&mut marks);
        marks.forget(&HashSet::from([key.clone()]));
        read(before, None);
        marks.poll();
        assert_eq!(marks.known(key), None);
        // Nor does it count once the photo is back and asked for again.
        let after = ask(&mut marks);
        read(before, None);
        marks.poll();
        assert_eq!(marks.known(key), None);
        read(after, Some(Mark::Delete));
        marks.poll();
        assert_eq!(marks.known(key), Some(Ok(Some(&Mark::Delete))));
    }

    #[test]
    fn clear_reads_them_afresh_and_drops_marks_asked_for_before() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        let stale = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], Some(Mark::Delete))],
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
    fn a_photo_with_no_mark_is_known_once_its_sidecar_has_been_read() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "broken", "marked"]);
        std::fs::write(tmp.path().join("broken.xmp"), b"\xff\xfe").unwrap();
        write_mark(&rows[2].photo, Some(&Mark::Delete)).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        let known = |marks: &Marks| {
            let known = rows.iter().map(|row| marks.is_known(&row.key));
            known.collect::<Vec<_>>()
        };
        assert_eq!(known(&marks), [false; 3]);
        marks.want(&rows);
        settle(&mut marks, &rows, 1);
        assert_eq!(known(&marks), [true, false, true]);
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
        marks.want(&rows);
        marks.set(&rows[0], None);
        marks.set(&rows[1], Some(Mark::Delete));
        let read = Done::Read {
            generation: marks.generation,
            marks: vec![
                late(&marks, &rows[0], Some(Mark::Delete)),
                late(&marks, &rows[1], None),
            ],
        };
        marks.send.send(read).unwrap();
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
    fn no_mark_is_known_only_once_its_read_and_each_change_shows_in_the_version() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        let mut writer = Writer::default();
        let mut version = marks.version();
        let mut changed = |marks: &Marks| {
            let before = std::mem::replace(&mut version, marks.version());
            marks.version() > before
        };
        let read = |marks: &Marks| Done::Read {
            generation: marks.generation,
            marks: vec![late(marks, &rows[0], None)],
        };
        marks.want(&rows);
        assert_eq!(marks.known(&rows[0].key), None);
        assert!(!changed(&marks));
        marks.send.send(read(&marks)).unwrap();
        marks.poll();
        assert_eq!(marks.known(&rows[0].key), Some(Ok(None)));
        assert!(changed(&marks));
        marks.read_now(&rows[1]);
        assert_eq!(marks.known(&rows[1].key), Some(Ok(None)));
        assert!(changed(&marks));
        marks.read_now(&rows[1]);
        assert!(!changed(&marks), "it was read before");
        marks.set(&rows[0], delete());
        assert_eq!(marks.known(&rows[0].key), Some(Ok(delete().as_ref())));
        assert!(changed(&marks));
        write_next(&marks, &mut writer, false);
        marks.poll();
        assert!(!changed(&marks), "the sidecar holds what already shows");
        // The mark still shows in a folder opened again, but its sidecar may have changed since.
        marks.clear();
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
        assert_eq!(marks.known(&rows[0].key), None);
        assert!(changed(&marks));
        marks.want(&rows);
        marks.send.send(read(&marks)).unwrap();
        marks.poll();
        assert_eq!(marks.known(&rows[0].key), Some(Ok(None)));
    }

    #[test]
    fn a_key_reads_a_mark_again_in_a_folder_opened_again_once_it_was_written() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.set(&rows[0], delete());
        write_next(&marks, &mut Writer::default(), false);
        marks.poll();
        // Another app takes it away.
        write_mark(&rows[0].photo, None).unwrap();
        assert_eq!(marks.read_now(&rows[0]), delete());
        marks.clear();
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
        assert_eq!(marks.read_now(&rows[0]), None);
        assert_eq!(marks.known(&rows[0].key), Some(Ok(None)));
    }

    #[test]
    fn a_mark_that_goes_back_shows_in_the_version() {
        let tmp = tempfile::tempdir().unwrap();
        let row = photo_that_can_fail(tmp.path());
        let (mut marks, _send) = Marks::without_worker();
        marks.set(&row, delete());
        let version = marks.version();
        write_next(&marks, &mut Writer::default(), true);
        assert_eq!(marks.poll().len(), 1);
        assert_eq!(marks.known(&row.key), Some(Ok(None)));
        assert!(marks.version() > version);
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

    #[test]
    fn a_photo_is_turning_until_each_of_its_turns_is_written_or_has_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        std::fs::write(&rows[0].key, crate::thumbs::tests::jpeg(30, 20)).unwrap();
        // b isn't a JPEG, so it can't be turned.
        std::fs::write(&rows[1].key, b"not a photo").unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.turn(&rows[0], Turn::Right);
        marks.turn(&rows[0], Turn::Right);
        marks.turn(&rows[1], Turn::Right);
        assert!(rows.iter().all(|row| marks.is_turning(&row.key)));
        let deadline = Instant::now() + Duration::from_secs(10);
        let (mut turned, mut failed) = (0, 0);
        while turned + failed < 3 {
            assert!(Instant::now() < deadline, "the turns never ended");
            failed += marks.poll().len();
            turned += marks.take_turned().len();
            assert_eq!(marks.is_turning(&rows[0].key), turned < 2);
            assert_eq!(marks.is_turning(&rows[1].key), failed < 1);
        }
        assert_eq!((turned, failed), (2, 1));
    }

    #[test]
    fn a_turn_and_marks_made_moments_apart_are_all_written() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        std::fs::write(&rows[0].key, crate::thumbs::tests::jpeg(30, 20)).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], Some(Mark::Delete));
        marks.turn(&rows[0], Turn::Right);
        marks.set(&rows[1], Some(Mark::Delete));
        marks.turn(&rows[0], Turn::Right);
        // Undo takes back marks, not turns.
        assert_eq!(marks.undo().unwrap().name, "b");
        assert_eq!(marks.undo().unwrap().name, "a");
        assert!(marks.undo().is_none());
        marks.set(&rows[0], Some(Mark::Move("./picks".into())));
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut turned = Vec::new();
        while turned.len() < 2 {
            assert!(Instant::now() < deadline, "the turns were never written");
            assert!(marks.poll().is_empty());
            turned.extend(marks.take_turned());
        }
        assert_eq!(turned, [rows[0].key.clone(), rows[0].key.clone()]);
        // Closing the window finishes the writes.
        drop(marks);
        assert!(holds(&rows[0], Some(&Mark::Move("./picks".into()))));
        let orientation = cerno_core::read_orientation(&rows[0].photo).unwrap();
        assert_eq!(orientation, Some(3), "upside down");
        assert!(!tmp.path().join("b.xmp").exists());
    }

    /// A photo whose sidecar, from another app, can be made read-only so writes to it fail.
    fn photo_that_can_fail(root: &Path) -> Row {
        let row = rows(root, &["a"]).remove(0);
        // Only a sidecar that's there can be read-only.
        write_other_sidecar(&row);
        row
    }

    /// Gives `row`'s photo a sidecar from another app, with no mark.
    pub fn write_other_sidecar(row: &Row) {
        write_mark(&row.photo, Some(&Mark::Delete)).unwrap();
        let sidecar = row.key.with_extension("xmp");
        let text = std::fs::read_to_string(&sidecar).unwrap();
        std::fs::write(&sidecar, text.replace("-1", "3")).unwrap();
        assert!(holds(row, None));
    }

    /// Takes the oldest write still waiting, of a mark.
    fn next_write(marks: &Marks) -> Write {
        match lock(&marks.shared).edits.pop_front() {
            Some(Edit::Mark(write)) => write,
            _ => panic!("no mark to write"),
        }
    }

    /// Does the oldest write still waiting. With `fails`, the photo's sidecar is read-only then.
    fn write_next(marks: &Marks, writer: &mut Writer, fails: bool) {
        let write = next_write(marks);
        let sidecar = write.key.with_extension("xmp");
        let set = |readonly| {
            let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(readonly);
            std::fs::set_permissions(&sidecar, permissions).unwrap();
        };
        if fails {
            set(true);
        }
        let done = writer.write(write);
        if fails {
            set(false);
        }
        marks.send.send(done).unwrap();
    }

    /// What a key does.
    enum Key {
        Set(Option<Mark>),
        Undo,
    }

    /// Presses `keys` for one photo with no mark, all before the first write is done. Then does the
    /// writes, of which those numbered in `fails` fail, counted from 1. Gives the photo's mark, once
    /// the window, the sidecar and the window's history all agree on it, and how many changes undo
    /// still takes back.
    fn after(keys: Vec<Key>, fails: &[usize]) -> (Option<Mark>, usize) {
        let tmp = tempfile::tempdir().unwrap();
        let row = photo_that_can_fail(tmp.path());
        let (mut marks, _send) = Marks::without_worker();
        let mut writer = Writer::default();
        let count = keys.len();
        for key in keys {
            match key {
                Key::Set(mark) => marks.set(&row, mark),
                Key::Undo => assert!(marks.undo().is_some()),
            }
        }
        for number in 1..=count {
            write_next(&marks, &mut writer, fails.contains(&number));
        }
        assert_eq!(marks.poll().len(), fails.len());
        let mark = marks.get(&row.key).cloned();
        assert!(holds(&row, mark.as_ref()), "the window shows {mark:?}");
        let mut undone = 0;
        while marks.undo().is_some() {
            // Right from the start, for a key pressed before it's written.
            let shown = marks.get(&row.key).cloned();
            write_next(&marks, &mut writer, false);
            assert!(marks.poll().is_empty());
            assert_eq!(marks.get(&row.key), shown.as_ref());
            undone += 1;
        }
        assert!(holds(&row, None), "undo goes back to the start");
        assert_eq!(marks.get(&row.key), None);
        (mark, undone)
    }

    fn delete() -> Option<Mark> {
        Some(Mark::Delete)
    }

    pub fn move_to(folder: &str) -> Option<Mark> {
        Some(Mark::Move(folder.into()))
    }

    #[test]
    fn undo_leaves_out_marks_that_were_never_written() {
        use Key::{Set, Undo};
        assert_eq!(after(vec![Set(delete())], &[1]), (None, 0));
        assert_eq!(
            after(vec![Set(delete()), Set(move_to("a"))], &[1]),
            (move_to("a"), 1)
        );
        // Clearing a mark that isn't there changes nothing.
        assert_eq!(after(vec![Set(delete()), Set(None)], &[1]), (None, 0));
        // The undo goes back past the mark that failed.
        let keys = vec![Set(delete()), Set(move_to("a")), Undo];
        assert_eq!(after(keys, &[1]), (None, 0));
        let keys = vec![Set(delete()), Set(move_to("a")), Undo];
        assert_eq!(after(keys, &[2]), (delete(), 1));
        let keys = vec![
            Set(delete()),
            Set(move_to("a")),
            Undo,
            Undo,
            Set(move_to("b")),
        ];
        assert_eq!(after(keys, &[2]), (move_to("b"), 1));
    }

    #[test]
    fn an_undo_that_cant_be_written_can_be_tried_again() {
        use Key::{Set, Undo};
        assert_eq!(after(vec![Set(delete()), Undo], &[2]), (delete(), 1));
        // The mark it was to take back wasn't written either.
        assert_eq!(after(vec![Set(delete()), Undo], &[1]), (None, 0));
        // An earlier change's undo took it back too.
        let keys = || vec![Set(delete()), Set(move_to("a")), Undo, Undo];
        assert_eq!(after(keys(), &[3]), (None, 0));
        assert_eq!(after(keys(), &[4]), (delete(), 1));
        assert_eq!(after(keys(), &[3, 4]), (move_to("a"), 2));
        // Only the later change was written, and its own undo failed.
        assert_eq!(after(keys(), &[1, 3]), (None, 0));
    }

    #[test]
    fn an_undo_leaves_other_photos_changes_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let (mut marks, _send) = Marks::without_worker();
        let mut writer = Writer::default();
        for i in [0, 1, 0, 2] {
            let mark = move_to(&format!("{}", marks.writes));
            marks.set(&rows[i], mark);
        }
        let mut names = Vec::new();
        while let Some(row) = marks.undo() {
            names.push(row.name);
            while !lock(&marks.shared).edits.is_empty() {
                write_next(&marks, &mut writer, false);
            }
            assert!(marks.poll().is_empty());
        }
        assert_eq!(names, ["c", "a", "b", "a"]);
        assert!(rows.iter().all(|row| holds(row, None)));
        assert!(writer.before.is_empty());
    }

    #[test]
    fn a_folder_opened_again_starts_with_nothing_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        let mut writer = Writer::default();
        marks.set(&rows[0], delete());
        marks.undo();
        marks.set(&rows[0], delete());
        // The undo is still written.
        marks.clear();
        assert!(marks.undo().is_none());
        for _ in 0..3 {
            write_next(&marks, &mut writer, false);
        }
        assert!(holds(&rows[0], delete().as_ref()));
        // The worker keeps nothing from before.
        assert_eq!(writer.before.len(), 1);
        marks.set(&rows[0], None);
        write_next(&marks, &mut writer, false);
        assert_eq!(writer.before.keys().collect::<Vec<_>>(), [&4]);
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
            let write = next_write(marks);
            let error = io::Error::other("no");
            let holds = None;
            let failed = Done::Wrote {
                write,
                result: Err(error),
                holds: Ok(holds),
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
        marks.want(&rows);
        // Read once it was written, and another app changed it since.
        let read = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], None)],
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
        // Once it's written. The frames then leave egui ready to ask for another.
        wakes.recv_timeout(Duration::from_secs(10)).unwrap();
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
        }
        marks.poll();
        while wakes.try_recv().is_ok() {}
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
            Job::Edit(Edit::Mark(write)) => (write.key, None),
            Job::Edit(Edit::Turn { key, .. }) => (key, None),
            Job::Edit(Edit::Tell(_)) => unreachable!("nothing waits"),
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
