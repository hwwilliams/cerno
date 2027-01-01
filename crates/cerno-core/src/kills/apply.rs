//! Kills during Apply: photos moved to a folder and sent to the trash, on one disk and to another.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use super::{DISK, Write, kill_tests, tiny_jpeg};
use crate::preview::tests::raf_with;
use crate::sidecar::tests::photo;
use crate::{
    Mark, Scan, Trash, Turn, move_photo, read_mark, scan_folder, trash_photo, turn_photo,
    write_mark,
};

/// The photos that are moved, those sent to the trash, and one with no mark, by their base names.
const MOVED: [&str; 3] = ["m1", "m2", "m3"];
const TRASHED: [&str; 3] = ["d1", "d2", "d3"];
const KEPT: &str = "k1";
const ALL: [&str; 7] = ["m1", "m2", "m3", "d1", "d2", "d3", KEPT];

/// A moved photo that is also turned, so its sidecar moves with it. The others' sidecars hold only the
/// move mark, so they're deleted once it's taken out (D-42).
const TURNED: &str = "m1";

/// The folder the photos are in.
const SHOOT: &str = "shoot";

/// Applies the marks of seven RAF+JPEG pairs in `run/shoot`. Three move, three go to the trash, and one
/// has no mark. With `other_disk`, the move target and the trash are on another disk.
struct Apply {
    other_disk: bool,
}

impl Apply {
    /// The folder in the run that the photos move to, and the trash.
    fn place(&self) -> &'static str {
        if self.other_disk { DISK } else { "." }
    }

    /// The move target, as a mark holds it. The run is the home folder, so the mark holds no path that
    /// changes from one kill to the next.
    fn target(&self) -> String {
        format!("~/{}/picks", self.place())
    }

    fn trash(&self, run: &Path) -> PathBuf {
        run.join(self.place()).join("trash")
    }

    /// The folders a photo's files can be in: its own, the move target and the trash.
    fn places(&self, run: &Path) -> [PathBuf; 3] {
        [
            run.join(SHOOT),
            run.join(self.place()).join("picks"),
            self.trash(run).join("files"),
        ]
    }

    /// Applies each photo's mark. Errors are passed to `failed`.
    fn apply(&self, run: &Path, failed: &mut dyn FnMut(std::io::Error), step: &mut dyn FnMut()) {
        let trash = Trash::in_folder(self.trash(run));
        for photo in scan_folder(&run.join(SHOOT)).unwrap() {
            let done = match read_mark(&photo).unwrap() {
                Some(Mark::Delete) => trash_photo(&photo, &trash),
                Some(Mark::Move(to)) => move_photo(&photo, &to, Some(run)).map(|_| ()),
                None => continue,
            };
            if let Err(e) = done {
                failed(e);
            }
            step();
        }
    }

    /// Checks that each photo's RAF and JPEG are still in one of its `places`, and that those still in
    /// its own folder have their mark. Gives what a kill left.
    fn find_all(&self, run: &Path) -> Vec<&'static str> {
        let places = self.places(run);
        let trashed = self.trashed(run);
        let mut left = Vec::new();
        for base in ALL {
            let found = |ext: &str| -> Vec<&PathBuf> {
                let name = format!("{base}.{ext}");
                let mut found: Vec<&PathBuf> = places[..2]
                    .iter()
                    .filter(|place| place.join(&name).exists())
                    .collect();
                if trashed.contains(&name) {
                    found.push(&places[2]);
                }
                found
            };
            let (raf, jpg) = (found("raf"), found("jpg"));
            assert!(!raf.is_empty() && !jpg.is_empty(), "{base} has lost a file");
            if raf.len() > 1 || jpg.len() > 1 {
                left.push("a copy of a photo's file in two folders");
            }
            if !raf.iter().any(|place| jpg.contains(place)) {
                left.push("a pair split between two folders");
            }
            if base == KEPT {
                continue;
            }
            // The sidecar goes last, so a file still in the photo's folder keeps its mark. The new
            // sidecar comes first, so a file in the move target has the turn.
            let sidecars = found("xmp");
            let (shoot, picks) = (&places[0], &places[1]);
            if raf.contains(&shoot) || jpg.contains(&shoot) {
                assert!(sidecars.contains(&shoot), "{base} has lost its mark");
            }
            if base == TURNED && (raf.contains(&picks) || jpg.contains(&picks)) {
                assert!(sidecars.contains(&picks), "{base} has lost its turn");
            }
            if sidecars
                .iter()
                .any(|place| !raf.contains(place) && !jpg.contains(place))
            {
                left.push("a sidecar without its photo");
            }
        }
        left
    }

    /// The names that the files in the trash had in the photos' folder. A file's name in the trash may
    /// have a number added, when a note that a kill left has its name, so its note says what it was.
    fn trashed(&self, run: &Path) -> BTreeSet<String> {
        let trash = self.trash(run);
        let notes = fs::read_dir(trash.join("info")).into_iter().flatten();
        let notes = notes.map(|note| note.unwrap().path());
        let whole =
            notes.filter(|note| trash.join("files").join(note.file_stem().unwrap()).exists());
        let from = format!("/{SHOOT}/");
        whole
            .filter_map(|note| {
                let text = fs::read_to_string(note).unwrap_or_default();
                let path = text.lines().find_map(|line| line.strip_prefix("Path="))?;
                Some(path.rsplit_once(&from)?.1.to_owned())
            })
            .collect()
    }
}

