//! The marker that tells the next start how the last Cerno ended (D-156 to D-159).
//!
//! Each Cerno with a window keeps a marker in the crashes folder and holds a lock on it. The
//! system drops the lock when the process ends, so a marker that no one holds belongs to a Cerno
//! that has gone.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use super::report_key;

/// The start of a marker's name. The process ID follows.
const RUNNING: &str = ".running-";

/// The start of a marker's name while it's made, before it's locked.
const STARTING: &str = ".starting-";

/// The line a normal close adds to a marker that lists a report.
const CLOSED: &str = "closed";

/// The start of the line that names a report.
const REPORT: &str = "report ";

/// How the last Cerno ended, when that needs a warning (D-159). Of several, the first of these
/// that applies wins.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ending {
    /// It closed on an error, and wrote this report.
    ClosedOnError(PathBuf),
    /// It didn't close properly, and wrote no report.
    NotClosed,
    /// It closed normally, after an error on another thread that wrote this report.
    HitError(PathBuf),
}

impl Ending {
    /// The report that the warning's Show in folder button selects.
    pub fn report(&self) -> Option<&Path> {
        match self {
            Ending::ClosedOnError(report) | Ending::HitError(report) => Some(report),
            Ending::NotClosed => None,
        }
    }

    /// Where it comes in the order that picks one of several.
    fn rank(&self) -> u8 {
        match self {
            Ending::ClosedOnError(_) => 0,
            Ending::NotClosed => 1,
            Ending::HitError(_) => 2,
        }
    }
}

/// The marker of the Cerno that runs now.
#[derive(Debug)]
pub struct Marker {
    /// Open while Cerno runs, with the lock on it.
    file: File,
    finished: AtomicBool,
}

impl Marker {
    /// Makes this Cerno's marker in `folder`, locked, and makes the folder first when it isn't
    /// there. Call it after `last_ending`, which would take this Cerno's marker for an old one
    /// with the same process ID.
    pub fn begin(folder: &Path) -> io::Result<Marker> {
        fs::create_dir_all(folder)?;
        let id = std::process::id();
        let starting = folder.join(format!("{STARTING}{id}"));
        let path = folder.join(format!("{RUNNING}{id}"));
        // It gets its name once it's locked, so another start never reads it unlocked.
        let _ = fs::remove_file(&starting);
        let file = OpenOptions::new()
            .append(true)
            .create_new(true)
            .open(&starting)?;
        let locked = file.try_lock().map_err(io::Error::from);
        if let Err(e) = locked.and_then(|()| fs::rename(&starting, &path)) {
            let _ = fs::remove_file(&starting);
            return Err(e);
        }
        Ok(Marker {
            file,
            finished: AtomicBool::new(false),
        })
    }

    /// Notes the report named `name`. One noted after `finish` still counts.
    pub fn note_report(&self, name: &str) {
        self.write(&format!("{REPORT}{name}\n"));
    }

    /// Marks the marker closed, for a normal close (D-157). The next start deletes it. A second
    /// call does nothing.
    pub fn finish(&self) {
        if !self.finished.swap(true, Ordering::Relaxed) {
            self.write(&format!("{CLOSED}\n"));
        }
    }

    fn write(&self, line: &str) {
        // A file opened to append takes each write whole, and needs no lock of Cerno's.
        if let Err(e) = (&self.file).write_all(line.as_bytes()) {
            eprintln!("cerno: can't write to the marker, so the next start may warn wrongly: {e}");
        }
    }
}

/// How long a marker may stay half made before another start deletes it.
const STALE: Duration = Duration::from_secs(60);

