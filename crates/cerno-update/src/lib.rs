//! Finds a newer release of Cerno, downloads it and puts it in place (D-134, D-135), and tells the
//! first start after that (D-174). Each step is a piece of its own with no UI, so the window can
//! show it however it likes.

use std::{fmt, io};

pub mod changes;
pub mod check;
pub mod download;
mod first_start;
mod http;
pub mod install;
mod newer;
pub mod release;
pub mod signature;
mod version;

pub use check::{Checked, RELEASES, check};
pub use download::fetch;
pub use first_start::first_start_after_update;
pub use http::Client;
pub use install::Place;
pub use newer::Newer;
pub use release::{Asset, Download, Release, System};
pub use version::Version;

/// Why an update step failed.
#[derive(Debug)]
pub enum Error {
    /// GitHub couldn't be reached, or stopped answering: no network, a time limit passed, or a
    /// certificate wasn't trusted.
    Unreachable(String),
    /// GitHub answered with something Cerno can't use, such as an error code.
    Answer(String),
    /// A download didn't arrive whole, or the server didn't have the file.
    Download(String),
    /// A downloaded file failed the signature check (D-135).
    Signature(String),
    /// The new version couldn't be written or put in place, such as on a full disk or in a folder
    /// Cerno can't write to.
    Write(io::Error),
    /// The update was stopped before it finished.
    Stopped,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreachable(why) => write!(f, "can't reach GitHub: {why}"),
            Error::Answer(why) => write!(f, "GitHub's answer can't be used: {why}"),
            Error::Download(why) => write!(f, "the download failed: {why}"),
            Error::Signature(why) => write!(f, "the download's signature doesn't match: {why}"),
            Error::Write(e) => write!(f, "can't write the new version: {e}"),
            Error::Stopped => write!(f, "the update was stopped"),
        }
    }
}

impl std::error::Error for Error {}
