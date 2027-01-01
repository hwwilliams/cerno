//! Exports photos on a thread of its own, one after another, and says how it went (D-47). Stop ends it
//! after the photo it's at, and the files saved so far stay.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime};

use cerno_core::export::{
    Export, Exported, Found, IfTaken, OutputFolder, export_photo, is_own_file_error,
};
use cerno_core::names::{Named, Names, file_name};
use cerno_core::since_boot;
use cerno_core::{ExportFolder, MetadataChoices, Photo, Scanned, drive_time};
use eframe::egui;

use crate::run::{cant, count};
use crate::task::Task;

/// The most numbers tried for one photo's name before it fails.
pub const MOST_NUMBERS: u32 = 10_000;

/// What to do when a file already has the export's name (D-45).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum IfExists {
    /// Add the next free number to the end of the name.
    #[default]
    Number,
    /// Leave the photo out.
    Skip,
    /// Put the export in the file's place. A photo's own files are never replaced, and nor is a file that
    /// came during the export.
    Replace,
}

/// A photo to export, and the name the export gave it.
#[derive(Debug, Clone)]
pub struct Job {
    pub photo: Photo,
    pub named: Named,
}

/// When Export was pressed, on two clocks.
#[derive(Debug, Clone, Copy)]
pub struct Press {
    /// On this computer's clock, which can be set.
    clock: SystemTime,
    /// On a clock that can't be set, from `up`.
    timed: Duration,
    /// Counts the press as this much later, for a test whose files are all to be older than it.
    #[cfg(test)]
    later: Duration,
}

impl Press {
    pub fn now() -> Press {
        Press::at(computer_now())
    }

    /// A press that this computer's clock puts at `clock`.
    fn at(clock: SystemTime) -> Press {
        Press {
            clock,
            timed: up(),
            #[cfg(test)]
            later: Duration::ZERO,
        }
    }

    /// When it was on a drive's clock, which says `there` now. That's counted back by how long ago
    /// it was. The clock that can't be set misses the time a virtual computer was paused, and the
    /// other one can be set back. So the longer time counts, which only makes more files count as
    /// new.
    fn on_drive(self, there: SystemTime) -> SystemTime {
        let on_clock = computer_now().duration_since(self.clock);
        let timed = up().saturating_sub(self.timed);
        let ago = timed.max(on_clock.unwrap_or_default());
        let press = there.checked_sub(ago).unwrap_or(SystemTime::UNIX_EPOCH);
        #[cfg(test)]
        let press = press + self.later;
        press
    }
}

/// Everything an export needs, made when Export is pressed.
pub struct Order {
    /// The photos, in the order they're exported.
    pub jobs: Vec<Job>,
    /// The names the jobs were given, so that a number added later passes over them.
    pub names: Names,
    pub export: Export,
    pub metadata: MetadataChoices,
    pub output: OutputFolder,
    /// The output folder as the message names it, from `folder_text`.
    pub folder_text: String,
    pub if_exists: IfExists,
    /// The photos an export must never take a name from, from `protected`.
    pub protected: Protected,
    /// When Export was pressed.
    pub pressed: Press,
    /// Gives a word, or closes, once the turns and crops made so far are in their sidecars, which the
    /// export reads (`Marks::when_written`).
    pub written: mpsc::Receiver<()>,
}

/// The names of the photos in the open folder, outside its export folders, by their folders with links
/// followed. An export never takes one of these names, so it never replaces another photo's file, and
/// never pairs with another photo's RAF (D-45).
#[derive(Debug, Clone, Default)]
pub struct Protected {
    names: HashSet<(PathBuf, String)>,
    /// The folders that they're in.
    folders: HashSet<PathBuf>,
}

impl Protected {
    /// The names of the photos in the view of `root`. `export` is the export folder set in Settings,
    /// which the tree leaves out too (D-31). An output folder chosen for one export doesn't count, so the
    /// photos in it stay protected. None when the scan doesn't have `root`. Make it once the scan has
    /// listed every folder, or photos in the folders still to come aren't protected.
    pub fn new(scanned: &Scanned, root: &Path, export: &ExportFolder) -> Option<Protected> {
        let mut real = HashMap::new();
        let mut names = HashSet::new();
        let view = scanned.view_leaving_out(root, export)?;
        for entry in view.entries() {
            let folder = (real.entry(entry.folder()))
                .or_insert_with(|| real_folder(entry.folder()))
                .clone();
            names.insert((folder, lower(entry.photo().base())));
        }
        let folders = real.into_values().collect();
        Some(Protected { names, folders })
    }

    /// Whether the file name `name`, in the folder `real` with its links followed, is a photo's.
    fn has(&self, real: &Path, name: &OsStr) -> bool {
        let stem = Path::new(name).file_stem().unwrap_or(name);
        self.names.contains(&(real.to_owned(), lower(stem)))
    }
}

fn lower(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

/// How the end message names the output folder `folder`, as Settings writes it.
pub fn folder_text(folder: &str) -> String {
    match OutputFolder::new(folder, None) {
        Ok(OutputFolder::Inside(inside)) if inside.as_os_str().is_empty() => {
            "each photo's own folder".to_owned()
        }
        _ => folder.to_owned(),
    }
}

fn real_folder(folder: &Path) -> PathBuf {
    fs::canonicalize(folder).unwrap_or_else(|_| folder.to_owned())
}

/// The export running.
pub struct ExportRun {
    task: Task<Outcome>,
    progress: Arc<Progress>,
    total: usize,
}

#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    /// The user pressed Stop, or closed the window. The photo being exported is finished.
    stop: AtomicBool,
}

