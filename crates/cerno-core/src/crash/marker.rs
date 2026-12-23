//! The marker that tells the next start how the last Cerno ended (D-156 to D-158).
//!
//! Each Cerno with a window keeps a marker in the crashes folder and holds a lock on it. The
//! system drops the lock when the process ends, so a marker that no one holds belongs to a Cerno
//! that has gone.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, ThreadId};

use super::report_key;

/// The start of a marker's name. The process ID follows.
const RUNNING: &str = ".running-";

/// The start of a marker's name while it's made, before it's locked.
const STARTING: &str = ".starting-";

/// The line a normal close adds to a marker that lists a report.
const CLOSED: &str = "closed";

/// The start of the line that names a report.
const REPORT: &str = "report ";

/// How the last Cerno ended, when that needs a warning (D-158). Of several, the first of these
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
    path: PathBuf,
    /// Open while Cerno runs, with the lock on it.
    file: File,
    /// The thread that began the marker, whose panic closes Cerno.
    main: ThreadId,
    wrote_report: AtomicBool,
    main_panicked: AtomicBool,
    finished: AtomicBool,
}

impl Marker {
    /// Makes this Cerno's marker in `folder`, locked, and makes the folder first when it isn't
    /// there. Call it on the main thread, after `last_ending`, which would take this Cerno's
    /// marker for an old one with the same process ID.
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
        let locked = file.try_lock().map_err(|e| match e {
            TryLockError::Error(e) => e,
            TryLockError::WouldBlock => io::ErrorKind::WouldBlock.into(),
        });
        if let Err(e) = locked.and_then(|()| fs::rename(&starting, &path)) {
            let _ = fs::remove_file(&starting);
            return Err(e);
        }
        Ok(Marker {
            path,
            file,
            main: thread::current().id(),
            wrote_report: AtomicBool::new(false),
            main_panicked: AtomicBool::new(false),
            finished: AtomicBool::new(false),
        })
    }

    /// Notes a panic on the thread `thread`. A panic on the main thread closes Cerno, so a close
    /// that may still follow it doesn't count as normal.
    pub fn note_panic(&self, thread: ThreadId) {
        if thread == self.main {
            self.main_panicked.store(true, Ordering::Relaxed);
        }
    }

    /// Notes the report named `name`.
    pub fn note_report(&self, name: &str) {
        self.wrote_report.store(true, Ordering::Relaxed);
        // A file opened to append takes each write whole, and needs no lock of Cerno's.
        if let Err(e) = (&self.file).write_all(format!("{REPORT}{name}\n").as_bytes()) {
            eprintln!("cerno: can't note the crash report in the marker: {e}");
        }
    }

    /// Ends the marker for a normal close (D-157). It's deleted, or marked closed when it lists a
    /// report. After a panic on the main thread it stays as it is. A second call does nothing.
    pub fn finish(&self) {
        if self.finished.swap(true, Ordering::Relaxed) || self.main_panicked.load(Ordering::Relaxed)
        {
            return;
        }
        let done = if self.wrote_report.load(Ordering::Relaxed) {
            (&self.file).write_all(format!("{CLOSED}\n").as_bytes())
        } else {
            fs::remove_file(&self.path)
        };
        if let Err(e) = done {
            eprintln!("cerno: can't end the marker, so the next start may warn: {e}");
        }
    }
}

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
        if !marker && !name.starts_with(STARTING) {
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
        let read = file.read_to_string(&mut text);
        let _ = fs::remove_file(entry.path());
        // A marker still being made belongs to a Cerno that ended before its window opened.
        if marker {
            let text = if read.is_ok() { text } else { String::new() };
            endings.extend(ending(folder, &text));
        }
    }
    // Of two with the same rank, the one with the newer report.
    let newest = |ending: &Ending| {
        ending
            .report()
            .and_then(|path| report_key(&file_name(path)))
    };
    endings
        .into_iter()
        .min_by_key(|ending| (ending.rank(), std::cmp::Reverse(newest(ending))))
}

/// How the Cerno whose marker holds `text` ended. Its newest report that's still in `folder`
/// stands for it.
fn file_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or_default()
        .to_string_lossy()
        .into_owned()
}

