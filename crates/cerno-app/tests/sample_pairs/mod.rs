//! The photos of the sample set, for the speed tests and the soak test.

use std::fs;

use cerno_core::{Kind, Photo, scan_folder};
use cerno_test_files::sample_folder;

/// The RAF+JPG photos of the sample set, with full paths that links can lead to. Fails when there
/// are none, so a test never passes without its photos.
pub fn sample_pairs() -> Vec<Photo> {
    let folder = sample_folder();
    let mut photos = fs::canonicalize(&folder)
        .and_then(|path| scan_folder(&path))
        .unwrap_or_else(|err| {
            panic!(
                "could not read samples at {}: {err}. Set CERNO_SAMPLES to their folder's full path.",
                folder.display()
            )
        });
    photos.retain(|photo| photo.kind() == Kind::RafJpg);
    assert!(
        !photos.is_empty(),
        "no RAF+JPG sample pairs at {}. Set CERNO_SAMPLES to their folder's full path.",
        folder.display()
    );
    photos
}