/// What became of the photos.
#[derive(Debug, Default)]
pub struct Outcome {
    exported: usize,
    /// Those whose name a file had, with Skip.
    skipped: usize,
    /// Those saved without a block of metadata Cerno couldn't read (D-137).
    left_out: usize,
    /// Those saved whole, since Cerno doesn't apply a tilted (D-184) or damaged crop.
    uncropped: usize,
    /// The names of those whose border lacks a shot detail that couldn't be read.
    lacking_details: Vec<String>,
    /// Each photo that wasn't exported, and why.
    failed: Vec<(String, io::Error)>,
    /// Every folder that got a file.
    pub folders: BTreeSet<PathBuf>,
    folder_text: String,
    total: usize,
    stopped: bool,
}

impl ExportRun {
    /// Starts exporting the photos in `order`.
    pub fn start(ctx: &egui::Context, order: Order) -> ExportRun {
        ExportRun::start_with(ctx, order, export_photo)
    }

    /// Starts exporting the photos in `order`, for a test. Each photo waits for two words from `gate`,
    /// or for it to close. On a channel with no room, the first word's send returns once the photo has
    /// come to the gate, and the second lets it go on.
    #[cfg(test)]
    pub(crate) fn start_gated(
        ctx: &egui::Context,
        order: Order,
        gate: std::sync::mpsc::Receiver<()>,
    ) -> ExportRun {
        ExportRun::start_with(ctx, order, move |photo, export, metadata, to, if_taken| {
            let _ = gate.recv();
            let _ = gate.recv();
            export_photo(photo, export, metadata, to, if_taken)
        })
    }

    /// Starts exporting the photos in `order`, with `export` saving each one.
    fn start_with(
        ctx: &egui::Context,
        order: Order,
        export: impl Fn(&Photo, &Export, &MetadataChoices, &Path, IfTaken) -> io::Result<Exported>
        + Send
        + 'static,
    ) -> ExportRun {
        let total = order.jobs.len();
        let progress = Arc::new(Progress::default());
        let task = {
            let (progress, wake) = (progress.clone(), ctx.clone());
            Task::start(ctx, "export", move || {
                carry_out(order, &progress, || wake.request_repaint(), export)
            })
        };
        ExportRun {
            task,
            progress,
            total,
        }
    }

    /// How many photos are done, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        (self.progress.done.load(Ordering::Relaxed), self.total)
    }

    /// Finishes the photo being exported, and exports no more.
    pub fn stop(&self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopping(&self) -> bool {
        self.progress.stop.load(Ordering::Relaxed)
    }

    /// How it went, once, when it has ended. An error means that Cerno panicked outside a photo.
    pub fn poll(&mut self) -> Option<thread::Result<Outcome>> {
        self.task.poll()
    }

    /// Waits for it to end, for a test.
    #[cfg(test)]
    pub fn wait(&mut self) -> Option<thread::Result<Outcome>> {
        self.task.wait()
    }
}

impl Drop for ExportRun {
    fn drop(&mut self) {
        // The task then waits for the photo it's at.
        self.stop();
    }
}

/// What happened to one photo.
enum Done {
    Exported(Exported),
    Skipped,
}

/// The output folders the run has used, made and checked once each, and what it saved in them.
#[derive(Default)]
struct Folders {
    /// Each folder that can be written to, with its links followed, or why it can't.
    ready: HashMap<PathBuf, Result<PathBuf, (io::ErrorKind, String)>>,
    /// The name of each file saved, in any letter case, by its folder with links followed. Two output
    /// folders can be one through a link, and the run never replaces a file it saved itself.
    saved: HashSet<(PathBuf, String)>,
    /// With Replace, the files that were in each folder before the run, or why it can't be listed, by the
    /// folder with links followed. Any other file may be a photo that has come since (#490).
    old: HashMap<PathBuf, Result<HashSet<Found>, (io::ErrorKind, String)>>,
}

impl Folders {
    /// Finds the files that Replace may take the place of, in the folders of `jobs`, before anything is
    /// saved there. One that came after `pressed` isn't among them.
    fn find_old(&mut self, jobs: &[Job], pressed: Press, progress: &Progress) {
        let list = |folder: &Path| -> io::Result<HashSet<Found>> {
            let mut old = HashSet::new();
            for file in fs::read_dir(folder)? {
                let file = file?;
                let name = file.file_name();
                let is_jpeg = Path::new(&name)
                    .extension()
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("jpg"));
                if is_jpeg && let Ok(meta) = file.metadata() {
                    old.insert(Found::new(&meta));
                }
            }
            if !old.is_empty() {
                // A network drive stamps files with its server's clock, which may be far off this
                // computer's (#600, #607). So the press is counted back from the drive's time.
                let there = drive_time(folder)?;
                // Asked after the drive's time, so that a slow drive only counts more files as new.
                let press = pressed.on_drive(there);
                old.retain(|file| !file.is_since(press));
            }
            Ok(old)
        };
        let folders: HashSet<&Path> = jobs.iter().map(|job| job.named.folder.as_path()).collect();
        for folder in folders {
            if progress.stop.load(Ordering::Relaxed) {
                return;
            }
            let old = match list(folder) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(HashSet::new()),
                old => old.map_err(|e| (e.kind(), format!("can't list its folder: {e}"))),
            };
            self.old.insert(real_folder(folder), old);
        }
    }

    /// What Replace does with a file at `to`, which is in the folder `real`: takes its place when it was
    /// there before the run, and leaves any other.
    fn if_taken(&self, real: &Path, to: &Path, protected: &Protected) -> io::Result<IfTaken> {
        let Some(found) = Found::at(to)? else {
            return Ok(IfTaken::Keep);
        };
        match self.old.get(real) {
            // The scan has every photo of this folder but the newest, so that's what this one is.
            _ if protected.folders.contains(real) => Ok(IfTaken::Keep),
            Some(Err((kind, why))) => Err(io::Error::new(*kind, why.clone())),
            Some(Ok(old)) if old.contains(&found) => Ok(IfTaken::ReplaceThis(found)),
            _ => Ok(IfTaken::Keep),
        }
    }

    /// The folder `folder` with its links followed, once it's there and can be written to. A folder that
    /// failed once fails again with the same error, so its photos aren't read for nothing.
    fn ready(
        &mut self,
        folder: &Path,
        photo_folder: &Path,
        output: &OutputFolder,
    ) -> io::Result<PathBuf> {
        if !self.ready.contains_key(folder) {
            let made = output
                .make(folder, photo_folder)
                .and_then(|()| check_writable(folder));
            let ready = made
                .map(|()| real_folder(folder))
                .map_err(|e| (e.kind(), e.to_string()));
            self.ready.insert(folder.to_owned(), ready);
        }
        let ready = &self.ready[folder];
        ready
            .clone()
            .map_err(|(kind, why)| io::Error::new(kind, why))
    }

    /// Fails the rest of the photos for `folder`, after `error`, which writing a file there gave.
    fn fail(&mut self, folder: &Path, error: &io::Error) {
        self.ready
            .insert(folder.to_owned(), Err((error.kind(), error.to_string())));
    }
}

