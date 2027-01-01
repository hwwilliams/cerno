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
    /// The drives that each photo's links lead to, by its key. Most have none. It's None while one of
    /// the first workers looks.
    of: HashMap<PathBuf, Option<Vec<PathBuf>>>,
    /// The sets of drives that have workers of their own.
    lanes: HashSet<Vec<PathBuf>>,
}

impl Routes {
    /// Whether a worker of `drives` may take the photo's job. Those of no drive are the first ones.
    pub fn takes(&self, drives: &[PathBuf], key: &Path) -> bool {
        match self.of.get(key) {
            Some(of) => of.as_deref() == Some(drives),
            None => drives.is_empty(),
        }
    }

    /// Whether it's known where the photo's links lead, or a worker is finding that out.
    pub fn knows(&self, key: &Path) -> bool {
        self.of.contains_key(key)
    }

    /// Keeps every worker from the photo's job while one looks where its links lead.
    pub fn claim(&mut self, key: PathBuf) {
        self.of.insert(key, None);
    }

    /// Keeps where the photo's links lead, unless it was forgotten since it was claimed. True when
    /// those drives have no workers yet, and the caller then starts them.
    pub fn learn(&mut self, key: &Path, drives: &[PathBuf]) -> bool {
        let Some(of) = self.of.get_mut(key) else {
            return false;
        };
        *of = Some(drives.to_vec());
        !drives.is_empty() && self.lanes.insert(drives.to_vec())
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

#[cfg(test)]
pub mod tests {
    use std::path::{Path, PathBuf};

    use super::Routes;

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
        routes.claim(key.to_path_buf());
        assert!(!routes.takes(&[], key) && !routes.takes(&nas, key));
        assert!(routes.learn(key, &nas), "its drive has no workers yet");
        assert!(!routes.takes(&[], key) && routes.takes(&nas, key));
    }

    #[test]
    fn a_photo_forgotten_since_it_was_claimed_is_looked_at_again() {
        let mut routes = Routes::default();
        let (key, nas) = (Path::new("/shoot/a.jpg"), [PathBuf::from("/nas")]);
        routes.claim(key.to_path_buf());
        routes.forget(key);
        assert!(!routes.learn(key, &nas));
        assert!(!routes.knows(key) && routes.takes(&[], key));
    }

    #[test]
    fn each_set_of_drives_gets_workers_once() {
        let mut routes = Routes::default();
        let nas = [PathBuf::from("/nas")];
        let [a, b, c] = ["/shoot/a.jpg", "/shoot/b.jpg", "/shoot/c.jpg"].map(Path::new);
        routes.claim(a.to_path_buf());
        assert!(routes.learn(a, &nas));
        routes.claim(b.to_path_buf());
        assert!(!routes.learn(b, &nas));
        // The workers stay when everything starts over.
        routes.clear();
        assert!(!routes.knows(a));
        routes.claim(c.to_path_buf());
        assert!(!routes.learn(c, &nas));
    }
}
