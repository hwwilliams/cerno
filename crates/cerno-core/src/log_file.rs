//! Cerno's log file (D-140 to D-145): one file a day, in the system's folder for logs.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use chrono::NaiveDate;

use crate::folders::cerno_folder;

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
    if macos {
        let home = var("HOME").map(PathBuf::from).filter(|p| p.is_absolute())?;
        return Some(home.join("Library/Logs/Cerno"));
    }
    let state = cerno_folder(false, "", ".local/state", "XDG_STATE_HOME", var)?;
    Some(state.join("logs"))
}

/// The name of the log file for `day`, such as `cerno-2027-01-05.log`.
pub fn file_name(day: NaiveDate) -> String {
    format!("cerno-{}.log", day.format("%Y-%m-%d"))
}

/// The day of a log file named by `file_name`. None for any other name.
fn day_of(name: &str) -> Option<NaiveDate> {
    let date = name.strip_prefix("cerno-")?.strip_suffix(".log")?;
    // The parser would take a year of any length, and so names `file_name` never makes.
    if date.len() != "2027-01-05".len() {
        return None;
    }
    NaiveDate::parse_from_str(date, "%Y-%m-%d").ok()
}

/// The log files in `folder`, oldest first, with their days and sizes. Other files are left out.
fn log_files(folder: &Path) -> io::Result<Vec<(NaiveDate, PathBuf, u64)>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(day) = entry.file_name().to_str().and_then(day_of) else {
            continue;
        };
        let meta = entry.metadata()?;
        if meta.is_file() {
            files.push((day, entry.path(), meta.len()));
        }
    }
    files.sort();
    Ok(files)
}

/// The newest log file in `folder`, which a crash report reads from. None when there is none.
pub fn newest(folder: &Path) -> Option<PathBuf> {
    let files = log_files(folder).ok()?;
    files.into_iter().next_back().map(|(_, path, _)| path)
}

/// Deletes the log files in `folder` that are more than `KEEP_DAYS` older than `today`. Then
/// deletes the oldest of the rest until all of them together are under `MOST_BYTES` (D-141).
/// Today's file is never deleted. Gives how many bytes the files left hold.
pub fn clean(folder: &Path, today: NaiveDate) -> io::Result<u64> {
    clean_to(folder, today, MOST_BYTES - 1)
}

/// Cleans up as `clean` does, until the files hold at most `most` bytes.
fn clean_to(folder: &Path, today: NaiveDate, most: u64) -> io::Result<u64> {
    let mut kept = Vec::new();
    for (day, path, size) in log_files(folder)? {
        if (today - day).num_days() > KEEP_DAYS {
            remove(&path)?;
        } else {
            kept.push((day, path, size));
        }
    }
    let mut total: u64 = kept.iter().map(|(_, _, size)| size).sum();
    for (day, path, size) in kept {
        if total <= most || day >= today {
            break;
        }
        remove(&path)?;
        total -= size;
    }
    Ok(total)
}

/// Deletes the file at `path`. One already gone counts as deleted.
fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The home folders that a log line shows as `~` (D-144).
#[derive(Debug, Clone, Default)]
pub struct Homes {
    /// Each as text, longest first, without a `/` at the end.
    texts: Vec<String>,
}

impl Homes {
    /// `folders` as homes. The root folder is left out, since every path is inside it.
    pub fn new(folders: &[PathBuf]) -> Homes {
        let mut texts: Vec<String> = folders
            .iter()
            .filter_map(|home| Some(home.to_str()?.trim_end_matches('/').to_owned()))
            .filter(|home| !home.is_empty())
            .collect();
        texts.sort_by_key(|home| std::cmp::Reverse(home.len()));
        texts.dedup();
        Homes { texts }
    }

    /// The user's home folder, `$HOME`, and its real path when a link leads there. Empty
    /// when there is no home folder.
    pub fn of_user() -> Homes {
        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return Homes::default();
        };
        let real = fs::canonicalize(&home).ok().filter(|real| *real != home);
        let folders: Vec<PathBuf> = std::iter::once(home).chain(real).collect();
        Homes::new(&folders)
    }

    /// `text`, with each home shown as `~`. A home counts only as a whole name, so `/home/ana`
    /// stays in `/home/anabel` and in `/mnt/home/ana`. The longest home goes first, so a home
    /// inside another is never cut in half.
    pub fn hide<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut text = Cow::Borrowed(text);
        for home in &self.texts {
            if text.contains(home.as_str()) {
                text = Cow::Owned(hide_home(&text, home));
            }
        }
        text
    }
}

/// `text`, with `home` shown as `~` wherever it's a whole name.
fn hide_home(text: &str, home: &str) -> String {
    // A character that a name in a path can go on with, so a home next to one isn't whole.
    let in_name = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | '/');
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(home) {
        let (before, after) = (&rest[..at], &rest[at + home.len()..]);
        let starts = before.chars().next_back().is_none_or(|c| !in_name(c));
        // A full stop after it can end the sentence.
        let mut next = after.chars();
        let ends = match next.next() {
            None | Some('/') => true,
            Some('.') => next.next().is_none_or(|c| !in_name(c)),
            Some(c) => !in_name(c),
        };
        out.push_str(before);
        out.push_str(if starts && ends { "~" } else { home });
        rest = after;
    }
    out.push_str(rest);
    out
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
        let notes = tmp.path().join("notes.txt");
        fs::write(&notes, "kept").unwrap();
        // A folder with a log's name isn't a log.
        let folder = tmp.path().join(file_name(day("2026-01-01")));
        fs::create_dir(&folder).unwrap();

        assert_eq!(clean(tmp.path(), today).unwrap(), 30);
        assert!(!twenty.exists() && !fifteen.exists());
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
    fn the_newest_log_is_found_by_its_day() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(newest(tmp.path()), None);
        assert_eq!(newest(&tmp.path().join("missing")), None);
        log_of(tmp.path(), day("2026-12-31"), 0);
        let new = log_of(tmp.path(), day("2027-01-02"), 0);
        log_of(tmp.path(), day("2027-01-01"), 0);
        assert_eq!(newest(tmp.path()), Some(new));
    }

    #[test]
    fn the_home_folder_shows_as_a_tilde_where_it_is_a_whole_name() {
        let homes = Homes::new(&[PathBuf::from("/home/ana/"), PathBuf::from("/")]);
        assert_eq!(homes.texts, ["/home/ana"]);
        let hide = |text| homes.hide(text).into_owned();
        assert_eq!(hide("Opened /home/ana/Photos"), "Opened ~/Photos");
        assert_eq!(hide("/home/ana"), "~");
        assert_eq!(hide("\"/home/ana/a b\", /home/ana."), "\"~/a b\", ~.");
        assert_eq!(hide("[\"/home/ana/x\"]"), "[\"~/x\"]");
        assert_eq!(hide("/home/anabel/x"), "/home/anabel/x");
        assert_eq!(hide("/mnt/home/ana/x"), "/mnt/home/ana/x");
        assert_eq!(hide("/home/anabel and /home/ana/x"), "/home/anabel and ~/x");
        assert_eq!(hide("no home"), "no home");

        // A home inside another goes after it, so the longer one is never cut in half.
        let homes = Homes::new(&[PathBuf::from("/home"), PathBuf::from("/home/ana")]);
        assert_eq!(homes.hide("/home/ana/x and /home/bo"), "~/x and ~/bo");
    }
}
