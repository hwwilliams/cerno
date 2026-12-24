//! Kills during Clear marks and its undo.

use std::fs;
use std::path::Path;

use super::sidecars::tiny_jpeg;
use super::{FEW, Write, kill_often, many};
use crate::preview::tests::raf_with;
use crate::sidecar::tests::{OTHER_APP, photo};
use crate::{
    Mark, Turn, put_back, read_sidecar, scan_folder, turn_photo, write_mark, write_mark_keeping,
};

/// Clears the marks of three photos and undoes it, twice: a JPEG whose sidecar Cerno made and deletes
/// when it clears the mark (D-42), a JPEG whose sidecar another app wrote, and a RAF+JPEG pair with a
/// move mark and a turn.
struct Clear;

impl Write for Clear {
    fn setup(&self, run: &Path) {
        let jpeg = tiny_jpeg();
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            fs::write(run.join(name), &jpeg).unwrap();
        }
        fs::write(run.join("c.raf"), raf_with(&jpeg)).unwrap();
        fs::write(run.join("b.xmp"), OTHER_APP.replace("RATING", "-1")).unwrap();
        write_mark(&photo(run, "a"), Some(&Mark::Delete)).unwrap();
        let c = photo(run, "c");
        write_mark(&c, Some(&Mark::Move("./picks".into()))).unwrap();
        turn_photo(&c, Turn::Right).unwrap();
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        let photos = scan_folder(run).unwrap();
        for _ in 0..2 {
            let mut befores = Vec::new();
            for photo in &photos {
                befores.push(write_mark_keeping(photo, None).unwrap());
                step();
            }
            for (photo, before) in photos.iter().zip(&befores) {
                put_back(photo, before).unwrap();
                step();
            }
        }
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        let photos = scan_folder(run).unwrap();
        assert_eq!(photos.len(), 3);
        for photo in photos {
            read_sidecar(&photo).unwrap();
            // The next clear and its undo work, whatever the kill left.
            let before = write_mark_keeping(&photo, None).unwrap();
            put_back(&photo, &before).unwrap();
        }
        Vec::new()
    }
}

#[test]
fn a_killed_clear_or_undo_leaves_each_sidecar_as_it_was_or_cleared() {
    let test = "a_killed_clear_or_undo_leaves_each_sidecar_as_it_was_or_cleared";
    kill_often(&Clear, module_path!(), test, FEW);
}

#[test]
#[ignore = "kills Clear marks and its undo 10,000 times, or as many as CERNO_KILLS says"]
fn many_killed_clears() {
    kill_often(&Clear, module_path!(), "many_killed_clears", many());
}