#[cfg(test)]
thread_local! {
    /// Sets this computer's clock off from the drive's, for a test.
    static COMPUTER_CLOCK: std::cell::Cell<fn(SystemTime) -> SystemTime> =
        const { std::cell::Cell::new(|now| now) };
    /// How long a test says the computer has slept.
    static SLEPT: std::cell::Cell<Duration> = const { std::cell::Cell::new(Duration::ZERO) };
}

/// The time on this computer's clock.
fn computer_now() -> SystemTime {
    let now = SystemTime::now();
    #[cfg(test)]
    let now = COMPUTER_CLOCK.get()(now);
    now
}

/// The time on the clock that can't be set and goes on while the computer sleeps.
fn up() -> Duration {
    let up = since_boot();
    #[cfg(test)]
    let up = up + SLEPT.get();
    up
}

/// Whether a file can be made in `folder`. A file is made and taken away again, since a folder's
/// permissions don't tell for every disk.
fn check_writable(folder: &Path) -> io::Result<()> {
    // Its own name each time, so a probe that a crash left behind is no matter.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let probe = folder.join(format!(".cerno-{}-{nanos}-check.tmp", std::process::id()));
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)?;
    // The file could be made, which is all that's asked.
    let _ = fs::remove_file(&probe);
    Ok(())
}

/// Whether every photo after `error` in `folder` would get it too: the disk or the quota is full, the
/// disk can't be written to, or the folder has gone, as when its disk is pulled out.
fn fails_the_folder(error: &io::Error, folder: &Path) -> bool {
    use io::ErrorKind::{QuotaExceeded, ReadOnlyFilesystem, StorageFull};
    matches!(
        error.kind(),
        StorageFull | QuotaExceeded | ReadOnlyFilesystem
    ) || !folder.is_dir()
}

fn carry_out(
    mut order: Order,
    progress: &Progress,
    wake: impl Fn(),
    export: impl Fn(&Photo, &Export, &MetadataChoices, &Path, IfTaken) -> io::Result<Exported>,
) -> Outcome {
    let mut outcome = Outcome {
        folder_text: std::mem::take(&mut order.folder_text),
        total: order.jobs.len(),
        ..Outcome::default()
    };
    let jobs = std::mem::take(&mut order.jobs);
    let mut folders = Folders::default();
    if order.if_exists == IfExists::Replace {
        folders.find_old(&jobs, order.pressed, progress);
    }
    // An error means that the window has closed, once they're written.
    let _ = order.written.recv();
    let total = jobs.len();
    let photos = count(total, "photo");
    log::info!("Exporting {photos} to {}", outcome.folder_text);
    for (i, job) in jobs.into_iter().enumerate() {
        if progress.stop.load(Ordering::Relaxed) {
            outcome.stopped = true;
            log::info!("Stopped the export, before {}", count(total - i, "photo"));
            break;
        }
        // A panic keeps this photo from being exported, and the others go on.
        let done = catch_unwind(AssertUnwindSafe(|| {
            export_one(&job, &mut order, &mut folders, &export)
        }))
        .unwrap_or_else(|_| Err(io::Error::other("Cerno ran into a problem of its own")));
        match done {
            Ok(Done::Exported(exported)) => {
                outcome.exported += 1;
                outcome.left_out += usize::from(exported.left_out);
                outcome.uncropped += usize::from(exported.uncropped);
                if exported.lacks_details {
                    let name = job.photo.base().to_string_lossy().into_owned();
                    outcome.lacking_details.push(name);
                }
                outcome.folders.insert(job.named.folder.clone());
            }
            Ok(Done::Skipped) => outcome.skipped += 1,
            Err(error) => {
                if fails_the_folder(&error, &job.named.folder) {
                    folders.fail(&job.named.folder, &error);
                }
                let photo = job.photo.key().unwrap_or(Path::new("")).display();
                log::error!("Can't export {photo}: {error}");
                let name = job.photo.base().to_string_lossy().into_owned();
                outcome.failed.push((name, error));
            }
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
        wake();
    }
    outcome
}

/// Exports one photo under its name, or under another as `order.if_exists` says.
fn export_one(
    job: &Job,
    order: &mut Order,
    folders: &mut Folders,
    export: &impl Fn(&Photo, &Export, &MetadataChoices, &Path, IfTaken) -> io::Result<Exported>,
) -> io::Result<Done> {
    let (folder, stem) = (&job.named.folder, &job.named.stem);
    let mut number = job.named.number;
    let photo_folder = (job.photo.key())
        .and_then(Path::parent)
        .ok_or_else(|| io::Error::other("the photo has no folder"))?;
    let real = folders.ready(folder, photo_folder, &order.output)?;
    let (photo, settings, metadata) = (&job.photo, &order.export, &order.metadata);
    for _ in 0..MOST_NUMBERS {
        let name = file_name(stem, number);
        let to = folder.join(&name);
        let saved = (real.clone(), lower(&name));
        let taken = |e: &io::Error| e.kind() == io::ErrorKind::AlreadyExists;
        if folders.saved.contains(&saved) {
            number = order.names.give(folder, stem, number + 1);
            continue;
        }
        // `export` tells whether a file has the name before it makes any picture.
        let tried = match (order.if_exists, order.protected.has(&real, &name)) {
            (IfExists::Replace, true) => return Err(another_photos_name()),
            (IfExists::Skip, true) => return Ok(Done::Skipped),
            (IfExists::Number, true) => None,
            (IfExists::Replace, false) => {
                let if_taken = folders.if_taken(&real, &to, &order.protected)?;
                Some(export(photo, settings, metadata, &to, if_taken))
            }
            (_, false) => Some(export(photo, settings, metadata, &to, IfTaken::Keep)),
        };
        match (order.if_exists, tried) {
            (_, None) => {}
            (IfExists::Number, Some(Err(e))) if taken(&e) => {}
            (IfExists::Skip, Some(Err(e))) if taken(&e) => return Ok(Done::Skipped),
            (IfExists::Replace, Some(Err(e))) if taken(&e) && !is_own_file_error(&e) => {
                return Err(came_since());
            }
            (_, Some(done)) => {
                if done.is_ok() {
                    folders.saved.insert(saved);
                }
                return done.map(Done::Exported);
            }
        }
        number = order.names.give(folder, stem, number + 1);
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "every name Cerno tried is taken",
    ))
}

