//! Crash reports (D-154 to D-159). A panic hook writes each panic to a report file, with the home
//! folder shown as `~`. The folder is always given, so tests write to a temp folder.

use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use chrono::{DateTime, Local, NaiveDateTime};

use crate::log_file::{self, Homes};

mod hook;
mod marker;
mod signals;

pub use hook::{Reports, WAIT};
pub use marker::{Ending, Marker, last_ending};
pub use signals::finish_on_signals;

/// How many reports are kept (D-154).
pub const KEEP: usize = 10;

/// How many lines of the log end a report (D-154).
pub const LOG_LINES: usize = 200;

/// Where the reports go (D-154). That is `~/Library/Logs/Cerno/crashes` on macOS, and on Linux
/// `$XDG_STATE_HOME/cerno/crashes`, or `~/.local/state/cerno/crashes` when that isn't set. None
/// when there is no home folder.
pub fn default_folder() -> Option<PathBuf> {
    folder_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn folder_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(log_file::state_folder(macos, var)?.join("crashes"))
}

/// The name of a report written at `time`, such as `crash-2027-01-05-143012.txt`. A second report
/// in the same second has `-2` before the extension, and so on.
pub fn report_name(time: NaiveDateTime, number: u32) -> String {
    let time = time.format("%Y-%m-%d-%H%M%S");
    match number {
        1 => format!("crash-{time}.txt"),
        n => format!("crash-{time}-{n}.txt"),
    }
}

/// The time and number of a report named by `report_name`. None for any other name.
fn report_key(name: &str) -> Option<(NaiveDateTime, u32)> {
    let stem = name.strip_prefix("crash-")?.strip_suffix(".txt")?;
    // The time is 17 characters, such as 2027-01-05-143012.
    let (time, rest) = (stem.get(..17)?, stem.get(17..)?);
    let time = NaiveDateTime::parse_from_str(time, "%Y-%m-%d-%H%M%S").ok()?;
    let number = match rest.strip_prefix('-') {
        Some(n) => n.parse().ok().filter(|n| *n >= 2)?,
        None if rest.is_empty() => 1,
        None => return None,
    };
    // The parser also takes forms that `report_name` never writes.
    (report_name(time, number) == name).then_some((time, number))
}

/// The reports in `folder`, oldest first by when they were last written, then by name. A name
/// gives the local time, which can go back an hour when summer time ends. Other files are left
/// out.
pub fn reports(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let Some(key) = entry.file_name().to_str().and_then(report_key) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_file() {
            let written = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            found.push(((written, key), entry.path()));
        }
    }
    found.sort();
    Ok(found.into_iter().map(|(_, path)| path).collect())
}

/// Deletes all but the `KEEP` newest reports in `folder` (D-154). One that can't be deleted is
/// passed over, and reported on the terminal by its name alone.
pub fn keep_newest(folder: &Path) {
    let Ok(found) = reports(folder) else {
        return;
    };
    let old = found.len().saturating_sub(KEEP);
    for path in &found[..old] {
        if let Err(e) = fs::remove_file(path)
            && e.kind() != io::ErrorKind::NotFound
        {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            eprintln!("cerno: can't delete the old crash report {name}: {e}");
        }
    }
}

/// Cerno's version and the system's name and version, which start each report (D-154).
pub fn system_details() -> String {
    format!(
        "Cerno {}\nSystem: {}, {}",
        env!("CARGO_PKG_VERSION"),
        system_name(),
        std::env::consts::ARCH
    )
}

/// The system's name and version, such as "Fedora Linux 41, Linux 6.12.5" or "macOS 15.1".
fn system_name() -> String {
    if cfg!(target_os = "macos") {
        let plist = "/System/Library/CoreServices/SystemVersion.plist";
        let text = fs::read_to_string(plist).unwrap_or_default();
        let name = plist_string(&text, "ProductName").unwrap_or("macOS");
        match plist_string(&text, "ProductVersion") {
            Some(version) => format!("{name} {version}"),
            None => name.to_owned(),
        }
    } else {
        let release = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        linux_name(&release, kernel.trim())
    }
}

