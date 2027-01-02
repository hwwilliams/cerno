//! Reads the marks of the photos in view from their sidecars, and writes marks, turns, crops and
//! borders in the background (D-04, D-05, D-16, D-56, D-105).
//!
//! The rows ask for their photos' marks each time they're rebuilt. Only photos not asked for
//! before are read, so a scan that streams in reads each photo once. One whose sidecar may have
//! changed is read again (D-103). One worker reads them in order and sends them back in batches. It
//! also writes, in the order the keys were pressed, and a write goes before the reads still waiting.
//! What it has done comes back in the order it did it.
//!
//! A photo with a link to another drive is read and written by a worker of that drive instead, since
//! the drive can stop answering (#587). The first worker hands it over, and order holds for each photo.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime};

use cerno_core::settings::TARGETS;
use cerno_core::{
    Before, Border, Crop, Fields, Mark, Photo, SavedCrop, Size, Turn, linked_drives, load_picture,
    put_back, read_sidecar, turn_photo, write_border, write_crop, write_mark_keeping_unless,
};
use eframe::egui;

use crate::away::Away;
use crate::list::{self, Row};
use crate::run::cant;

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
    /// Takes in the keys pressed and released this frame. Call it once a frame, before any event is taken out.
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

/// How long a linked drive may take over one write before Cerno no longer waits for it.
pub(crate) const SILENT: Duration = Duration::from_secs(5);

/// How often a wait for the writes looks whether it's to stop.
pub(crate) const STOP_LOOK: Duration = Duration::from_millis(50);

/// How long the window's thread waits for a sidecar on a linked drive.
const READ_FOR: Duration = Duration::from_millis(100);

/// How far the clock of a file system may be behind.
const CLOCK_SLACK: Duration = Duration::from_secs(2);

/// The marks of the photos in view.
pub struct Marks {
    shared: Arc<Shared>,
    done: mpsc::Receiver<Done>,
    /// Lets a test send what the worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    /// The photos asked for, by their row's key, and the number of the last time each one was. Thousands
    /// are looked up at once, and whole strings hash faster than paths, which go part by part.
    asked: HashMap<OsString, u64>,
    asks: u64,
    /// The marks read or made so far. A photo that isn't here hasn't been read yet.
    marks: HashMap<OsString, Held>,
    /// The number of each photo's newest write of a mark, by its row's key, until the worker says what
    /// came of it. It's kept when the photo is forgotten, since the write still goes on.
    newest_writes: HashMap<OsString, u64>,
    /// How many writes there have been. Each one's number tells it apart.
    writes: u64,
    /// The marks made since the window last started over, oldest first, for undo.
    changes: Vec<Change>,
    /// How many batches of writes there have been. Each one's number tells it apart.
    batches: u64,
    /// The batches with writes still to come back, by their numbers.
    in_flight: HashMap<u64, Batch>,
    /// The photos with a turn still to be written, by their rows' keys, once for each turn.
    turning: Vec<PathBuf>,
    /// The photos turned since `take_turned` last gave them, by their rows' keys.
    turned: Vec<PathBuf>,
    /// The crops written since `take_cropped` last gave them.
    cropped: Vec<Option<Crop>>,
    /// The borders set since their photos' sidecars were read, by the keys of the photos' rows. They're
    /// kept apart from what was read, since a photo can get one before that.
    bordering: HashMap<OsString, Bordering>,
    /// The batches written since `take_finished` last gave them.
    finished: Vec<Finished>,
    /// The writes that failed while `wait_for_guessed` waited, for `poll` to give.
    failures: Vec<Failed>,
    /// The last write before the window last started over. Undo doesn't go back past it.
    old_writes: u64,
    /// Goes up each time the window starts over, so marks asked for before are left out.
    generation: u64,
    /// When the window last started over.
    began: SystemTime,
    /// Goes up when what `known` gives may have changed.
    version: u64,
    /// Reads the sidecars that the window's thread needs from linked drives.
    away: Away,
    /// How long a linked drive may take over a write, `SILENT` but in tests.
    patience: Duration,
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
    /// The number of its last write, until the worker says what came of it.
    writing: Option<u64>,
    /// `mark` is only a guess until that write is back: it undoes a change made before the photo was read.
    guessed: bool,
    /// The orientation in its sidecar, if there is one.
    orientation: Option<u16>,
    /// The crop in its sidecar, if there is one.
    crop: Option<SavedCrop>,
    /// The number of the last write of its crop, until the worker says what came of it.
    cropping: Option<u64>,
    border: Option<Border>,
    /// When the sidecar was last written or put there (`touched`). The time it was read when it came or
    /// went after the scan. None when there never was one.
    written: Option<SystemTime>,
    /// Whether the sidecar has been read. Until then only what has been written is known.
    read: bool,
}

impl Held {
    /// What's known of a photo whose sidecar hasn't been read: nothing until a write says what it holds.
    fn unread() -> Held {
        Held {
            mark: Ok(None),
            writing: None,
            guessed: false,
            orientation: None,
            crop: None,
            cropping: None,
            border: None,
            written: None,
            read: false,
        }
    }
}

/// What `undo` takes back.
#[derive(Debug, PartialEq)]
pub enum ToUndo<'a> {
    /// The mark of one photo, whose row this was then.
    Mark(&'a Row),
    /// The marks of the photos that were selected, whose rows these were then, in their order.
    Selected(Vec<&'a Row>),
    /// The marks that a clearing took off.
    Clearing,
}

/// A mark made, for undo. The worker knows whether it was written, and what the sidecar held before.
struct Change {
    row: Row,
    step: Step,
    /// The mark the photo showed before. It shows again until the worker says what the sidecar holds.
    before: Option<Mark>,
    /// `before` is only a guess, since the photo hadn't been read. The write says what it really had.
    guessed: bool,
    /// The number of the write.
    write: u64,
    /// Taken back. It's kept until that has been written, since that can still fail.
    undone: bool,
    /// The number of the last write that failed because its photo wasn't there, or had become a duplicate. The
    /// photo may only be on a drive that comes back, so undo tries these again once nothing else is left.
    put_off: Option<u64>,
}

/// What a change was made with. Undo takes back a whole step.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    /// A key that marked one photo.
    Mark,
    /// A key that marked the selected photos, by the number of its batch.
    Selected(u64),
    /// A clearing, by the number of its batch.
    Clearing(u64),
}

/// What a worker is given to do, and for the first worker, the workers of linked drives.
#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    lanes: Mutex<HashMap<Vec<PathBuf>, Lane>>,
}

impl Shared {
    fn lanes(&self) -> MutexGuard<'_, HashMap<Vec<PathBuf>, Lane>> {
        self.lanes.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ends the worker once its writes are made. The photos still to be read stay unread.
    fn stop(&self) {
        let mut queue = lock(self);
        queue.stop = true;
        queue.reads.clear();
        queue.photos.clear();
        queue.soon.clear();
        drop(queue);
        self.wake.notify_one();
    }
}

/// The worker of one set of linked drives.
struct Lane {
    shared: Arc<Shared>,
    worker: JoinHandle<()>,
}

#[derive(Default)]
struct Queue {
    edits: VecDeque<Edit>,
    /// The keys of the rows whose photos are to be read, in that order. One that isn't in `photos` any
    /// more has been read since.
    reads: VecDeque<PathBuf>,
    /// The photos to read, by those keys, as last heard of, with the numbers they were asked for by.
    photos: HashMap<OsString, (u64, Photo)>,
    /// The keys of those to read again before the others (`renew`).
    soon: HashSet<OsString>,
    /// The generation that `reads` belongs to.
    generation: u64,
    /// Set when the window closes. The writes are still finished then.
    stop: bool,
    /// The job in hand.
    at: Option<Busy>,
}

/// A job that a worker is on.
struct Busy {
    since: Instant,
    /// For an edit, the photo's name.
    edit: Option<OsString>,
    /// Whether `take_stalled` has given it.
    told: bool,
}

/// A change to a photo's sidecar.
enum Edit {
    Mark(Write),
    Turn {
        key: PathBuf,
        photo: Photo,
        turn: Turn,
    },
    Crop {
        number: u64,
        key: PathBuf,
        photo: Photo,
        crop: Option<Crop>,
    },
    Border {
        number: u64,
        batch: u64,
        key: PathBuf,
        photo: Photo,
        border: Option<Border>,
        /// For a border that's written only if the photo's picture loads, says whether it does.
        check: Option<mpsc::Receiver<bool>>,
    },
    /// Says when every edit queued before it is done.
    Tell(mpsc::Sender<()>),
}

/// A mark to write to a photo's sidecar.
struct Write {
    number: u64,
    /// The batch it's part of, whose failures `poll` gives as one.
    batch: Option<u64>,
    /// The key of the photo's row.
    key: PathBuf,
    photo: Photo,
    what: What,
    /// The last write that undo can't go back past any more.
    old_writes: u64,
}

impl Write {
    /// What undo tells the photo by.
    fn base(&self) -> PathBuf {
        base(&self.key)
    }
}

/// The path of a row's photo without its extension, by the row's key. The key changes when the photo
/// gets or loses its JPEG, and this stays, as its sidecar does.
pub fn base(key: &Path) -> PathBuf {
    key.with_extension("")
}

/// The text of `base`, without making a path. For work on thousands of photos.
pub fn base_text(key: &Path) -> &[u8] {
    let cut = key.extension().map_or(0, |extension| extension.len() + 1);
    let key = key.as_os_str().as_encoded_bytes();
    &key[..key.len() - cut]
}

/// Whether the row with this key has the photo with this `base`. Undoing a clearing compares thousands
/// of them.
fn has_base(key: &Path, base: &Path) -> bool {
    base_text(key) == base.as_os_str().as_encoded_bytes()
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
        /// It was asked to be read again, before the others.
        soon: bool,
    },
}

enum Done {
    Read {
        generation: u64,
        /// Each photo's key, the number it was asked for by, and what was read.
        marks: Vec<(PathBuf, u64, Held)>,
    },
    /// A write, what came of it, and the mark the sidecar holds now.
    Wrote {
        write: Write,
        result: io::Result<Written>,
        holds: Reading,
    },
    /// A turn, and the orientation the sidecar has now, if the turn was written.
    Turned {
        key: PathBuf,
        photo: Photo,
        result: io::Result<Option<u16>>,
    },
    /// A crop with the number of its write, whether it was written, and the crop the sidecar holds now.
    Cropped {
        number: u64,
        key: PathBuf,
        photo: Photo,
        result: io::Result<Option<Crop>>,
        holds: Option<SavedCrop>,
    },
    Bordered {
        number: u64,
        batch: u64,
        key: PathBuf,
        photo: Photo,
        /// False when the photo was left out, since its picture can't be shown.
        result: io::Result<bool>,
        holds: Option<Border>,
    },
}

enum Written {
    /// The photo has another mark now. This is the one it had before.
    Changed(Option<Mark>),
    /// The photo already had this mark.
    Same,
    Undone,
}

/// What the photos of a batch are given, with None for a mark that's cleared or a border that's removed.
#[derive(Debug, Clone, PartialEq)]
pub enum Given {
    Mark(Option<Mark>),
    Border(Option<Border>),
}

impl Given {
    /// What a message ends with when `count` of the selected photos were left out, since they can't have this.
    pub fn left_out(&self, count: usize) -> String {
        let have = match self {
            Given::Mark(_) => "be marked",
            Given::Border(_) => "have one",
        };
        match count {
            0 => String::new(),
            _ => format!(" {count} of the selected files can't {have}."),
        }
    }
}

/// A batch of marks or borders that has been written.
#[derive(Debug, Clone, PartialEq)]
pub struct Finished {
    pub given: Given,
    /// How many photos it changed. Those that already had the mark don't count.
    pub photos: usize,
    /// How many more were selected, and can't have what was given.
    pub left_out: usize,
}

/// A mark, turn, crop or border that couldn't be written. For a batch, the first that failed.
pub struct Failed {
    photo: Photo,
    /// What Cerno can't do, up to the photo's name, for one photo and for more.
    action: [&'static str; 2],
    error: io::Error,
    /// How many photos of its batch failed.
    count: usize,
    /// What `Given::left_out` says of the batch, when no `Finished` says it.
    left_out: String,
}

impl fmt::Display for Failed {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let name = self.photo.base().to_string_lossy();
        f.write_str(&cant(self.action, self.count, &name, &self.error))?;
        match self.left_out.as_str() {
            "" => Ok(()),
            left_out => write!(f, ".{left_out}"),
        }
    }
}

/// A border that was set since the photo's sidecar was read.
struct Bordering {
    /// The number of its write. None once that's done, while the sidecar hasn't been read at all.
    writing: Option<u64>,
    border: Option<Border>,
}

/// Writes that belong together: those of the selected photos, of a clearing, or of an undo.
struct Batch {
    /// What `take_finished` says that its photos were given. None for a clearing and for an undo, which
    /// have said so already.
    given: Option<Given>,
    left_out: usize,
    left: usize,
    /// How many of its writes changed their photo.
    changed: usize,
    failed: Option<Failed>,
}

impl Marks {
    pub fn new(ctx: &egui::Context) -> Marks {
        Marks::with_patience(ctx, SILENT)
    }