fn another_photos_name() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "that's the name of a photo in the folder",
    )
}

fn came_since() -> io::Error {
    io::Error::new(
        io::ErrorKind::AlreadyExists,
        "a new file in the folder has that name",
    )
}

impl Outcome {
    /// What was exported, such as "Exported 12 photos to ./export." None when nothing was and it wasn't
    /// stopped, as the problems then say why.
    pub fn done(&self) -> Option<String> {
        let mut parts = Vec::new();
        match (self.stopped, self.exported) {
            (false, 0) => {}
            (false, n) => parts.push(format!(
                "Exported {} to {}.",
                count(n, "photo"),
                self.folder_text
            )),
            (true, n) => parts.push(format!(
                "Stopped. Exported {n} of {} to {}.",
                count(self.total, "photo"),
                self.folder_text
            )),
        }
        match self.skipped {
            0 => {}
            1 => parts.push("Skipped 1 photo whose file name was taken.".to_owned()),
            n => parts.push(format!("Skipped {n} photos whose file names were taken.")),
        }
        match self.left_out {
            0 => {}
            1 => parts.push("1 was saved without metadata that Cerno couldn't read.".to_owned()),
            n => parts.push(format!(
                "{n} were saved without metadata that Cerno couldn't read."
            )),
        }
        match self.uncropped {
            0 => {}
            1 => parts.push("1 was saved whole, since Cerno can't apply its crop.".to_owned()),
            n => parts.push(format!(
                "{n} were saved whole, since Cerno can't apply their crops."
            )),
        }
        match self.lacking_details.as_slice() {
            [] => {}
            [name] => parts.push(format!(
                "The border of {name} lacks shot details that Cerno couldn't read."
            )),
            [first, ..] => parts.push(format!(
                "The borders of {} lack shot details that Cerno couldn't read. The first is \
                 {first}.",
                count(self.lacking_details.len(), "photo")
            )),
        }
        (!parts.is_empty()).then(|| parts.join(" "))
    }

    /// What went wrong: how many photos weren't exported, and why the first wasn't.
    pub fn problems(&self) -> Vec<String> {
        let Some((name, error)) = self.failed.first() else {
            return Vec::new();
        };
        vec![cant(["export"; 2], self.failed.len(), name, error)]
    }
}

#[cfg(test)]
pub(crate) mod props;

