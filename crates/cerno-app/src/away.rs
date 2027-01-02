//! Does what touches a linked drive on a thread of that drive, and waits for it only so long. A drive
//! can stop answering, as a network drive does, and then only what's asked of it waits (#587).

use std::collections::{HashMap, HashSet};
use std::io;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use crate::marks::STOP_LOOK;

type Job = Box<dyn FnOnce() + Send>;

/// The threads of the linked drives, one for each set of drives that a photo's links lead to.
#[derive(Default)]
pub struct Away(HashMap<Vec<PathBuf>, Drive>);

struct Drive {
    jobs: mpsc::Sender<Job>,
    /// Since when the thread has been on the job in hand.
    since: Arc<Mutex<Option<Instant>>>,
}

impl Away {
    /// What `job` gives on the thread of `drives`. None when it isn't back within `wait`, and at once
    /// when the drive has been on one job for that long.
    pub fn ask<T: Send + 'static>(
        &mut self,
        drives: Vec<PathBuf>,
        wait: Duration,
        job: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        let (drive, slow) = self.drive(drives, wait);
        if slow {
            return None;
        }
        let (send, done) = mpsc::channel();
        let job = move || _ = send.send(job());
        drive.jobs.send(Box::new(job)).ok()?;
        done.recv_timeout(wait).ok()
    }

    /// As `ask`, for a job that passes on what it finds itself. When the drive has been on one job
    /// for `wait`, the job is done later and not waited for at all.
    pub fn hand(
        &mut self,
        drives: Vec<PathBuf>,
        wait: Duration,
        job: impl FnOnce() + Send + 'static,
    ) {
        let (drive, slow) = self.drive(drives, wait);
        let (send, done) = mpsc::channel();
        let job = move || {
            job();
            _ = send.send(());
        };
        if drive.jobs.send(Box::new(job)).is_ok() && !slow {
            _ = done.recv_timeout(wait);
        }
    }

    /// The thread of `drives`, and whether it has been on the job in hand for `wait`.
    fn drive(&mut self, drives: Vec<PathBuf>, wait: Duration) -> (&Drive, bool) {
        let drive = self.0.entry(drives).or_insert_with(Drive::start);
        let since = *drive.since.lock().unwrap_or_else(PoisonError::into_inner);
        (drive, since.is_some_and(|since| since.elapsed() >= wait))
    }
}

impl Drive {
    fn start() -> Drive {
        let (jobs, queue) = mpsc::channel::<Job>();
        let since = Arc::new(Mutex::new(None));
        let at = since.clone();
        let work = move || {
            let at = |now| *at.lock().unwrap_or_else(PoisonError::into_inner) = now;
            for job in queue {
                at(Some(Instant::now()));
                job();
                at(None);
            }
        };
        // Nothing waits for it, since its drive may never answer.
        if let Err(error) = thread::Builder::new().name("away".into()).spawn(work) {
            log::warn!("No thread for a linked drive: {error}");
        }
        Drive { jobs, since }
    }
}

/// How far the work that `until_stopped` started has come.
const ASKING: u8 = 0;
const WORKING: u8 = 1;
const GIVEN_UP: u8 = 2;

/// Runs `work`, on a photo whose links lead to `drives`, on a thread of its own, and waits for it.
/// A drive that answers is waited for, however slow. Once `stop` is set and a drive says nothing for
/// `patience`, the wait ends with an error and the thread is left behind. Work that hasn't started by
/// then never does (#623).
pub fn until_stopped<T: Send + 'static>(
    drives: Vec<PathBuf>,
    patience: Duration,
    stop: &AtomicBool,
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    let state = Arc::new(AtomicU8::new(ASKING));
    let (send, done) = mpsc::channel();
    let (theirs, asked) = (state.clone(), drives.clone());
    thread::Builder::new().name("away".into()).spawn(move || {
        // Work starts only once the drives answer, so that none starts long after it was given up.
        asked.iter().for_each(|drive| cerno_core::ask_drive(drive));
        let started = theirs.compare_exchange(ASKING, WORKING, Ordering::SeqCst, Ordering::SeqCst);
        if started.is_ok() {
            // Nothing takes it once the wait has ended.
            _ = send.send(catch_unwind(AssertUnwindSafe(work)));
        }
    })?;
    let mut look = STOP_LOOK;
    loop {
        match done.recv_timeout(look) {
            Ok(went) => return went.unwrap_or_else(|panic| resume_unwind(panic)),
            Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
        if stop.load(Ordering::Relaxed) {
            if !answers(&drives, patience) {
                break;
            }
            look = patience;
        }
    }
    // It may have ended while the drives were asked.
    if let Ok(went) = done.try_recv() {
        return went.unwrap_or_else(|panic| resume_unwind(panic));
    }
    Err(io::Error::other(
        match state.swap(GIVEN_UP, Ordering::SeqCst) {
            ASKING => "its drive doesn't answer, so Cerno left it alone",
            _ => {
                "its drive stopped answering partway. Cerno stopped waiting, and it may still finish \
                 when the drive answers"
            }
        },
    ))
}