/// The distribution's name from the text of `/etc/os-release`, and the kernel's version.
fn linux_name(os_release: &str, kernel: &str) -> String {
    let pretty = os_release.lines().find_map(|line| {
        let value = line.strip_prefix("PRETTY_NAME=")?.trim();
        Some(value.trim_matches(|c| c == '"' || c == '\'').to_owned())
    });
    let distro = pretty.filter(|name| !name.is_empty());
    let kernel = (!kernel.is_empty()).then(|| format!("Linux {kernel}"));
    match (distro, kernel) {
        (Some(distro), Some(kernel)) => format!("{distro}, {kernel}"),
        (Some(name), None) | (None, Some(name)) => name,
        (None, None) => "Linux".to_owned(),
    }
}

/// The string that follows `<key>name</key>` in a property list's text.
fn plist_string<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let after = &text[text.find(&format!("<key>{name}</key>"))?..];
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim())
}

/// What a report says about the panic.
#[derive(Debug, Clone)]
pub struct Panic {
    pub message: String,
    /// The file, line and column, such as `crates/cerno-core/src/scan.rs:12:5`.
    pub place: Option<String>,
    pub thread: String,
}

/// The start of a report, up to the backtrace, with each of `homes` shown as `~` (D-155).
/// `system` comes first, as `system_details` gives it.
pub fn report_text(system: &str, panic: &Panic, written: DateTime<Local>, homes: &Homes) -> String {
    let written = written.format("%Y-%m-%d %H:%M:%S %:z");
    let place = panic.place.as_deref().unwrap_or("unknown");
    let text = format!(
        "Cerno crash report, written {written}\n\n{system}\n\nError: {}\nPlace: {place}\nThread: {}\n",
        panic.message.trim_end(),
        panic.thread,
    );
    homes.hide(&text).into_owned()
}

/// The section with the backtrace, as its alternate form writes it, with each of `homes` shown
/// as `~`. That form keeps each path whole, where the plain one writes the paths under the
/// current folder from `./`, which can cut a home folder in two.
pub fn backtrace_section(backtrace: &str, homes: &Homes) -> String {
    let text = format!("\nBacktrace:\n{}\n", backtrace.trim_end());
    homes.hide(&text).into_owned()
}

/// The section that ends a report: the last lines of the log at `log`, with each of `homes`
/// shown as `~`. Says why when the log can't be read.
pub fn log_section(log: Option<&Path>, homes: &Homes) -> String {
    let Some(log) = log else {
        return "\nThere's no log file to add.\n".to_owned();
    };
    let name = log.file_name().unwrap_or_default().to_string_lossy();
    let text = match log_file::last_lines(log, LOG_LINES) {
        Ok(lines) if lines.is_empty() => format!("\nThe log {name} is empty.\n"),
        Ok(lines) => {
            let count = lines.lines().count();
            let heading = match count {
                1 => format!("The last line of the log {name}"),
                n => format!("The last {n} lines of the log {name}"),
            };
            let end = if lines.ends_with('\n') { "" } else { "\n" };
            format!("\n{heading}:\n{lines}{end}")
        }
        Err(e) => format!("\nCan't read the log {name}: {e}\n"),
    };
    homes.hide(&text).into_owned()
}

