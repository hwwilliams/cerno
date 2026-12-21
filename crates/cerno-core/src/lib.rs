//! Cerno's photo model and file handling. The UI lives in another crate and builds on this one.

pub mod pairing;

pub use pairing::{Kind, Photo, pair};
