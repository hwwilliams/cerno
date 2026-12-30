//! Keeps to one Cerno for each user (D-140). A later start asks the Cerno that runs to open its folder
//! or photo.
//! On Linux the request comes through a socket, and the window takes it from a mailbox.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

#[cfg(target_os = "linux")]
mod socket;

#[cfg(target_os = "linux")]
pub use socket::{Claimed, Server, Start, claim, folder, start};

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
    /// The window has closed, and takes no more requests.
    closed: bool,
    /// The folder or photo that the closed window never opened.
    left_over: Option<PathBuf>,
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

    /// Whether a folder or a photo waits to open, so a window that opens now can leave out the last one it had
    /// (D-160).
    pub fn holds_folder(&self) -> bool {
        matches!(self.held().request, Some(Request::Open(_)))
    }

    pub fn take(&self) -> Option<Request> {
        self.held().request.take()
    }

    /// Takes no more requests, for a window that has closed. Its process may still be finishing its work,
    /// and a later start then waits for it to end (D-141).
    ///
    /// `waiting` is a folder or photo the window had taken and not yet opened. It's kept for
    /// [`Mailbox::left_over`], unless a newer one is still in the mailbox and `opens` says the window
    /// would open it.
    pub fn close(&self, waiting: Option<PathBuf>, opens: impl FnOnce(&Path) -> bool) {
        let mut held = self.held();
        held.closed = true;
        held.left_over = match held.request.take() {
            Some(Request::Open(newer)) if opens(&newer) => Some(newer),
            _ => waiting,
        };
    }

    /// The folder or photo that was accepted and that the closed window never opened (#491). It's given
    /// once, and only after [`Mailbox::close`].
    pub fn left_over(&self) -> Option<PathBuf> {
        self.held().left_over.take()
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
    fn closing_keeps_the_newest_folder_that_never_opened() {
        let untaken = Mailbox::default();
        untaken.put(Request::Open("/newer".into()));
        assert_eq!(untaken.left_over(), None);
        untaken.close(Some("/older".into()), |_| true);
        assert_eq!(untaken.left_over(), Some("/newer".into()));
        assert_eq!(untaken.left_over(), None);

        let front = Mailbox::default();
        front.put(Request::Front);
        front.close(Some("/taken".into()), |_| true);
        assert_eq!(front.left_over(), Some("/taken".into()));

        let nothing = Mailbox::default();
        nothing.put(Request::Front);
        nothing.close(None, |_| true);
        assert_eq!(nothing.left_over(), None);

        let refused = Mailbox::default();
        refused.put(Request::Open("/elsewhere".into()));
        refused.close(Some("/taken".into()), |_| false);
        assert_eq!(refused.left_over(), Some("/taken".into()));
    }

    #[test]
    fn a_closed_mailbox_takes_no_more_requests() {
        let mailbox = Mailbox::default();
        assert!(mailbox.put(Request::Open("/a".into())));
        mailbox.close(None, |_| true);
        assert_eq!(mailbox.take(), None);
        assert!(!mailbox.put(Request::Front));
        assert_eq!(mailbox.take(), None);
    }
}
