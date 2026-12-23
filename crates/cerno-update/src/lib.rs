//! Finds a newer release of Cerno, downloads it and puts it in place (D-134, D-135). Each step is a
//! piece of its own with no UI, so the window can show it however it likes.

use std::fmt;

pub mod check;
mod http;
pub mod release;
mod version;

pub use check::{Checked, LATEST, check};
pub use http::Client;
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
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unreachable(why) => write!(f, "can't reach GitHub: {why}"),
            Error::Answer(why) => write!(f, "GitHub's answer can't be used: {why}"),
        }
    }
}

impl std::error::Error for Error {}
