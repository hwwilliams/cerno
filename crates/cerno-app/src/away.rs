//! Does what touches a linked drive on a thread of that drive, and waits for it only so long. A drive
//! can stop answering, as a network drive does, and then only what's asked of it waits (#587).

use std::collections::HashMap;
use std::path::PathBuf;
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
