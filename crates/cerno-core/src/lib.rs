//! Cerno's photo model and file handling. The UI lives in another crate and builds on this one.

pub mod apply;
pub mod cache;
pub mod capture;
pub mod details;
mod develop;
mod file;
mod folders;
mod maker_notes;
mod mounts;
pub mod pairing;
pub mod picture;
mod preview;
pub mod scan;
pub mod settings;
mod sharpen;
pub mod sidecar;
pub mod stream;
pub mod thumb;
pub mod trash;
pub mod view;
pub mod xmp;

pub use apply::{Moved, move_photo, target_folder, trash_photo};
pub use cache::{Cache, DEFAULT_LIMIT};
pub use capture::{capture_time, sort_time};
pub use details::{ShotDetails, shot_details};
pub use pairing::{Kind, Photo, pair};
pub use picture::{MOST_PIXELS, Picture, Size, develop_picture, load_picture};
pub use scan::{Folder, scan_folder, scan_tree, walk};
pub use settings::{Detail, MoveTarget, Settings, TargetProblem, full_folder};
pub use sidecar::{read_mark, read_orientation, sidecar_path, turn_photo, write_mark};
pub use stream::{Scan, Scanned};
pub use thumb::{Rgb, THUMBNAIL_SIZE, Thumbnail, Turn, make_thumbnail, orient_point};
pub use trash::Trash;
pub use view::{Entry, View};
pub use xmp::Mark;
