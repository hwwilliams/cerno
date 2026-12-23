//! Cerno's log file (D-140 to D-145): one file a day, in the system's folder for logs.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::folders::absolute;

/// How many days of logs are kept, besides today's (D-141).
pub const KEEP_DAYS: i64 = 14;

/// How big all the log files together can grow, in bytes (D-141).
pub const MOST_BYTES: u64 = 50_000_000;

/// Where the logs go (D-140). That is `~/Library/Logs/Cerno` on macOS, and on Linux
/// `$XDG_STATE_HOME/cerno/logs`, or `~/.local/state/cerno/logs` when that isn't set. None when
/// there is no home folder.
pub fn default_folder() -> Option<PathBuf> {
    folder_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn folder_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let home = || absolute(&var, "HOME");
    if macos {
        return Some(home()?.join("Library/Logs/Cerno"));
    }
    let state = absolute(&var, "XDG_STATE_HOME").or_else(|| Some(home()?.join(".local/state")))?;
    Some(state.join("cerno/logs"))
}

/// The name of the log file for `day`, such as `cerno-2027-01-05.log`.
pub fn file_name(day: NaiveDate) -> String {
    format!("cerno-{}.log", day.format("%Y-%m-%d"))
}

/// The day of a log file named by `file_name`. None for any other name.
fn day_of(name: &str) -> Option<NaiveDate> {
    let date = name.strip_prefix("cerno-")?.strip_suffix(".log")?;
    let day = NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()?;
    // The parser also takes a sign and one-digit months, which `file_name` never writes.
    (file_name(day) == name).then_some(day)
}

/// The log files in `folder`, oldest first, with their days and sizes. Other files are left out,
/// and so is one that another copy of Cerno deletes while this reads the folder.
fn log_files(folder: &Path) -> io::Result<Vec<(NaiveDate, PathBuf, u64)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(day) = entry.file_name().to_str().and_then(day_of) else {
            continue;
        };
        let meta = match entry.metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            meta => meta?,
        };
        if meta.is_file() {
            files.push((day, entry.path(), meta.len()));
        }
    }
    files.sort();
    Ok(files)
}

/// The newest log file in `folder`, which a crash report reads from. None when there is none.
pub fn newest(folder: &Path) -> Option<PathBuf> {
    log_files(folder).ok()?.pop().map(|(_, path, _)| path)
}

/// Deletes the log files in `folder` that are more than `KEEP_DAYS` older than `today`, and those
/// dated after it, which only a wrong clock can leave. Then deletes the oldest of the rest until
/// all of them together are under `MOST_BYTES` (D-141). Today's file is never deleted. Gives how
/// many bytes the files left hold. A file that can't be deleted is passed over, and counts.
pub fn clean(folder: &Path, today: NaiveDate) -> io::Result<u64> {
    clean_to(folder, today, MOST_BYTES - 1)
}

/// Cleans up as `clean` does, until the files hold at most `most` bytes.
fn clean_to(folder: &Path, today: NaiveDate, most: u64) -> io::Result<u64> {
    let mut kept = Vec::new();
    for (day, path, size) in log_files(folder)? {
        let age = (today - day).num_days();
        if !(0..=KEEP_DAYS).contains(&age) && remove(&path) {
            continue;
        }
        kept.push((day, path, size));
    }
    let mut total: u64 = kept.iter().map(|(_, _, size)| size).sum();
    for (day, path, size) in kept {
        if total <= most || day >= today {
            break;
        }
        if remove(&path) {
            total -= size;
        }
    }
    Ok(total)
}

