//! Kills during sidecar writes: marks and turns.

use std::fs;
use std::path::Path;

use super::{FEW, Write, kill_often, many};
use crate::preview::tests::{camera_jpeg, raf_with, solid_jpeg};
use crate::sidecar::tests::OTHER_APP;
use crate::{Mark, Turn, read_sidecar, scan_folder, turn_photo, write_mark};

/// Marks and turns two photos, back and forth: a RAF+JPEG pair with no sidecar, whose sidecar Cerno
/// makes and deletes again (D-42), and a JPEG with another app's sidecar.
struct Marks;

/// A camera JPEG of a few pixels.
pub(super) fn tiny_jpeg() -> Vec<u8> {
    camera_jpeg(&solid_jpeg(8, 8, [90, 120, 150]), Some(1), None, 0)
}

impl Write for Marks {
    fn setup(&self, run: &Path) {
        let jpeg = tiny_jpeg();
        fs::write(run.join("a.raf"), raf_with(&jpeg)).unwrap();
        fs::write(run.join("a.jpg"), &jpeg).unwrap();
        fs::write(run.join("b.jpg"), &jpeg).unwrap();
        fs::write(run.join("b.xmp"), OTHER_APP.replace("RATING", "3")).unwrap();
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        let picks = Mark::Move("./picks".into());
        for photo in scan_folder(run).unwrap() {
            write_mark(&photo, Some(&Mark::Delete)).unwrap();
            step();
            turn_photo(&photo, Turn::Right).unwrap();
            step();
            write_mark(&photo, Some(&picks)).unwrap();
            step();
            turn_photo(&photo, Turn::Left).unwrap();
            step();
            write_mark(&photo, None).unwrap();
            step();
        }
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        let photos = scan_folder(run).unwrap();
        assert_eq!(photos.len(), 2);
        for photo in photos {
            read_sidecar(&photo).unwrap();
            // The next write works, whatever the kill left.
            write_mark(&photo, Some(&Mark::Delete)).unwrap();
            turn_photo(&photo, Turn::Left).unwrap();
        }
        Vec::new()
    }
}

#[test]
fn a_killed_sidecar_write_leaves_the_old_sidecar_or_the_new() {
    let test = "a_killed_sidecar_write_leaves_the_old_sidecar_or_the_new";
    kill_often(&Marks, module_path!(), test, FEW);
}

#[test]
#[ignore = "kills sidecar writes 10,000 times, or as many as CERNO_KILLS says"]
fn many_killed_sidecar_writes() {
    kill_often(&Marks, module_path!(), "many_killed_sidecar_writes", many());
}
