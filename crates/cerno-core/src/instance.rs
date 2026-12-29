//! Keeps to one Cerno for each user (D-140). A later start asks the Cerno that runs to open its folder
//! or photo.
//! On Linux the request comes through a socket, and the window takes it from a mailbox.

use std::path::PathBuf;
#[cfg(target_os = "linux")]
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(target_os = "linux")]
mod socket;

#[cfg(target_os = "linux")]
pub use socket::{Claimed, Server, Start, folder, start};

/// What a later start asks of the Cerno that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Come to the front.
    Front,
    /// Open this folder, given as a full path, and come to the front. A file stands for its folder, and
    /// a photo shows once the folder opens (D-161, D-176).
    Open(PathBuf),
}

/// The request that the window hasn't taken yet. A newer one takes the place of an older one. A request
/// to come to the front leaves a folder waiting, since opening it brings the window to the front too.
#[derive(Debug, Clone, Default)]
pub struct Mailbox(Arc<Mutex<Held>>);

#[derive(Debug, Default)]
struct Held {
    request: Option<Request>,
    /// Told `true` when the window takes `request`, and `false` when the mailbox closes first.
    #[cfg(target_os = "linux")]
    waiters: Vec<mpsc::Sender<bool>>,
    /// The window has closed, and takes no more requests.
    closed: bool,
}

/// A request waiting in the mailbox for the window to take it.
#[cfg(target_os = "linux")]
struct Waiting(mpsc::Receiver<bool>);

#[cfg(target_os = "linux")]
impl Waiting {
    /// Waits until the window takes the request, or the mailbox closes first. Gives whether the window
    /// took it.
    fn wait(self) -> bool {
        self.0.recv().unwrap_or(false)
    }
}

impl Mailbox {
    /// Puts `request` in the mailbox. Gives false once it's closed, since no window takes it then.
    pub fn put(&self, request: Request) -> bool {
        let mut held = self.held();
        if held.closed {
            return false;
        }
        if request != Request::Front || held.request.is_none() {
            held.request = Some(request);
        }
        true
    }

    /// Puts `request` in the mailbox and gives a handle that tells whether the window took it or the
    /// mailbox closed first. Gives `None` once the mailbox is closed.
    #[cfg(target_os = "linux")]
    fn put_waiting(&self, request: Request) -> Option<Waiting> {
        let mut held = self.held();
        if held.closed {
            return None;
        }
        if request != Request::Front || held.request.is_none() {
            held.request = Some(request);
        }
        let (tx, rx) = mpsc::channel();
        held.waiters.push(tx);
        Some(Waiting(rx))
    }

    /// Whether a folder or a photo waits to open, so a window that opens now can leave out the last one it had
    /// (D-160).
    pub fn holds_folder(&self) -> bool {
        matches!(self.held().request, Some(Request::Open(_)))
    }

    pub fn take(&self) -> Option<Request> {
        let mut held = self.held();
        let request = held.request.take();
        #[cfg(target_os = "linux")]
        if request.is_some() {
            for waiter in held.waiters.drain(..) {
                let _ = waiter.send(true);
            }
        }
        request
    }

    /// Takes no more requests, for a window that has closed. Its process may still be finishing its work,
    /// and a later start then waits for it to end (D-141).
    pub fn close(&self) {
        let mut held = self.held();
        held.closed = true;
        held.request = None;
        #[cfg(target_os = "linux")]
        for waiter in held.waiters.drain(..) {
            let _ = waiter.send(false);
        }
    }

    fn held(&self) -> MutexGuard<'_, Held> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_newer_request_takes_the_place_of_an_older_one_but_front_leaves_a_folder() {
        let mailbox = Mailbox::default();
        mailbox.put(Request::Front);
        mailbox.put(Request::Open("/a".into()));
        mailbox.put(Request::Front);
        mailbox.put(Request::Open("/b".into()));
        mailbox.put(Request::Front);
        assert!(mailbox.holds_folder());
        assert_eq!(mailbox.take(), Some(Request::Open("/b".into())));
        assert_eq!(mailbox.take(), None);
        mailbox.put(Request::Front);
        assert!(!mailbox.holds_folder());
        assert_eq!(mailbox.take(), Some(Request::Front));
    }

    #[test]
    fn a_closed_mailbox_takes_no_more_requests() {
        let mailbox = Mailbox::default();
        assert!(mailbox.put(Request::Open("/a".into())));
        mailbox.close();
        assert_eq!(mailbox.take(), None);
        assert!(!mailbox.put(Request::Front));
        assert_eq!(mailbox.take(), None);
    }
}