/// Writes a new report holding `text` in `folder`, named for `time`, and gives its path. The
/// folder is made first when it isn't there. A report never takes the place of another. A report
/// that can't be written whole is deleted, so it never counts among the ten kept.
pub fn write_report(folder: &Path, time: NaiveDateTime, text: &str) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    for number in 1..1000 {
        let path = folder.join(report_name(time, number));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                return match file.write_all(text.as_bytes()) {
                    Ok(()) => Ok(path),
                    Err(e) => {
                        let _ = fs::remove_file(&path);
                        Err(e)
                    }
                };
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::ErrorKind::AlreadyExists.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::folders::tests::vars;
    use std::fs::File;
    use std::time::Duration;

    fn time(text: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    #[test]
    fn the_reports_live_beside_the_logs() {
        let home = vars(&[("HOME", "/home/u")]);
        let linux = folder_from(false, home);
        assert_eq!(
            linux,
            Some(PathBuf::from("/home/u/.local/state/cerno/crashes"))
        );
        let mac = folder_from(true, home);
        assert_eq!(
            mac,
            Some(PathBuf::from("/home/u/Library/Logs/Cerno/crashes"))
        );
        let xdg = vars(&[("HOME", "/home/u"), ("XDG_STATE_HOME", "/state")]);
        assert_eq!(
            folder_from(false, xdg),
            Some(PathBuf::from("/state/cerno/crashes"))
        );
        assert_eq!(folder_from(false, vars(&[])), None);
    }

    #[test]
    fn each_report_is_named_for_its_time() {
        let at = time("2027-01-05 14:30:12");
        assert_eq!(report_name(at, 1), "crash-2027-01-05-143012.txt");
        assert_eq!(report_name(at, 2), "crash-2027-01-05-143012-2.txt");
        assert_eq!(report_key("crash-2027-01-05-143012.txt"), Some((at, 1)));
        assert_eq!(report_key("crash-2027-01-05-143012-12.txt"), Some((at, 12)));
        for other in [
            "crash-2027-01-05-143012-1.txt",
            "crash-2027-01-05-143012-x.txt",
            "crash-2027-1-05-143012.txt",
            "crash-2027-01-05-143012.txt.bak",
            "crash-2027-01-05-146012.txt",
            "crash-.txt",
            "notes.txt",
        ] {
            assert_eq!(report_key(other), None, "{other}");
        }
    }

    #[test]
    fn reports_in_one_second_get_numbers_and_sort_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let at = time("2027-01-05 14:30:12");
        let paths: Vec<PathBuf> = (0..11)
            .map(|n| write_report(tmp.path(), at, &format!("report {n}")).unwrap())
            .collect();
        assert_eq!(
            paths[1].file_name().unwrap(),
            "crash-2027-01-05-143012-2.txt"
        );
        assert_eq!(fs::read_to_string(&paths[10]).unwrap(), "report 10");
        // All were written in one moment, so their names put them in order.
        let base = SystemTime::now();
        for path in &paths {
            File::options()
                .write(true)
                .open(path)
                .unwrap()
                .set_modified(base)
                .unwrap();
        }
        fs::write(tmp.path().join("notes.txt"), "kept").unwrap();
        assert_eq!(reports(tmp.path()).unwrap(), paths);

        keep_newest(tmp.path());
        let kept = reports(tmp.path()).unwrap();
        assert_eq!(kept, paths[1..]);
        assert!(tmp.path().join("notes.txt").exists());
    }

    #[test]
    fn a_report_named_for_an_hour_that_came_again_is_still_the_newest() {
        let tmp = tempfile::tempdir().unwrap();
        // Ten reports from 01:30 in summer time, then one from 01:10 after the clocks went back.
        let base = SystemTime::now() - Duration::from_secs(3600);
        for n in 0..KEEP as u64 {
            let at = time(&format!("2027-10-31 01:30:{n:02}"));
            let path = write_report(tmp.path(), at, "summer").unwrap();
            let file = File::options().write(true).open(&path).unwrap();
            file.set_modified(base + Duration::from_secs(n)).unwrap();
        }
        let after = write_report(tmp.path(), time("2027-10-31 01:10:00"), "winter").unwrap();
        keep_newest(tmp.path());
        let kept = reports(tmp.path()).unwrap();
        assert_eq!(kept.len(), KEEP);
        assert_eq!(kept.last(), Some(&after));
    }

    #[test]
    fn a_report_makes_its_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("state/cerno/crashes");
        let at = time("2027-01-05 14:30:12");
        assert!(
            write_report(&folder, at, "text")
                .unwrap()
                .starts_with(&folder)
        );
        assert!(reports(&tmp.path().join("gone")).is_err());
        keep_newest(&tmp.path().join("gone"));
    }

    #[test]
    fn the_system_is_named_by_its_release_and_kernel() {
        let release = "NAME=\"Fedora Linux\"\nPRETTY_NAME=\"Fedora Linux 41 (Workstation)\"\n";
        assert_eq!(
            linux_name(release, "6.12.5"),
            "Fedora Linux 41 (Workstation), Linux 6.12.5"
        );
        assert_eq!(linux_name("PRETTY_NAME=Arch\n", ""), "Arch");
        assert_eq!(linux_name("PRETTY_NAME=\"\"", "6.1"), "Linux 6.1");
        assert_eq!(linux_name("", ""), "Linux");
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t<key>ProductVersion</key>\n\t<string>15.1</string>\n</dict>";
        assert_eq!(plist_string(plist, "ProductVersion"), Some("15.1"));
        assert_eq!(plist_string(plist, "ProductName"), Some("macOS"));
        assert_eq!(plist_string(plist, "BuildVersion"), None);
        let details = system_details();
        assert!(details.starts_with(&format!("Cerno {}\nSystem: ", env!("CARGO_PKG_VERSION"))));
        assert!(details.ends_with(std::env::consts::ARCH), "{details}");
    }

    #[test]
    fn a_report_shows_the_home_folder_as_a_tilde() {
        let homes = Homes::new(&[PathBuf::from("/home/ana")]);
        let panic = Panic {
            message: "can't open /home/ana/Photos/a.jpg\n".into(),
            place: Some("crates/cerno-core/src/scan.rs:12:5".into()),
            thread: "loader".into(),
        };
        let backtrace = "   0: cerno::main\n             at /home/ana/.cargo/registry/x.rs:3:1";
        let written = DateTime::parse_from_rfc3339("2027-01-05T14:30:12+01:00").unwrap();
        let text = report_text("Cerno 0.1.0\nSystem: Linux", &panic, written.into(), &homes)
            + &backtrace_section(backtrace, &homes);
        assert!(!text.contains("/home/ana"), "{text}");
        let local = written
            .with_timezone(&Local)
            .format("%Y-%m-%d %H:%M:%S %:z");
        let expected = format!(
            "Cerno crash report, written {local}\n\nCerno 0.1.0\nSystem: Linux\n\nError: can't open ~/Photos/a.jpg\nPlace: crates/cerno-core/src/scan.rs:12:5\nThread: loader\n\nBacktrace:\n   0: cerno::main\n             at ~/.cargo/registry/x.rs:3:1\n"
        );
        assert_eq!(text, expected);
    }

    #[test]
    fn the_log_section_has_its_last_lines() {
        let tmp = tempfile::tempdir().unwrap();
        let homes = Homes::new(&[tmp.path().to_path_buf()]);
        let log = tmp.path().join("cerno-2027-01-05.log");
        let lines: String = (1..=300)
            .map(|n| format!("line {n} in {}\n", tmp.path().display()))
            .collect();
        fs::write(&log, lines).unwrap();
        let section = log_section(Some(&log), &homes);
        assert!(
            section.starts_with(
                "\nThe last 200 lines of the log cerno-2027-01-05.log:\nline 101 in ~\n"
            )
        );
        assert!(section.ends_with("line 300 in ~\n"), "{section}");
        assert_eq!(section.lines().count(), 202);
        assert_eq!(log_section(None, &homes), "\nThere's no log file to add.\n");
        // A short log says how many lines it has, and the section ends its last line.
        fs::write(&log, "one\ntwo").unwrap();
        let short = log_section(Some(&log), &homes);
        assert_eq!(
            short,
            "\nThe last 2 lines of the log cerno-2027-01-05.log:\none\ntwo\n"
        );
        fs::write(&log, "one\n").unwrap();
        let one = log_section(Some(&log), &homes);
        assert_eq!(
            one,
            "\nThe last line of the log cerno-2027-01-05.log:\none\n"
        );
        fs::write(&log, "").unwrap();
        let empty = log_section(Some(&log), &homes);
        assert_eq!(empty, "\nThe log cerno-2027-01-05.log is empty.\n");
        let gone = log_section(Some(&tmp.path().join("gone.log")), &homes);
        assert!(
            gone.starts_with("\nCan't read the log gone.log: "),
            "{gone}"
        );
    }
}