    /// `new`, with another time than `SILENT` for a linked drive to answer.
    pub(crate) fn with_patience(ctx: &egui::Context, patience: Duration) -> Marks {
        let (mut marks, send) = Marks::without_worker();
        let (shared, ctx) = (marks.shared.clone(), ctx.clone());
        let router = Router { of: HashMap::new() };
        let worker = thread::Builder::new()
            .name("marks".into())
            .spawn(move || work(&shared, &send, &ctx, Some(router), &Writer::default()))
            .expect("a thread for marks");
        marks.patience = patience;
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
            newest_writes: HashMap::new(),
            writes: 0,
            changes: Vec::new(),
            batches: 0,
            in_flight: HashMap::new(),
            turning: Vec::new(),
            turned: Vec::new(),
            cropped: Vec::new(),
            bordering: HashMap::new(),
            finished: Vec::new(),
            failures: Vec::new(),
            old_writes: 0,
            generation: 0,
            began: SystemTime::now(),
            version: 0,
            away: Away::default(),
            patience: SILENT,
            worker: None,
        };
        (marks, send)
    }

    /// Takes in the marks read since the last frame, and gives the writes that failed. Call it once
    /// a frame.
    pub fn poll(&mut self) -> Vec<Failed> {
        let mut failures = std::mem::take(&mut self.failures);
        while let Ok(done) = self.done.try_recv() {
            match done {
                Done::Read { generation, marks } if generation == self.generation => {
                    for (key, ask, read) in marks {
                        // Unless it was forgotten since, and perhaps asked for again.
                        if self.asked.get(key.as_os_str()) == Some(&ask) {
                            self.take_in(key, read);
                        }
                    }
                }
                Done::Read { .. } => {}
                Done::Wrote {
                    write,
                    result,
                    holds,
                } => {
                    // Unless a newer write of this photo is on its way, it shows what it has.
                    let key = write.key.as_os_str();
                    let is_newest = self.newest_writes.get(key) == Some(&write.number);
                    if is_newest {
                        self.newest_writes.remove(key);
                    }
                    // One forgotten and read again since may have been read before this write.
                    if is_newest && let Some(held) = self.marks.get_mut(key) {
                        held.writing = None;
                        let was_guess = std::mem::take(&mut held.guessed);
                        // `known` can tell a guess now, even a right one, and a write from before the
                        // window started over.
                        if was_guess || held.mark != holds || write.number <= self.old_writes {
                            held.mark = holds;
                            self.version += 1;
                        }
                    }
                    let photo = write.photo.clone();
                    let changed = !matches!(result, Ok(Written::Same));
                    let failed = settle(&mut self.changes, &write, result).err();
                    let failed = failed.map(|error| Failed {
                        photo,
                        action: ["change the mark of", "change the marks of"],
                        error,
                        count: 1,
                        left_out: String::new(),
                    });
                    match write.batch {
                        Some(batch) => failures.extend(self.batch_done(batch, changed, failed)),
                        None => failures.extend(failed),
                    }
                }
                Done::Turned { key, photo, result } => {
                    if let Some(i) = self.turning.iter().position(|k| *k == key) {
                        self.turning.swap_remove(i);
                    }
                    match result {
                        Ok(orientation) => {
                            if let Some(held) = self.marks.get_mut(key.as_os_str()) {
                                held.orientation = orientation;
                            }
                            self.turned.push(key);
                        }
                        Err(error) => failures.push(Failed {
                            photo,
                            action: ["turn"; 2],
                            error,
                            count: 1,
                            left_out: String::new(),
                        }),
                    }
                }
                Done::Cropped {
                    number,
                    key,
                    photo,
                    result,
                    holds,
                } => {
                    // Unless a newer crop of this photo is on its way, it shows what it has.
                    if let Some(held) = self.marks.get_mut(key.as_os_str())
                        && held.cropping.is_none_or(|newest| newest == number)
                    {
                        held.cropping = None;
                        held.crop = holds;
                    }
                    match result {
                        Ok(crop) => self.cropped.push(crop),
                        Err(error) => failures.push(Failed {
                            photo,
                            action: ["change the crop of"; 2],
                            error,
                            count: 1,
                            left_out: String::new(),
                        }),
                    }
                }
                Done::Bordered {
                    number,
                    batch,
                    key,
                    photo,
                    result,
                    holds,
                } => {
                    let key = key.as_os_str();
                    let held = self.marks.get_mut(key);
                    let left_out = matches!(result, Ok(false));
                    // Not when it was changed again since.
                    if let Some(newest) = self.bordering.get_mut(key)
                        && newest.writing == Some(number)
                    {
                        if held.is_none() && matches!(result, Ok(true)) {
                            newest.writing = None;
                        } else {
                            self.bordering.remove(key);
                        }
                    }
                    // Its sidecar may have been read before this write.
                    if let Some(held) = held {
                        held.border = holds;
                    }
                    let failed = result.err().map(|error| Failed {
                        photo,
                        action: ["change the border of", "change the borders of"],
                        error,
                        count: 1,
                        left_out: String::new(),
                    });
                    if left_out && let Some(waiting) = self.in_flight.get_mut(&batch) {
                        waiting.left_out += 1;
                    }
                    failures.extend(self.batch_done(batch, !left_out, failed));
                }
            }
        }
        failures
    }

    /// When the mark of one of these photos is only a guess, waits until `until` at most for the writes made so
    /// far, which say what it is, and takes in what has come back. For a key that acts on the marks the photos
    /// have.
    pub fn wait_for_guessed<'a>(
        &mut self,
        rows: impl IntoIterator<Item = &'a Row>,
        until: Instant,
    ) {
        if rows.into_iter().any(|row| self.is_guessed(&row.key)) {
            // What has come back counts, also when the writes of other photos take longer.
            let left = until.saturating_duration_since(Instant::now());
            let _ = self.when_written().recv_timeout(left);
            self.failures = self.poll();
        }
    }

    /// Whether the mark of the photo, by its row's key, is a guess at what undo is still putting back.
    pub fn is_guessed(&self, key: &Path) -> bool {
        (self.marks.get(key.as_os_str())).is_some_and(|held| held.guessed)
    }

    /// Counts a write of `batch` as back, by whether it `changed` its photo or `failed`. Once they're all
    /// back, `take_finished` gives the batch, unless every change failed. This gives its failures then.
    fn batch_done(&mut self, batch: u64, changed: bool, failed: Option<Failed>) -> Option<Failed> {
        let waiting = self.in_flight.get_mut(&batch)?;
        waiting.left -= 1;
        match (&mut waiting.failed, failed) {
            (Some(first), Some(_)) => first.count += 1,
            (first, failed @ Some(_)) => *first = failed,
            (_, None) => waiting.changed += usize::from(changed),
        }
        if waiting.left > 0 {
            return None;
        }
        let batch = self.in_flight.remove(&batch)?;
        let mut failed = batch.failed;
        match (batch.given, &mut failed) {
            (Some(given), Some(failed)) if batch.changed == 0 => {
                failed.left_out = given.left_out(batch.left_out);
            }
            (Some(given), _) => self.finished.push(Finished {
                given,
                photos: batch.changed,
                left_out: batch.left_out,
            }),
            (None, _) => {}
        }
        failed
    }

    /// Takes in what was `read` for a photo. A mark or a crop made since stays, as it's about to be
    /// written.
    fn take_in(&mut self, key: PathBuf, read: Held) {
        if (self.bordering.get(key.as_os_str())).is_some_and(|set| set.writing.is_none()) {
            self.bordering.remove(key.as_os_str());
        }
        let Some(held) = self.marks.get_mut(key.as_os_str()) else {
            // Its picture may have loaded before that, and nothing else would tell that it turned.
            if (read.written).is_some_and(|written| written + CLOCK_SLACK >= self.began) {
                self.turned.push(key.clone());
            }
            self.marks.insert(key.into(), read);
            self.version += 1;
            return;
        };
        held.read = true;
        if held.writing.is_none() && held.mark != read.mark {
            held.mark = read.mark;
            self.version += 1;
        }
        if held.cropping.is_none() {
            held.crop = read.crop;
        }
        held.border = read.border;
        if std::mem::replace(&mut held.orientation, read.orientation) != read.orientation {
            self.turned.push(key);
        }
    }

    /// Reads the sidecar of `photo` again, as another app may have changed it. `key` is its row's.
    /// Cerno's own writes come by here too, and read back the same. A photo not asked for yet is left
    /// until it is.
    pub fn renew(&mut self, key: PathBuf, photo: Photo) {
        let Some(&ask) = self.asked.get(key.as_os_str()) else {
            return;
        };
        if !self.marks.contains_key(key.as_os_str()) {
            // Its picture may show a turn that nothing else knows of, and that may be gone.
            self.turned.push(key.clone());
        }
        // Before the photos not read yet, which can be a whole tree.
        let mut queue = lock(&self.shared);
        queue.reads.push_front(key.clone());
        queue.soon.insert(key.clone().into());
        queue.photos.insert(key.into(), (ask, photo));
        self.shared.wake.notify_one();
    }

    /// Reads the sidecar of `photo` again, unless it has been read: what kept it from that may be gone.
    /// `key` is its row's.
    pub fn retry(&mut self, key: PathBuf, photo: Photo) {
        let read = (self.marks.get(key.as_os_str())).is_some_and(|held| held.mark.is_ok());
        // A read that still waits sees the permissions as they are now.
        let waiting = lock(&self.shared).photos.contains_key(key.as_os_str());
        if !read && !waiting {
            self.renew(key, photo);
        }
    }

    /// Lets go of what's known of the photos with these rows' keys, which are gone or may be others now.
    /// Another one by the same name is read afresh. Edits still waiting are written all the same.
    pub fn forget<'a>(&mut self, keys: impl IntoIterator<Item = &'a PathBuf>) {
        let mut queue = lock(&self.shared);
        for key in keys {
            self.bordering.remove(key.as_os_str());
            let was_asked = self.asked.remove(key.as_os_str()).is_some();
            let was_known = self.marks.remove(key.as_os_str()).is_some();
            if was_asked || was_known {
                queue.photos.remove(key.as_os_str());
                self.version += 1;
            }
        }
    }

    /// Asks for the marks of `rows`. Photos asked for before aren't read again.
    pub fn want(&mut self, rows: &[Row]) {
        let mut queue = lock(&self.shared);
        for row in rows {
            if !self.asked.contains_key(row.key.as_os_str()) {
                self.asks += 1;
                self.asked.insert(row.key.clone().into(), self.asks);
                queue.reads.push_back(row.key.clone());
                let photo = (self.asks, row.photo.clone());
                queue.photos.insert(row.key.clone().into(), photo);
            }
        }
        self.shared.wake.notify_one();
    }

    /// Gives `row`'s photo this mark, or none, in place of the one it has. It shows at once, and is
    /// written to the sidecar in the background. `poll` says when that fails.
    pub fn set(&mut self, row: &Row, mark: Option<Mark>) {
        let before = self.read_now(row);
        let guessed = self.is_guess(&row.key);
        let edit = self.write(row, mark.clone(), What::Mark(mark), None);
        self.queue([edit]);
        self.changes.push(Change {
            row: row.clone(),
            step: Step::Mark,
            before,
            guessed,
            write: self.writes,
            undone: false,
            put_off: None,
        });
    }

    /// Gives each of these photos this mark, or none, as `set` gives it to one (D-190). Undo takes all of
    /// it back at once. `take_finished` gives the batch once it's written, with how many photos were
    /// `left_out` of it, and `poll` gives any failure. No sidecar is read here, since there may be hundreds.
    pub fn set_selected<'a>(
        &mut self,
        rows: impl IntoIterator<Item = &'a Row>,
        mark: Option<Mark>,
        left_out: usize,
    ) {
        let shown = |row: &'a Row| (row, self.get(&row.key).cloned());
        let photos: Vec<_> = rows.into_iter().map(shown).collect();
        let given = Some(Given::Mark(mark.clone()));
        self.write_all(photos, mark, given, left_out, Step::Selected);
    }

    /// Takes the mark off each of these photos, which have the marks given (D-30). Undo takes all of
    /// them back at once. No sidecar is read here, since there may be thousands.
    pub fn clear_all<'a>(&mut self, photos: impl IntoIterator<Item = (&'a Row, &'a Mark)>) {
        let photos = photos.into_iter();
        let photos = photos.map(|(row, mark)| (row, Some(mark.clone())));
        self.write_all(photos.collect(), None, None, 0, Step::Clearing);
    }

    /// Writes `mark` to each of these photos as one batch. Each comes with the mark it shows now. `step`
    /// makes the step for undo from the batch's number.
    fn write_all(
        &mut self,
        photos: Vec<(&Row, Option<Mark>)>,
        mark: Option<Mark>,
        given: Option<Given>,
        left_out: usize,
        step: fn(u64) -> Step,
    ) {
        if photos.is_empty() {
            return;
        }
        let batch = self.new_batch(photos.len(), given, left_out);
        let mut edits = Vec::with_capacity(photos.len());
        for (row, before) in photos {
            let what = What::Mark(mark.clone());
            let guessed = self.is_guess(&row.key);
            edits.push(self.write(row, mark.clone(), what, Some(batch)));
            self.changes.push(Change {
                row: row.clone(),
                step: step(batch),
                before,
                guessed,
                write: self.writes,
                undone: false,
                put_off: None,
            });
        }
        self.queue(edits);
    }

    /// Whether the mark the photo shows now is only a guess at what its sidecar holds: it hasn't been read,
    /// can't be, or is what undo is still putting back on one that wasn't read.
    fn is_guess(&self, key: &Path) -> bool {
        !matches!(self.known(key), Some(Ok(_)))
    }

    /// Starts a batch of `writes` writes, and gives its number.
    fn new_batch(&mut self, writes: usize, given: Option<Given>, left_out: usize) -> u64 {
        self.batches += 1;
        let batch = Batch {
            given,
            left_out,
            left: writes,
            changed: 0,
            failed: None,
        };
        self.in_flight.insert(self.batches, batch);
        self.batches
    }

    /// What `undo` takes back. None when there's nothing left to undo.
    pub fn to_undo(&self) -> Option<ToUndo<'_>> {
        let changes = self.last_changes();
        let last = &self.changes[*changes.last()?];
        Some(match last.step {
            Step::Mark => ToUndo::Mark(&last.row),
            Step::Selected(_) => {
                ToUndo::Selected(changes.iter().map(|&i| &self.changes[i].row).collect())
            }
            Step::Clearing(_) => ToUndo::Clearing,
        })
    }

    /// The changes that `undo` takes back: what's left to undo of the last step.
    fn last_changes(&self) -> Vec<usize> {
        let left = (self.changes.iter().enumerate().rev()).filter(|(_, change)| !change.undone);
        // Of those put off, the one tried longest ago comes first, so none keeps the others waiting. The last
        // change is the first of equals.
        let Some((last, _)) = left.min_by_key(|(_, change)| change.put_off) else {
            return Vec::new();
        };
        let Change { step, put_off, .. } = self.changes[last];
        if step == Step::Mark {
            return vec![last];
        }
        let changes = self.changes.iter().enumerate();
        let left = changes.filter(|(_, c)| {
            !c.undone && c.put_off.is_some() == put_off.is_some() && c.step == step
        });
        left.map(|(i, _)| i).collect()
    }

    /// Takes back the last mark made or cleared, or every mark that the last step set or took off. `now`
    /// gives each photo's row as it is now, from its row then.
    pub fn undo(&mut self, mut now: impl FnMut(&Row) -> Row) {
        let undo = self.last_changes();
        let Some(&last) = undo.last() else {
            return;
        };
        let batch = match self.changes[last].step {
            Step::Mark => None,
            Step::Selected(batch) | Step::Clearing(batch) => {
                // What it says once it's written would come after the undo's own message.
                if let Some(batch) = self.in_flight.get_mut(&batch) {
                    batch.given = None;
                }
                Some(self.new_batch(undo.len(), None, 0))
            }
        };
        let mut edits = Vec::with_capacity(undo.len());
        for i in undo {
            let change = &mut self.changes[i];
            change.undone = true;
            let (before, what) = (change.before.clone(), What::Undo(change.write));
            let row = now(&change.row);
            let guessed = change.guessed;
            edits.push(self.write(&row, before, what, batch));
            if guessed && let Some(held) = self.marks.get_mut(row.key.as_os_str()) {
                held.guessed = true;
            }
        }
        self.queue(edits);
    }

    /// Turns `row`'s photo 90°, in the background. `take_turned` gives it once that's written, and
    /// `poll` says when it fails.
    pub fn turn(&mut self, row: &Row, turn: Turn) {
        self.turning.push(row.key.clone());
        self.queue([Edit::Turn {
            key: row.key.clone(),
            photo: row.photo.clone(),
            turn,
        }]);
    }

    /// Whether a turn of the photo is still to be written, by its row's key.
    pub fn is_turning(&self, key: &Path) -> bool {
        self.turning.iter().any(|turning| turning == key)
    }

    /// The photos that Cerno or another app turned since the last call, by their rows' keys.
    pub fn take_turned(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.turned)
    }

    /// Gives `row`'s photo this crop, or none, in place of the one it has. It's one of the photo as its
    /// files store it (`Crop::stored`). It shows at once, and is written to the sidecar in the background.
    /// `take_cropped` gives it once that's done, and `poll` says when it fails.
    pub fn set_crop(&mut self, row: &Row, crop: Option<Crop>) {
        self.writes += 1;
        let number = self.writes;
        let held = self.held(&row.key, &row.photo);
        held.crop = crop.map(SavedCrop::Straight);
        held.cropping = Some(number);
        self.queue([Edit::Crop {
            number,
            key: row.key.clone(),
            photo: row.photo.clone(),
            crop,
        }]);
    }

    /// Whether a crop of the photo is still to be written, by its row's key.
    pub fn is_cropping(&self, key: &Path) -> bool {
        (self.marks.get(key.as_os_str())).is_some_and(|held| held.cropping.is_some())
    }

    /// The crops written since the last call, with None for one that was removed.
    pub fn take_cropped(&mut self) -> Vec<Option<Crop>> {
        std::mem::take(&mut self.cropped)
    }

    /// Gives these photos this border, or none. It shows at once, and is written in the background.
    /// `take_finished` gives the batch once it's done, with how many photos were `left_out` of it, and
    /// `poll` gives any failure.
    pub fn set_borders<'a>(
        &mut self,
        rows: impl IntoIterator<Item = &'a Row>,
        border: Option<Border>,
        left_out: usize,
    ) {
        self.write_borders(rows, border, left_out, None);
    }

    /// Gives the selected photos this border, as `set_borders` does. A photo whose picture can't be shown
    /// can't have one, and that's found out in the background before its border is written. One that has
    /// none then counts as left out too. `shown` is the key of the photo whose picture is on screen.
    pub fn set_selected_borders<'a>(
        &mut self,
        rows: impl IntoIterator<Item = &'a Row>,
        border: Border,
        left_out: usize,
        shown: &Path,
    ) {
        self.write_borders(rows, Some(border), left_out, Some(shown));
    }

    /// Writes `border` to each of these photos as one batch. With `shown`, the row on the screen, each
    /// of the others gets it only if its picture loads.
    fn write_borders<'a>(
        &mut self,
        rows: impl IntoIterator<Item = &'a Row>,
        border: Option<Border>,
        left_out: usize,
        shown: Option<&Path>,
    ) {
        let rows: Vec<_> = rows.into_iter().collect();
        if rows.is_empty() {
            return;
        }
        let batch = self.new_batch(rows.len(), Some(Given::Border(border)), left_out);
        let mut checks = Vec::new();
        let mut queue = lock(&self.shared);
        for row in rows {
            self.writes += 1;
            let number = self.writes;
            let set = Bordering {
                writing: Some(number),
                border,
            };
            self.bordering.insert(row.key.clone().into(), set);
            let check = shown.is_some_and(|shown| row.key != shown).then(|| {
                let (tell, told) = mpsc::channel();
                checks.push((row.photo.clone(), tell));
                told
            });
            queue.edits.push_back(Edit::Border {
                number,
                batch,
                key: row.key.clone(),
                photo: row.photo.clone(),
                border,
                check,
            });
        }
        self.shared.wake.notify_one();
        drop(queue);
        check_pictures(checks);
    }

    /// Whether the last border of the photo is still to be written, by its row's key.
    pub fn is_bordering(&self, key: &Path) -> bool {
        (self.bordering.get(key.as_os_str())).is_some_and(|set| set.writing.is_some())
    }

    /// The batches of marks and borders written since the last call.
    pub fn take_finished(&mut self) -> Vec<Finished> {
        std::mem::take(&mut self.finished)
    }

    /// Makes a write for `row`'s photo, as part of `batch` if it has one. The caller queues it. The photo has
    /// `mark` until the worker says what its sidecar holds.
    fn write(&mut self, row: &Row, mark: Option<Mark>, what: What, batch: Option<u64>) -> Edit {
        self.writes += 1;
        let write = self.writes;
        let held = match batch {
            // A batch can be thousands of photos, and reading them here would hold up the window. The
            // worker reads each one after its write.
            Some(_) => (self.marks)
                .entry(row.key.clone().into())
                .or_insert_with(Held::unread),
            None => self.held(&row.key, &row.photo),
        };
        held.mark = Ok(mark);
        held.writing = Some(write);
        held.guessed = false;
        self.newest_writes.insert(row.key.clone().into(), write);
        self.version += 1;
        Edit::Mark(Write {
            number: write,
            batch,
            key: row.key.clone(),
            photo: row.photo.clone(),
            what,
            old_writes: self.old_writes,
        })
    }

    fn queue(&self, edits: impl IntoIterator<Item = Edit>) {
        lock(&self.shared).edits.extend(edits);
        self.shared.wake.notify_one();
    }

    /// The mark of `row`'s photo, read now if it hasn't been yet, or not since the window last started
    /// over. One still on its way to the sidecar counts as it is. For a key that acts on the mark the
    /// photo has. None too when the photo's linked drive doesn't answer, and `is_read` says so then.
    pub fn read_now(&mut self, row: &Row) -> Option<Mark> {
        self.read_unknown(&row.key, &row.photo);
        self.get(&row.key).cloned()
    }

    /// What's known of the photo, by its row's key, read now if it hasn't been yet. When its drive
    /// doesn't answer, nothing is known of it until a write or a read says.
    fn held(&mut self, key: &Path, photo: &Photo) -> &mut Held {
        self.read_unknown(key, photo);
        self.marks.entry(key.into()).or_insert_with(Held::unread)
    }

    /// Reads the photo's sidecar now, when nothing is known of the photo, unless its drive doesn't
    /// answer.
    fn read_unknown(&mut self, key: &Path, photo: &Photo) {
        if !self.marks.contains_key(key.as_os_str())
            && let Some((read, _)) = self.read_here(photo)
        {
            self.take_in_now(key, read);
        }
    }

    /// Whether the sidecar of the photo has been read, by its row's key, even one that can't be.
    pub fn is_read(&self, key: &Path) -> bool {
        (self.marks.get(key.as_os_str())).is_some_and(|held| held.read)
    }

    /// Reads the photo's sidecar for the window's thread, and gives why when it can't be read. None when
    /// the photo's linked drive doesn't answer in time.
    fn read_here(&mut self, photo: &Photo) -> Option<(Held, Option<io::Error>)> {
        let drives = linked_drives(photo);
        if drives.is_empty() {
            return Some(read_with_why(photo));
        }
        let photo = photo.clone();
        let job = move || read_with_why(&photo);
        self.away.ask(drives, READ_FOR, job)
    }

    /// What `read_here` gives, with why it can't be read as an error.
    fn read_or_why(&mut self, photo: &Photo) -> io::Result<Held> {
        let (read, why) = self.read_here(photo).ok_or_else(no_answer)?;
        why.map_or(Ok(read), Err)
    }

    /// Whether the sidecar of `row`'s photo can be read now, and why not.
    pub fn check(&mut self, row: &Row) -> io::Result<()> {
        self.read_or_why(&row.photo).map(drop)
    }

    /// Reads the sidecar of `row`'s photo once more, for one that couldn't be read. Gives why it still can't
    /// be, or takes in what it holds.
    pub fn read_again(&mut self, row: &Row) -> io::Result<()> {
        let read = self.read_or_why(&row.photo)?;
        self.take_in_now(&row.key, read);
        Ok(())
    }

    /// Takes in what the window's own thread has read. What the worker may have read before this, and not sent
    /// yet, is older.
    fn take_in_now(&mut self, key: &Path, read: Held) {
        if let Some(ask) = self.asked.get_mut(key.as_os_str()) {
            self.asks += 1;
            *ask = self.asks;
        }
        self.take_in(key.to_path_buf(), read);
    }

    /// The photo's mark, by its row's key. None when it has none, when it hasn't been read yet, and
    /// when it can't be. `is_known` tells those apart.
    pub fn get(&self, key: &Path) -> Option<&Mark> {
        self.marks
            .get(key.as_os_str())?
            .mark
            .as_ref()
            .ok()?
            .as_ref()
    }

    /// Whether the photo's sidecar has been read, so that `get` can say that it has no mark.
    pub fn is_known(&self, key: &Path) -> bool {
        self.marks
            .get(key.as_os_str())
            .is_some_and(|held| held.mark.is_ok() && !held.guessed)
    }

    /// The orientation in the photo's sidecar, by its row's key, as `crop` gives the crop.
    pub fn orientation(&self, key: &Path) -> Option<u16> {
        self.marks.get(key.as_os_str())?.orientation
    }

    /// The crop in the photo's sidecar, by its row's key. None when it has none, when it hasn't been read
    /// yet, and when it can't be.
    pub fn crop(&self, key: &Path) -> Option<SavedCrop> {
        self.marks.get(key.as_os_str())?.crop
    }

    /// The crop that `crop` gives, when it's one that Cerno applies.
    pub fn applied_crop(&self, key: &Path) -> Option<Crop> {
        self.crop(key).and_then(SavedCrop::applied)
    }

    /// The border in the photo's sidecar, by its row's key, as `crop` gives the crop. One that was just set
    /// counts already, also on a photo that hasn't been read.
    pub fn border(&self, key: &Path) -> Option<Border> {
        match self.bordering.get(key.as_os_str()) {
            Some(set) => set.border,
            None => self.marks.get(key.as_os_str())?.border,
        }
    }

    /// What the photo's sidecar holds, by its row's key: its mark, none, or that it can't be read.
    /// None when it hasn't been read yet, or not since the window last started over, and while its mark
    /// is only a guess.
    pub fn known(&self, key: &Path) -> Option<Result<Option<&Mark>, Unreadable>> {
        let held = self.marks.get(key.as_os_str())?;
        let read_since = held.writing.is_none_or(|write| write > self.old_writes);
        let mark = held.mark.as_ref().map(Option::as_ref);
        (read_since && !held.guessed).then_some(mark.map_err(|error| *error))
    }

    /// A number that goes up when what `known` gives may have changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// Gives what to wait on, off the window's thread, until every mark, turn, crop and border made so
    /// far has been written or has failed, also those that a linked drive keeps waiting. `recv`
    /// gives an error when the window has closed, and they're done then too.
    pub fn when_written(&self) -> mpsc::Receiver<()> {
        let (tell, written) = mpsc::channel();
        self.queue([Edit::Tell(tell)]);
        written
    }

    /// The name of a photo whose write has waited too long for its linked drive, once each time the
    /// drive keeps one waiting. Until a drive has had that long, this asks for a frame when it will
    /// have, so it's called in every frame.
    pub fn take_stalled(&mut self, ctx: &egui::Context) -> Option<OsString> {
        let lanes = self.shared.lanes();
        lanes.values().find_map(|lane| {
            let mut queue = lock(&lane.shared);
            let since = queue.at.as_ref().filter(|busy| !busy.told)?.since;
            // A read in hand keeps the writes behind it waiting, so the first of those is named then.
            let name = queue.unwritten().next()?;
            let left = self.patience.saturating_sub(since.elapsed());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return None;
            }
            queue.at.as_mut()?.told = true;
            Some(name)
        })
    }

    /// Forgets the photos with these rows' keys, which Cerno has moved or put in the trash. Undo skips
    /// them too.
    pub fn let_go(&mut self, keys: &HashSet<PathBuf>) {
        // One may have been marked before it got its JPEG, and so another key.
        let gone: HashSet<PathBuf> = keys.iter().map(|key| base(key)).collect();
        self.changes
            .retain(|change| !gone.contains(&base(&change.row.key)));
        self.forget(keys);
    }

    /// Starts over, for a folder opened again, so marks changed since are read afresh. The writes
    /// still waiting go first, so the marks made show until they're read back. Undo doesn't go back
    /// past this.
    pub fn clear(&mut self) {
        self.changes.clear();
        self.asked.clear();
        self.marks.retain(|_, held| held.writing.is_some());
        self.bordering.retain(|_, set| set.writing.is_some());
        self.old_writes = self.writes;
        self.generation += 1;
        self.began = SystemTime::now();
        self.version += 1;
        let mut queue = lock(&self.shared);
        queue.reads.clear();
        queue.photos.clear();
        queue.soon.clear();
        queue.generation = self.generation;
    }
}