/// Whether every one of `drives` answers within `wait`.
fn answers(drives: &[PathBuf], wait: Duration) -> bool {
    let (send, answered) = mpsc::channel();
    for drive in drives {
        let (send, drive) = (send.clone(), drive.clone());
        // It never ends when the drive never answers, so nothing waits for it but this.
        let ask = move || {
            cerno_core::ask_drive(&drive);
            _ = send.send(());
        };
        if let Err(error) = thread::Builder::new().name("away".into()).spawn(ask) {
            log::warn!("No thread to ask a linked drive: {error}");
        }
    }
    let until = Instant::now() + wait;
    drives.iter().all(|_| {
        let left = until.saturating_duration_since(Instant::now());
        answered.recv_timeout(left).is_ok()
    })
}

/// Which workers of a pool take each photo's job, for a pool that gives the photos with links to other
/// drives to workers of those drives. The first workers take the others, and look where the links of a
/// photo lead when they first come to it.
#[derive(Default)]
pub struct Routes {
    /// Where each photo's links lead, by its key.
    of: HashMap<PathBuf, Route>,
    /// The sets of drives that have workers of their own.
    lanes: HashSet<Vec<PathBuf>>,
    /// How many photos have been claimed, so each claim has a number of its own.
    claims: u64,
}

enum Route {
    /// One of the first workers is looking, under this claim.
    Looking(u64),
    /// The drives that the photo's links lead to. Most have none.
    Drives(Vec<PathBuf>),
}

impl Routes {
    /// Whether a worker of `drives` may take the photo's job. Those of no drive are the first ones.
    pub fn takes(&self, drives: &[PathBuf], key: &Path) -> bool {
        match self.of.get(key) {
            Some(Route::Looking(_)) => false,
            _ => self.of(key) == drives,
        }
    }

    /// The drives that the photo's links lead to. None while that isn't known.
    pub fn of(&self, key: &Path) -> &[PathBuf] {
        match self.of.get(key) {
            Some(Route::Drives(drives)) => drives,
            _ => &[],
        }
    }

    /// Whether it's known where the photo's links lead, or a worker is finding that out.
    pub fn knows(&self, key: &Path) -> bool {
        self.of.contains_key(key)
    }

    /// Keeps every worker from the photo's job while one looks where its links lead. Gives the
    /// number of this claim.
    pub fn claim(&mut self, key: PathBuf) -> u64 {
        self.claims += 1;
        self.of.insert(key, Route::Looking(self.claims));
        self.claims
    }

    /// Keeps what was found under `claim`, unless the photo was forgotten since. True when those
    /// drives have no workers yet, and the caller then starts them.
    pub fn learn(&mut self, key: &Path, claim: u64, drives: &[PathBuf]) -> bool {
        match self.of.get_mut(key) {
            Some(route) if matches!(*route, Route::Looking(looking) if looking == claim) => {
                *route = Route::Drives(drives.to_vec());
            }
            _ => return false,
        }
        !drives.is_empty() && self.lanes.insert(drives.to_vec())
    }

    /// Has the photo's links looked at again, as they may lead elsewhere now.
    pub fn forget(&mut self, key: &Path) {
        self.of.remove(key);
    }

    /// Has the photo's links lead to `drive`, which gets no workers, so that only looking again takes
    /// that away. For a test.
    #[cfg(test)]
    pub fn plant(&mut self, key: &Path, drive: &Path) {
        let claim = self.claim(key.to_path_buf());
        self.learn(key, claim, &[drive.to_path_buf()]);
    }

    /// Has every photo's links looked at again. The workers stay.
    pub fn clear(&mut self) {
        self.of.clear();
    }
}

#[cfg(test)]
pub mod tests {
    use std::io;
    use std::panic::{AssertUnwindSafe, catch_unwind};
    use std::path::{Path, PathBuf};
    use std::sync::atomic::AtomicBool;
    use std::sync::mpsc;
    use std::thread;
    use std::time::Duration;

    use cerno_core::test_drives::Drive;

    use super::{Routes, until_stopped};

    /// A short time for a linked drive to answer, so a test doesn't wait as long as the user would.
    const SHORT: Duration = Duration::from_millis(200);