/// The start of a note in the trash, up to its time.
const NOTE_TIME: &[u8] = b"\nDeletionDate=";

impl Write for Apply {
    fn setup(&self, run: &Path) {
        let shoot = run.join(SHOOT);
        fs::create_dir(&shoot).unwrap();
        let jpeg = tiny_jpeg();
        let raf = raf_with(&jpeg);
        for base in ALL {
            fs::write(shoot.join(format!("{base}.raf")), &raf).unwrap();
            fs::write(shoot.join(format!("{base}.jpg")), &jpeg).unwrap();
        }
        for base in MOVED {
            write_mark(&photo(&shoot, base), Some(&Mark::Move(self.target()))).unwrap();
        }
        for base in TRASHED {
            write_mark(&photo(&shoot, base), Some(&Mark::Delete)).unwrap();
        }
        turn_photo(&photo(&shoot, TURNED), Turn::Right).unwrap();
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        self.apply(run, &mut |e| panic!("{e}"), step);
    }

    fn normal(&self, file: &Path, bytes: Vec<u8>) -> Vec<u8> {
        if file.extension().is_none_or(|ext| ext != "trashinfo") {
            return bytes;
        }
        // A note in the trash holds the time the file went there, and where it was. That path starts
        // with the run's folder, and each kill has a folder of its own.
        let from = format!("/{SHOOT}/");
        let text = String::from_utf8_lossy(&bytes);
        let lines = text.split_inclusive('\n').map(|line| {
            let whole = line.ends_with('\n');
            match line.split_once('=') {
                Some(("DeletionDate", _)) if whole => "DeletionDate=<time>\n".to_owned(),
                Some(("Path", path)) if whole => match path.rsplit_once(&from) {
                    Some((_, name)) => format!("Path=<run>{from}{name}"),
                    None => line.to_owned(),
                },
                _ => line.to_owned(),
            }
        });
        lines.collect::<String>().into_bytes()
    }

    fn leftover(&self, run: &Path, file: &Path) -> Option<&'static str> {
        // A note is written in place, before its file goes to the trash.
        let name = file.file_name()?.to_str()?.strip_suffix(".trashinfo")?;
        let gone = !self.trash(run).join("files").join(name).exists();
        (file.parent()? == self.trash(run).join("info") && gone)
            .then_some("a half-written note in the trash, without its file")
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        let mut left = self.find_all(run);
        // Every file in the trash has its note, or no trash would show it.
        let trash = self.trash(run);
        for file in fs::read_dir(trash.join("files")).into_iter().flatten() {
            let name = file.unwrap().file_name();
            if name.to_string_lossy().starts_with(".cerno-") {
                continue;
            }
            let note = trash
                .join("info")
                .join(format!("{}.trashinfo", name.display()));
            let text = fs::read_to_string(&note).unwrap_or_default();
            let time = String::from_utf8_lossy(NOTE_TIME);
            assert!(
                text.ends_with('\n') && text.contains(&*time),
                "{note:?}: {text:?}"
            );
        }
        for note in fs::read_dir(trash.join("info")).into_iter().flatten() {
            let name = note.unwrap().file_name();
            let name = name.to_string_lossy();
            let file = name.strip_suffix(".trashinfo").unwrap();
            if !trash.join("files").join(file).exists() {
                left.push("a note in the trash without its file");
            }
        }
        // The next scan brings back what the kill left hidden (#548).
        let mut scan = Scan::watch(run.join(SHOOT), || {});
        while scan.wait() {}
        assert_eq!(scan.take_left_hidden(), Vec::<PathBuf>::new());
        self.find_all(run);
        // Applying again loses no file, whatever the kill left. Each photo that the kill left whole in
        // its folder goes, and only one that it left in two places may stay.
        let picks = &self.places(run)[1];
        let trashed = self.trashed(run);
        let shoot = run.join(SHOOT);
        let whole: Vec<&str> = (MOVED.iter().chain(&TRASHED).copied())
            .filter(|base| {
                let names = ["raf", "jpg", "xmp"].map(|ext| format!("{base}.{ext}"));
                names.iter().all(|name| shoot.join(name).exists())
                    && !names
                        .iter()
                        .any(|name| picks.join(name).exists() || trashed.contains(name))
            })
            .collect();
        self.apply(run, &mut |_| {}, &mut || {});
        self.find_all(run);
        for base in whole {
            let file = shoot.join(format!("{base}.jpg"));
            assert!(!file.exists(), "{base} wasn't applied again");
        }
        left
    }

    fn other_disk(&self) -> bool {
        self.other_disk
    }
}

kill_tests!(
    Apply { other_disk: false },
    a_killed_apply_loses_no_photo,
    many_killed_applies,
    "kills Apply as many times as CERNO_KILLS says"
);

kill_tests!(
    Apply { other_disk: true },
    a_killed_apply_to_another_disk_loses_no_photo,
    many_killed_applies_to_another_disk,
    "kills Apply to another disk as many times as CERNO_KILLS says"
);
