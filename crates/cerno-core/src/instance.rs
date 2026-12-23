//! Keeps to one Cerno for each user (D-140). A later start asks the Cerno that runs to open its folder.
//! On Linux the request comes through a socket, and the window takes it from a mailbox.

use std::path::PathBuf;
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
    /// Open this folder, given as a full path, and come to the front.
    Open(PathBuf),
}

/// The request that the window hasn't taken yet. A newer one takes the place of an older one. A request
/// to come to the front leaves a folder waiting, since opening it brings the window to the front too.
#[derive(Debug, Clone, Default)]
pub struct Mailbox(Arc<Mutex<Option<Request>>>);

impl Mailbox {
    pub fn put(&self, request: Request) {
        let mut held = self.held();
        if request != Request::Front || held.is_none() {
            *held = Some(request);
        }
    }

    pub fn take(&self) -> Option<Request> {
        self.held().take()
    }

    fn held(&self) -> MutexGuard<'_, Option<Request>> {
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
        assert_eq!(mailbox.take(), Some(Request::Open("/b".into())));
        assert_eq!(mailbox.take(), None);
    }
}