/// Waits for what `Marks::when_written` gave, until `stop` is set. A linked drive that doesn't answer
/// can keep a write waiting for good, and closing the window sets `stop`.
pub fn wait_unless_stopped(written: &mpsc::Receiver<()>, stop: &AtomicBool) {
    let waits = || written.recv_timeout(STOP_LOOK) == Err(mpsc::RecvTimeoutError::Timeout);
    while !stop.load(Ordering::Relaxed) && waits() {}
}

/// Keeps the changes true to the sidecars once `write` is done. Gives the error when it failed.
fn settle(changes: &mut Vec<Change>, write: &Write, result: io::Result<Written>) -> io::Result<()> {
    let number = match write.what {
        What::Mark(_) => write.number,
        What::Undo(number) => number,
    };
    let base = write.base();
    let no_photo = (result.as_ref())
        .is_err_and(|e| e.kind() == io::ErrorKind::NotFound || !write.photo.can_be_marked());
    let put_off = no_photo.then_some(write.number);
    if no_photo || changes.iter().any(|change| change.put_off.is_some()) {
        let of_photo = changes.iter_mut();
        for change in of_photo.filter(|change| has_base(&change.row.key, &base)) {
            change.put_off = put_off;
        }
    }
    // They're in the order they were written.
    let at = (changes.binary_search_by_key(&number, |change| change.write)).ok();
    match (&write.what, result) {
        (_, Ok(Written::Changed(before))) => {
            if let Some(at) = at {
                changes[at].before = before;
                changes[at].guessed = false;
            }
        }
        // The sidecar went back to before this change, and so to before the photo's later ones.
        (_, Ok(Written::Undone)) => {
            changes.retain(|change| {
                let undone = (number..write.number).contains(&change.write);
                !undone || !has_base(&change.row.key, &base)
            });
        }
        // The write left the sidecar as it was, so there's nothing to take back.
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
        self.shared.stop();
        // The worker finishes its writes first. None of them waits for a linked drive.
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        self.end_lanes();
        // The window is gone, so only the log can say so.
        for failed in self.poll() {
            log::warn!("{failed}");
        }
    }
}

impl Marks {
    /// Lets the workers of linked drives finish their writes. One whose drive doesn't answer is left,
    /// so the window closes, and the log says what it didn't write.
    fn end_lanes(&mut self) {
        let lanes = std::mem::take(&mut *self.shared.lanes());
        for lane in lanes.values() {
            lane.shared.stop();
        }
        for lane in lanes.into_values() {
            while !lane.worker.is_finished() {
                let queue = lock(&lane.shared);
                // A read alone has nothing to lose.
                if queue.unwritten().next().is_none() || queue.is_silent(self.patience) {
                    for name in queue.unwritten() {
                        let name = name.to_string_lossy();
                        log::warn!(
                            "Not written, since its drive doesn't answer: a change to {name}"
                        );
                    }
                    break;
                }
                drop(queue);
                #[expect(
                    clippy::disallowed_methods,
                    reason = "a thread has no join with a deadline"
                )]
                thread::sleep(Duration::from_millis(10));
            }
        }
    }
}

impl Edit {
    /// The photo's key and the photo, when it's a change to one.
    fn photo(&self) -> Option<(&Path, &Photo)> {
        match self {
            Edit::Mark(Write { key, photo, .. })
            | Edit::Turn { key, photo, .. }
            | Edit::Crop { key, photo, .. }
            | Edit::Border { key, photo, .. } => Some((key, photo)),
            Edit::Tell(_) => None,
        }
    }

    fn name(&self) -> Option<OsString> {
        self.photo().map(|(_, photo)| photo.base().to_owned())
    }
}

impl Queue {
    /// The names of the photos whose changes aren't written yet, the one in hand first.
    fn unwritten(&self) -> impl Iterator<Item = OsString> + '_ {
        let held = self.at.as_ref().and_then(|busy| busy.edit.clone());
        held.into_iter()
            .chain(self.edits.iter().filter_map(Edit::name))
    }

    /// Whether the worker has been on one job for longer than `patience`.
    fn is_silent(&self, patience: Duration) -> bool {
        self.at
            .as_ref()
            .is_some_and(|busy| busy.since.elapsed() >= patience)
    }

    /// Takes the next job. A write goes before every read.
    fn next(&mut self) -> Option<Job> {
        if let Some(edit) = self.edits.pop_front() {
            return Some(Job::Edit(edit));
        }
        while let Some(key) = self.reads.pop_front() {
            if let Some((ask, photo)) = self.photos.remove(key.as_os_str()) {
                return Some(Job::Read {
                    soon: self.soon.remove(key.as_os_str()),
                    key,
                    ask,
                    photo,
                    generation: self.generation,
                });
            }
        }
        None
    }
}

/// Hands what's for a photo with a link to another drive to a worker of that drive.
struct Router {
    /// For each such photo, by its base path: the drives its links led to, and the worker it went to.
    of: HashMap<PathBuf, (Vec<PathBuf>, Arc<Shared>)>,
}

impl Router {
    /// Gives `job` back when the first worker is to do it.
    fn hand_over(
        &mut self,
        first: &Shared,
        job: Job,
        writer: &Writer,
        send: &mpsc::Sender<Done>,
        ctx: &egui::Context,
    ) -> Option<Job> {
        let (key, photo) = match &job {
            Job::Edit(Edit::Tell(tell)) => {
                return (!self.tell(first, tell)).then_some(job);
            }
            Job::Edit(edit) => edit.photo()?,
            Job::Read { key, photo, .. } => (key.as_path(), photo),
        };
        let Some(lane) = self.lane(first, key, photo, writer, send, ctx) else {
            return Some(job);
        };
        let mut queue = lock(&lane);
        match job {
            Job::Edit(edit) => {
                // A frame then sees how long the drive has had, by `take_stalled`.
                ctx.request_repaint();
                queue.edits.push_back(edit);
            }
            Job::Read {
                key,
                ask,
                photo,
                generation,
                soon,
            } => {
                if queue.generation != generation {
                    queue.reads.clear();
                    queue.photos.clear();
                    queue.soon.clear();
                    queue.generation = generation;
                }
                if soon {
                    queue.reads.push_front(key.clone());
                } else {
                    queue.reads.push_back(key.clone());
                }
                queue.photos.insert(key.into(), (ask, photo));
            }
        }
        lane.wake.notify_one();
        None
    }

    /// The worker for the photo, if it's to have one of its own.
    fn lane(
        &mut self,
        first: &Shared,
        key: &Path,
        photo: &Photo,
        writer: &Writer,
        send: &mpsc::Sender<Done>,
        ctx: &egui::Context,
    ) -> Option<Arc<Shared>> {
        let base = base(key);
        let drives = linked_drives(photo);
        if let Some((of, lane)) = self.of.get(&base) {
            // Its links may lead elsewhere now. It stays while a change to it waits there, so its
            // changes are made in order.
            if *of == drives || lock(lane).unwritten().any(|name| name == photo.base()) {
                return Some(lane.clone());
            }
        }
        if drives.is_empty() {
            self.of.remove(&base);
            return None;
        }
        let mut lanes = first.lanes();
        let lane = match lanes.get(&drives) {
            Some(lane) => lane.shared.clone(),
            None => {
                let shared = Arc::new(Shared::default());
                let (own, send, ctx) = (shared.clone(), send.clone(), ctx.clone());
                let writer = writer.clone();
                let worker = thread::Builder::new()
                    .name("marks-linked".into())
                    .spawn(move || work(&own, &send, &ctx, None, &writer));
                let worker = worker
                    .inspect_err(|error| log::warn!("No thread for a linked drive: {error}"))
                    .ok()?;
                let lane = Lane {
                    shared: shared.clone(),
                    worker,
                };
                lanes.insert(drives.clone(), lane);
                shared
            }
        };
        self.of.insert(base, (drives, lane.clone()));
        Some(lane)
    }