fn ending(folder: &Path, text: &str) -> Option<Ending> {
    let closed = text.lines().any(|line| line == CLOSED);
    let report = text
        .lines()
        .filter_map(|line| line.strip_prefix(REPORT))
        .filter_map(|name| Some((report_key(name)?, name)))
        .map(|(key, name)| (key, folder.join(name)))
        .filter(|(_, path)| path.is_file())
        .max()
        .map(|(_, path)| path);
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

    use crate::crash::hook::tests::{child_folder, run_child};
    use crate::crash::{Reports, reports};
    use crate::log_file::Homes;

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
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("crashes");
        let marker = Marker::begin(&folder).unwrap();
        let name = format!(".running-{}", std::process::id());
        assert_eq!(marker_names(&folder), [name.clone()]);
        // Another start, such as one with `--new-window`, finds it locked.
        assert_eq!(last_ending(&folder), None);
        assert_eq!(marker_names(&folder), [name]);
        marker.finish();
        assert!(marker_names(&folder).is_empty());
        marker.finish();
        assert_eq!(last_ending(&folder), None);
    }

    #[test]
    fn a_marker_with_no_close_is_a_cerno_that_didnt_close_properly() {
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
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (report(tmp.path(), 1), report(tmp.path(), 2));
        let other_thread = thread::spawn(|| thread::current().id()).join().unwrap();

        let marker = Marker::begin(tmp.path()).unwrap();
        marker.note_panic(other_thread);
        marker.note_report(&second);
        marker.note_report(&first);
        marker.finish();
        drop(marker);
        let newest = tmp.path().join(&second);
        assert_eq!(
            last_ending(tmp.path()),
            Some(Ending::HitError(newest.clone()))
        );

        // A panic on the main thread is no normal close, even when a close follows.
        let marker = Marker::begin(tmp.path()).unwrap();
        marker.note_report(&first);
        marker.note_report(&second);
        marker.note_panic(thread::current().id());
        marker.finish();
        drop(marker);
        assert_eq!(last_ending(tmp.path()), Some(Ending::ClosedOnError(newest)));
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
        let tmp = tempfile::tempdir().unwrap();
        let (first, second) = (report(tmp.path(), 1), report(tmp.path(), 2));
        let write =
            |id: u32, text: String| fs::write(tmp.path().join(format!(".running-{id}")), text);
        write(1, format!("report {first}\nclosed\n")).unwrap();
        write(2, String::new()).unwrap();
        assert_eq!(last_ending(tmp.path()), Some(Ending::NotClosed));
        write(1, format!("report {first}\nclosed\n")).unwrap();
        write(2, String::new()).unwrap();
        write(3, format!("report {second}\n")).unwrap();
        write(4, format!("report {first}\n")).unwrap();
        let worst = Ending::ClosedOnError(tmp.path().join(&second));
        assert_eq!(last_ending(tmp.path()), Some(worst));
        assert!(marker_names(tmp.path()).is_empty());
        // A marker that was never locked and named is deleted, and counts for nothing.
        fs::write(tmp.path().join(".starting-4"), "").unwrap();
        assert_eq!(last_ending(tmp.path()), None);
        assert!(marker_names(tmp.path()).is_empty());
        assert_eq!(last_ending(&tmp.path().join("gone")), None);
    }

    #[test]
    fn a_cerno_that_is_killed_leaves_its_marker() {
        if let Some(folder) = child_folder() {
            let _marker = Marker::begin(&folder.join("crashes")).unwrap();
            // As `kill -9` would, with nothing run on the way out.
            std::process::abort();
        }
        let tmp = tempfile::tempdir().unwrap();
        let ended = run_child(
            module_path!(),
            "a_cerno_that_is_killed_leaves_its_marker",
            tmp.path(),
        );
        assert!(!ended.success);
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
                system: String::new(),
                marker: Some(marker.clone()),
            }
            .install();
            let loader = thread::Builder::new().name("loader".into());
            assert!(
                loader
                    .spawn(|| panic!("on a loader"))
                    .unwrap()
                    .join()
                    .is_err()
            );
            if folder.join(".main").exists() {
                panic!("on the main thread");
            }
            marker.finish();
            return;
        }
        for (main, ending) in [(false, "HitError"), (true, "ClosedOnError")] {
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
            assert!(format!("{found:?}").starts_with(ending), "{found:?}");
        }
    }
}
