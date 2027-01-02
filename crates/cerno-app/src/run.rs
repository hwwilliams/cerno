//! Carries out the plan on a thread of its own, one photo after another, and says how it went.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::thread;

use cerno_core::{Mark, Photo, Trash, linked_folders, move_photo, target_folder, trash_photo};
use eframe::egui;

use crate::away::{SILENT, until_stopped};
use crate::marks::wait_unless_stopped;
use crate::plan::{Action, Place, Plan};
use crate::task::Task;

/// A photo to move or trash.
#[derive(Clone)]
struct Job {
    key: PathBuf,
    photo: Photo,
    mark: Mark,
    /// The folder its files are in, and the one its mark moves them to.
    folders: Vec<PathBuf>,
    /// Where its group goes, and what the message calls that. None for the trash.
    to: Option<(Place, String)>,
}

/// Where the photos go, apart from what their marks say.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub trash: Option<Trash>,
    /// The user's home folder, for a target that starts with `~/`. The app gives `list::home()`, which
    /// is also what the plan shows. A test gives another, so that no photo goes to the real one.
    pub home: Option<PathBuf>,
}

/// The plan being carried out.
pub struct Run {
    task: Task<Outcome>,
    progress: Arc<Progress>,
    total: usize,
}

#[derive(Default)]
struct Progress {
    done: AtomicUsize,
    /// The user pressed Stop, or closed the window. The photo being moved is finished, unless a linked
    /// drive says nothing, and the others keep their marks.
    stop: AtomicBool,
}

/// What became of the photos.
#[derive(Debug, Default)]
pub struct Outcome {
    /// The photos that were moved or trashed, by their rows' keys.
    pub gone: HashSet<PathBuf>,
    /// Every folder that may have lost or got a file.
    pub folders: BTreeSet<PathBuf>,
    trashed: usize,
    /// The RAFs and JPEGs in the trash, without the sidecars.
    trashed_files: usize,
    /// How many photos went to each target or folder, in the order of the plan's groups.
    moved: BTreeMap<Place, (String, usize)>,
    /// Each photo that stayed, and why.
    failed: Vec<(String, io::Error)>,
    /// What was left behind in the old folders of photos that were moved.
    left: Vec<String>,
    /// It was stopped before it came to every photo.
    stopped: bool,
}

impl Run {
    /// Starts on the photos in the plan, once `written` says that the marks made before are written.
    pub fn start(
        ctx: &egui::Context,
        plan: &Plan,
        places: Places,
        written: mpsc::Receiver<()>,
    ) -> Run {
        let wait = move |stop: &AtomicBool| wait_unless_stopped(&written, stop);
        Run::start_after(ctx, plan, places, wait)
    }

    /// Starts on the photos as `start` does, once `wait` returns. It gets the flag that says to stop.
    pub fn start_after(
        ctx: &egui::Context,
        plan: &Plan,
        places: Places,
        wait: impl FnOnce(&AtomicBool) + Send + 'static,
    ) -> Run {
        let jobs = jobs(plan, places.home.as_deref());
        let total = jobs.len();
        let progress = Arc::new(Progress::default());
        let task = {
            let (progress, ctx) = (progress.clone(), ctx.clone());
            Task::start(&ctx.clone(), "apply", move || {
                wait(&progress.stop);
                carry_out(
                    jobs,
                    &progress,
                    || ctx.request_repaint(),
                    |job| act_unless_stopped(job, &places, &progress.stop),
                )
            })
        };
        Run {
            task,
            progress,
            total,
        }
    }

    /// How many photos are done, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        (self.progress.done.load(Ordering::Relaxed), self.total)
    }

    /// Finishes the photo being moved, and leaves the others with their marks.
    pub fn stop(&self) {
        self.progress.stop.store(true, Ordering::Relaxed);
    }

    pub fn is_stopping(&self) -> bool {
        self.progress.stop.load(Ordering::Relaxed)
    }

    /// Tells whether it's stopping, for a test that no longer has it.
    #[cfg(test)]
    pub fn stopping(&self) -> impl Fn() -> bool + Send + 'static {
        let progress = self.progress.clone();
        move || progress.stop.load(Ordering::Relaxed)
    }

    /// How it went, once, when it has ended.
    pub fn poll(&mut self) -> Option<thread::Result<Outcome>> {
        self.task.poll()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        // The task then waits for the photo it's at.
        self.stop();
    }
}