/// Deletes the log file at `path`, and says whether it's gone. One already gone counts as
/// deleted. Another failure is reported on the terminal, by the file's name alone.
fn remove(path: &Path) -> bool {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            eprintln!("cerno: can't delete the old log {name}: {e}");
            false
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;

    use crate::folders::tests::vars;

    fn day(text: &str) -> NaiveDate {
        NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap()
    }

    /// Makes a log file for `day` in `folder` that seems `size` bytes long, without writing them.
    fn log_of(folder: &Path, day: NaiveDate, size: u64) -> PathBuf {
        let path = folder.join(file_name(day));
        File::create(&path).unwrap().set_len(size).unwrap();
        path
    }

    #[test]
    fn the_logs_live_in_the_systems_folder_for_them() {
        let home = vars(&[("HOME", "/home/u")]);
        let linux = folder_from(false, home);
        assert_eq!(
            linux,
            Some(PathBuf::from("/home/u/.local/state/cerno/logs"))
        );
        let mac = folder_from(true, home);
        assert_eq!(mac, Some(PathBuf::from("/home/u/Library/Logs/Cerno")));
        let xdg = vars(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/state")]);
        let linux = folder_from(false, xdg);
        assert_eq!(linux, Some(PathBuf::from("/state/cerno/logs")));
        assert_eq!(folder_from(true, xdg), mac);
        // A relative XDG path is ignored, and a relative home counts as none.
        let relative = vars(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "state")]);
        assert_eq!(
            folder_from(false, relative),
            Some(PathBuf::from("/home/u/.local/state/cerno/logs"))
        );
        assert_eq!(folder_from(true, vars(&[("HOME", "u")])), None);
        assert_eq!(folder_from(false, vars(&[])), None);
    }

    #[test]
    fn each_day_has_a_file_named_for_it() {
        let name = file_name(day("2027-01-05"));
        assert_eq!(name, "cerno-2027-01-05.log");
        assert_eq!(day_of(&name), Some(day("2027-01-05")));
        for other in [
            "cerno-2027-1-5.log",
            "cerno-12027-01-05.log",
            "cerno-2027-01-05.log.bak",
            "cerno-2027-02-30.log",
            "cerno-+2027-1-05.log",
            "cerno-+202-01-05.log",
            "notes.txt",
        ] {
            assert_eq!(day_of(other), None, "{other}");
        }
    }

    #[test]
    fn logs_older_than_14_days_are_deleted() {
        let tmp = tempfile::tempdir().unwrap();
        let today = day("2027-01-20");
        let at = |days| log_of(tmp.path(), today - chrono::Days::new(days), 10);
        let (twenty, fifteen, fourteen, one, now) = (at(20), at(15), at(14), at(1), at(0));
        // Only a wrong clock leaves a file dated after today.
        let ahead = log_of(tmp.path(), today + chrono::Days::new(1), 10);
        let notes = tmp.path().join("notes.txt");
        fs::write(&notes, "kept").unwrap();
        // A folder with a log's name isn't a log.
        let folder = tmp.path().join(file_name(day("2026-01-01")));
        fs::create_dir(&folder).unwrap();

        assert_eq!(clean(tmp.path(), today).unwrap(), 30);
        assert!(!twenty.exists() && !fifteen.exists() && !ahead.exists());
        assert!(fourteen.exists() && one.exists() && now.exists());
        assert!(notes.exists() && folder.exists());
    }

    #[test]
    fn the_oldest_logs_go_until_all_are_under_50_mb() {
        let tmp = tempfile::tempdir().unwrap();
        let today = day("2027-01-20");
        let at =
            |days, mb: u64| log_of(tmp.path(), today - chrono::Days::new(days), mb * 1_000_000);
        let (three, two, one, now) = (at(3, 10), at(2, 20), at(1, 20), at(0, 20));

        assert_eq!(clean(tmp.path(), today).unwrap(), 40_000_000);
        assert!(!three.exists() && !two.exists());
        assert!(one.exists() && now.exists());

        // Today's file stays even when it alone is over.
        File::create(&now).unwrap().set_len(MOST_BYTES + 1).unwrap();
        assert_eq!(clean(tmp.path(), today).unwrap(), MOST_BYTES + 1);
        assert!(!one.exists() && now.exists());
    }

    #[test]
    fn a_log_that_cant_be_deleted_is_passed_over() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let today = day("2027-01-20");
        let old = log_of(tmp.path(), day("2026-12-01"), 10);
        log_of(tmp.path(), today, 5);
        // A folder that can't be written to holds on to its files.
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let total = clean(tmp.path(), today);
        fs::set_permissions(tmp.path(), fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(total.unwrap(), 15);
        assert!(old.exists());
    }

    #[test]
    fn the_newest_log_is_found_by_its_day() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(newest(tmp.path()), None);
        assert_eq!(newest(&tmp.path().join("missing")), None);
        log_of(tmp.path(), day("2026-12-31"), 0);
        let new = log_of(tmp.path(), day("2027-01-02"), 0);
        log_of(tmp.path(), day("2027-01-01"), 0);
        assert_eq!(newest(tmp.path()), Some(new));
    }
}
