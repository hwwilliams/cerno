//! Kills during sidecar writes: marks and turns.

use std::fs;
use std::path::Path;

use super::{Write, kill_tests, tiny_jpeg};
use crate::preview::tests::raf_with;
use crate::sidecar::tests::OTHER_APP;
use crate::{Mark, Turn, read_sidecar, scan_folder, turn_photo, write_mark};

/// Marks and turns two photos, back and forth: a RAF+JPEG pair with no sidecar, whose sidecar Cerno
/// makes and deletes again (D-42), and a JPEG with another app's sidecar.
struct Marks;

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

kill_tests!(
    Marks,
    a_killed_sidecar_write_leaves_the_old_sidecar_or_the_new,
    many_killed_sidecar_writes,
    "kills sidecar writes 10,000 times, or as many as CERNO_KILLS says"
);