fn jobs(plan: &Plan, home: Option<&Path>) -> Vec<Job> {
    let mut jobs = Vec::new();
    for group in plan.groups() {
        let to = match &group.action {
            Action::Trash => None,
            Action::Move { folder, target } => {
                let name = target.as_ref().map_or(folder, |(_, name)| name);
                Some((group.place.clone(), name.clone()))
            }
        };
        for photo in group.photos.iter().filter(|photo| plan.has(photo)) {
            // One that's being read again. Apply is off then, so this is only a second guard.
            let Some(mark) = &photo.mark else {
                continue;
            };
            let from = photo.row.key.parent();
            // One that can't be worked out gets no file either.
            let folder = match (mark, from) {
                (Mark::Move(to), Some(from)) => target_folder(to, from, home).ok(),
                _ => None,
            };
            jobs.push(Job {
                key: photo.row.key.clone(),
                folders: from.map(PathBuf::from).into_iter().chain(folder).collect(),
                photo: photo.row.photo.clone(),
                mark: mark.clone(),
                to: to.clone(),
            });
        }
    }
    jobs
}

/// Moves or trashes one photo as `act` does. Once `stop` is set, it no longer waits for a linked drive
/// that says nothing.
fn act_unless_stopped(job: &Job, places: &Places, stop: &AtomicBool) -> io::Result<Option<String>> {
    let folders = linked_folders(&job.photo);
    let (job, places) = (job.clone(), places.clone());
    until_stopped(folders, SILENT, stop, move || act(&job, &places))
}

/// Moves or trashes one photo. Gives what was left behind in its old folder.
fn act(job: &Job, places: &Places) -> io::Result<Option<String>> {
    match &job.mark {
        Mark::Delete => {
            let trash = (places.trash.as_ref())
                .ok_or_else(|| io::Error::other("Cerno has no trash to use"))?;
            trash_photo(&job.photo, trash).map(|()| None)
        }
        Mark::Move(to) => move_photo(&job.photo, to, places.home.as_deref()),
    }
}

fn carry_out(
    jobs: Vec<Job>,
    progress: &Progress,
    wake: impl Fn(),
    act: impl Fn(&Job) -> io::Result<Option<String>>,
) -> Outcome {
    let mut outcome = Outcome::default();
    let total = jobs.len();
    log::info!("Applying the marks of {}", count(total, "photo"));
    for (i, job) in jobs.into_iter().enumerate() {
        if progress.stop.load(Ordering::Relaxed) {
            outcome.stopped = true;
            let left = count(total - i, "photo");
            log::info!("Stopped applying the marks. {left} kept their marks");
            break;
        }
        // Also when it fails, since its files may not all be back.
        outcome.folders.extend(job.folders.iter().cloned());
        // A panic keeps this photo from being applied, and the others go on.
        let went = catch_unwind(AssertUnwindSafe(|| act(&job)))
            .unwrap_or_else(|_| Err(io::Error::other("Cerno ran into a problem of its own")));
        log_went(&job, &went);
        match went {
            Ok(left) => {
                outcome.left.extend(left);
                match job.to {
                    Some((to, name)) => outcome.moved.entry(to).or_insert((name, 0)).1 += 1,
                    None => {
                        outcome.trashed += 1;
                        outcome.trashed_files += job.photo.images().count();
                    }
                }
                outcome.gone.insert(job.key);
            }
            Err(error) => {
                let name = job.photo.base().to_string_lossy().into_owned();
                outcome.failed.push((name, error));
            }
        }
        progress.done.fetch_add(1, Ordering::Relaxed);
        wake();
    }
    outcome
}

/// Logs what became of the photo of `job` (D-150).
fn log_went(job: &Job, went: &io::Result<Option<String>>) {
    let photo = job.key.display();
    // The folder it went to, or the mark's when that couldn't be worked out.
    let to = match &job.mark {
        Mark::Delete => None,
        Mark::Move(folder) => Some(
            job.folders
                .get(1)
                .map_or(folder.clone(), |to| to.display().to_string()),
        ),
    };
    // A photo that stays is something the user asked for that failed (D-149).
    match (to, went) {
        (Some(to), Ok(_)) => log::info!("Moved {photo} to {to}"),
        (None, Ok(_)) => log::info!("Put {photo} in the trash"),
        (Some(to), Err(e)) => log::error!("Can't move {photo} to {to}: {e}"),
        (None, Err(e)) => log::error!("Can't put {photo} in the trash: {e}"),
    }
    if let Ok(Some(left)) = went {
        log::warn!("{photo} left files in its old folder: {left}");
    }
}