/// How the Cernos whose markers are in `folder` ended, after reading and deleting each marker that
/// no running Cerno holds (D-156). None when they all closed normally without an error. A marker
/// that can't be read counts as one with no report.
pub fn last_ending(folder: &Path) -> Option<Ending> {
    let entries = fs::read_dir(folder).ok()?;
    let mut endings = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let marker = name.starts_with(RUNNING);
        // A marker still being made may be another start's, which is about to lock it. One left
        // for a minute belongs to a Cerno that ended before its window opened.
        let stale = || {
            let written = entry.metadata().and_then(|meta| meta.modified());
            written.is_ok_and(|time| time.elapsed().is_ok_and(|age| age > STALE))
        };
        if !marker && !(name.starts_with(STARTING) && stale()) {
            continue;
        }
        let Ok(mut file) = File::open(entry.path()) else {
            continue;
        };
        // A running Cerno holds its marker.
        if file.try_lock().is_err() {
            continue;
        }
        let mut text = String::new();
        if file.read_to_string(&mut text).is_err() {
            text.clear();
        }
        let _ = fs::remove_file(entry.path());
        if marker {
            endings.extend(ending(folder, &text));
        }
    }
    // Of two with the same rank, the one with the report written last.
    let written = |ending: &Ending| {
        let meta = fs::metadata(ending.report()?).ok()?;
        meta.modified().ok()
    };
    endings
        .into_iter()
        .min_by_key(|ending| (ending.rank(), std::cmp::Reverse(written(ending))))
}

