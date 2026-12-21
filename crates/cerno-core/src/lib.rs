//! Cerno's photo model and file handling. The UI lives in another crate and builds on this one.

pub mod capture;
pub mod pairing;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "thumbnails use it, in the next step")
)]
mod preview;
pub mod scan;
pub mod sidecar;
pub mod stream;
pub mod view;
pub mod xmp;

pub use capture::{capture_time, sort_time};
pub use pairing::{Kind, Photo, pair};
pub use scan::{Folder, scan_folder, scan_tree, walk};
pub use sidecar::{read_mark, sidecar_path, write_mark};
pub use stream::{Scan, Scanned};
pub use view::{Entry, View};
pub use xmp::Mark;