/// "1 file", "2 files".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Names a photo after the first in `failed` that was given up on, since its drive may still change its
/// files. `action` is how it's said of one photo, as `cant` says it.
pub fn given_up(action: &str, failed: &[(String, io::Error)]) -> Option<String> {
    let mut later = failed.iter().skip(1);
    let (name, error) = later.find(|(_, error)| error.kind() == io::ErrorKind::TimedOut)?;
    Some(cant([action; 2], 1, name, error))
}

/// Says what can't be done to `n` photos, and why it can't to the first, `name`. `one` is how that's
/// said of one photo, such as "apply the mark of", and `many` how it's said of more.
pub fn cant([one, many]: [&str; 2], n: usize, name: &str, error: &io::Error) -> String {
    match n {
        1 => format!("Can't {one} {name}: {error}"),
        n => format!("Can't {many} {n} photos. The first is {name}: {error}"),
    }
}

impl Outcome {
    /// What was done, such as "Done: 3 to the trash (5 files), 2 to Picks. 1 still marked." None when
    /// nothing was, unless that's because it was stopped.
    pub fn done(&self, still_marked: usize) -> Option<String> {
        let trashed = (self.trashed > 0).then(|| {
            let files = count(self.trashed_files, "file");
            format!("{} to the trash ({files})", self.trashed)
        });
        let moved = self.moved.values().map(|(to, n)| format!("{n} to {to}"));
        let parts: Vec<String> = trashed.into_iter().chain(moved).collect();
        if parts.is_empty() {
            return (self.stopped).then(|| "Stopped. No marks were applied.".to_owned());
        }
        let mut text = format!("Done: {}.", parts.join(", "));
        if still_marked > 0 {
            text.push_str(&format!(" {still_marked} still marked."));
        }
        Some(text)
    }

    /// What went wrong, one message for each kind of trouble.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        if let Some((name, error)) = self.failed.first() {
            let action = ["apply the mark of", "apply the marks of"];
            problems.push(cant(action, self.failed.len(), name, error));
        }
        problems.extend(given_up("apply the mark of", &self.failed));
        if let Some(first) = self.left.first() {
            problems.push(match self.left.len() {
                1 => format!("Left in the old folder: {first}"),
                n => format!("{n} photos left files in their old folders. The first: {first}"),
            });
        }
        problems
    }
}