/// How the Cerno whose marker holds `text` ended. The last report it noted that's still in
/// `folder` stands for it.
fn ending(folder: &Path, text: &str) -> Option<Ending> {
    let closed = text.lines().any(|line| line == CLOSED);
    let report = text
        .lines()
        .filter_map(|line| line.strip_prefix(REPORT))
        .filter(|name| report_key(name).is_some())
        .map(|name| folder.join(name))
        .rfind(|path| path.is_file());
    match (closed, report) {
        (false, Some(report)) => Some(Ending::ClosedOnError(report)),
        (false, None) => Some(Ending::NotClosed),
        (true, Some(report)) => Some(Ending::HitError(report)),
        (true, None) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;
    use std::thread;
    use std::time::SystemTime;

    use crate::crash::hook::tests::{child_folder, no_spawns, run_child};
    use crate::crash::{Reports, reports};
    use crate::log_file::Homes;
    use crate::system_info::{Details, Latest};

    fn marker_names(folder: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(folder)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|name| name.starts_with('.'))
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_running_cernos_marker_is_left_alone() {
        let _quiet = no_spawns();
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("crashes");
        let marker = Marker::begin(&folder).unwrap();
        let name = format!(".running-{}", std::process::id());
        assert_eq!(marker_names(&folder), std::slice::from_ref(&name));
        // Another start, such as one with `--new-window`, finds it locked.
        assert_eq!(last_ending(&folder), None);
        marker.finish();
        marker.finish();
        assert_eq!(last_ending(&folder), None);
        assert_eq!(marker_names(&folder), [name]);
        // Once this Cerno has gone, the next start deletes the closed marker.
        drop(marker);
        assert_eq!(last_ending(&folder), None);
        assert!(marker_names(&folder).is_empty());
    }

    #[test]
    fn a_marker_with_no_close_is_a_cerno_that_didnt_close_properly() {
        let _quiet = no_spawns();
        let tmp = tempfile::tempdir().unwrap();
        let marker = Marker::begin(tmp.path()).unwrap();
        // As the system does when the process ends.
        drop(marker);
        assert_eq!(last_ending(tmp.path()), Some(Ending::NotClosed));
        assert!(marker_names(tmp.path()).is_empty());
        assert_eq!(last_ending(tmp.path()), None);
    }

    /// Writes a report named for a time in 2027, and gives its name.
    fn report(folder: &Path, second: u32) -> String {
        let name = format!("crash-2027-01-05-1430{second:02}.txt");
        fs::write(folder.join(&name), "report").unwrap();
        name
    }

    #[test]
    fn the_reports_a_marker_lists_say_how_it_ended() {
        let _quiet = no_spawns();
        let tmp = tempfile::tempdir().unwrap();
        // The second is named for an earlier time, as after the clocks go back.
        let (first, second) = (report(tmp.path(), 2), report(tmp.path(), 1));
        let last = tmp.path().join(&second);

        let marker = Marker::begin(tmp.path()).unwrap();
        marker.note_report(&first);
        marker.note_report(&second);
        drop(marker);
        let ending = last_ending(tmp.path());
        assert_eq!(ending, Some(Ending::ClosedOnError(last.clone())));

        let marker = Marker::begin(tmp.path()).unwrap();
        marker.note_report(&first);
        marker.finish();
        // A report written while Cerno closes still counts.
        marker.note_report(&second);
        drop(marker);
        assert_eq!(last_ending(tmp.path()), Some(Ending::HitError(last)));
    }

    #[test]
    fn a_report_that_has_gone_leaves_only_the_marker() {
        let tmp = tempfile::tempdir().unwrap();
        let text = "report crash-2027-01-05-143001.txt\nreport ../../escape.txt\n";
        assert_eq!(ending(tmp.path(), text), Some(Ending::NotClosed));
        assert_eq!(ending(tmp.path(), &format!("{text}closed\n")), None);
        assert_eq!(ending(tmp.path(), ""), Some(Ending::NotClosed));
    }

    #[test]
    fn of_several_markers_the_worst_ending_wins() {
        let _quiet = no_spawns();
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (report(tmp.path(), 1), report(tmp.path(), 2));
        let later = SystemTime::now() + Duration::from_secs(10);
        let file = File::options().write(true).open(tmp.path().join(&first));
        file.unwrap().set_modified(later).unwrap();
        let write = |name: &str, text: String| fs::write(tmp.path().join(name), text).unwrap();
        write(".running-1", format!("report {first}\nclosed\n"));
        write(".running-2", String::new());
        assert_eq!(last_ending(tmp.path()), Some(Ending::NotClosed));
        write(".running-1", format!("report {first}\nclosed\n"));
        write(".running-2", String::new());
        write(".running-3", format!("report {second}\n"));
        write(".running-4", format!("report {first}\n"));
        // Of two that closed on an error, the one whose report was written last.
        let worst = Ending::ClosedOnError(tmp.path().join(&first));
        assert_eq!(last_ending(tmp.path()), Some(worst));
        assert!(marker_names(tmp.path()).is_empty());
    }

    #[test]
    fn a_half_made_marker_is_deleted_only_once_it_is_stale() {
        let _quiet = no_spawns();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(".starting-4");
        fs::write(&path, "").unwrap();
        // Another start may be about to lock it.
        assert_eq!(last_ending(tmp.path()), None);
        assert!(path.exists());
        let old = SystemTime::now() - STALE * 2;
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert_eq!(last_ending(tmp.path()), None);
        assert!(!path.exists());
        assert_eq!(last_ending(&tmp.path().join("gone")), None);
    }

    #[test]
    fn a_cerno_that_is_killed_leaves_its_marker() {
        if let Some(folder) = child_folder() {
            let _marker = Marker::begin(&folder.join("crashes")).unwrap();
            // As `kill -9` does, with nothing run on the way out and no core dump.
            let me = rustix::process::getpid();
            rustix::process::kill_process(me, rustix::process::Signal::KILL).unwrap();
        }
        let tmp = tempfile::tempdir().unwrap();
        let ended = run_child(
            module_path!(),
            "a_cerno_that_is_killed_leaves_its_marker",
            tmp.path(),
        );
        assert_eq!(ended.signal, Some(9));
        let folder = tmp.path().join("crashes");
        assert_eq!(last_ending(&folder), Some(Ending::NotClosed));
    }

    #[test]
    fn the_hook_lists_its_reports_in_the_marker() {
        if let Some(folder) = child_folder() {
            let crashes = folder.join("crashes");
            let marker = Arc::new(Marker::begin(&crashes).unwrap());
            Reports {
                folder: crashes,
                log_folder: None,
                homes: Homes::default(),
                system: Latest::new(Details::gather(None, None)),
                marker: Some(marker.clone()),
            }
            .install();
            let loader = thread::Builder::new().name("loader".into());
            let ended = loader.spawn(|| panic!("on a loader")).unwrap().join();
            assert!(ended.is_err());
            // A panic that isn't caught ends Cerno before anything calls `finish`.
            if folder.join(".main").exists() {
                panic!("on the main thread");
            }
            marker.finish();
            return;
        }
        for main in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            if main {
                fs::write(tmp.path().join(".main"), "").unwrap();
            }
            let name = "the_hook_lists_its_reports_in_the_marker";
            let ended = run_child(module_path!(), name, tmp.path());
            assert_eq!(ended.success, !main, "{}", ended.stderr);
            let crashes = tmp.path().join("crashes");
            let newest = reports(&crashes).unwrap().pop().unwrap();
            let found = last_ending(&crashes).unwrap();
            assert_eq!(found.report(), Some(newest.as_path()));
            match found {
                Ending::HitError(_) => assert!(!main),
                Ending::ClosedOnError(_) => assert!(main),
                Ending::NotClosed => panic!("the marker lists no report"),
            }
        }
    }
}
