//! Kills during an export, from a camera JPEG and from the preview in a RAF.

use std::fs;
use std::path::Path;

use super::{Write, kill_tests};
use crate::export::{Export, IfTaken, export_photo};
use crate::preview::tests::{camera_jpeg, jpeg, raf_with, solid_jpeg};
use crate::{MetadataChoices, scan_folder};

/// The folder the photos are in, and the one the exports go to.
const SHOOT: &str = "shoot";
const OUT: &str = "out";

/// Exports a JPEG and a RAF+JPEG pair, twice each to new names and twice over an earlier export. The
/// pair starts from its RAF's preview, since developing a raw takes far longer (D-67).
struct Exports;

/// How each photo is exported. Its preview is big enough for this size.
const EXPORT: Export = Export {
    long: Some(48),
    quality: 90,
    most_bytes: None,
    from_raf: true,
    sharpen: false,
    crop: false,
    border: None,
};

impl Write for Exports {
    fn setup(&self, run: &Path) {
        let shoot = run.join(SHOOT);
        fs::create_dir(&shoot).unwrap();
        fs::create_dir(run.join(OUT)).unwrap();
        let picture = |x: usize, y: usize| [(x * 4) as u8, (y * 5) as u8, 90];
        let camera = camera_jpeg(&jpeg(64, 48, picture), Some(1), None, 0);
        fs::write(shoot.join("a.jpg"), &camera).unwrap();
        fs::write(shoot.join("b.jpg"), &camera).unwrap();
        fs::write(shoot.join("b.raf"), raf_with(&camera)).unwrap();
        // Exports from before, which the first Replace puts new ones in place of.
        let old = solid_jpeg(16, 12, [200, 30, 30]);
        fs::write(run.join(OUT).join("a.jpg"), &old).unwrap();
        fs::write(run.join(OUT).join("b.jpg"), &old).unwrap();
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        let out = run.join(OUT);
        let choices = MetadataChoices::default();
        for round in 0..2 {
            for photo in scan_folder(&run.join(SHOOT)).unwrap() {
                let base = photo.base().to_str().unwrap();
                let new = out.join(format!("{base}_{round}.jpg"));
                export_photo(&photo, &EXPORT, &choices, &new, IfTaken::Keep).unwrap();
                step();
                let same = out.join(format!("{base}.jpg"));
                export_photo(&photo, &EXPORT, &choices, &same, IfTaken::Replace).unwrap();
                step();
            }
        }
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        // The next export works, whatever the kill left.
        let choices = MetadataChoices::default();
        let to = run.join(OUT).join("next.jpg");
        for photo in scan_folder(&run.join(SHOOT)).unwrap() {
            export_photo(&photo, &EXPORT, &choices, &to, IfTaken::Replace).unwrap();
        }
        Vec::new()
    }
}

kill_tests!(
    Exports,
    a_killed_export_leaves_no_part_of_a_file,
    many_killed_exports,
    "kills exports as many times as CERNO_KILLS says"
);