#[cfg(test)]
mod props;

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use std::time::Duration;

    use crate::list::{self, Row};
    use crate::marks::Marks;
    use crate::marks::tests::{move_to, rows};
    use crate::plan::Source;

    /// Photos with these marks, in a folder of their own, and the plan for them.
    fn planned(marks: &[Option<Mark>]) -> (tempfile::TempDir, Marks, Plan) {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("shoot");
        std::fs::create_dir(&folder).unwrap();
        let rows = rows(&folder, &["a", "b", "c", "d"][..marks.len()]);
        let mut held = Marks::new(&egui::Context::default());
        for (row, mark) in rows.iter().zip(marks) {
            held.set(row, mark.clone());
        }
        let mut plan = Plan::default();
        update(&mut plan, &rows, &held);
        (tmp, held, plan)
    }

    /// Makes the plan again for these photos.
    fn update(plan: &mut Plan, rows: &[Row], marks: &Marks) {
        plan.update(&Source {
            shown: rows,
            in_view: rows,
            all: rows,
            marks,
            targets: &[],
            with_others: false,
        });
    }

    fn places(tmp: &Path) -> Places {
        Places {
            trash: Some(Trash::in_folder(tmp.join("Trash"))),
            home: None,
        }
    }

    /// Every file under `folder`, by its path from there.
    fn files(folder: &Path) -> BTreeSet<PathBuf> {
        let mut files = BTreeSet::new();
        for entry in std::fs::read_dir(folder).into_iter().flatten() {
            let path = entry.unwrap().path();
            let name = PathBuf::from(path.file_name().unwrap());
            if path.is_dir() {
                files.extend(self::files(&path).iter().map(|inside| name.join(inside)));
            } else {
                files.insert(name);
            }
        }
        files
    }

    /// A write can wait for a linked drive that never answers.
    #[test]
    fn closing_doesnt_wait_for_a_write_that_never_ends_and_moves_nothing() {
        let (tmp, marks, plan) = planned(&[Some(Mark::Delete)]);
        marks
            .when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        let before = files(tmp.path());
        let (_tell, written) = mpsc::channel();
        let run = Run::start(
            &egui::Context::default(),
            &plan,
            places(tmp.path()),
            written,
        );
        crate::waits::until_dropped(run, "it waits for the write");
        assert_eq!(files(tmp.path()), before);
    }

    #[test]
    fn stop_gives_up_on_a_photo_whose_linked_drive_doesnt_answer() {
        gives_up_on_a_linked_sidecar(false);
    }

    /// As a share that is mounted in a folder of another drive, which still answers.
    #[test]
    fn stop_gives_up_on_a_drive_that_sits_inside_another() {
        gives_up_on_a_linked_sidecar(true);
    }

    fn gives_up_on_a_linked_sidecar(inside: bool) {
        let (drive, tmp, rows) = crate::marks::tests::linked();
        let mut held = Marks::new(&egui::Context::default());
        for row in &rows {
            held.set(row, Some(Mark::Delete));
        }
        held.when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        let mut plan = Plan::default();
        update(&mut plan, &rows, &held);
        let inner = inside.then(|| {
            let (away, link) = (tmp.path().join("away"), tmp.path().join("here/a.xmp"));
            std::fs::create_dir(away.join("share")).unwrap();
            std::fs::rename(away.join("a.xmp"), away.join("share/a.xmp")).unwrap();
            std::fs::remove_file(&link).unwrap();
            std::os::unix::fs::symlink(away.join("share/a.xmp"), &link).unwrap();
            cerno_core::test_drives::Drive::at(&away.join("share"))
        });
        let drive = inner.as_ref().unwrap_or(&drive);
        let before = files(tmp.path());
        drive.stop();
        let ctx = egui::Context::default();
        let mut run = Run::start(&ctx, &plan, places(tmp.path()), mpsc::channel().1);
        crate::waits::until_true("the drive is asked", || drive.waiting() > 0);
        run.stop();
        let mut outcome = None;
        crate::waits::until_true("the run ends", || {
            outcome = run.poll();
            outcome.is_some()
        });
        let outcome = outcome.unwrap().unwrap();
        let left = "Can't apply the mark of a: its drive doesn't answer, so Cerno left it alone";
        assert_eq!(outcome.problems(), [left]);
        assert_eq!(
            outcome.done(2).as_deref(),
            Some("Stopped. No marks were applied.")
        );
        // The drive answers later, and what was given up on stays given up.
        drive.start();
        #[expect(clippy::disallowed_methods, reason = "nothing may happen meanwhile")]
        thread::sleep(Duration::from_millis(100));
        assert_eq!(files(tmp.path()), before);
    }

    #[test]
    fn each_photo_goes_where_its_mark_says_and_one_left_out_stays() {
        let delete = Some(Mark::Delete);
        let (tmp, marks, mut plan) = planned(&[delete.clone(), move_to("./picks"), None, delete]);
        let shoot = tmp.path().join("shoot");
        plan.toggle(&shoot.join("d.jpg"));
        let mut run = Run::start(
            &egui::Context::default(),
            &plan,
            places(tmp.path()),
            marks.when_written(),
        );
        assert_eq!(run.progress().1, 2);
        let outcome = run.task.wait().unwrap().unwrap();
        assert_eq!(run.progress(), (2, 2));
        let there = ["c.jpg", "d.jpg", "d.xmp", "picks/b.jpg"].map(PathBuf::from);
        assert_eq!(files(&shoot), BTreeSet::from(there));
        let trashed = ["a.jpg", "a.xmp"].map(PathBuf::from);
        assert_eq!(
            files(&tmp.path().join("Trash/files")),
            BTreeSet::from(trashed)
        );
        assert_eq!(
            outcome.gone,
            HashSet::from(["a.jpg", "b.jpg"].map(|name| shoot.join(name)))
        );
        assert_eq!(
            outcome.folders,
            BTreeSet::from([shoot.clone(), shoot.join("picks")])
        );
        let done = "Done: 1 to the trash (1 file), 1 to ./picks. 1 still marked.";
        assert_eq!(outcome.done(1).as_deref(), Some(done));
        assert!(outcome.problems().is_empty());
    }

    #[test]
    fn a_photo_given_up_on_after_another_failed_is_named_too() {
        let mut outcome = Outcome::default();
        let locked = io::Error::other("it's locked");
        let silent = io::Error::new(io::ErrorKind::TimedOut, "its drive doesn't answer");
        outcome.failed = vec![("a".into(), locked), ("b".into(), silent)];
        let first = "Can't apply the marks of 2 photos. The first is a: it's locked";
        let second = "Can't apply the mark of b: its drive doesn't answer";
        assert_eq!(outcome.problems(), [first, second]);
    }

    #[test]
    fn a_photo_whose_mark_is_being_read_again_isnt_applied() {
        let delete = Some(Mark::Delete);
        let (_tmp, mut marks, mut plan) = planned(&[delete.clone(), delete]);
        let rows: Vec<_> = plan.included().map(|photo| photo.row.clone()).collect();
        marks.forget([&rows[0].key]);
        update(&mut plan, &rows, &marks);
        assert_eq!(plan.included().count(), 2);
        let jobs = jobs(&plan, None);
        let keys: Vec<_> = jobs.iter().map(|job| &job.key).collect();
        assert_eq!(keys, [&rows[1].key]);
    }

    #[test]
    fn a_run_waits_for_the_marks_to_be_written() {
        let (tmp, marks, plan) = planned(&[Some(Mark::Delete)]);
        marks
            .when_written()
            .recv_timeout(crate::waits::PATIENCE)
            .unwrap();
        let (tell, written) = mpsc::channel();
        let ctx = egui::Context::default();
        let mut run = Run::start(&ctx, &plan, places(tmp.path()), written);
        #[expect(clippy::disallowed_methods, reason = "nothing may happen meanwhile")]
        thread::sleep(Duration::from_millis(50));
        assert!(run.poll().is_none());
        assert!(tmp.path().join("shoot/a.jpg").exists());
        tell.send(()).unwrap();
        assert_eq!(run.task.wait().unwrap().unwrap().gone.len(), 1);
    }

    #[test]
    fn a_folder_written_two_ways_is_counted_once() {
        let old = format!("{}/old", list::home().unwrap().display());
        let (_tmp, _marks, plan) = planned(&[move_to("~/old"), move_to(&old)]);
        // As from two groups, of photos in two folders.
        let mut two = jobs(&plan, None);
        two[1].to.as_mut().unwrap().1 = old;
        let outcome = carry_out(two, &Progress::default(), || (), |_| Ok(None));
        assert_eq!(outcome.done(0).as_deref(), Some("Done: 2 to ~/old."));
    }

    #[test]
    fn a_photo_that_fails_or_panics_doesnt_stop_the_others() {
        let delete = Some(Mark::Delete);
        let (_tmp, _marks, plan) = planned(&[delete.clone(), delete.clone(), delete.clone()]);
        let act = |job: &Job| match job.photo.base().to_str() {
            Some("a") => Err(io::Error::other("a.jpg: it's locked")),
            Some("b") => panic!("on purpose"),
            _ => Ok(Some("c.xmp".into())),
        };
        let outcome = carry_out(jobs(&plan, None), &Progress::default(), || (), act);
        assert_eq!(outcome.gone.len(), 1);
        assert_eq!(
            outcome.problems(),
            [
                "Can't apply the marks of 2 photos. The first is a: a.jpg: it's locked",
                "Left in the old folder: c.xmp",
            ]
        );
        assert_eq!(
            outcome.done(0).as_deref(),
            Some("Done: 1 to the trash (1 file).")
        );
        assert_eq!(Outcome::default().done(3), None);
    }

    #[test]
    fn a_failed_move_still_names_the_folder_that_may_have_got_a_file() {
        let (tmp, _marks, plan) = planned(&[move_to("./picks"), move_to("~/best")]);
        let fail = |_: &Job| Err(io::Error::other("a.raf: it couldn't go back"));
        let jobs = jobs(&plan, Some(Path::new("/home/u")));
        let outcome = carry_out(jobs, &Progress::default(), || (), fail);
        let shoot = tmp.path().join("shoot");
        let folders = [shoot.join("picks"), shoot, "/home/u/best".into()];
        assert_eq!(outcome.folders, BTreeSet::from(folders));
        assert!(outcome.gone.is_empty());
    }

    #[test]
    fn closing_the_window_stops_after_the_photo_its_at() {
        let delete = Some(Mark::Delete);
        let (_tmp, _marks, plan) = planned(&[delete.clone(), delete.clone(), delete]);
        let (progress, tried) = (Progress::default(), Cell::new(0));
        let outcome = carry_out(
            jobs(&plan, None),
            &progress,
            || (),
            |_| {
                tried.set(tried.get() + 1);
                progress.stop.store(tried.get() == 2, Ordering::Relaxed);
                Ok(None)
            },
        );
        assert_eq!((tried.get(), outcome.gone.len()), (2, 2));

        // Stopped before the first one.
        let outcome = carry_out(jobs(&plan, None), &progress, || (), |_| panic!());
        assert_eq!(
            outcome.done(3).as_deref(),
            Some("Stopped. No marks were applied.")
        );
    }
}
