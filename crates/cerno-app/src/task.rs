//! One piece of work too slow for the window's thread, such as emptying a big cache.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc;
use std::thread;

use eframe::egui;

/// Work running on a thread of its own, and the result it will give. Dropping it waits for the
/// work to end, so closing the window never stops it halfway. A detached task isn't waited for.
pub struct Task<T> {
    done: mpsc::Receiver<thread::Result<T>>,
    detached: bool,
}

impl<T: Send + 'static> Task<T> {
    /// Starts `work` on a thread called `name`, and wakes the window when it ends.
    pub fn start(
        ctx: &egui::Context,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Task<T> {
        Task::spawn(ctx, name, work, false)
    }

    /// Starts `work` as `start` does, but dropping the task leaves it to end by itself. For work
    /// that may take long, such as asking a server. Cerno may end in the middle of it, so the
    /// caller deletes any file it would leave.
    pub fn start_detached(
        ctx: &egui::Context,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Task<T> {
        Task::spawn(ctx, name, work, true)
    }

    fn spawn(
        ctx: &egui::Context,
        name: &str,
        work: impl FnOnce() -> T + Send + 'static,
        detached: bool,
    ) -> Task<T> {
        let (send, done) = mpsc::channel();
        let ctx = ctx.clone();
        thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                let _ = send.send(catch_unwind(AssertUnwindSafe(work)));
                ctx.request_repaint();
            })
            .expect("a thread for a task");
        Task { done, detached }
    }

    /// The result, once, when the work has ended. An error means that the work panicked.
    pub fn poll(&mut self) -> Option<thread::Result<T>> {
        self.done.try_recv().ok()
    }

    /// Waits for the work to end, and gives its result as `poll` does. None when `poll` has already
    /// given it.
    pub fn wait(&mut self) -> Option<thread::Result<T>> {
        self.done.recv().ok()
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        if self.detached {
            return;
        }
        // Ends at once when `poll` has taken the result, since nothing more can come.
        let _ = self.done.recv();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use super::*;

    fn wait<T: Send + 'static>(task: &mut Task<T>) -> thread::Result<T> {
        let mut result = None;
        crate::waits::until_true("the end of the task", || {
            result = task.poll();
            result.is_some()
        });
        result.unwrap()
    }

    #[test]
    fn a_task_gives_its_result_once() {
        let mut task = Task::start(&egui::Context::default(), "test", || 7);
        assert_eq!(wait(&mut task).unwrap(), 7);
        assert!(task.poll().is_none());
    }

    #[test]
    fn a_task_that_panics_gives_an_error() {
        let mut task = Task::start(&egui::Context::default(), "test", || {
            panic!("on purpose");
        });
        assert!(wait::<()>(&mut task).is_err());
    }

    #[test]
    fn dropping_a_task_waits_for_its_work() {
        let ended = Arc::new(AtomicBool::new(false));
        let task = {
            let ended = ended.clone();
            Task::start(&egui::Context::default(), "test", move || {
                #[expect(clippy::disallowed_methods, reason = "it stands in for slow work")]
                thread::sleep(Duration::from_millis(50));
                ended.store(true, Ordering::Relaxed);
            })
        };
        drop(task);
        assert!(ended.load(Ordering::Relaxed));
    }

    #[test]
    fn dropping_a_detached_task_leaves_its_work_running() {
        let ended = Arc::new(AtomicBool::new(false));
        let (send, held) = mpsc::channel::<()>();
        let task = {
            let ended = ended.clone();
            Task::start_detached(&egui::Context::default(), "test", move || {
                // Held until the test lets go, or for at most 10 seconds when dropping waits.
                let _ = held.recv_timeout(Duration::from_secs(10));
                ended.store(true, Ordering::Relaxed);
            })
        };
        drop(task);
        assert!(!ended.load(Ordering::Relaxed));
        drop(send);
    }
}