    /// A made-up drive, and its top folder.
    fn drive() -> (Drive, tempfile::TempDir, Vec<PathBuf>) {
        let tmp = tempfile::tempdir().unwrap();
        let top = std::fs::canonicalize(tmp.path()).unwrap();
        (Drive::at(&top), tmp, vec![top])
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "a drive that's slow takes its time"
    )]
    fn a_while() {
        thread::sleep(3 * SHORT);
    }

    #[test]
    fn work_on_a_drive_that_answers_is_waited_for_however_slow() {
        let (_drive, _tmp, drives) = drive();
        let stop = AtomicBool::new(true);
        let slow = || {
            a_while();
            Ok(1)
        };
        assert_eq!(until_stopped(drives, SHORT, &stop, slow).unwrap(), 1);
    }

    #[test]
    fn a_drive_is_waited_for_until_stop_is_set() {
        let (drive, _tmp, drives) = drive();
        drive.stop();
        let went = thread::scope(|scope| {
            scope.spawn(|| {
                a_while();
                drive.start();
            });
            until_stopped(drives, SHORT, &AtomicBool::new(false), || Ok(1))
        });
        assert_eq!(went.unwrap(), 1);
    }

    #[test]
    fn work_whose_drive_stops_partway_is_left_behind() {
        let (drive, _tmp, drives) = drive();
        let (begin, begun) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        let went: io::Result<()> = thread::scope(|scope| {
            let nas = &drive;
            scope.spawn(move || {
                begun.recv_timeout(crate::waits::PATIENCE).unwrap();
                nas.stop();
            });
            until_stopped(drives, SHORT, &AtomicBool::new(true), move || {
                begin.send(()).unwrap();
                let _ = released.recv_timeout(crate::waits::PATIENCE);
                Ok(())
            })
        });
        let why = went.unwrap_err().to_string();
        assert!(
            why.starts_with("its drive stopped answering partway"),
            "{why}"
        );
        drop(release);
    }

    #[test]
    fn a_panic_in_the_work_goes_on_to_the_caller() {
        let (_drive, _tmp, drives) = drive();
        let went = catch_unwind(AssertUnwindSafe(|| {
            let panics = || -> io::Result<()> { panic!("on purpose") };
            until_stopped(drives, SHORT, &AtomicBool::new(false), panics)
        }));
        assert!(went.is_err());
    }

    /// Moves `file` to `to`, which is on another drive, and leaves a link to it in its place.
    pub fn link_away(file: &Path, to: &Path) {
        std::fs::rename(file, to).unwrap();
        std::os::unix::fs::symlink(to, file).unwrap();
    }

    #[test]
    fn no_worker_takes_a_photo_while_one_looks_where_its_links_lead() {
        let mut routes = Routes::default();
        let (key, nas) = (Path::new("/shoot/a.jpg"), [PathBuf::from("/nas")]);
        assert!(routes.takes(&[], key) && !routes.takes(&nas, key));
        let claim = routes.claim(key.to_path_buf());
        assert!(!routes.takes(&[], key) && !routes.takes(&nas, key));
        assert!(
            routes.learn(key, claim, &nas),
            "its drive has no workers yet"
        );
        assert!(!routes.takes(&[], key) && routes.takes(&nas, key));
    }

    #[test]
    fn a_photo_forgotten_since_it_was_claimed_is_looked_at_again() {
        let mut routes = Routes::default();
        let (key, nas) = (Path::new("/shoot/a.jpg"), [PathBuf::from("/nas")]);
        let claim = routes.claim(key.to_path_buf());
        routes.forget(key);
        assert!(!routes.learn(key, claim, &nas));
        assert!(!routes.knows(key) && routes.takes(&[], key));
    }

    #[test]
    fn what_an_earlier_claim_found_is_left_out() {
        let mut routes = Routes::default();
        let (key, nas) = (Path::new("/shoot/a.jpg"), [PathBuf::from("/nas")]);
        let earlier = routes.claim(key.to_path_buf());
        routes.forget(key);
        let later = routes.claim(key.to_path_buf());
        assert!(!routes.learn(key, earlier, &nas));
        assert!(!routes.takes(&[], key) && !routes.takes(&nas, key));
        assert!(routes.learn(key, later, &nas));
    }

    #[test]
    fn each_set_of_drives_gets_workers_once() {
        let mut routes = Routes::default();
        let nas = [PathBuf::from("/nas")];
        let [a, b, c] = ["/shoot/a.jpg", "/shoot/b.jpg", "/shoot/c.jpg"].map(Path::new);
        let claim = routes.claim(a.to_path_buf());
        assert!(routes.learn(a, claim, &nas));
        let claim = routes.claim(b.to_path_buf());
        assert!(!routes.learn(b, claim, &nas));
        // The workers stay when everything starts over.
        routes.clear();
        assert!(!routes.knows(a));
        let claim = routes.claim(c.to_path_buf());
        assert!(!routes.learn(c, claim, &nas));
    }
}
