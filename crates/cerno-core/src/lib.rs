//! Cerno's photo model and file handling. The UI lives in another crate and builds on this one.

pub mod apply;
mod bmp;
pub mod border;
pub mod burst;
pub mod cache;
pub mod capture;
mod colour;
pub mod crash;
pub mod crop;
pub mod details;
mod develop;
pub mod export;
mod file;
mod flat;
mod folders;
mod gif;
mod ico;
pub mod instance;
#[cfg(test)]
mod kills;
mod links;
mod lock;
pub mod log_file;
mod maker_notes;
pub mod metadata;
mod mounts;
pub mod names;
mod network;
pub mod pairing;
pub mod picture;
mod png;
mod preview;
pub mod recipe;
pub mod scan;
pub mod settings;
mod sharpen;
pub mod sidecar;
pub mod state;
pub mod stream;
pub mod svg;
pub mod system_info;
pub mod thumb;
mod tiff_sizes;
pub mod trash;
pub mod view;
mod view_only;
pub mod watch;
mod webp;
pub mod xmp;
mod zone;

pub use apply::{move_photo, target_folder, trash_photo};
pub use border::{Border, BorderLayout, BorderShape, BorderText};
pub use burst::{Member, bursts};
pub use cache::{Cache, DEFAULT_LIMIT};
pub use capture::{capture_time, sort_time};
pub use crop::{Crop, SavedCrop};
pub use details::{Frame, ShotDetails, shot_details};
pub use file::{drive_time, touched};
#[cfg(any(test, feature = "test-drives"))]
pub use links::test_drives;
pub use links::{ask_folder, is_file, linked_drives, linked_folders};
pub use metadata::MetadataChoices;
pub use pairing::{Kind, Photo, pair};
pub use picture::{
    MOST_CAMERA_PIXELS, MOST_PIXELS, Picture, Size, develop_picture, load_picture, picture_to_copy,
};
pub use png::to_png;
pub use recipe::{Recipe, RecipeSettings};
pub use scan::{Folder, scan_folder, scan_tree, walk};
pub use settings::{
    Detail, FolderProblem, Metadata, MoveTarget, NamePart, NameTag, PatternProblem, Preset,
    PresetProblem, Settings, ShutterUnit, TargetProblem, full_folder,
};
pub use sidecar::{
    Before, put_back, read_mark, read_orientation, read_sidecar, sidecar_path, turn_photo,
    write_border, write_crop, write_mark, write_mark_keeping, write_mark_keeping_unless,
};
pub use stream::{Scan, Scanned};
pub use thumb::{Rgb, THUMBNAIL_SIZE, Thumbnail, Turn, make_thumbnail, orient_point, raf_refused};
pub use trash::Trash;
pub use view::{Entry, ExportFolder, View};
pub use view_only::Format;
pub use watch::{Change, Unwatched};
pub use xmp::{Fields, Mark};
