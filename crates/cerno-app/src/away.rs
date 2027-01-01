//! Does what touches a linked drive on a thread of that drive, and waits for it only so long. A drive
//! can stop answering, as a network drive does, and then only what's asked of it waits (#587).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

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
        let drive = self.0.entry(drives).or_insert_with(Drive::start);
        let since = *drive.since.lock().unwrap_or_else(PoisonError::into_inner);
        if since.is_some_and(|since| since.elapsed() >= wait) {
            return None;
        }
        let (send, done) = mpsc::channel();
        let job = move || _ = send.send(job());
        drive.jobs.send(Box::new(job)).ok()?;
        done.recv_timeout(wait).ok()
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

/// Which workers of a pool take each photo's job, for a pool that gives the photos with links to other
/// drives to workers of those drives. The first workers take the others, and look where the links of a
/// photo lead when they first come to it.
#[derive(Default)]
pub struct Routes {
    /// The drives that each photo's links lead to, by its key. None for most.
    of: HashMap<PathBuf, Vec<PathBuf>>,
    /// The sets of drives that have workers of their own.
    lanes: HashSet<Vec<PathBuf>>,
}

impl Routes {
    /// Whether a worker of `drives` may take the photo's job. Those of no drive are the first ones.
    pub fn takes(&self, drives: &[PathBuf], key: &Path) -> bool {
        (self.of.get(key)).map_or(drives.is_empty(), |of| of == drives)
    }

    /// Whether it's known where the photo's links lead.
    pub fn knows(&self, key: &Path) -> bool {
        self.of.contains_key(key)
    }

    /// Keeps where the photo's links lead. True when those drives have no workers yet, and the caller
    /// then starts them.
    pub fn learn(&mut self, key: PathBuf, drives: Vec<PathBuf>) -> bool {
        let new = !drives.is_empty() && self.lanes.insert(drives.clone());
        self.of.insert(key, drives);
        new
    }

    /// Has the photo's links looked at again, as they may lead elsewhere now.
    pub fn forget(&mut self, key: &Path) {
        self.of.remove(key);
    }

    /// Has every photo's links looked at again. The workers stay.
    pub fn clear(&mut self) {
        self.of.clear();
    }
}