    /// Hands `tell` on to every worker with edits to make. A thread of its own says when they're all
    /// done. False when there are none.
    fn tell(&mut self, first: &Shared, tell: &mpsc::Sender<()>) -> bool {
        let pending = |lane: &&Lane| lock(&lane.shared).unwritten().next().is_some();
        let waits: Vec<_> = (first.lanes().values())
            .filter(pending)
            .map(|lane| {
                let (done, waits) = mpsc::channel();
                lock(&lane.shared).edits.push_back(Edit::Tell(done));
                lane.shared.wake.notify_one();
                waits
            })
            .collect();
        if waits.is_empty() {
            return false;
        }
        let tell = tell.clone();
        thread::spawn(move || {
            waits.iter().for_each(|done| _ = done.recv());
            let _ = tell.send(());
        });
        true
    }
}

/// A worker reads sidecars and writes edits until the window stops. The first one has a `router`.
fn work(
    shared: &Shared,
    send: &mpsc::Sender<Done>,
    ctx: &egui::Context,
    mut router: Option<Router>,
    writer: &Writer,
) {
    // The marks read and not sent yet, the generation they were read for, and since when.
    let (mut marks, mut read_for, mut since) = (Vec::new(), 0, Instant::now());
    let send_marks = |marks: &mut Vec<_>, generation| {
        let marks = std::mem::take(marks);
        let _ = send.send(Done::Read { generation, marks });
        // Even for photos with no mark, since one of them may still show an old one.
        ctx.request_repaint();
    };
    loop {
        let mut queue = lock(shared);
        queue.at = None;
        let Some(job) = queue.next() else {
            if !marks.is_empty() {
                // Nothing else may come for a long time.
                drop(queue);
                send_marks(&mut marks, read_for);
            } else if queue.stop {
                return;
            } else {
                drop(shared.wake.wait(queue));
            }
            continue;
        };
        let edit = match &job {
            Job::Edit(edit) => edit.name(),
            Job::Read { .. } => None,
        };
        if router.is_none() && edit.is_some() {
            ctx.request_repaint();
        }
        queue.at = Some(Busy {
            since: Instant::now(),
            edit,
            told: false,
        });
        drop(queue);
        let job = match &mut router {
            Some(router) => router.hand_over(shared, job, writer, send, ctx),
            None => Some(job),
        };
        let Some(job) = job else {
            continue;
        };
        match job {
            Job::Edit(edit) => {
                // First, so nothing read before the edit is taken for newer than it.
                if !marks.is_empty() {
                    send_marks(&mut marks, read_for);
                }
                let _ = send.send(match edit {
                    Edit::Tell(tell) => {
                        let _ = tell.send(());
                        continue;
                    }
                    Edit::Mark(write) => writer.write(write),
                    Edit::Turn { key, photo, turn } => {
                        let result = guarded("edit", || turn_photo(&photo, turn));
                        Done::Turned { key, photo, result }
                    }
                    Edit::Crop {
                        number,
                        key,
                        photo,
                        crop,
                    } => {
                        let result = guarded("edit", || write_crop(&photo, crop)).map(|()| crop);
                        let holds = match result {
                            Ok(crop) => crop.map(SavedCrop::Straight),
                            Err(_) => read(&photo).crop,
                        };
                        Done::Cropped {
                            number,
                            key,
                            photo,
                            result,
                            holds,
                        }
                    }
                    Edit::Border {
                        number,
                        batch,
                        key,
                        photo,
                        border,
                        check,
                    } => {
                        // No answer counts as a picture that can't be shown.
                        let shows = check.is_none_or(|told| told.recv().unwrap_or(false));
                        let result = if !shows {
                            Ok(false)
                        } else {
                            guarded("edit", || write_border(&photo, border)).map(|()| true)
                        };
                        let holds = match result {
                            Ok(true) => border,
                            _ => read(&photo).border,
                        };
                        Done::Bordered {
                            number,
                            batch,
                            key,
                            photo,
                            result,
                            holds,
                        }
                    }
                });
                ctx.request_repaint();
            }
            Job::Read {
                key,
                ask,
                photo,
                generation,
                ..
            } => {
                if read_for != generation {
                    marks.clear();
                    read_for = generation;
                }
                if marks.is_empty() {
                    since = Instant::now();
                }
                marks.push((key, ask, read(&photo)));
                if since.elapsed() >= BATCH {
                    send_marks(&mut marks, generation);
                }
            }
        }
    }
}

/// Loads a small picture of each of these photos and says whether it could. A marks thread waits for
/// each answer only as it comes to that photo's border. Photos with links to other drives are checked
/// on threads of their own, so a drive that has stopped answering keeps no other check waiting.
fn check_pictures(photos: Vec<(Photo, mpsc::Sender<bool>)>) {
    // Which drives they're on is looked up off the window's thread.
    thread::spawn(move || {
        let mut sets: BTreeMap<Vec<PathBuf>, Vec<_>> = BTreeMap::new();
        for (photo, tell) in photos {
            let drives = linked_drives(&photo);
            sets.entry(drives).or_default().push((photo, tell));
        }
        sets.into_values().for_each(check_on_every_core);
    });
}

/// Checks the pictures on every core and in this order.
fn check_on_every_core(photos: Vec<(Photo, mpsc::Sender<bool>)>) {
    let cores = thread::available_parallelism().map_or(4, |n| n.get());
    let threads = cores.min(photos.len());
    let photos = Arc::new(Mutex::new(photos.into_iter()));
    for _ in 0..threads {
        let photos = Arc::clone(&photos);
        let check = move || {
            loop {
                let next = photos.lock().unwrap_or_else(PoisonError::into_inner).next();
                let Some((photo, tell)) = next else { break };
                // The marks thread is gone when nobody hears.
                let _ = tell.send(can_show(&photo));
            }
        };
        thread::spawn(check);
    }
}

/// Whether the photo's picture can be shown, found out by loading a small one. True for a photo that's
/// gone, so that writing its border says so.
fn can_show(photo: &Photo) -> bool {
    let load = || load_picture(photo, Size::long_side(64)).map(drop);
    // A panic counts as it does for the picture on screen.
    let loaded = catch_unwind(load).unwrap_or_else(|_| Err(io::Error::other("Cerno panicked")));
    match loaded {
        Ok(()) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(error) => {
            let name = photo.key().unwrap_or(Path::new("")).display();
            log::warn!("No border for {name}, since its picture can't be shown: {error}");
            false
        }
    }
}

/// By the number of the write that changed it: the photo's base path, and what its sidecar held
/// before.
type History = BTreeMap<u64, (PathBuf, Before)>;

/// Writes marks, and keeps what each sidecar held before, so undo goes back to that whichever of the
/// writes failed. Every worker shares that, since a photo may move from one to another.
#[derive(Default, Clone)]
struct Writer {
    before: Arc<Mutex<History>>,
}

impl Writer {
    fn before(&self) -> MutexGuard<'_, History> {
        self.before.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn write(&self, write: Write) -> Done {
        let mut before = self.before();
        while let Some(oldest) = before.first_entry()
            && *oldest.key() <= write.old_writes
        {
            oldest.remove();
        }
        drop(before);
        let result = match &write.what {
            What::Mark(mark) => self.mark(&write, mark.as_ref()),
            What::Undo(number) => self.undo(&write, *number),
        };
        let (result, holds) = match result {
            Ok((written, holds)) => (Ok(written), holds),
            Err(error) => (Err(error), read(&write.photo).mark),
        };
        Done::Wrote {
            write,
            result,
            holds,
        }
    }

    /// Gives what came of it, and the mark the photo has now.
    fn mark(&self, write: &Write, mark: Option<&Mark>) -> io::Result<(Written, Reading)> {
        let before = guarded("edit", || {
            write_mark_keeping_unless(&write.photo, mark, list::is_mark)
        })?;
        let had = before.mark().cloned();
        if list::is_mark(had.as_ref(), mark) {
            return Ok((Written::Same, Ok(had)));
        }
        self.before().insert(write.number, (write.base(), before));
        Ok((Written::Changed(had), Ok(mark.cloned())))
    }

    /// Gives what came of it, and the mark the photo has now.
    fn undo(&self, write: &Write, number: u64) -> io::Result<(Written, Reading)> {
        let base = write.base();
        let of_photo = |(of, _): &&(PathBuf, Before)| of.as_os_str() == base.as_os_str();
        // When that one was never written, a later one still can be, if its own undo failed.
        let before = self
            .before()
            .range(number..)
            .map(|(_, before)| before)
            .find(of_photo)
            .cloned();
        let Some((_, before)) = before else {
            return Ok((Written::Undone, read(&write.photo).mark));
        };
        // Every byte comes back, unless another app has changed the sidecar since.
        guarded("edit", || put_back(&write.photo, &before))?;
        // The photo's later changes went with it.
        let mut history = self.before();
        let later = history.range(number..);
        let later = later.filter(|(_, before)| of_photo(before));
        let later: Vec<u64> = later.map(|(&write, _)| write).collect();
        for write in later {
            history.remove(&write);
        }
        Ok((Written::Undone, Ok(before.mark().cloned())))
    }
}

/// `read`, and why the sidecar can't be read.
fn read_with_why(photo: &Photo) -> (Held, Option<io::Error>) {
    let fields = try_read(photo);
    let why = fields.as_ref().err();
    let why = why.map(|error| io::Error::new(error.kind(), error.to_string()));
    (held(photo, fields), why)
}

fn no_answer() -> io::Error {
    io::Error::new(io::ErrorKind::TimedOut, "its drive doesn't answer")
}

/// What the photo's sidecar holds. A photo whose sidecar can't be read still shows, as its file says.
fn read(photo: &Photo) -> Held {
    held(photo, try_read(photo))
}

fn held(photo: &Photo, read: io::Result<Fields>) -> Held {
    let fields = read.as_ref().ok();
    let orientation = fields.and_then(|fields| fields.orientation);
    let crop = fields.and_then(|fields| fields.crop);
    let border = fields.and_then(|fields| fields.border);
    Held {
        mark: read.map(|fields| fields.mark).map_err(|_| Unreadable),
        writing: None,
        guessed: false,
        orientation,
        crop,
        cropping: None,
        border,
        written: match photo.sidecar() {
            Some(path) => {
                let written = cerno_core::touched(path);
                Some(written.unwrap_or_else(|_| SystemTime::now()))
            }
            None => orientation.map(|_| SystemTime::now()),
        },
        read: true,
    }
}

/// What the photo's sidecar holds, or why it can't be read.
pub fn try_read(photo: &Photo) -> io::Result<Fields> {
    guarded("read", || read_sidecar(photo))
}

