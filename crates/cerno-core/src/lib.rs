//! Cerno's photo model and file handling. The UI lives in another crate and builds on this one.

pub mod pairing;
pub mod scan;

pub use pairing::{Kind, Photo, pair};
pub use scan::{Folder, scan_folder, scan_tree};
