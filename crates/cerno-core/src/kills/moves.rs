//! Kills during a move that takes more than one rename: on a disk that can neither rename without
//! replacing nor give a file a second name (#549), and to another disk, where the original goes
//! through a hidden folder to be deleted (#548).

use std::fs;
use std::path::Path;

use super::{Write, kill_tests, tiny_jpeg};
use crate::crash::{child_folder, run_child};
use crate::file::hooks;
use crate::preview::tests::raf_with;
use crate::sidecar::tests::photo;
use crate::{Mark, Scan, Turn, move_photo, scan_folder, turn_photo, write_mark};

/// The photos that are moved, by their base names.
const PHOTOS: [&str; 3] = ["a", "b", "c"];

/// The folder the photos are in, and the one they move to.
const SHOOT: &str = "shoot";
const PICKS: &str = "picks";

/// What is added to each file, so a move that copies it takes long enough to be killed partway.
const LARGE: usize = 4 << 20;

/// The contents of a photo's file, each unlike the others'.
fn contents(base: &str, ext: &str) -> Vec<u8> {
    let jpeg = tiny_jpeg();
    let mut bytes = match ext {
        "raf" => raf_with(&jpeg),
        _ => jpeg,
    };
    bytes.extend_from_slice(format!("{base}.{ext}").as_bytes());
    bytes.resize(bytes.len() + LARGE, 7);
    bytes
}

/// Makes three RAF+JPEG pairs in `run/shoot`, each marked to move to `to`.
fn shoot(run: &Path, to: &str) {
    let shoot = run.join(SHOOT);
    fs::create_dir(&shoot).unwrap();
    for base in PHOTOS {
        for ext in ["raf", "jpg"] {
            fs::write(shoot.join(format!("{base}.{ext}")), contents(base, ext)).unwrap();
        }
        write_mark(&photo(&shoot, base), Some(&Mark::Move(to.to_owned()))).unwrap();
    }
    // Its sidecar holds the turn too, so one is written where it goes.
    turn_photo(&photo(&shoot, PHOTOS[0]), Turn::Right).unwrap();
}

/// Moves three photos on a disk where Cerno has no safe rename (#549).
struct PlainRenames;

impl Write for PlainRenames {
    fn setup(&self, run: &Path) {
        shoot(run, "~/picks");
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        hooks::NO_SAFE_RENAME.set(true);
        for photo in scan_folder(&run.join(SHOOT)).unwrap() {
            move_photo(&photo, "~/picks", Some(run)).unwrap();
            step();
        }
        hooks::NO_SAFE_RENAME.set(false);
    }

    fn leftover(&self, run: &Path, file: &Path) -> Option<&'static str> {
        // Cerno takes the new name with an empty file, and then renames the photo's file over it.
        let waiting = file.parent()? == run.join(PICKS)
            && fs::metadata(file).ok()?.len() == 0
            && run.join(SHOOT).join(file.file_name()?).exists();
        waiting.then_some("an empty file at a new name, with the file still under its old one")
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        for base in PHOTOS {
            for ext in ["raf", "jpg"] {
                let name = format!("{base}.{ext}");
                let whole = [SHOOT, PICKS].iter().any(|folder| {
                    fs::read(run.join(folder).join(&name)).ok() == Some(contents(base, ext))
                });
                assert!(whole, "{name} isn't whole anywhere");
            }
        }
        Vec::new()
    }
}

kill_tests!(
    PlainRenames,
    a_killed_move_with_no_safe_rename_leaves_no_part_of_a_photo,
    many_killed_moves_with_no_safe_rename,
    "kills a move with no safe rename as many times as CERNO_KILLS says"
);

/// Kills Cerno just as an original that it copied to another disk is hidden, to be deleted (#548).
#[cfg(target_os = "linux")]
#[test]
fn a_photo_left_in_a_hidden_folder_comes_back_at_the_next_scan() {
    if let Some(run) = child_folder() {
        hooks::on_hide(|_| {
            // As `kill -9` does, with nothing run on the way out.
            let me = rustix::process::getpid();
            rustix::process::kill_process(me, rustix::process::Signal::KILL).unwrap();
        });
        let photos = scan_folder(&run.join(SHOOT)).unwrap();
        let moved = move_photo(&photos[0], "~/disk/picks", Some(&run));
        panic!("the move wasn't killed: {moved:?}");
    }
    let tmp = tempfile::tempdir().unwrap();
    let run = tmp.path();
    let disk = crate::file::tests::folder_on_another_disk();
    std::os::unix::fs::symlink(disk.path(), run.join(super::DISK)).unwrap();
    shoot(run, "~/disk/picks");
    let ended = run_child(
        module_path!(),
        "a_photo_left_in_a_hidden_folder_comes_back_at_the_next_scan",
        run,
    );
    assert_eq!(ended.signal, Some(9), "{}", ended.stderr);
    let shoot = run.join(SHOOT);
    let gone = |shoot: &Path| {
        let names = PHOTOS.map(|base| ["raf", "jpg"].map(|ext| (base, ext)));
        (names.as_flattened().iter())
            .filter(|(base, ext)| !shoot.join(format!("{base}.{ext}")).exists())
            .count()
    };
    assert_eq!(gone(&shoot), 1, "the kill left one file hidden");

    let mut scan = Scan::watch(shoot.clone(), || {});
    while scan.wait() {}

    assert_eq!(gone(&shoot), 0, "the scan didn't bring it back");
    for base in PHOTOS {
        for ext in ["raf", "jpg"] {
            let bytes = fs::read(shoot.join(format!("{base}.{ext}"))).unwrap();
            assert_eq!(bytes, contents(base, ext), "{base}.{ext}");
        }
    }
    let hidden = fs::read_dir(&shoot)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .filter(|name| name.to_string_lossy().starts_with(".cerno-"))
        .count();
    assert_eq!(hidden, 0, "the hidden folder is still there");
    let photos = scan.scanned().tree().unwrap().photos().len();
    assert_eq!(photos, PHOTOS.len(), "the scan shows every photo");
}