/// Does this to a sidecar: `verb` says what. A panic fails this one alone, and the worker goes on to
/// the next.
fn guarded<T>(verb: &str, run: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    catch_unwind(AssertUnwindSafe(run)).unwrap_or_else(|_| {
        Err(io::Error::other(format!(
            "Cerno couldn't {verb} the sidecar"
        )))
    })
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    // The queue is whole between any two lines that change it, so a panic leaves it usable.
    shared.queue.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use cerno_core::{write_mark, write_mark_keeping};
    use std::sync::mpsc::{RecvTimeoutError, TryRecvError};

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
                }
            })
            .collect()
    }

    /// What reading a sidecar with this mark and no turn gives.
    fn unturned(mark: Option<Mark>) -> Held {
        Held {
            mark: Ok(mark),
            writing: None,
            guessed: false,
            orientation: None,
            crop: None,
            cropping: None,
            border: None,
            written: None,
            read: true,
        }
    }

    /// What the worker sends when it has read `mark` for the photo, as it was asked for last.
    fn late(marks: &Marks, row: &Row, mark: Option<Mark>) -> (PathBuf, u64, Held) {
        (
            row.key.clone(),
            marks.asked[row.key.as_os_str()],
            unturned(mark),
        )
    }

    fn keys(rows: &[Row]) -> HashSet<PathBuf> {
        rows.iter().map(|row| row.key.clone()).collect()
    }

    /// Takes the photos still to read off the queue, with the numbers they were asked for by.
    fn take_reads(marks: &Marks) -> Vec<(PathBuf, u64, Photo)> {
        let mut queue = lock(&marks.shared);
        let keys = std::mem::take(&mut queue.reads).into_iter();
        let mut take = |key: PathBuf| {
            let (ask, photo) = queue.photos.remove(key.as_os_str())?;
            Some((key, ask, photo))
        };
        keys.filter_map(&mut take).collect()
    }

    /// Takes back the last mark of a photo whose key is still the same.
    fn undo(marks: &mut Marks) -> Option<Row> {
        let ToUndo::Mark(row) = marks.to_undo()? else {
            panic!("a clearing is next to undo");
        };
        let row = row.clone();
        marks.undo(|_| row.clone());
        Some(row)
    }

    /// Polls until every row's mark has been read.
    fn settle(marks: &mut Marks, rows: &[Row], expect: usize) {
        crate::waits::until_true("the marks", || {
            marks.poll();
            rows.iter().filter(|r| marks.get(&r.key).is_some()).count() >= expect
        });
    }

    /// The photos `a` and `b`, where `a`'s sidecar is a link into a drive of its own. The drive comes
    /// first, so a test that fails lets go of it before its marks wait for their worker.
    pub(crate) fn linked() -> (cerno_core::test_drives::Drive, tempfile::TempDir, Vec<Row>) {
        let tmp = tempfile::tempdir().unwrap();
        let (here, away) = (tmp.path().join("here"), tmp.path().join("away"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&away).unwrap();
        let mut rows = rows(&here, &["a", "b"]);
        write_mark(&rows[0].photo, Some(&Mark::Delete)).unwrap();
        link_away(&mut rows[0], &away);
        (cerno_core::test_drives::Drive::at(&away), tmp, rows)
    }

    /// Moves the sidecar of the row's photo into `away`, and leaves a link to it, as the next scan
    /// finds it.
    fn link_away(row: &mut Row, away: &Path) {
        let link = row.key.with_extension("xmp");
        let target = away.join(link.file_name().unwrap());
        std::fs::rename(&link, &target).unwrap();
        std::os::unix::fs::symlink(target, &link).unwrap();
        row.photo = cerno_core::pair([row.key.clone(), link]).remove(0);
    }

    /// A short time for a linked drive to answer, so a test doesn't wait as long as the user would.
    const SHORT: Duration = Duration::from_millis(200);

    /// Takes in what the workers send until the photo's sidecar holds `mark`.
    #[track_caller]
    fn until_written(marks: &mut Marks, row: &Row, mark: Option<Mark>) {
        crate::waits::until_true("the sidecar", || {
            marks.poll();
            cerno_core::read_mark(&row.photo).is_ok_and(|written| written == mark)
        });
    }

    /// Polls until the window has a photo to name, whose write a linked drive keeps waiting.
    #[track_caller]
    fn until_stalled(marks: &mut Marks, ctx: &egui::Context) -> OsString {
        let mut stalled = None;
        crate::waits::until_true("the notice", || {
            stalled = marks.take_stalled(ctx);
            stalled.is_some()
        });
        stalled.unwrap()
    }

    /// Runs frames until egui asks for no other.
    fn draw(ctx: &egui::Context) {
        for _ in 0..3 {
            ctx.run_ui(Default::default(), |_| {})
                .textures_delta
                .clear();
        }
    }

    #[test]
    fn other_photos_are_marked_while_the_drive_of_a_linked_sidecar_doesnt_answer() {
        let ctx = egui::Context::default();
        let mut marks = Marks::with_patience(&ctx, SHORT);
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.want(&rows[..1]);
        crate::waits::until_true("the read of the linked sidecar", || nas.waiting() > 0);
        // Keys that act on the linked photo don't wait for its drive.
        assert_eq!(marks.read_now(&rows[0]), None);
        assert!(!marks.is_read(&rows[0].key));
        assert_eq!(
            marks.check(&rows[0]).unwrap_err().kind(),
            io::ErrorKind::TimedOut
        );
        marks.set(&rows[0], None);
        marks.set(&rows[1], Some(Mark::Delete));
        until_written(&mut marks, &rows[1], Some(Mark::Delete));
        // What waits for the writes waits for the drive too, and the window says what is still to be
        // written.
        let written = marks.when_written();
        assert_eq!(until_stalled(&mut marks, &ctx), "a");
        assert_eq!(marks.take_stalled(&ctx), None);
        assert_eq!(written.try_recv(), Err(TryRecvError::Empty));
        nas.start();
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
        assert_eq!(cerno_core::read_mark(&rows[0].photo).unwrap(), None);
    }

    /// Without one, nothing would draw the window again to say that the drive doesn't answer.
    #[test]
    fn the_window_asks_for_a_frame_when_a_linked_drive_will_have_had_long_enough() {
        let ctx = egui::Context::default();
        let mut marks = Marks::new(&ctx);
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.set(&rows[0], None);
        // The drive's worker asks for a frame as it takes the write, so the frames are drawn after that.
        // `nas.waiting` can't show that, since the read before the write waits for the drive first.
        crate::waits::until_true("the drive's worker to take the write", || {
            let has_it =
                |lane: &Lane| (lock(&lane.shared).at.as_ref()).is_some_and(|b| b.edit.is_some());
            marks.shared.lanes().values().any(has_it)
        });
        draw(&ctx);
        let mut output = ctx.run_ui(Default::default(), |_| {
            assert_eq!(marks.take_stalled(&ctx), None);
        });
        output.textures_delta.clear();
        let delay = output.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
        assert!(!delay.is_zero() && delay <= SILENT, "{delay:?}");
        nas.start();
    }

    /// The hand-over asks for frames too, and they can all be drawn before the drive's worker takes
    /// the write. So the write goes straight to that worker here.
    #[test]
    fn a_linked_drives_worker_asks_for_a_frame_as_it_takes_a_write() {
        let ctx = egui::Context::default();
        let mut marks = Marks::new(&ctx);
        let (nas, _tmp, rows) = linked();
        // A read makes the drive's worker.
        marks.want(&rows[..1]);
        settle(&mut marks, &rows[..1], 1);
        let lane = marks.shared.lanes().values().next().unwrap().shared.clone();
        let give = |edit| {
            lock(&lane).edits.push_back(edit);
            lane.wake.notify_one();
        };
        // Once it answers this, it has asked for the frame that goes with the read.
        let (done, idle) = mpsc::channel();
        give(Edit::Tell(done));
        idle.recv_timeout(crate::waits::PATIENCE).unwrap();
        draw(&ctx);
        assert!(!ctx.has_requested_repaint());
        // A stopped drive keeps the write from ending, which would ask for a frame too.
        nas.stop();
        give(marks.write(&rows[0], None, What::Mark(None), None));
        crate::waits::until_true("the drive's worker to take the write", || {
            lock(&lane).at.as_ref().is_some_and(|b| b.edit.is_some())
        });
        assert!(ctx.has_requested_repaint());
        nas.start();
    }

    #[test]
    fn a_mark_that_goes_behind_a_stuck_read_wakes_the_window() {
        let ctx = egui::Context::default();
        let (woke, wakes) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = woke.send(());
        });
        let mut marks = Marks::with_patience(&ctx, SHORT);
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.want(&rows[..1]);
        crate::waits::until_true("the read of the linked sidecar", || nas.waiting() > 0);
        draw(&ctx);
        while wakes.try_recv().is_ok() {}
        marks.set(&rows[0], None);
        wakes.recv_timeout(crate::waits::PATIENCE).unwrap();
        nas.start();
    }

    #[test]
    fn the_window_closes_while_a_linked_drive_doesnt_answer() {
        let mut marks = Marks::with_patience(&egui::Context::default(), SHORT);
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.set(&rows[0], None);
        crate::waits::until_true("the write of the linked sidecar", || nas.waiting() > 0);
        let (send, closed) = mpsc::channel();
        thread::spawn(move || {
            drop(marks);
            send.send(())
        });
        closed
            .recv_timeout(crate::waits::PATIENCE)
            .expect("it waits for the drive");
    }

    #[test]
    fn a_write_to_a_linked_drive_that_answers_is_finished_before_the_window_closes() {
        let mut marks = Marks::new(&egui::Context::default());
        let (_nas, _tmp, rows) = linked();
        marks.set(&rows[0], None);
        drop(marks);
        assert_eq!(cerno_core::read_mark(&rows[0].photo).unwrap(), None);
    }

    #[test]
    fn what_waits_for_the_writes_waits_for_a_linked_drive_that_is_only_slow() {
        let mut marks = Marks::new(&egui::Context::default());
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.set(&rows[0], None);
        crate::waits::until_true("the write of the linked sidecar", || nas.waiting() > 0);
        let written = marks.when_written();
        assert_eq!(written.recv_timeout(SHORT), Err(RecvTimeoutError::Timeout));
        // Nor does the window say yet that the drive doesn't answer.
        assert_eq!(marks.take_stalled(&egui::Context::default()), None);
        nas.start();
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
        assert_eq!(cerno_core::read_mark(&rows[0].photo).unwrap(), None);
    }

    /// A read has nothing to lose, so closing gives a silent drive no time for it.
    #[test]
    fn the_window_closes_at_once_while_only_a_read_waits_for_a_linked_drive() {
        let hour = Duration::from_secs(3600);
        let mut marks = Marks::with_patience(&egui::Context::default(), hour);
        let (nas, _tmp, rows) = linked();
        nas.stop();
        marks.want(&rows[..1]);
        crate::waits::until_true("the read of the linked sidecar", || nas.waiting() > 0);
        let (send, closed) = mpsc::channel();
        thread::spawn(move || {
            drop(marks);
            send.send(())
        });
        closed
            .recv_timeout(crate::waits::PATIENCE)
            .expect("it waits for the drive");
    }

    /// The photos `a` and `c`, both with sidecars that are links into one drive, and `b` with none.
    fn two_linked() -> (cerno_core::test_drives::Drive, tempfile::TempDir, Vec<Row>) {
        let (nas, tmp, mut all) = linked();
        let mut more = rows(&tmp.path().join("here"), &["c", "d"]);
        for row in &mut more {
            write_mark(&row.photo, Some(&Mark::Delete)).unwrap();
            link_away(row, &tmp.path().join("away"));
        }
        all.extend(more);
        (nas, tmp, all)
    }

    #[test]
    fn a_linked_photo_to_be_read_again_goes_before_the_others_on_its_drive() {
        let mut marks = Marks::with_patience(&egui::Context::default(), SHORT);
        let (nas, _tmp, rows) = two_linked();
        nas.stop();
        marks.want(&rows);
        let lane = || {
            let lanes = marks.shared.lanes();
            lanes.values().next().map(|lane| lane.shared.clone())
        };
        let waiting = || lane().map_or(0, |lane| lock(&lane).reads.len());
        crate::waits::until_true("the reads of the linked sidecars", || {
            nas.waiting() > 0 && waiting() == 2
        });
        let last = &rows[3];
        marks.renew(last.key.clone(), last.photo.clone());
        let lane = marks.shared.lanes().values().next().unwrap().shared.clone();
        crate::waits::until_true("the read that was asked for again", || {
            lock(&lane).reads.front() == Some(&last.key)
        });
        nas.start();
    }

    #[test]
    fn a_photo_whose_link_has_gone_is_marked_while_its_old_drive_doesnt_answer() {
        let mut marks = Marks::with_patience(&egui::Context::default(), SHORT);
        let (nas, _tmp, rows) = two_linked();
        let other = &rows[2];
        nas.stop();
        // The read of `a` keeps the drive's worker, so `other` only waits its turn there.
        marks.want(&rows);
        crate::waits::until_true("the read of a linked sidecar", || nas.waiting() > 0);
        std::fs::remove_file(other.key.with_extension("xmp")).unwrap();
        write_mark(&other.photo, Some(&Mark::Delete)).unwrap();
        marks.set(other, None);
        until_written(&mut marks, other, None);
        nas.start();
    }

    /// A check of a picture on a drive that has stopped never ends, and there can be as many of them
    /// as there are threads for checks.
    #[test]
    fn a_border_is_written_while_pictures_on_a_linked_drive_cant_be_checked() {
        let mut marks = Marks::with_patience(&egui::Context::default(), SHORT);
        let tmp = tempfile::tempdir().unwrap();
        let (here, away) = (tmp.path().join("here"), tmp.path().join("away"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&away).unwrap();
        let linked = thread::available_parallelism().map_or(4, |n| n.get());
        let mut names: Vec<String> = (0..linked).map(|n| format!("linked{n}")).collect();
        names.push("local".into());
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        let mut rows = rows(&here, &names);
        let jpeg = crate::thumbs::tests::jpeg(64, 48);
        for row in &mut rows[..linked] {
            let target = away.join(row.key.file_name().unwrap());
            std::fs::write(&target, &jpeg).unwrap();
            std::fs::remove_file(&row.key).unwrap();
            std::os::unix::fs::symlink(target, &row.key).unwrap();
            row.photo = cerno_core::pair([row.key.clone()]).remove(0);
        }
        let local = &rows[linked];
        std::fs::write(&local.key, &jpeg).unwrap();
        let nas = cerno_core::test_drives::Drive::at(&away);
        nas.stop();
        let border = black_border().unwrap();
        // The photo on screen isn't checked, and here it's none of these.
        marks.set_selected_borders(&rows, border, 0, &here);
        crate::waits::until_true("the border of the local photo", || {
            marks.poll();
            read_sidecar(&local.photo).is_ok_and(|fields| fields.border == Some(border))
        });
        nas.start();
    }

    #[test]
    fn a_linked_photos_mark_is_read_again_after_starting_over() {
        let mut marks = Marks::new(&egui::Context::default());
        let (_nas, _tmp, rows) = linked();
        for _ in 0..2 {
            marks.clear();
            marks.want(&rows);
            settle(&mut marks, &rows, 1);
        }
    }

    /// The first worker made the write that undo takes back last, and the other one undoes it.
    #[test]
    fn undo_goes_back_past_the_link_that_a_sidecar_got() {
        let tmp = tempfile::tempdir().unwrap();
        let (here, away) = (tmp.path().join("here"), tmp.path().join("away"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&away).unwrap();
        let mut row = rows(&here, &["a"]).remove(0);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&row, Some(Mark::Delete));
        until_written(&mut marks, &row, Some(Mark::Delete));

        link_away(&mut row, &away);
        let _nas = cerno_core::test_drives::Drive::at(&away);
        let moved = Some(Mark::Move("./picks".into()));
        marks.set(&row, moved.clone());
        until_written(&mut marks, &row, moved);
        for before in [Some(Mark::Delete), None] {
            marks.undo(|_| row.clone());
            until_written(&mut marks, &row, before);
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
    fn undo_only_guesses_the_mark_of_a_photo_that_hadnt_been_read() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let key = &rows[0].key;
        let mut marks = Marks::new(&egui::Context::default());
        let written = |marks: &mut Marks| {
            let written = marks.when_written();
            written.recv_timeout(crate::waits::PATIENCE).unwrap();
            assert!(marks.poll().is_empty());
        };
        let guess = |marks: &mut Marks| {
            marks.clear();
            marks.set_selected(&rows, None, 0);
            marks.undo(Row::clone);
            assert_eq!(marks.known(key), None);
            assert!(!marks.is_known(key));
        };
        guess(&mut marks);
        let version = marks.version();
        written(&mut marks);
        // The guess of no mark was right, and `known` can tell it now.
        assert_eq!(marks.known(key), Some(Ok(None)));
        assert!(marks.version() > version);

        // What one more key had before it is a guess too.
        guess(&mut marks);
        marks.set(&rows[0], Some(Mark::Delete));
        marks.undo(Row::clone);
        assert_eq!(marks.known(key), None);
        written(&mut marks);

        // A mark made on a guess is known at once, and so is what it had once its write is back.
        guess(&mut marks);
        marks.set_selected(&rows, Some(Mark::Delete), 0);
        assert_eq!(marks.known(key), Some(Ok(Some(&Mark::Delete))));
        written(&mut marks);
        marks.undo(Row::clone);
        assert_eq!(marks.known(key), Some(Ok(None)));

        // Nothing is guessed on a photo that has been read, also before the write is back.
        written(&mut marks);
        marks.set_selected(&rows, Some(Mark::Delete), 0);
        marks.undo(Row::clone);
        assert_eq!(marks.known(key), Some(Ok(None)));
    }

    /// Marks that nothing reads or writes, for a window test.
    pub fn with_no_worker() -> Marks {
        Marks::without_worker().0
    }

    /// Keeps the worker from writing what's queued after this, until what this gives is dropped. It waits
    /// for a check of `row`'s picture that never answers, so it writes nothing for it.
    pub fn hold_writes(marks: &Marks, row: &Row) -> mpsc::Sender<bool> {
        let (answer, check) = mpsc::channel();
        marks.queue([Edit::Border {
            number: 0,
            batch: 0,
            key: row.key.clone(),
            photo: row.photo.clone(),
            border: None,
            check: Some(check),
        }]);
        answer
    }

    #[test]
    fn a_mark_that_has_come_back_is_taken_in_when_the_other_writes_take_too_long() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        write_mark(&rows[0].photo, delete().as_ref()).unwrap();
        let (mut marks, _send) = Marks::without_worker();
        marks.set_selected(&rows, None, 0);
        marks.undo(Row::clone);
        // Both writes are back, and what was queued after them isn't done.
        let writer = Writer::default();
        write_next(&marks, &writer, false);
        write_next(&marks, &writer, false);
        marks.wait_for_guessed(&rows, Instant::now());
        assert_eq!(marks.known(&rows[0].key), Some(Ok(delete().as_ref())));
    }

    #[test]
    fn a_photo_asked_for_again_isnt_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        let taken = |marks: &Marks| {
            let reads = take_reads(marks).into_iter();
            reads.map(|(key, ..)| key).collect::<Vec<_>>()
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
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
        for row in &rows {
            assert_eq!(
                cerno_core::read_mark(&row.photo).unwrap(),
                Some(Mark::Delete)
            );
        }
        // Closing the window finishes the writes, and the wait with them.
        marks.set(&rows[0], None);
        let written = marks.when_written();
        drop(marks);
        let _ = written.recv_timeout(crate::waits::PATIENCE);
        assert_eq!(cerno_core::read_mark(&rows[0].photo).unwrap(), None);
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
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
        let sidecar = rows[1].key.with_extension("xmp");
        for file in [&rows[1].key, &sidecar] {
            std::fs::remove_file(file).unwrap();
        }
        marks.let_go(&keys(&rows[1..]));
        assert_eq!(marks.known(&rows[1].key), None);
        assert_eq!(undo(&mut marks).unwrap().key, rows[0].key);
        assert!(undo(&mut marks).is_none());
        let written = marks.when_written();
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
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
    fn undo_skips_a_photo_that_got_its_jpeg_before_it_left() {
        let tmp = tempfile::tempdir().unwrap();
        let mut rows = rows(tmp.path(), &["a", "b"]);
        let raf = tmp.path().join("b.raf");
        std::fs::rename(&rows[1].key, &raf).unwrap();
        let jpg = std::mem::replace(&mut rows[1].key, raf.clone());
        rows[1].photo = cerno_core::pair([raf]).remove(0);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], Some(Mark::Delete));
        marks.set(&rows[1], Some(Mark::Delete));
        marks.let_go(&HashSet::from([jpg]));
        assert_eq!(undo(&mut marks).unwrap().key, rows[0].key);
    }

    #[test]
    fn clear_reads_them_afresh_and_drops_marks_asked_for_before() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        let stale = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], delete())],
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
        try_read(&row.photo).unwrap().mark.as_ref() == mark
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
    fn a_sidecar_that_waits_or_has_been_read_isnt_asked_for_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        let retry = |marks: &mut Marks| marks.retry(rows[0].key.clone(), rows[0].photo.clone());
        marks.want(&rows);
        retry(&mut marks);
        assert!(marks.take_turned().is_empty());
        assert_eq!(take_reads(&marks).len(), 1);
        let read = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], None)],
        };
        marks.send.send(read).unwrap();
        marks.poll();
        retry(&mut marks);
        assert_eq!(take_reads(&marks).len(), 0);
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
                late(&marks, &rows[0], delete()),
                late(&marks, &rows[1], None),
            ],
        };
        marks.send.send(read).unwrap();
        assert!(marks.poll().is_empty());
        assert_eq!(marks.get(&rows[0].key), None);
        assert_eq!(marks.get(&rows[1].key), Some(&Mark::Delete));
    }

    #[test]
    fn what_was_read_before_a_key_read_the_sidecar_doesnt_replace_it() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let key = &rows[0].key;
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        // The worker has read it and not sent it yet, and another app then changes the sidecar.
        let older = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], None)],
        };
        let crop = Crop::new([0.0, 0.0, 0.5, 0.5]);
        let border = Some(Border::default());
        write_mark(&rows[0].photo, Some(&Mark::Delete)).unwrap();
        write_crop(&rows[0].photo, crop).unwrap();
        cerno_core::write_border(&rows[0].photo, border).unwrap();
        assert_eq!(marks.read_now(&rows[0]), delete());
        marks.send.send(older).unwrap();
        marks.poll();
        assert_eq!(marks.get(key), Some(&Mark::Delete));
        assert_eq!(marks.applied_crop(key), crop);
        assert_eq!(marks.border(key), border);
        // One read after that counts.
        marks.renew(key.clone(), rows[0].photo.clone());
        let newer = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], None)],
        };
        marks.send.send(newer).unwrap();
        marks.poll();
        assert_eq!(marks.get(key), None);
        assert_eq!(marks.applied_crop(key), None);
        assert_eq!(marks.border(key), None);
        marks.forget([key]);
        marks.read_now(&rows[0]);
        assert_eq!(marks.border(key), border);
        marks.forget([key]);
        assert_eq!(marks.border(key), None);
    }

    /// Polls until `count` crops have been written or have failed. Gives those written, and the failures.
    fn settle_crops(marks: &mut Marks, count: usize) -> (Vec<Option<Crop>>, Vec<String>) {
        let (mut cropped, mut failed) = (Vec::new(), Vec::new());
        crate::waits::until_true("the end of the crops' writes", || {
            failed.extend(marks.poll().iter().map(Failed::to_string));
            cropped.extend(marks.take_cropped());
            cropped.len() + failed.len() >= count
        });
        (cropped, failed)
    }

    #[test]
    fn a_crop_shows_at_once_and_is_written_changed_and_removed_beside_a_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let row = rows(tmp.path(), &["a"]).remove(0);
        let mut marks = Marks::new(&egui::Context::default());
        let crops = [[0.0, 0.0, 0.5, 0.5], [0.1, 0.2, 0.9, 0.8]].map(Crop::new);
        marks.set(&row, delete());
        for crop in crops {
            marks.set_crop(&row, crop);
            assert_eq!(marks.applied_crop(&row.key), crop);
            assert!(marks.is_cropping(&row.key));
        }
        assert_eq!(settle_crops(&mut marks, 2), (crops.to_vec(), vec![]));
        assert!(!marks.is_cropping(&row.key));
        assert_eq!(marks.applied_crop(&row.key), crops[1]);
        // Undo takes back the mark alone.
        undo(&mut marks);
        let written = marks.when_written();
        written.recv_timeout(crate::waits::PATIENCE).unwrap();
        let fields = read_sidecar(&row.photo).unwrap();
        assert_eq!(fields.mark, None);
        assert_eq!(fields.crop, crops[1].map(SavedCrop::Straight));
        marks.set_crop(&row, None);
        assert_eq!(marks.crop(&row.key), None);
        // Closing the window finishes the write.
        drop(marks);
        assert!(!row.key.with_extension("xmp").exists());
    }

    #[test]
    fn a_crop_read_late_doesnt_replace_one_made_since() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let key = &rows[0].key;
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        marks.read_now(&rows[0]);
        marks.renew(key.clone(), rows[0].photo.clone());
        let [first, second] = [0.5, 0.7].map(|right| Crop::new([0.0, 0.0, right, 1.0]));
        marks.set_crop(&rows[0], first);
        marks.set_crop(&rows[0], second);
        let older = Done::Read {
            generation: marks.generation,
            marks: vec![late(&marks, &rows[0], None)],
        };
        marks.send.send(older).unwrap();
        marks.poll();
        assert_eq!(marks.applied_crop(key), second);
        let numbers: Vec<_> = (lock(&marks.shared).edits.iter())
            .map(|edit| match edit {
                Edit::Crop { number, .. } => *number,
                _ => panic!("no crop to write"),
            })
            .collect();
        for (number, crop) in numbers.into_iter().zip([first, second]) {
            let wrote = Done::Cropped {
                number,
                key: key.clone(),
                photo: rows[0].photo.clone(),
                result: Ok(crop),
                holds: crop.map(SavedCrop::Straight),
            };
            marks.send.send(wrote).unwrap();
            marks.poll();
            assert_eq!(marks.applied_crop(key), second, "the first one is older");
        }
        assert!(!marks.is_cropping(key));
    }

    #[test]
    fn a_crop_that_cant_be_written_says_why_and_shows_what_the_sidecar_holds() {
        let tmp = tempfile::tempdir().unwrap();
        let row = photo_that_can_fail(tmp.path());
        let sidecar = row.key.with_extension("xmp");
        let crop = Crop::new([0.0, 0.0, 0.5, 0.5]);
        write_crop(&row.photo, crop).unwrap();
        let text = std::fs::read_to_string(&sidecar).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        // Another app tilts the crop just before Cerno would write one.
        assert_eq!(marks.read_now(&row), None);
        let tilted = text.replace("CropAngle=\"0\"", "CropAngle=\"2.5\"");
        assert_ne!(tilted, text);
        std::fs::write(&sidecar, &tilted).unwrap();
        for new in [Crop::new([0.2, 0.2, 0.5, 0.5]), None] {
            marks.set_crop(&row, new);
            let (cropped, failed) = settle_crops(&mut marks, 1);
            assert_eq!(cropped, []);
            let why = "Can't change the crop of a: another app tilted its crop";
            assert!(failed[0].starts_with(why), "{failed:?}");
            assert_eq!(marks.crop(&row.key), Some(SavedCrop::Tilted));
            assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), tilted);
        }
    }

    /// Waits for the queued writes and takes in their results.
    fn written(marks: &mut Marks) -> (Vec<Finished>, Vec<String>) {
        marks
            .when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        let failed = marks.poll().iter().map(Failed::to_string).collect();
        (marks.take_finished(), failed)
    }

    fn black_border() -> Option<Border> {
        let mut border = Border::default();
        border.colour = [0; 3];
        Some(border)
    }

    #[test]
    fn a_border_shows_at_once_and_is_written_changed_and_removed_beside_a_mark() {
        let tmp = tempfile::tempdir().unwrap();
        let row = rows(tmp.path(), &["a"]).remove(0);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&row, delete());
        for border in [Some(Border::default()), black_border(), None] {
            marks.set_borders([&row], border, 0);
            assert_eq!(marks.border(&row.key), border);
            assert!(marks.is_bordering(&row.key));
            assert_eq!(
                written(&mut marks),
                (
                    vec![Finished {
                        given: Given::Border(border),
                        photos: 1,
                        left_out: 0
                    }],
                    vec![]
                )
            );
            assert!(!marks.is_bordering(&row.key));
            let fields = read_sidecar(&row.photo).unwrap();
            assert_eq!(fields.mark, delete());
            assert_eq!(fields.border, border);
            assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&row)));
        }
        assert!(marks.take_finished().is_empty());
    }

    #[test]
    fn a_batch_writes_borders_without_making_an_unread_mark_look_known() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let unread = &rows[2];
        write_mark(&unread.photo, delete().as_ref()).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.read_now(&rows[0]);
        marks.read_now(&rows[1]);
        let border = Some(Border::default());
        marks.set_borders([], border, 0);
        assert!(marks.in_flight.is_empty());
        marks.set_borders(&rows, border, 0);
        assert_eq!(marks.border(&rows[0].key), border);
        assert!(!marks.is_known(&unread.key));
        assert_eq!(marks.border(&unread.key), border);
        assert!(marks.is_bordering(&unread.key));
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Border(border),
                    photos: 3,
                    left_out: 0
                }],
                vec![]
            )
        );
        for row in &rows {
            assert_eq!(read_sidecar(&row.photo).unwrap().border, border);
            assert!(!marks.is_bordering(&row.key));
        }
        assert!(!marks.is_known(&unread.key));
        assert_eq!(marks.border(&unread.key), border);
        // Another app takes it off before the first read.
        write_border(&unread.photo, None).unwrap();
        marks.want(std::slice::from_ref(unread));
        settle(&mut marks, &rows, 1);
        assert!(marks.is_known(&unread.key));
        assert_eq!(marks.border(&unread.key), None);
    }

    #[test]
    fn a_border_on_its_way_stays_when_the_window_starts_over_or_reads_the_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let row = &rows(tmp.path(), &["a"])[0];
        // Nothing is written, as in the middle of a large batch.
        let (mut marks, _send) = Marks::without_worker();
        let border = Some(Border::default());
        marks.set_borders([row], border, 0);
        marks.read_now(row);
        assert_eq!(marks.border(&row.key), border);
        marks.clear();
        assert!(!marks.is_known(&row.key));
        assert_eq!(marks.border(&row.key), border);
        assert!(marks.is_bordering(&row.key));
        marks.forget([&row.key]);
        assert_eq!(marks.border(&row.key), None);
    }

    #[test]
    fn a_late_read_and_an_older_write_leave_the_newest_border_in_place() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let row = &rows[0];
        let (mut marks, send) = Marks::without_worker();
        marks.want(&rows);
        marks.read_now(row);
        let first = Some(Border::default());
        let second = black_border();
        marks.set_borders([row], first, 0);
        let late_read = |marks: &mut Marks| {
            send.send(Done::Read {
                generation: marks.generation,
                marks: vec![late(marks, row, None)],
            })
            .unwrap();
            assert!(marks.poll().is_empty());
        };
        late_read(&mut marks);
        assert_eq!(marks.border(&row.key), first);
        marks.set_borders([row], second, 0);
        late_read(&mut marks);
        assert_eq!(marks.border(&row.key), second);
        for newest in [false, true] {
            let Some(Edit::Border {
                number,
                batch,
                key,
                photo,
                border,
                ..
            }) = lock(&marks.shared).edits.pop_front()
            else {
                panic!("no border to write");
            };
            send.send(Done::Bordered {
                number,
                batch,
                key,
                photo,
                result: Ok(true),
                holds: border,
            })
            .unwrap();
            assert!(marks.poll().is_empty());
            assert_eq!(marks.border(&row.key), second);
            assert_eq!(marks.is_bordering(&row.key), !newest);
        }
    }

    #[test]
    fn a_batch_of_borders_that_partly_fails_says_so_once() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c", "d", "e"]);
        let original = Some(Border::default());
        let mut marks = Marks::new(&egui::Context::default());
        for row in &rows[..3] {
            write_border(&row.photo, original).unwrap();
            set_read_only(row, true);
            marks.read_now(row);
        }
        let border = black_border();
        marks.set_borders(&rows, border, 1);
        assert_eq!(marks.border(&rows[0].key), border);
        let why = "Can't change the borders of 3 photos. The first is a: the sidecar is read-only";
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Border(border),
                    photos: 2,
                    left_out: 1
                }],
                vec![why.to_owned()]
            )
        );
        for row in &rows[..3] {
            assert_eq!(marks.border(&row.key), original);
            assert!(!marks.is_bordering(&row.key));
        }
        marks.set_borders([&rows[0]], None, 0);
        let why = "Can't change the border of a: the sidecar is read-only";
        assert_eq!(written(&mut marks), (vec![], vec![why.to_owned()]));
        assert_eq!(marks.border(&rows[0].key), original);
    }

    #[test]
    fn a_selected_photo_that_is_gone_says_so_when_a_border_is_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        std::fs::remove_file(rows[1].photo.jpg().unwrap()).unwrap();
        let border = black_border().unwrap();
        marks.set_selected_borders(&rows, border, 0, &rows[0].key);
        let finished = Finished {
            given: Given::Border(Some(border)),
            photos: 1,
            left_out: 0,
        };
        let why = "Can't change the border of b: the photo isn't there any more";
        assert_eq!(written(&mut marks), (vec![finished], vec![why.to_owned()]));
    }

    #[test]
    fn a_selected_photo_left_out_before_its_sidecar_is_read_shows_no_border() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        std::fs::write(rows[1].photo.jpg().unwrap(), b"not a picture").unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        let border = black_border().unwrap();
        marks.set_selected_borders(&rows, border, 0, &rows[0].key);
        written(&mut marks);
        assert_eq!(marks.border(&rows[0].key), Some(border));
        assert_eq!(marks.border(&rows[1].key), None);
    }

    #[test]
    fn a_sidecar_that_can_be_read_again_is_taken_in() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (row, mut marks) = (&rows[0], Marks::new(&egui::Context::default()));
        let sidecar = tmp.path().join("a.xmp");
        std::fs::write(&sidecar, "<not xml").unwrap();
        marks.read_now(row);
        assert!(marks.read_again(row).is_err());
        assert!(!marks.is_known(&row.key));
        std::fs::remove_file(&sidecar).unwrap();
        write_border(&row.photo, black_border()).unwrap();
        assert!(marks.read_again(row).is_ok());
        assert!(marks.is_known(&row.key));
        assert_eq!(marks.border(&row.key), black_border());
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
        let writer = Writer::default();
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
        write_next(&marks, &writer, false);
        marks.poll();
        assert!(!changed(&marks), "the sidecar holds what already shows");
        // One on its way still shows in a folder opened again, but its sidecar may have changed since.
        marks.set(&rows[0], move_to("a"));
        marks.clear();
        assert_eq!(marks.get(&rows[0].key), move_to("a").as_ref());
        assert_eq!(marks.known(&rows[0].key), None);
        assert!(changed(&marks));
        write_next(&marks, &writer, false);
        marks.poll();
        assert_eq!(
            marks.known(&rows[0].key),
            Some(Ok(move_to("a").as_ref())),
            "it's what the sidecar holds"
        );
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
        write_next(&marks, &Writer::default(), false);
        marks.poll();
        // Another app takes it away.
        write_mark(&rows[0].photo, None).unwrap();
        assert_eq!(marks.read_now(&rows[0]), delete());
        marks.clear();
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
        write_next(&marks, &Writer::default(), true);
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
        while let Some(row) = undo(&mut marks) {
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

    /// Another app's sidecar with a rating of -1 between its other fields, where Cerno would write
    /// it back in another place.
    pub const RATED_BETWEEN: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:xmp="http://ns.adobe.com/xap/1.0/"
    xmp:Rating="-1"
    xmlns:dc="http://purl.org/dc/elements/1.1/"
    dc:format="image/jpeg"/>
 </rdf:RDF>
</x:xmpmeta>
"#;

    #[test]
    fn undo_puts_back_every_byte_of_another_apps_sidecar() {
        let tmp = tempfile::tempdir().unwrap();
        let row = rows(tmp.path(), &["a"]).remove(0);
        let sidecar = tmp.path().join("a.xmp");
        std::fs::write(&sidecar, RATED_BETWEEN).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&row, None);
        marks
            .when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        assert!(holds(&row, None));
        // Writing the mark back by itself would put the rating in another place.
        let plain = write_mark_keeping(&row.photo, Some(&Mark::Delete)).unwrap();
        assert_ne!(std::fs::read_to_string(&sidecar).unwrap(), RATED_BETWEEN);
        put_back(&row.photo, &plain).unwrap();
        assert!(undo(&mut marks).is_some());
        drop(marks);
        assert_eq!(std::fs::read_to_string(&sidecar).unwrap(), RATED_BETWEEN);
    }

    /// Every sidecar in these folders, by its path, with its bytes.
    pub fn sidecars(folders: &[&Path]) -> BTreeMap<PathBuf, Vec<u8>> {
        let files = folders
            .iter()
            .flat_map(|folder| std::fs::read_dir(folder).unwrap());
        let files = files.map(|entry| entry.unwrap().path());
        let sidecars = files.filter(|path| path.extension().is_some_and(|ext| ext == "xmp"));
        sidecars
            .map(|path| (path.clone(), std::fs::read(path).unwrap()))
            .collect()
    }

    /// Makes `row`'s sidecar read-only, or lets it be written again.
    pub fn set_read_only(row: &Row, read_only: bool) {
        let sidecar = row.key.with_extension("xmp");
        let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(read_only);
        std::fs::set_permissions(&sidecar, permissions).unwrap();
    }

    /// Five photos with no sidecar, two marks from Cerno and two ratings from another app.
    fn mixed_marks(root: &Path) -> Vec<Row> {
        let rows = rows(root, &["a", "b", "c", "d", "e"]);
        write_mark(&rows[1].photo, delete().as_ref()).unwrap();
        write_mark(&rows[2].photo, move_to("./picks").as_ref()).unwrap();
        std::fs::write(root.join("d.xmp"), RATED_BETWEEN.replace("-1", "3")).unwrap();
        std::fs::write(root.join("e.xmp"), RATED_BETWEEN).unwrap();
        rows
    }

    #[test]
    fn marking_a_group_changes_each_photo_and_one_undo_puts_every_sidecar_back() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = mixed_marks(tmp.path());
        let was = sidecars(&[tmp.path()]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        settle(&mut marks, &rows, 3);

        let target = move_to("./keepers");
        let selected = [&rows[2], &rows[0], &rows[4], &rows[1], &rows[3]];
        marks.set_selected(selected, target.clone(), 2);
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Mark(target.clone()),
                    photos: 5,
                    left_out: 2,
                }],
                vec![],
            )
        );
        assert!(rows.iter().all(|row| holds(row, target.as_ref())));
        assert!(
            rows.iter()
                .all(|row| marks.get(&row.key) == target.as_ref())
        );
        assert_eq!(marks.to_undo(), Some(ToUndo::Selected(selected.to_vec())));

        marks.undo(Row::clone);
        assert_eq!(written(&mut marks), (vec![], vec![]));
        assert_eq!(sidecars(&[tmp.path()]), was);
        assert_eq!(marks.to_undo(), None);
    }

    #[test]
    fn clearing_a_group_counts_only_the_marks_it_took_off_and_undo_puts_them_back() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = mixed_marks(tmp.path());
        let was = sidecars(&[tmp.path()]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&rows);
        settle(&mut marks, &rows, 3);

        marks.set_selected(&rows, None, 0);
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Mark(None),
                    photos: 3,
                    left_out: 0,
                }],
                vec![],
            )
        );
        assert!(rows.iter().all(|row| holds(row, None)));
        assert_eq!(
            marks.to_undo(),
            Some(ToUndo::Selected(vec![&rows[1], &rows[2], &rows[4]]))
        );

        marks.undo(Row::clone);
        assert_eq!(written(&mut marks), (vec![], vec![]));
        assert_eq!(sidecars(&[tmp.path()]), was);
        assert_eq!(marks.to_undo(), None);
    }

    #[test]
    fn marking_an_unread_group_for_the_same_folder_written_another_way_leaves_it_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        write_mark(&rows[0].photo, move_to("./picks/").as_ref()).unwrap();
        let sidecar = tmp.path().join("a.xmp");
        let before = std::fs::read(&sidecar).unwrap();
        let was_modified = SystemTime::UNIX_EPOCH;
        std::fs::File::open(&sidecar)
            .unwrap()
            .set_modified(was_modified)
            .unwrap();

        let mut marks = Marks::new(&egui::Context::default());
        let target = move_to("./picks");
        marks.set_selected(&rows, target.clone(), 0);
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Mark(target.clone()),
                    photos: 1,
                    left_out: 0,
                }],
                vec![],
            )
        );
        assert_eq!(std::fs::read(&sidecar).unwrap(), before);
        assert_eq!(
            std::fs::metadata(&sidecar).unwrap().modified().unwrap(),
            was_modified
        );
        assert_eq!(marks.get(&rows[0].key), move_to("./picks/").as_ref());
        assert_eq!(marks.to_undo(), Some(ToUndo::Selected(vec![&rows[1]])));
    }

    #[test]
    fn undoing_a_group_keeps_another_apps_edit_to_one_sidecar() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = mixed_marks(tmp.path());
        let mut was = sidecars(&[tmp.path()]);
        let edited = tmp.path().join("e.xmp");
        was.remove(&edited).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        let target = move_to("./keepers");
        marks.set_selected(&rows, target.clone(), 0);
        assert!(written(&mut marks).1.is_empty());
        assert!(holds(&rows[4], target.as_ref()));

        let text = std::fs::read_to_string(&edited).unwrap();
        assert!(text.contains("image/jpeg"));
        std::fs::write(&edited, text.replace("image/jpeg", "image/tiff")).unwrap();

        marks.undo(Row::clone);
        assert_eq!(written(&mut marks), (vec![], vec![]));
        let mut now = sidecars(&[tmp.path()]);
        let text = String::from_utf8(now.remove(&edited).unwrap()).unwrap();
        assert!(text.contains(r#"dc:format="image/tiff""#));
        assert!(holds(&rows[4], delete().as_ref()));
        assert_eq!(marks.get(&rows[4].key), Some(&Mark::Delete));
        assert_eq!(now, was);
        assert_eq!(marks.to_undo(), None);
    }

    #[test]
    fn a_group_that_partly_fails_says_so_once_and_undo_can_retry_one_photo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c", "d"]);
        for row in &rows {
            write_other_sidecar(row);
        }
        write_mark(&rows[2].photo, delete().as_ref()).unwrap();
        let was = sidecars(&[tmp.path()]);
        set_read_only(&rows[2], true);
        set_read_only(&rows[3], true);
        let mut marks = Marks::new(&egui::Context::default());
        let target = move_to("./picks");

        marks.set_selected(&rows, target.clone(), 0);
        let text = "Can't change the marks of 2 photos. The first is c: the sidecar is read-only";
        assert_eq!(
            written(&mut marks),
            (
                vec![Finished {
                    given: Given::Mark(target.clone()),
                    photos: 2,
                    left_out: 0,
                }],
                vec![text.to_owned()],
            )
        );
        assert!(marks.poll().is_empty());
        for (row, expected) in
            rows.iter()
                .zip([target.as_ref(), target.as_ref(), Some(&Mark::Delete), None])
        {
            assert_eq!(marks.get(&row.key), expected);
            assert!(holds(row, expected));
        }
        assert_eq!(
            marks.to_undo(),
            Some(ToUndo::Selected(rows[..2].iter().collect()))
        );

        set_read_only(&rows[0], true);
        marks.undo(Row::clone);
        let text = "Can't change the mark of a: the sidecar is read-only";
        assert_eq!(written(&mut marks), (vec![], vec![text.to_owned()]));
        assert_eq!(marks.to_undo(), Some(ToUndo::Selected(vec![&rows[0]])));
        assert_eq!(marks.get(&rows[0].key), target.as_ref());
        assert!(holds(&rows[0], target.as_ref()));
        let sidecar = rows[0].key.with_extension("xmp");
        let mut restored = was.clone();
        restored.insert(sidecar.clone(), std::fs::read(&sidecar).unwrap());
        assert_eq!(sidecars(&[tmp.path()]), restored);

        set_read_only(&rows[0], false);
        marks.undo(Row::clone);
        assert_eq!(written(&mut marks), (vec![], vec![]));
        assert_eq!(marks.to_undo(), None);
        assert_eq!(sidecars(&[tmp.path()]), was);
        set_read_only(&rows[2], false);
        set_read_only(&rows[3], false);
    }

    #[test]
    fn undo_goes_past_a_photo_that_another_app_took_away() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], delete());
        marks.set_selected(&rows[1..], delete(), 0);
        assert!(written(&mut marks).1.is_empty());
        std::fs::remove_file(&rows[2].key).unwrap();
        marks.undo(Row::clone);
        let text = "Can't change the mark of c: the photo isn't there any more";
        assert_eq!(written(&mut marks).1, [text]);
        assert!(holds(&rows[1], None));
        assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&rows[0])));
        marks.undo(Row::clone);
        assert_eq!(written(&mut marks), (vec![], vec![]));
        assert!(holds(&rows[0], None));
        // Only the photo that's gone is left, so undo tries that one again.
        let left = || Some(ToUndo::Selected(vec![&rows[2]]));
        assert_eq!(marks.to_undo(), left());
        marks.undo(Row::clone);
        assert_eq!(written(&mut marks).1, [text]);
        assert_eq!(marks.to_undo(), left());
    }

    #[test]
    fn undo_goes_past_a_photo_that_has_become_a_duplicate() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], delete());
        marks.set(&rows[1], delete());
        // Another JPEG with its base name came, which sorts before it (D-72).
        let other = tmp.path().join("b.jpeg");
        std::fs::copy(&rows[1].key, &other).unwrap();
        let photos = cerno_core::pair([other, rows[1].key.clone()]);
        let duplicate = photos.into_iter().find(|photo| !photo.can_be_marked());
        let mut now = rows[1].clone();
        now.photo = duplicate.unwrap();
        now.key = now.photo.key().unwrap().to_owned();
        marks.undo(|_| now.clone());
        let failed = written(&mut marks).1;
        assert!(
            failed[0].contains("a duplicate has no sidecar"),
            "{failed:?}"
        );
        assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&rows[0])));

        // It stays a duplicate, which doesn't keep undo from a photo that comes back.
        let away = tmp.path().join("away");
        std::fs::rename(&rows[0].key, &away).unwrap();
        marks.undo(Row::clone);
        assert_eq!(written(&mut marks).1.len(), 1);
        std::fs::rename(&away, &rows[0].key).unwrap();
        assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&rows[1])));
        marks.undo(|_| now.clone());
        assert_eq!(written(&mut marks).1.len(), 1);
        assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&rows[0])));
        marks.undo(Row::clone);
        assert!(written(&mut marks).1.is_empty());
        assert!(holds(&rows[0], None));
    }

    #[test]
    fn undo_tries_a_photo_again_whose_sidecar_isnt_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[0], delete());
        marks.set(&rows[1], delete());
        assert!(written(&mut marks).1.is_empty());
        let (sidecar, away) = (tmp.path().join("b.xmp"), tmp.path().join("away"));
        std::fs::rename(&sidecar, &away).unwrap();
        std::fs::create_dir(&sidecar).unwrap();
        marks.undo(Row::clone);
        assert_eq!(written(&mut marks).1.len(), 1);
        assert_eq!(marks.to_undo(), Some(ToUndo::Mark(&rows[1])));
        std::fs::remove_dir(&sidecar).unwrap();
        std::fs::rename(&away, &sidecar).unwrap();
        marks.undo(Row::clone);
        assert!(written(&mut marks).1.is_empty());
        assert!(!sidecar.exists());
    }

    #[test]
    fn a_group_that_fails_altogether_still_counts_the_files_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let row = photo_that_can_fail(tmp.path());
        set_read_only(&row, true);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set_selected([&row], delete(), 1);
        let text = "Can't change the mark of a: the sidecar is read-only. \
                    1 of the selected files can't be marked.";
        assert_eq!(written(&mut marks), (vec![], vec![text.to_owned()]));
        set_read_only(&row, false);
    }

    #[test]
    fn undo_takes_back_the_marks_on_a_drive_that_was_away_once_its_back() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.set(&rows[1], move_to("./picks"));
        marks.set_selected(&rows[..2], delete(), 0);
        marks.set(&rows[2], delete());
        assert!(written(&mut marks).1.is_empty());
        let was = sidecars(&[tmp.path()]);
        // A mount point that stays while its drive is away is an empty folder.
        let away = tmp.path().with_extension("away");
        std::fs::rename(tmp.path(), &away).unwrap();
        std::fs::create_dir(tmp.path()).unwrap();
        for _ in 0..3 {
            marks.undo(Row::clone);
            assert_eq!(written(&mut marks).1.len(), 1);
        }
        std::fs::remove_dir(tmp.path()).unwrap();
        std::fs::rename(&away, tmp.path()).unwrap();
        assert_eq!(sidecars(&[tmp.path()]), was);

        // A mark that can be written says that its photo is back, so its older marks don't wait any more.
        marks.set(&rows[1], None);
        assert!(written(&mut marks).1.is_empty());
        for left in [
            ToUndo::Mark(&rows[1]),
            ToUndo::Selected(vec![&rows[1]]),
            ToUndo::Mark(&rows[1]),
            // The other one was tried since.
            ToUndo::Selected(vec![&rows[0]]),
            ToUndo::Mark(&rows[2]),
        ] {
            assert_eq!(marks.to_undo(), Some(left));
            marks.undo(Row::clone);
            assert_eq!(written(&mut marks), (vec![], vec![]));
        }
        assert_eq!(marks.to_undo(), None);
        assert!(sidecars(&[tmp.path()]).is_empty());
    }

    #[test]
    fn marking_a_group_and_undoing_it_read_no_sidecar_on_the_windows_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        for row in &rows {
            write_mark(&row.photo, delete().as_ref()).unwrap();
        }
        let (mut marks, _send) = Marks::without_worker();
        // A photo read here would have the time its sidecar was written.
        let unread = |marks: &Marks| {
            rows.iter()
                .all(|row| marks.marks[row.key.as_os_str()].written.is_none())
        };
        marks.set_selected(&rows, move_to("./picks"), 0);
        assert!(unread(&marks));
        // The photos have left the view before undo.
        marks.forget(&keys(&rows));
        marks.undo(Row::clone);
        assert!(unread(&marks));
    }

    #[test]
    fn closing_the_window_finishes_every_write_of_a_group() {
        let tmp = tempfile::tempdir().unwrap();
        let names: Vec<_> = (0..50).map(|index| index.to_string()).collect();
        let rows = rows(
            tmp.path(),
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let mut marks = Marks::new(&egui::Context::default());
        marks.set_selected(&rows, delete(), 0);
        drop(marks);
        assert!(rows.iter().all(|row| holds(row, Some(&Mark::Delete))));
    }

    #[test]
    fn a_key_has_the_base_that_base_gives() {
        for key in [
            "day1/a.jpg",
            "day1/a.RAF",
            "day1/a.b.jpg",
            "a",
            "day1/.hidden.jpg",
        ] {
            let key = Path::new(key);
            assert!(has_base(key, &base(key)), "{key:?}");
        }
        assert!(!has_base(Path::new("day1/ab.jpg"), Path::new("day1/a")));
        assert!(!has_base(Path::new("day2/a.jpg"), Path::new("day1/a")));
    }

    #[test]
    fn a_clearing_takes_every_mark_off_and_one_undo_puts_every_sidecar_back() {
        let tmp = tempfile::tempdir().unwrap();
        let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
        std::fs::create_dir_all(&day1).unwrap();
        std::fs::create_dir_all(&day2).unwrap();
        let mut all = rows(&day1, &["a", "b", "c"]);
        all.extend(rows(&day2, &["d", "e"]));
        // Sidecars that Cerno made, which go when their marks are cleared (D-42).
        write_mark(&all[0].photo, delete().as_ref()).unwrap();
        write_mark(&all[1].photo, move_to("./picks").as_ref()).unwrap();
        // Another app's, with its own -1, and one with Cerno's mark over its rating (D-84, D-85).
        std::fs::write(day2.join("d.xmp"), RATED_BETWEEN).unwrap();
        write_other_sidecar(&all[4]);
        write_mark(&all[4].photo, delete().as_ref()).unwrap();
        let was = sidecars(&[&day1, &day2]);
        let mut marks = Marks::new(&egui::Context::default());
        marks.want(&all);
        settle(&mut marks, &all, 4);
        let marked = all
            .iter()
            .filter_map(|row| Some((row, marks.get(&row.key)?.clone())));
        let marked: Vec<(&Row, Mark)> = marked.collect();
        marks.clear_all(marked.iter().map(|(row, mark)| (*row, mark)));
        assert!(all.iter().all(|row| marks.get(&row.key).is_none()));
        assert_eq!(marks.to_undo(), Some(ToUndo::Clearing));
        marks
            .when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        assert!(marks.poll().is_empty());
        assert!(all.iter().all(|row| holds(row, None)));
        let left = sidecars(&[&day1, &day2]).into_keys();
        assert_eq!(
            left.collect::<Vec<_>>(),
            [day2.join("d.xmp"), day2.join("e.xmp")]
        );
        marks.undo(Row::clone);
        assert_eq!(marks.get(&all[1].key), move_to("./picks").as_ref());
        assert_eq!(marks.to_undo(), None);
        drop(marks);
        assert_eq!(sidecars(&[&day1, &day2]), was);
    }

    #[test]
    fn a_clearing_and_its_undo_read_no_sidecar_on_the_windows_thread() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        for row in &rows {
            write_mark(&row.photo, delete().as_ref()).unwrap();
        }
        let (mut marks, _send) = Marks::without_worker();
        // A photo read here would have the time its sidecar was written.
        let unread = |marks: &Marks| {
            (rows.iter()).all(|row| marks.marks[row.key.as_os_str()].written.is_none())
        };
        marks.clear_all(rows.iter().map(|row| (row, &Mark::Delete)));
        assert!(unread(&marks));
        assert_eq!(marks.get(&rows[0].key), None);
        // As when they've left the view.
        marks.forget(&keys(&rows));
        marks.undo(Row::clone);
        assert!(unread(&marks));
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
    }

    #[test]
    fn a_clearing_that_partly_fails_says_so_once_and_its_undo_can_be_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        for row in &rows {
            write_other_sidecar(row);
            write_mark(&row.photo, delete().as_ref()).unwrap();
        }
        let was = sidecars(&[tmp.path()]);
        set_read_only(&rows[1], true);
        set_read_only(&rows[2], true);
        let mut marks = Marks::new(&egui::Context::default());
        let written = |marks: &mut Marks| {
            marks
                .when_written()
                .recv_timeout(crate::waits::PATIENCE)
                .unwrap();
            let failures = marks.poll();
            failures.iter().map(ToString::to_string).collect::<Vec<_>>()
        };
        marks.clear_all(rows.iter().map(|row| (row, &Mark::Delete)));
        let text = "Can't change the marks of 2 photos. The first is b: the sidecar is read-only";
        assert_eq!(written(&mut marks), [text]);
        assert_eq!(marks.get(&rows[2].key), Some(&Mark::Delete));
        // Only the mark that came off goes back on.
        assert_eq!(marks.to_undo(), Some(ToUndo::Clearing));
        set_read_only(&rows[0], true);
        marks.undo(Row::clone);
        let text = "Can't change the mark of a: the sidecar is read-only";
        assert_eq!(written(&mut marks), [text]);
        assert_eq!(marks.to_undo(), Some(ToUndo::Clearing));
        set_read_only(&rows[0], false);
        marks.undo(Row::clone);
        assert!(written(&mut marks).is_empty());
        assert_eq!(marks.to_undo(), None);
        rows.iter().for_each(|row| set_read_only(row, false));
        drop(marks);
        assert_eq!(sidecars(&[tmp.path()]), was);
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
        let (mut turned, mut failed) = (0, 0);
        crate::waits::until_true("the end of the turns", || {
            failed += marks.poll().len();
            turned += marks.take_turned().len();
            assert_eq!(marks.is_turning(&rows[0].key), turned < 2);
            assert_eq!(marks.is_turning(&rows[1].key), failed < 1);
            turned + failed >= 3
        });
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
        assert_eq!(undo(&mut marks).unwrap().name, "b");
        assert_eq!(undo(&mut marks).unwrap().name, "a");
        assert!(undo(&mut marks).is_none());
        marks.set(&rows[0], Some(Mark::Move("./picks".into())));
        let mut turned = Vec::new();
        crate::waits::until_true("the turns' writes", || {
            assert!(marks.poll().is_empty());
            turned.extend(marks.take_turned());
            turned.len() >= 2
        });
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
    fn write_next(marks: &Marks, writer: &Writer, fails: bool) {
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

    #[test]
    fn two_group_marks_can_both_be_undone_before_any_write() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let (mut marks, _send) = Marks::without_worker();
        let writer = Writer::default();
        let target = move_to("./picks");
        marks.set_selected(&rows[..2], delete(), 0);
        marks.set_selected(&rows[1..], target, 1);
        assert_eq!(
            marks.to_undo(),
            Some(ToUndo::Selected(vec![&rows[1], &rows[2]]))
        );
        marks.undo(Row::clone);
        assert_eq!(
            marks.to_undo(),
            Some(ToUndo::Selected(vec![&rows[0], &rows[1]]))
        );
        marks.undo(Row::clone);
        assert_eq!(marks.to_undo(), None);
        assert!(sidecars(&[tmp.path()]).is_empty());

        for _ in 0..8 {
            write_next(&marks, &writer, false);
            assert!(marks.poll().is_empty());
        }
        // "Marks undone." stays on screen.
        assert!(marks.take_finished().is_empty());
        assert!(lock(&marks.shared).edits.is_empty());
        assert!(writer.before().is_empty());
        assert!(
            rows.iter()
                .all(|row| marks.known(&row.key) == Some(Ok(None)) && holds(row, None))
        );
        assert_eq!(marks.to_undo(), None);
    }

    #[test]
    fn undo_takes_back_a_whole_group_when_only_half_has_been_written() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        let writer = Writer::default();
        marks.set_selected(&rows, delete(), 0);
        write_next(&marks, &writer, false);
        assert!(marks.poll().is_empty());
        assert!(marks.take_finished().is_empty());
        assert!(holds(&rows[0], Some(&Mark::Delete)));
        assert!(holds(&rows[1], None));

        marks.undo(Row::clone);
        assert!(rows.iter().all(|row| marks.get(&row.key).is_none()));
        for _ in 0..3 {
            write_next(&marks, &writer, false);
            assert!(marks.poll().is_empty());
        }
        assert!(marks.take_finished().is_empty());
        assert!(
            rows.iter()
                .all(|row| marks.known(&row.key) == Some(Ok(None)) && holds(row, None))
        );
        assert_eq!(marks.to_undo(), None);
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
        let writer = Writer::default();
        let count = keys.len();
        for key in keys {
            match key {
                Key::Set(mark) => marks.set(&row, mark),
                Key::Undo => assert!(undo(&mut marks).is_some()),
            }
        }
        for number in 1..=count {
            write_next(&marks, &writer, fails.contains(&number));
        }
        assert_eq!(marks.poll().len(), fails.len());
        let mark = marks.get(&row.key).cloned();
        assert!(holds(&row, mark.as_ref()), "the window shows {mark:?}");
        let mut undone = 0;
        while undo(&mut marks).is_some() {
            // Right from the start, for a key pressed before it's written.
            let shown = marks.get(&row.key).cloned();
            write_next(&marks, &writer, false);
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
    fn an_undo_takes_back_a_photos_later_changes_after_it_got_a_jpeg_too() {
        let tmp = tempfile::tempdir().unwrap();
        let pair = photo_that_can_fail(tmp.path());
        let raf = Row {
            key: tmp.path().join("a.raf"),
            ..pair.clone()
        };
        let (mut marks, _send) = Marks::without_worker();
        let writer = Writer::default();
        marks.set(&raf, delete());
        marks.set(&pair, move_to("a"));
        marks.undo(|_| pair.clone());
        marks.undo(|_| pair.clone());
        // The undo of the later mark fails.
        for number in 1..=4 {
            write_next(&marks, &writer, number == 3);
        }
        assert_eq!(marks.poll().len(), 1);
        assert!(holds(&pair, None));
        assert!(marks.to_undo().is_none());
        assert!(writer.before().is_empty());
    }

    #[test]
    fn an_undo_leaves_other_photos_changes_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b", "c"]);
        let (mut marks, _send) = Marks::without_worker();
        let writer = Writer::default();
        for i in [0, 1, 0, 2] {
            let mark = move_to(&format!("{}", marks.writes));
            marks.set(&rows[i], mark);
        }
        let mut names = Vec::new();
        while let Some(row) = undo(&mut marks) {
            names.push(row.name);
            while !lock(&marks.shared).edits.is_empty() {
                write_next(&marks, &writer, false);
            }
            assert!(marks.poll().is_empty());
        }
        assert_eq!(names, ["c", "a", "b", "a"]);
        assert!(rows.iter().all(|row| holds(row, None)));
        assert!(writer.before().is_empty());
    }

    #[test]
    fn a_folder_opened_again_starts_with_nothing_to_undo() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        let writer = Writer::default();
        marks.set(&rows[0], delete());
        undo(&mut marks);
        marks.set(&rows[0], delete());
        // The undo is still written.
        marks.clear();
        assert!(undo(&mut marks).is_none());
        for _ in 0..3 {
            write_next(&marks, &writer, false);
        }
        assert!(holds(&rows[0], delete().as_ref()));
        // The worker keeps nothing from before.
        assert_eq!(writer.before().len(), 1);
        marks.set(&rows[0], None);
        write_next(&marks, &writer, false);
        assert_eq!(writer.before().keys().collect::<Vec<_>>(), [&4]);
    }

    /// Polls until `count` writes have failed.
    fn failures(marks: &mut Marks, count: usize) -> Vec<Failed> {
        let mut failed = Vec::new();
        crate::waits::until_true("the failed writes", || {
            failed.extend(marks.poll());
            failed.len() >= count
        });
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
        write_next(&marks, &Writer::default(), false);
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
        wakes.recv_timeout(crate::waits::PATIENCE).unwrap();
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
        wakes.recv_timeout(crate::waits::PATIENCE).unwrap();
        marks.poll();
        assert_eq!(marks.get(&rows[0].key), None);
    }

    #[test]
    fn a_sidecar_changed_elsewhere_is_read_again_but_not_over_a_mark_on_its_way() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (key, photo) = (&rows[0].key, &rows[0].photo);
        let (mut marks, send) = Marks::without_worker();
        // Does the reads still waiting.
        let read_all = |marks: &mut Marks| {
            let reads = take_reads(marks).into_iter();
            let reads = reads.map(|(key, ask, photo)| (key, ask, read(&photo)));
            let marks_read = Done::Read {
                generation: marks.generation,
                marks: reads.collect(),
            };
            send.send(marks_read).unwrap();
            assert!(marks.poll().is_empty());
        };
        marks.renew(key.clone(), photo.clone());
        assert!(lock(&marks.shared).reads.is_empty(), "not asked for yet");
        marks.want(&rows);
        read_all(&mut marks);
        write_mark(photo, delete().as_ref()).unwrap();
        marks.renew(key.clone(), photo.clone());
        read_all(&mut marks);
        assert_eq!(marks.get(key), Some(&Mark::Delete));

        marks.set(&rows[0], move_to("a"));
        marks.renew(key.clone(), photo.clone());
        read_all(&mut marks);
        assert_eq!(marks.get(key), move_to("a").as_ref());
        write_next(&marks, &Writer::default(), false);
        marks.poll();
        // Now that it's written, another app has the last word again.
        write_mark(photo, None).unwrap();
        marks.renew(key.clone(), photo.clone());
        read_all(&mut marks);
        assert_eq!(marks.get(key), None);
        assert!(marks.take_turned().is_empty());
    }

    #[test]
    fn a_photo_turned_elsewhere_loads_again_and_one_turned_here_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let photo = &rows[0].photo;
        std::fs::write(&rows[0].key, crate::thumbs::tests::jpeg(30, 20)).unwrap();
        let mut marks = Marks::new(&egui::Context::default());
        // The last one read has a mark, which says when they all have been.
        write_mark(&rows[1].photo, delete().as_ref()).unwrap();
        marks.want(&rows);
        settle(&mut marks, &rows, 1);
        let mut turned_after = |change: &dyn Fn(&mut Marks)| {
            change(&mut marks);
            // One read behind it, so the first has come back.
            let behind = Row {
                key: tmp.path().join(format!("behind{}", marks.asked.len())),
                ..rows[1].clone()
            };
            marks.want(std::slice::from_ref(&behind));
            settle(&mut marks, &[behind], 1);
            marks.take_turned().len()
        };
        let other_app = |marks: &mut Marks| {
            turn_photo(photo, Turn::Right).unwrap();
            marks.renew(rows[0].key.clone(), photo.clone());
        };
        assert_eq!(turned_after(&other_app), 1);
        assert_eq!(
            turned_after(&|marks| marks.renew(rows[0].key.clone(), photo.clone())),
            0,
            "the same"
        );
        let here = |marks: &mut Marks| {
            marks.turn(&rows[0], Turn::Right);
            marks.renew(rows[0].key.clone(), photo.clone());
        };
        assert_eq!(turned_after(&here), 1);
    }

    #[test]
    fn a_photo_turned_before_its_first_read_loads_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        for row in &rows {
            std::fs::write(&row.key, crate::thumbs::tests::jpeg(30, 20)).unwrap();
            turn_photo(&row.photo, Turn::Right).unwrap();
        }
        // As a scan finds them.
        let sidecar = |name| tmp.path().join(name);
        let photo =
            |i: usize, name| cerno_core::pair([rows[i].key.clone(), sidecar(name)]).remove(0);
        // An app that copies a sidecar here can keep the time it was saved.
        let copied = std::fs::File::options()
            .write(true)
            .open(sidecar("b.xmp"))
            .unwrap();
        copied.set_modified(SystemTime::UNIX_EPOCH).unwrap();
        let mut marks = Marks::without_worker().0;
        let long_ago = Held {
            written: Some(SystemTime::UNIX_EPOCH),
            ..read(&photo(0, "a.xmp"))
        };
        marks.take_in(rows[0].key.clone(), long_ago);
        assert!(marks.take_turned().is_empty());
        marks.take_in(rows[1].key.clone(), read(&photo(1, "b.xmp")));
        assert_eq!(marks.take_turned(), [rows[1].key.clone()]);
        // Its sidecar came after the scan, or went.
        marks.clear();
        marks.take_in(rows[0].key.clone(), read(&rows[0].photo));
        marks.take_in(rows[1].key.clone(), read(&photo(1, "gone.xmp")));
        assert_eq!(marks.take_turned().len(), 2);
    }

    #[test]
    fn a_photo_thats_gone_is_read_afresh_when_another_comes_by_its_name() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        take_reads(&marks);
        marks.take_in(rows[0].key.clone(), unturned(delete()));
        // Its mark is still on its way to the sidecar.
        marks.set(&rows[1], delete());
        let version = marks.version();
        marks.forget(&keys(&rows));
        assert!(rows.iter().all(|row| marks.known(&row.key).is_none()));
        assert!(marks.version() > version);
        write_next(&marks, &Writer::default(), false);
        assert!(marks.poll().is_empty());
        assert!(holds(&rows[1], delete().as_ref()));
        assert_eq!(marks.known(&rows[1].key), None);
        marks.want(&rows);
        assert_eq!(take_reads(&marks).len(), 2);
    }

    #[test]
    fn a_mark_written_after_its_photo_was_forgotten_and_read_shows() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        marks.set(&rows[0], delete());
        // Its files change, and a key reads the sidecar before the worker has written the mark.
        marks.forget(&keys(&rows));
        marks.want(&rows);
        assert_eq!(marks.read_now(&rows[0]), None);
        let version = marks.version();
        write_next(&marks, &Writer::default(), false);
        assert!(marks.poll().is_empty());
        assert!(holds(&rows[0], delete().as_ref()));
        assert_eq!(marks.get(&rows[0].key), Some(&Mark::Delete));
        assert!(marks.version() > version);
    }

    #[test]
    fn only_the_last_of_two_writes_shows_after_its_photo_was_forgotten() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        marks.set(&rows[0], delete());
        marks.set(&rows[0], None);
        marks.forget(&keys(&rows));
        marks.want(&rows);
        assert_eq!(marks.read_now(&rows[0]), None);
        let writer = Writer::default();
        write_next(&marks, &writer, false);
        assert!(marks.poll().is_empty());
        assert!(holds(&rows[0], delete().as_ref()));
        assert_eq!(marks.get(&rows[0].key), None, "the user cleared it since");
        write_next(&marks, &writer, false);
        assert!(marks.poll().is_empty());
        assert_eq!(marks.known(&rows[0].key), Some(Ok(None)));
        assert!(marks.newest_writes.is_empty());
    }

    #[test]
    fn what_was_read_before_a_photo_left_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, send) = Marks::without_worker();
        let key = &rows[0].key;
        let poll_read = |marks: &mut Marks, read| {
            let read = Done::Read {
                generation: marks.generation,
                marks: vec![read],
            };
            send.send(read).unwrap();
            marks.poll();
            marks.known(key).map(|mark| mark.unwrap().cloned())
        };
        marks.want(&rows);
        let [before, again] = [(); 2].map(|()| late(&marks, &rows[0], delete()));
        marks.forget(&keys(&rows));
        assert_eq!(poll_read(&mut marks, before), None);
        // Nor does it count once another photo has come by the name.
        marks.want(&rows);
        assert_eq!(poll_read(&mut marks, again), None);
        let now = late(&marks, &rows[0], None);
        assert_eq!(poll_read(&mut marks, now), Some(None));
    }

    #[test]
    fn a_photo_read_while_another_one_waiting_goes_still_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        let next = lock(&marks.shared).next();
        let Some(Job::Read {
            key,
            ask,
            photo,
            generation,
            ..
        }) = next
        else {
            panic!("nothing to read");
        };
        assert_eq!(key, rows[0].key);
        marks.forget(&keys(&rows[1..]));
        let marks_read = vec![(key, ask, read(&photo))];
        let done = Done::Read {
            generation,
            marks: marks_read,
        };
        marks.send.send(done).unwrap();
        marks.poll();
        assert!(marks.is_known(&rows[0].key));
        assert!(!marks.is_known(&rows[1].key));
    }

    #[test]
    fn a_photo_whose_sidecar_changes_before_its_first_read_loads_again() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a"]);
        let (mut marks, _send) = Marks::without_worker();
        let renew = |marks: &mut Marks| {
            marks.renew(rows[0].key.clone(), rows[0].photo.clone());
            marks.take_turned().len()
        };
        assert_eq!(renew(&mut marks), 0, "nothing asked for it");
        marks.want(&rows);
        assert_eq!(renew(&mut marks), 1);
        marks.take_in(rows[0].key.clone(), unturned(None));
        assert_eq!(renew(&mut marks), 0, "the read tells from now on");
    }

    #[test]
    fn a_photo_waiting_to_be_read_is_read_once_as_last_heard_of() {
        let tmp = tempfile::tempdir().unwrap();
        let rows = rows(tmp.path(), &["a", "b"]);
        let (mut marks, _send) = Marks::without_worker();
        marks.want(&rows);
        let sidecar = tmp.path().join("b.xmp");
        let now = cerno_core::pair([rows[1].key.clone(), sidecar]).remove(0);
        marks.renew(rows[1].key.clone(), now.clone());
        let mut queue = lock(&marks.shared);
        let mut next = || match queue.next()? {
            Job::Read { key, photo, .. } => Some((key, photo)),
            Job::Edit(_) => None,
        };
        assert_eq!(next(), Some((rows[1].key.clone(), now)));
        let first = (rows[0].key.clone(), rows[0].photo.clone());
        assert_eq!(next(), Some(first));
        assert_eq!(next(), None);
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
            Job::Edit(Edit::Mark(write)) => (write.key, "write"),
            Job::Edit(Edit::Turn { key, .. }) => (key, "turn"),
            Job::Edit(Edit::Crop { key, .. }) => (key, "crop"),
            Job::Edit(Edit::Border { key, .. }) => (key, "border"),
            Job::Edit(Edit::Tell(_)) => unreachable!("nothing waits"),
            Job::Read { key, .. } => (key, "read"),
        };
        assert_eq!(next(), (rows[1].key.clone(), "write"));
        assert_eq!(next(), (rows[0].key.clone(), "read"));
        assert_eq!(next(), (rows[1].key.clone(), "read"));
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