/// A press well after the files written so far, which Replace may then take the place of.
#[cfg(test)]
fn well_after_now() -> Press {
    let later = Duration::from_secs(3);
    Press {
        later,
        ..Press::now()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    use cerno_core::border::{Border, BorderText, WordChoices};
    use cerno_core::names::{NameOf, Pattern, name_all};
    use cerno_core::{Scan, Settings};

    use crate::thumbs::tests::jpeg;

    /// A folder `shoot` with a JPEG for each of `names`, scanned.
    fn shoot(names: &[&str]) -> (tempfile::TempDir, PathBuf, Vec<Photo>, Scan) {
        let tmp = tempfile::tempdir().unwrap();
        let shoot = fs::canonicalize(tmp.path()).unwrap().join("shoot");
        fs::create_dir(&shoot).unwrap();
        for name in names {
            fs::write(shoot.join(format!("{name}.jpg")), jpeg(60, 40)).unwrap();
        }
        let (photos, scan) = scanned(&shoot);
        (tmp, shoot, photos, scan)
    }

    /// The photos of the folder `shoot` as it is now, and the scan that found them.
    fn scanned(shoot: &Path) -> (Vec<Photo>, Scan) {
        let mut scan = Scan::start(shoot.to_owned(), || {});
        while scan.wait() {}
        let view = scan.scanned().view(shoot).unwrap();
        let photos = view.entries().iter().map(|e| e.photo().clone()).collect();
        (photos, scan)
    }

    /// The order that exports `photos` to `folder`, named by `pattern`.
    fn order(scan: &mut Scan, root: &Path, photos: &[Photo], folder: &str, pattern: &str) -> Order {
        let output = OutputFolder::new(folder, None).unwrap();
        let pattern = Pattern::new(pattern, "Share").unwrap();
        let named = photos.iter().map(|photo| {
            let of = NameOf {
                base: photo.base(),
                date: None,
            };
            (output.for_photo(photo.key().unwrap().parent().unwrap()), of)
        });
        let (named, names) = name_all(&pattern, named);
        let jobs = (photos.iter().zip(named))
            .map(|(photo, named)| Job {
                photo: photo.clone(),
                named,
            })
            .collect();
        // As Settings has it by default, whatever this export's folder is.
        let export_folder = ExportFolder::new("./export", None);
        // Scanned again, with what the test wrote since.
        let mut rescan = Scan::start(root.to_owned(), || {});
        while rescan.wait() {}
        *scan = rescan;
        Order {
            jobs,
            names,
            export: Export {
                long: Some(30),
                quality: 90,
                most_bytes: None,
                from_raf: false,
                sharpen: false,
                crop: false,
                border: None,
            },
            metadata: MetadataChoices::default(),
            output,
            folder_text: folder_text(folder),
            if_exists: IfExists::Number,
            protected: Protected::new(scan.scanned(), root, &export_folder).unwrap(),
            pressed: Press::now(),
            written: mpsc::channel().1,
        }
    }

    #[test]
    fn an_export_waits_for_the_crops_to_be_written() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let mut order = order(&mut scan, &shoot, &photos, "./export", "{name}");
        let (tell, written) = mpsc::channel();
        order.written = written;
        let mut run = ExportRun::start(&egui::Context::default(), order);
        #[expect(clippy::disallowed_methods, reason = "nothing may happen meanwhile")]
        thread::sleep(std::time::Duration::from_millis(100));
        assert!(run.poll().is_none());
        assert!(!shoot.join("export").exists());
        tell.send(()).unwrap();
        assert_eq!(run.wait().unwrap().unwrap().exported, 1);
    }

    fn run(order: Order) -> Outcome {
        let mut run = ExportRun::start(&egui::Context::default(), order);
        let outcome = run.wait().unwrap().unwrap();
        assert_eq!(run.progress().0, run.progress().1);
        outcome
    }

    /// The names of the files in `folder`, in order.
    fn files(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn each_photo_is_exported_under_its_name_in_a_folder_that_is_made() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b"]);
        let outcome = run(order(
            &mut scan,
            &shoot,
            &photos,
            "./export",
            "{name}_{preset}",
        ));
        assert_eq!(files(&shoot.join("export")), ["a_share.jpg", "b_share.jpg"]);
        assert_eq!(files(&shoot), ["a.jpg", "b.jpg", "export"]);
        let done = "Exported 2 photos to ./export.";
        assert_eq!(outcome.done().as_deref(), Some(done));
        assert!(outcome.problems().is_empty());
        assert_eq!(outcome.folders, BTreeSet::from([shoot.join("export")]));
    }

    #[test]
    fn a_taken_name_gets_a_number_is_skipped_or_is_replaced() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("a.jpg"), b"old").unwrap();
        // b's export would take a_2, so a's goes on to a_3.
        let mut numbered = order(&mut scan, &shoot, &photos, "./export", "a");
        assert_eq!(
            run(numbered).done().as_deref(),
            Some("Exported 2 photos to ./export.")
        );
        assert_eq!(files(&out), ["a.jpg", "a_2.jpg", "a_3.jpg"]);
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"old");

        numbered = order(&mut scan, &shoot, &photos, "./export", "{name}");
        numbered.if_exists = IfExists::Skip;
        let done = "Exported 1 photo to ./export. Skipped 1 photo whose file name was taken.";
        assert_eq!(run(numbered).done().as_deref(), Some(done));
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"old");
        assert!(out.join("b.jpg").exists());

        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        replace.pressed = well_after_now();
        assert_eq!(
            run(replace).done().as_deref(),
            Some("Exported 2 photos to ./export.")
        );
        assert_ne!(fs::read(out.join("a.jpg")).unwrap(), b"old");
        assert_eq!(files(&out), ["a.jpg", "a_2.jpg", "a_3.jpg", "b.jpg"]);
    }

    #[test]
    fn a_photo_that_arrives_during_an_export_is_never_replaced() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b", "c", "d"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        for old in ["a.jpg", "c.jpg", "d.jpg"] {
            fs::write(out.join(old), b"old").unwrap();
        }
        #[expect(clippy::disallowed_methods, reason = "the press has to be later")]
        thread::sleep(Duration::from_millis(200));
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        // After Export was pressed, and before the run lists the folder.
        fs::write(out.join("d.jpg"), b"new").unwrap();
        let export = |photo: &Photo, how: &Export, what: &MetadataChoices, to: &Path, if_taken| {
            if photo.base() == OsStr::new("a") {
                // One takes a free name, and one that of an old file.
                fs::write(out.join("b.jpg"), b"new").unwrap();
                fs::write(shoot.join("moving"), b"new").unwrap();
                fs::rename(shoot.join("moving"), out.join("c.jpg")).unwrap();
            }
            export_photo(photo, how, what, to, if_taken)
        };
        let outcome = carry_out(replace, &Progress::default(), || (), export);
        for name in ["b.jpg", "c.jpg", "d.jpg"] {
            assert_eq!(fs::read(out.join(name)).unwrap(), b"new", "{name}");
        }
        assert_ne!(fs::read(out.join("a.jpg")).unwrap(), b"old");
        assert_eq!(outcome.exported, 1);
        let why = "Can't export 3 photos. The first is b: a new file in the folder has that name";
        assert_eq!(outcome.problems(), [why]);
    }

    #[test]
    #[cfg(unix)]
    fn a_file_saved_right_after_the_press_is_never_replaced() {
        use std::os::unix::fs::MetadataExt;
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        fs::write(out.join("a.jpg"), b"new").unwrap();
        // Linux stamps a file from a clock that's behind the one the press is read from, so the
        // file's time can be a few milliseconds before the press.
        let meta = fs::metadata(out.join("a.jpg")).unwrap();
        let stamp = Duration::new(meta.ctime() as u64, meta.ctime_nsec() as u32);
        replace.pressed = Press::at(SystemTime::UNIX_EPOCH + stamp + Duration::from_millis(4));
        let why = "Can't export a: a new file in the folder has that name";
        assert_eq!(run(replace).problems(), [why]);
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"new");
    }

    #[test]
    fn a_file_saved_after_the_press_is_kept_on_a_drive_whose_clock_is_behind() {
        COMPUTER_CLOCK.set(|now| now + Duration::from_secs(3600));
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("a.jpg"), b"old").unwrap();
        #[expect(clippy::disallowed_methods, reason = "the press has to be later")]
        thread::sleep(Duration::from_millis(200));
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        // This computer's clock is an hour ahead of the drive's, so the press is too.
        replace.pressed = Press::now();
        fs::write(out.join("b.jpg"), b"new").unwrap();
        let outcome = carry_out(replace, &Progress::default(), || (), export_photo);
        assert_eq!(fs::read(out.join("b.jpg")).unwrap(), b"new");
        assert_ne!(fs::read(out.join("a.jpg")).unwrap(), b"old");
        let why = "Can't export b: a new file in the folder has that name";
        assert_eq!(outcome.problems(), [why]);
    }

    #[test]
    fn a_file_saved_after_the_press_is_kept_when_the_computers_clock_is_set_back() {
        // Set back an hour between the press and the look at the drive's clock.
        COMPUTER_CLOCK.set(|now| now - Duration::from_secs(3600));
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        replace.pressed = Press::at(SystemTime::now());
        fs::write(out.join("a.jpg"), b"new").unwrap();
        // The look comes long enough after that the file's time alone doesn't make it new.
        #[expect(clippy::disallowed_methods, reason = "the look has to be later")]
        thread::sleep(Duration::from_millis(200));
        let outcome = carry_out(replace, &Progress::default(), || (), export_photo);
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"new");
        assert_eq!(outcome.exported, 0);
    }

    #[test]
    fn an_old_file_is_replaced_on_a_drive_whose_clock_is_ahead() {
        COMPUTER_CLOCK.set(|now| now - Duration::from_secs(3600));
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("a.jpg"), b"old").unwrap();
        #[expect(clippy::disallowed_methods, reason = "the press has to be later")]
        thread::sleep(Duration::from_millis(200));
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        // This computer's clock is an hour behind the drive's, so the press is too.
        replace.pressed = Press::now();
        fs::write(out.join("b.jpg"), b"new").unwrap();
        let outcome = carry_out(replace, &Progress::default(), || (), export_photo);
        assert_eq!(fs::read(out.join("b.jpg")).unwrap(), b"new");
        assert_ne!(fs::read(out.join("a.jpg")).unwrap(), b"old");
        let why = "Can't export b: a new file in the folder has that name";
        assert_eq!(outcome.problems(), [why]);
    }

    #[test]
    fn a_file_saved_while_a_virtual_computer_was_paused_is_kept() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        fs::write(out.join("a.jpg"), b"new").unwrap();
        #[expect(clippy::disallowed_methods, reason = "the look has to be later")]
        thread::sleep(Duration::from_millis(200));
        // A paused virtual computer counts no time, and its clock is set right afterwards. So the
        // press was an hour ago by that clock, and just now by the one that can't be set.
        replace.pressed = Press::at(SystemTime::now() - Duration::from_secs(3600));
        let outcome = carry_out(replace, &Progress::default(), || (), export_photo);
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"new");
        assert_eq!(outcome.exported, 0);
    }

    #[test]
    fn the_press_is_counted_back_over_a_sleep_with_the_clock_set_back() {
        let pressed = SystemTime::now();
        let press = Press::at(pressed);
        // An hour's sleep, after which the computer's clock is set back half an hour.
        SLEPT.set(Duration::from_secs(3600));
        COMPUTER_CLOCK.set(|now| now - Duration::from_secs(1800));
        let there = pressed + Duration::from_secs(3600);
        assert!(press.on_drive(there) <= pressed + Duration::from_secs(1));
    }

    #[test]
    fn a_photo_that_isnt_in_the_view_yet_is_never_replaced() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let mut replace = order(&mut scan, &shoot, &photos, "./", "{name}_x");
        replace.if_exists = IfExists::Replace;
        fs::write(shoot.join("a_x.jpg"), b"new").unwrap();
        replace.pressed = well_after_now();
        assert_eq!(run(replace).problems().len(), 1);
        assert_eq!(fs::read(shoot.join("a_x.jpg")).unwrap(), b"new");
    }

    #[test]
    #[cfg(unix)]
    fn replace_in_a_folder_that_cant_be_listed_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        fs::write(out.join("a.jpg"), b"old").unwrap();
        let allow = |mode| fs::set_permissions(&out, fs::Permissions::from_mode(mode)).unwrap();
        allow(0o300);
        if fs::read_dir(&out).is_ok() {
            return; // Root can list it.
        }
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        let problems = run(replace).problems();
        allow(0o700);
        assert!(
            problems[0].contains("can't list its folder"),
            "{problems:?}"
        );
        assert_eq!(fs::read(out.join("a.jpg")).unwrap(), b"old");
    }

    #[test]
    #[cfg(unix)]
    fn exporting_to_the_photos_own_folder_never_touches_a_photos_files() {
        let (tmp, shoot, photos, mut scan) = shoot(&["a", "b"]);
        let before: Vec<Vec<u8>> = ["a.jpg", "b.jpg"]
            .map(|n| fs::read(shoot.join(n)).unwrap())
            .into();
        let link = tmp.path().join("link");
        std::os::unix::fs::symlink(&shoot, &link).unwrap();
        for folder in ["./", link.to_str().unwrap()] {
            let mut replace = order(&mut scan, &shoot, &photos, folder, "{name}");
            replace.if_exists = IfExists::Replace;
            let outcome = run(replace);
            assert_eq!(outcome.done(), None);
            let why =
                "Can't export 2 photos. The first is a: that's the name of a photo in the folder";
            assert_eq!(outcome.problems(), [why]);
            // Not even the other photo's name, which its own export can't protect.
            let mut taking = order(&mut scan, &shoot, &photos, folder, "{name}");
            taking.if_exists = IfExists::Replace;
            taking.jobs[1].named.stem = "a".into();
            let outcome = run(taking);
            assert_eq!(outcome.problems().len(), 1);
        }
        let after: Vec<Vec<u8>> = ["a.jpg", "b.jpg"]
            .map(|n| fs::read(shoot.join(n)).unwrap())
            .into();
        assert_eq!(after, before);
        assert_eq!(files(&shoot), ["a.jpg", "b.jpg"]);
        // Adding a number passes over the photos' names.
        let numbered = order(&mut scan, &shoot, &photos, "./", "{name}");
        assert_eq!(
            run(numbered).done().as_deref(),
            Some("Exported 2 photos to each photo's own folder.")
        );
        assert_eq!(files(&shoot), ["a.jpg", "a_2.jpg", "b.jpg", "b_2.jpg"]);
    }

    #[test]
    #[cfg(unix)]
    fn a_link_to_the_photo_itself_under_the_exports_name_gives_that_reason() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let out = shoot.join("export");
        fs::create_dir(&out).unwrap();
        std::os::unix::fs::symlink(shoot.join("a.jpg"), out.join("a.jpg")).unwrap();
        let before = fs::read(shoot.join("a.jpg")).unwrap();
        let why = "Can't export a: that's the name of one of the photo's own files";
        // The link is there when Export is pressed, or it comes after.
        for came_after in [false, true] {
            let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
            replace.if_exists = IfExists::Replace;
            replace.pressed = if came_after {
                Press::at(SystemTime::UNIX_EPOCH)
            } else {
                well_after_now()
            };
            assert_eq!(run(replace).problems(), [why], "{came_after}");
        }
        assert_eq!(fs::read(shoot.join("a.jpg")).unwrap(), before);
        assert!(out.join("a.jpg").symlink_metadata().unwrap().is_symlink());
    }

    #[test]
    fn an_export_names_a_photo_whose_border_lacks_details_that_cant_be_read() {
        let (_tmp, shoot, _, mut scan) = shoot(&["a", "b", "c"]);
        let preview = cerno_test_files::solid_jpeg(60, 40, [9, 9, 9]);
        for name in ["a", "b"] {
            let raf = cerno_test_files::raf(&preview, None);
            fs::write(shoot.join(format!("{name}.raf")), raf).unwrap();
        }
        let (photos, _) = scanned(&shoot);
        let shows = |camera, file_name| {
            let mut border = Border::default();
            border.text = BorderText {
                camera,
                file_name,
                ..BorderText::default()
            };
            border
        };
        // a's border shows a shot detail, b's only its name, and c's details can be read.
        for (photo, border) in
            photos
                .iter()
                .zip([shows(true, true), shows(false, true), shows(true, true)])
        {
            cerno_core::write_border(photo, Some(border)).unwrap();
        }
        let export_border = |photos: &[Photo], folder: &str, scan: &mut Scan| {
            let mut order = order(scan, &shoot, photos, folder, "{name}");
            order.export.from_raf = true;
            order.export.border = Some(WordChoices::from_settings(&Settings::default()));
            order
        };
        let one = export_border(&photos, "./one", &mut scan);
        let two = export_border(&photos, "./two", &mut scan);
        // Their JPEGs go after the scan, and the RAFs give no details of their own.
        fs::remove_file(shoot.join("a.jpg")).unwrap();
        fs::remove_file(shoot.join("b.jpg")).unwrap();
        let done = "Exported 3 photos to ./one. The border of a lacks shot details that Cerno \
                    couldn't read.";
        assert_eq!(run(one).done().as_deref(), Some(done));
        cerno_core::write_border(&photos[1], Some(shows(true, true))).unwrap();
        let done = "Exported 3 photos to ./two. The borders of 2 photos lack shot details that \
                    Cerno couldn't read. The first is a.";
        assert_eq!(run(two).done().as_deref(), Some(done));
    }

    #[test]
    fn a_photos_name_is_left_free_while_no_file_has_it() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["b"]);
        fs::write(shoot.join("a.raf"), b"raf").unwrap();
        // b's export asks for a's name. A JPEG under it would pair with the RAF.
        let mut skip = order(&mut scan, &shoot, &photos, "./", "a");
        skip.if_exists = IfExists::Skip;
        let done = "Skipped 1 photo whose file name was taken.";
        assert_eq!(run(skip).done().as_deref(), Some(done));
        assert_eq!(files(&shoot), ["a.raf", "b.jpg"]);
        let numbered = order(&mut scan, &shoot, &photos, "./", "a");
        run(numbered);
        assert_eq!(files(&shoot), ["a.raf", "a_2.jpg", "b.jpg"]);
    }

    #[test]
    fn a_photo_that_fails_or_panics_doesnt_stop_the_others() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b", "c"]);
        let order = order(&mut scan, &shoot, &photos, "./export", "{name}");
        let export =
            |photo: &Photo, _: &Export, _: &MetadataChoices, to: &Path, _: IfTaken| match photo
                .base()
                .to_str()
            {
                Some("a") => Err(io::Error::new(io::ErrorKind::InvalidData, "it won't read")),
                Some("b") => panic!("on purpose"),
                _ => {
                    fs::write(to, b"jpeg").unwrap();
                    Ok(exported(true))
                }
            };
        let outcome = carry_out(order, &Progress::default(), || (), export);
        let done = "Exported 1 photo to ./export. 1 was saved without metadata that Cerno \
                    couldn't read. 1 was saved whole, since Cerno can't apply its crop.";
        assert_eq!(outcome.done().as_deref(), Some(done));
        let why = "Can't export 2 photos. The first is a: it won't read";
        assert_eq!(outcome.problems(), [why]);
    }

    /// What an export says of a photo, with metadata left out and a crop that isn't applied, or with
    /// neither.
    fn exported(left_out: bool) -> Exported {
        Exported {
            width: 30,
            height: 20,
            bytes: 4,
            quality: 90,
            source: cerno_core::export::Source::Jpeg,
            left_out,
            uncropped: left_out,
            lacks_details: false,
        }
    }

    #[test]
    fn a_folder_that_cant_be_made_or_fills_up_fails_its_photos_without_reading_them() {
        let (tmp, shoot, photos, mut scan) = shoot(&["a", "b", "c"]);
        let gone = tmp.path().join("gone").join("out");
        let mut order_to = |folder: &Path| {
            order(
                &mut scan,
                &shoot,
                &photos,
                folder.to_str().unwrap(),
                "{name}",
            )
        };
        let tried = Cell::new(0);
        let export = |_: &Photo, _: &Export, _: &MetadataChoices, _: &Path, _: IfTaken| {
            tried.set(tried.get() + 1);
            Err(io::Error::new(
                io::ErrorKind::StorageFull,
                "the disk is full",
            ))
        };
        let outcome = carry_out(order_to(&gone), &Progress::default(), || (), export);
        assert_eq!(tried.get(), 0);
        assert_eq!(outcome.failed.len(), 3);
        assert!(
            outcome.problems()[0].contains("isn't there"),
            "{:?}",
            outcome.problems()
        );
        // Only the first photo is tried on a full disk.
        let full = tmp.path().join("full");
        let outcome = carry_out(order_to(&full), &Progress::default(), || (), export);
        assert_eq!(tried.get(), 1);
        let why = "Can't export 3 photos. The first is a: the disk is full";
        assert_eq!(outcome.problems(), [why]);
    }

    #[test]
    #[cfg(unix)]
    fn a_folder_that_cant_be_written_to_is_said() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, shoot, photos, mut scan) = shoot(&["a"]);
        let locked = tmp.path().join("locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
        if fs::write(locked.join("x"), b"").is_ok() {
            // Running as root, which every folder lets in.
            return;
        }
        let outcome = run(order(
            &mut scan,
            &shoot,
            &photos,
            locked.to_str().unwrap(),
            "{name}",
        ));
        assert_eq!(outcome.failed[0].1.kind(), io::ErrorKind::PermissionDenied);
        assert!(files(&locked).is_empty());
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn a_folder_that_goes_partway_fails_the_rest_of_its_photos_without_reading_them() {
        let (tmp, shoot, photos, mut scan) = shoot(&["a", "b", "c"]);
        let out = tmp.path().join("card");
        let order = order(&mut scan, &shoot, &photos, out.to_str().unwrap(), "{name}");
        let tried = Cell::new(0);
        let export = |_: &Photo, _: &Export, _: &MetadataChoices, _: &Path, _: IfTaken| {
            tried.set(tried.get() + 1);
            fs::remove_dir_all(&out).unwrap();
            Err(io::Error::new(
                io::ErrorKind::NotFound,
                "the card was pulled out",
            ))
        };
        let outcome = carry_out(order, &Progress::default(), || (), export);
        assert_eq!(tried.get(), 1);
        let why = "Can't export 3 photos. The first is a: the card was pulled out";
        assert_eq!(outcome.problems(), [why]);
    }

    #[test]
    #[cfg(unix)]
    fn two_output_folders_that_are_one_never_replace_a_file_the_export_saved() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let out = root.join("out");
        fs::create_dir(&out).unwrap();
        for day in ["day1", "day2"] {
            let folder = root.join("shoot").join(day);
            fs::create_dir_all(&folder).unwrap();
            fs::write(folder.join("a.jpg"), jpeg(60, 40)).unwrap();
            std::os::unix::fs::symlink(&out, folder.join("export")).unwrap();
        }
        let shoot = root.join("shoot");
        let mut scan = Scan::start(shoot.clone(), || {});
        while scan.wait() {}
        let view = scan.scanned().view(&shoot).unwrap();
        let photos: Vec<Photo> = view.entries().iter().map(|e| e.photo().clone()).collect();
        let mut replace = order(&mut scan, &shoot, &photos, "./export", "{name}");
        replace.if_exists = IfExists::Replace;
        assert_eq!(
            run(replace).done().as_deref(),
            Some("Exported 2 photos to ./export.")
        );
        assert_eq!(files(&out), ["a.jpg", "a_2.jpg"]);
    }

    #[test]
    fn stop_finishes_the_photo_its_at_and_keeps_the_files() {
        let (_tmp, shoot, photos, mut scan) = shoot(&["a", "b", "c"]);
        let order = order(&mut scan, &shoot, &photos, "./export", "{name}");
        let progress = Progress::default();
        let export = |photo: &Photo, _: &Export, _: &MetadataChoices, to: &Path, _: IfTaken| {
            fs::write(to, b"jpeg").unwrap();
            progress
                .stop
                .store(photo.base() == OsStr::new("b"), Ordering::Relaxed);
            Ok(exported(false))
        };
        let outcome = carry_out(order, &progress, || (), export);
        assert_eq!(files(&shoot.join("export")), ["a.jpg", "b.jpg"]);
        let done = "Stopped. Exported 2 of 3 photos to ./export.";
        assert_eq!(outcome.done().as_deref(), Some(done));
    }
}
