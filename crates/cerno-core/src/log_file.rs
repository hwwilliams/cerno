//! Cerno's log file (D-147 to D-152): one file a day, in the system's folder for logs.
//!
//! A message is formatted where it's logged. The rest of the line is added, and the line is
//! written, on a thread of its own, so a step never waits on the disk. Every line shows the home folder as `~`, from Cerno and from other
//! libraries alike. The folder is always given, so tests write to a temp folder.

use std::borrow::Cow;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use jiff::civil::Date;
use jiff::{Timestamp, ZonedDateTime};
use log::{Level, LevelFilter, Log, Metadata, Record};

use crate::folders::absolute;
use crate::state;
use crate::system_info::Latest;
use crate::zone;

/// How many days of logs are kept, besides today's (D-148).
pub const KEEP_DAYS: i64 = 14;

/// How big all the log files together can grow, in bytes (D-148).
pub const MOST_BYTES: u64 = 50_000_000;

/// How many lines can wait for the disk before new ones are dropped (D-152).
const QUEUE: usize = 10_000;

/// Room kept below `MOST_BYTES` for the line that says the log is full.
const NOTE_ROOM: u64 = 1_000;

/// The name of the thread that writes. A crash report doesn't wait for the log when the error is on
/// that thread, since nothing would write the lines.
pub const THREAD: &str = "log";

/// How long `flush` waits for the lines before it to be written.
const FLUSH_WAIT: Duration = Duration::from_secs(2);

/// Where the logs go (D-147). That is `~/Library/Logs/Cerno` on macOS, and on Linux
/// `$XDG_STATE_HOME/cerno/logs`, or `~/.local/state/cerno/logs` when that isn't set. None when
/// there is no home folder.
pub fn default_folder() -> Option<PathBuf> {
    folder_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn folder_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let base = reports_folder(macos, var)?;
    Some(if macos { base } else { base.join("logs") })
}

/// The folder that Cerno's logs and crash reports go in: `~/Library/Logs/Cerno` on macOS, and on
/// Linux `$XDG_STATE_HOME/cerno`, or `~/.local/state/cerno` when that isn't set. None when there
/// is no home folder.
pub(crate) fn reports_folder(
    macos: bool,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    if macos {
        return Some(absolute(&var, "HOME")?.join("Library/Logs/Cerno"));
    }
    state::folder_from(macos, var)
}

/// The name of the log file for `day`, such as `cerno-2027-01-05.log`.
pub fn file_name(day: Date) -> String {
    format!("cerno-{}.log", day.strftime("%Y-%m-%d"))
}

/// The day of a log file named by `file_name`. None for any other name.
fn day_of(name: &str) -> Option<Date> {
    let date = name.strip_prefix("cerno-")?.strip_suffix(".log")?;
    let day = Date::strptime("%Y-%m-%d", date).ok()?;
    // The parser also takes a sign and one-digit months, which `file_name` never writes.
    (file_name(day) == name).then_some(day)
}

/// The log files in `folder`, oldest first, with their days and sizes. Other files are left out,
/// and so is one that another copy of Cerno deletes while this reads the folder.
fn log_files(folder: &Path) -> io::Result<Vec<(Date, PathBuf, u64)>> {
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

/// The last `lines` lines of the file at `path`. Only the end of the file is read, since a log
/// can be 50 MB long (D-148). A line that isn't UTF-8 has its bad bytes replaced.
pub fn last_lines(path: &Path, lines: usize) -> io::Result<String> {
    if lines == 0 {
        return Ok(String::new());
    }
    let mut file = File::open(path)?;
    let len = file.metadata()?.len();
    let mut size: u64 = 64 * 1024;
    loop {
        let start = len.saturating_sub(size);
        file.seek(SeekFrom::Start(start))?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        // A last line without its line break counts as a line.
        let body = bytes.strip_suffix(b"\n").unwrap_or(&bytes);
        // The line break before the first of the lines wanted.
        let breaks = body.iter().enumerate().rev().filter(|(_, b)| **b == b'\n');
        let before = breaks.map(|(at, _)| at).nth(lines - 1);
        match before {
            Some(at) => return Ok(String::from_utf8_lossy(&bytes[at + 1..]).into_owned()),
            // The first line read may be cut, unless the read began at the file's start.
            None if start == 0 => return Ok(String::from_utf8_lossy(&bytes).into_owned()),
            None => size *= 4,
        }
    }
}

/// Deletes the log files in `folder` that are more than `KEEP_DAYS` older than `today`, and those
/// dated after it, which only a wrong clock can leave. Then deletes the oldest of the rest until
/// all of them together are under `MOST_BYTES` (D-148). Today's file is never deleted. Gives how
/// many bytes the files left hold. A file that can't be deleted is passed over, and counts.
pub fn clean(folder: &Path, today: Date) -> io::Result<u64> {
    clean_to(folder, today, MOST_BYTES)
}

/// Cleans up as `clean` does, until the files hold under `under` bytes.
fn clean_to(folder: &Path, today: Date, under: u64) -> io::Result<u64> {
    let mut kept = Vec::new();
    for (day, path, size) in log_files(folder)? {
        let age = today.duration_since(day).as_hours() / 24;
        if !(0..=KEEP_DAYS).contains(&age) && remove(&path) {
            continue;
        }
        kept.push((day, path, size));
    }
    let mut total: u64 = kept.iter().map(|(_, _, size)| size).sum();
    for (day, path, size) in kept {
        if total < under || day >= today {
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

/// The home folders that show as `~`, in a log line (D-151) and in the top bar's path.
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
            // As `Path::display` writes it, which is how messages show a path.
            .map(|home| home.to_string_lossy().trim_end_matches('/').to_owned())
            .filter(|home| !home.is_empty())
            .collect();
        texts.sort_by_key(|home| std::cmp::Reverse(home.len()));
        texts.dedup();
        Homes { texts }
    }

    /// The user's home folder, `$HOME`, and its real path when a link leads there. Empty
    /// when there is no home folder.
    pub fn of_user() -> Homes {
        let Some(home) = absolute(&|name| std::env::var_os(name), "HOME") else {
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

    /// `path` with the home it's in shown as `~`, such as `~/Pictures`. None when it's in no home.
    /// This compares whole names in the path, where `hide` has to look for a home in a text.
    pub fn short(&self, path: &Path) -> Option<String> {
        let mut homes = self.texts.iter();
        let inside = homes.find_map(|home| path.strip_prefix(home).ok())?;
        let short: PathBuf = Path::new("~").iter().chain(inside).collect();
        Some(short.display().to_string())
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
        // A URL such as `file:///home/ana` puts it after a `/` too.
        let starts =
            before.chars().next_back().is_none_or(|c| !in_name(c)) || before.ends_with("://");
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

/// The crate that a line's target names.
fn krate_of(target: &str) -> &str {
    target.split("::").next().unwrap_or(target)
}

/// Whether a line comes from Cerno, by its crate: `cerno`, or one whose name starts with `cerno_`.
/// Others come from libraries.
fn is_cerno(krate: &str) -> bool {
    krate == "cerno" || krate.starts_with("cerno_")
}

/// What goes to the thread that writes.
enum Message {
    Line(Line),
    /// Answers once every line sent before it is written.
    Flush(mpsc::Sender<()>),
}

/// A line, before the thread that writes adds the time and hides the home folder.
struct Line {
    /// When it was logged. The thread that writes turns it into local time, which reads the
    /// system's time zone.
    time: SystemTime,
    level: Level,
    /// The name of the library's crate, for a line that isn't Cerno's.
    library: Option<String>,
    text: String,
}

impl Line {
    /// A line of Cerno's own at `level`, logged at `time`.
    fn cerno(time: SystemTime, level: Level, text: String) -> Line {
        Line {
            time,
            level,
            library: None,
            text,
        }
    }

    /// A warning of Cerno's own, logged at `time`.
    fn warn(time: SystemTime, text: String) -> Line {
        Line::cerno(time, Level::Warn, text)
    }
}

/// Cerno's log (D-149): Cerno's lines from `level` up, and other libraries' from `warn` up, or
/// from `level` when that's higher. Install it once with `install`.
pub struct LogFile {
    folder: PathBuf,
    level: LevelFilter,
    send: SyncSender<Message>,
    /// Lines dropped since the writer last said so.
    dropped: Arc<AtomicU64>,
}

impl LogFile {
    /// Starts the thread that writes to the log files in `folder`, after deleting the old ones
    /// (D-148). Every line shows `homes` as `~`. Nothing is written until the first line. Each time
    /// a file is opened, at the first line of each start and of each day, `details` go first
    /// (D-162).
    pub fn start(
        folder: PathBuf,
        level: LevelFilter,
        homes: Homes,
        details: Option<Latest>,
    ) -> LogFile {
        let (send, receive) = mpsc::sync_channel(QUEUE);
        let writer = Writer::new(folder.clone(), homes, details);
        let dropped = writer.dropped.clone();
        let today = zone::now().date();
        thread::Builder::new()
            .name(THREAD.into())
            .spawn(move || writer.run(receive, today))
            .expect("a thread for the log");
        LogFile {
            folder,
            level,
            send,
            dropped,
        }
    }

    /// Makes this the log that `log::info!` and the rest write to, for as long as Cerno runs.
    /// Fails when another log was installed first.
    pub fn install(self) -> Result<&'static LogFile, log::SetLoggerError> {
        let level = self.level;
        let log: &'static LogFile = Box::leak(Box::new(self));
        log::set_logger(log)?;
        log::set_max_level(level);
        Ok(log)
    }

    /// The folder the files are in.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The level that the lines of the crate `krate` are kept from. usvg warns of each letter that it
    /// takes from another font, and a border's text can hold thousands of those in one export.
    fn level_for(&self, krate: &str) -> LevelFilter {
        match krate {
            _ if is_cerno(krate) => self.level,
            "usvg" => self.level.min(LevelFilter::Error),
            _ => self.level.min(LevelFilter::Warn),
        }
    }
}

impl Log for LogFile {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= self.level_for(krate_of(metadata.target()))
    }

    /// Hands the line to the thread that writes. When too many are waiting already, it's
    /// dropped and counted, so the caller never waits.
    fn log(&self, record: &Record) {
        let krate = krate_of(record.target());
        if record.level() > self.level_for(krate) {
            return;
        }
        let line = Line {
            time: SystemTime::now(),
            level: record.level(),
            library: (!is_cerno(krate)).then(|| krate.to_owned()),
            text: record.args().to_string(),
        };
        // The thread stops only when it panics, and then nothing can be told.
        if let Err(TrySendError::Full(_)) = self.send.try_send(Message::Line(line)) {
            self.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    /// Waits until the lines logged so far are written, or for at most two seconds.
    fn flush(&self) {
        let (done, answer) = mpsc::channel();
        let until = Instant::now() + FLUSH_WAIT;
        let mut message = Message::Flush(done);
        loop {
            match self.send.try_send(message) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return,
                Err(TrySendError::Full(back)) if Instant::now() < until => {
                    message = back;
                    thread::sleep(Duration::from_millis(5));
                }
                Err(TrySendError::Full(_)) => return,
            }
        }
        let _ = answer.recv_timeout(until.saturating_duration_since(Instant::now()));
    }
}

/// The thread that writes.
struct Writer {
    folder: PathBuf,
    homes: Homes,
    dropped: Arc<AtomicU64>,
    /// The day of the file lines go to now.
    day: Option<Date>,
    /// That file. None when it couldn't be opened, or when it's full, so the day's lines are
    /// lost.
    file: Option<BufWriter<File>>,
    /// How many bytes all the files hold.
    total: u64,
    /// The details that start each file it opens.
    details: Option<Latest>,
}

impl Writer {
    fn new(folder: PathBuf, homes: Homes, details: Option<Latest>) -> Writer {
        Writer {
            folder,
            homes,
            dropped: Arc::new(AtomicU64::new(0)),
            day: None,
            file: None,
            total: 0,
            details,
        }
    }

    /// Writes each line that comes, until the last `LogFile` is gone.
    fn run(mut self, receive: Receiver<Message>, today: Date) {
        self.clean(today, MOST_BYTES);
        while let Ok(message) = receive.recv() {
            let mut answers = Vec::new();
            // Writes what's waiting, then saves it to the disk once. A batch has an end, so lines
            // that keep coming never hold up the save and the answers to `flush`.
            for message in std::iter::once(message).chain(receive.try_iter().take(QUEUE)) {
                match message {
                    Message::Line(line) => self.write(&line),
                    Message::Flush(answer) => answers.push(answer),
                }
            }
            let dropped = self.dropped.swap(0, Ordering::Relaxed);
            if dropped > 0 {
                let text = format!("{dropped} lines were dropped because the disk fell behind");
                self.write(&Line::warn(SystemTime::now(), text));
            }
            self.save();
            for answer in answers {
                let _ = answer.send(());
            }
        }
    }

    /// Deletes the old files until the rest hold under `under` bytes, as `clean_to` does, and
    /// counts how many bytes they hold. When the folder can't be read, nothing is deleted and the
    /// count stays as it was.
    fn clean(&mut self, today: Date, under: u64) {
        match clean_to(&self.folder, today, under) {
            Ok(total) => self.total = total,
            Err(e) if e.kind() == io::ErrorKind::NotFound => self.total = 0,
            Err(e) => eprintln!("cerno: can't clean up the logs: {e}"),
        }
    }

    /// Adds `line` to the file for its day, opening that first when it isn't open.
    fn write(&mut self, line: &Line) {
        let time = Timestamp::try_from(line.time)
            .unwrap_or_else(|_| Timestamp::now())
            .to_zoned_datetime(zone::local());
        let day = time.date();
        // Lines can come a little out of order around midnight, since each takes its time
        // before it's queued. An earlier day's line goes in the open file, so a file never
        // goes back to a day that `open` would count as ahead of it.
        let opening = self.day.is_none_or(|open| day > open);
        if opening {
            self.open(day);
        }
        if self.file.is_none() {
            return;
        }
        let mut text = self.format(&time, line);
        if opening && let Some(details) = &self.details {
            let details = Line::cerno(line.time, Level::Info, details.text());
            let with = self.format(&time, &details) + &text;
            // On a day that's nearly full, the line goes in without them.
            if self.total + with.len() as u64 <= MOST_BYTES - NOTE_ROOM {
                text = with;
            }
        }
        // The room left for lines, past the room kept for the note that the log is full.
        let room = MOST_BYTES - NOTE_ROOM;
        let len = text.len() as u64;
        let mut full = false;
        if self.total + len > room {
            // The older files go first, so only today's can be left.
            self.save();
            self.clean(day, room.saturating_sub(len) + 1);
            if self.total + len > room {
                full = true;
                let note = format!(
                    "The log has reached {} MB, so nothing more is written to it today",
                    MOST_BYTES / 1_000_000
                );
                text = self.format(&time, &Line::warn(line.time, note));
                // A file that's full already has its note from an earlier start.
                if self.total + text.len() as u64 >= MOST_BYTES {
                    text.clear();
                }
            }
        }
        if let Some(file) = &mut self.file {
            match file.write_all(text.as_bytes()) {
                Ok(()) => self.total += text.len() as u64,
                Err(e) => {
                    eprintln!("cerno: can't write the log, so the rest of the day's is lost: {e}");
                    full = true;
                }
            }
        }
        if full {
            self.save();
            self.file = None;
        }
    }

    /// Saves what's written to the disk.
    fn save(&mut self) {
        if let Some(file) = &mut self.file {
            let _ = file.flush();
        }
    }

    /// Opens the file for `day`, after deleting the files that are now too old. When it can't be
    /// opened, the day's lines are lost.
    fn open(&mut self, day: Date) {
        self.save();
        self.day = Some(day);
        self.clean(day, MOST_BYTES);
        let path = self.folder.join(file_name(day));
        let opened = fs::create_dir_all(&self.folder)
            .and_then(|()| OpenOptions::new().create(true).append(true).open(&path));
        self.file = opened
            .inspect_err(|e| eprintln!("cerno: can't write the log: {e}"))
            .ok()
            .map(BufWriter::new);
    }

    /// `line` as it goes in the file at `time`, ending with a line break. A message of several
    /// lines has the ones after its first indented.
    fn format(&self, time: &ZonedDateTime, line: &Line) -> String {
        let time = time.strftime("%Y-%m-%d %H:%M:%S%.3f");
        let level = match line.level {
            Level::Error => "error",
            Level::Warn => "warn",
            Level::Info => "info",
            Level::Debug => "debug",
            Level::Trace => "trace",
        };
        let library = line
            .library
            .as_deref()
            .map_or(String::new(), |name| format!("[{name}] "));
        let text = self.homes.hide(&line.text);
        let mut text = text.trim_end();
        let indented;
        if text.contains('\n') {
            indented = text.replace('\n', "\n    ");
            text = &indented;
        }
        format!("{time} {level:<5} {library}{text}\n")
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use crate::folders::tests::vars;
    use jiff::ToSpan;
    use jiff::civil::DateTime;

    /// `text` with each digit as 9 and each sign as ±, to check the shape of a date.
    pub(crate) fn shape(text: &str) -> String {
        let one = |c: char| match c {
            '0'..='9' => '9',
            '+' | '-' => '±',
            c => c,
        };
        text.chars().map(one).collect()
    }

    fn day(text: &str) -> Date {
        Date::strptime("%Y-%m-%d", text).unwrap()
    }

    /// Makes a log file for `day` in `folder` that seems `size` bytes long, without writing them.
    fn log_of(folder: &Path, day: Date, size: u64) -> PathBuf {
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
        let at = |days: i64| log_of(tmp.path(), today - days.days(), 10);
        let (twenty, fifteen, fourteen, one, now) = (at(20), at(15), at(14), at(1), at(0));
        // Only a wrong clock leaves a file dated after today.
        let ahead = log_of(tmp.path(), today + 1.days(), 10);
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
        let at = |days: i64, mb: u64| log_of(tmp.path(), today - days.days(), mb * 1_000_000);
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
        if crate::sidecar::tests::is_root() {
            return;
        }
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

    #[test]
    fn the_last_lines_come_from_the_end_of_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cerno-2027-01-05.log");
        let text: String = (1..=50_000).map(|n| format!("line {n}\n")).collect();
        fs::write(&path, &text).unwrap();
        assert_eq!(last_lines(&path, 2).unwrap(), "line 49999\nline 50000\n");
        let many = last_lines(&path, 20_000).unwrap();
        assert_eq!(many.lines().count(), 20_000);
        assert!(many.starts_with("line 30001\n"), "{}", &many[..20]);
        assert_eq!(last_lines(&path, 0).unwrap(), "");
        // A short file gives all it has, and a last line needs no line break.
        fs::write(&path, "one\ntwo").unwrap();
        assert_eq!(last_lines(&path, 200).unwrap(), "one\ntwo");
        assert_eq!(last_lines(&path, 1).unwrap(), "two");
        fs::write(&path, b"bad \xff\n").unwrap();
        assert_eq!(last_lines(&path, 1).unwrap(), "bad \u{fffd}\n");
        fs::write(&path, "").unwrap();
        assert_eq!(last_lines(&path, 3).unwrap(), "");
        assert!(last_lines(&tmp.path().join("gone"), 3).is_err());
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
        assert_eq!(hide("file:///home/ana/a%20b.jpg"), "file://~/a%20b.jpg");

        // A home inside another goes after it, so the longer one is never cut in half.
        let homes = Homes::new(&[PathBuf::from("/home"), PathBuf::from("/home/ana")]);
        assert_eq!(homes.hide("/home/ana/x and /home/bo"), "~/x and ~/bo");
    }

    #[test]
    fn a_path_in_a_home_folder_is_short_and_any_other_is_not() {
        let homes = ["/home", "/home/anna/", "/var/home/anna", "/"];
        let homes = Homes::new(&homes.map(PathBuf::from));
        let short = |path: &str| homes.short(Path::new(path));
        assert_eq!(short("/home/anna/Pictures/a b").unwrap(), "~/Pictures/a b");
        assert_eq!(short("/home/anna").unwrap(), "~");
        assert_eq!(short("/home/anna/").unwrap(), "~");
        // The real path of a home behind a link.
        assert_eq!(short("/var/home/anna/x").unwrap(), "~/x");

        let homes = Homes::new(&["/home/anna".into(), "/".into()]);
        for path in [
            "/home/annabel",
            "/home/annabel/x",
            "/home/anna.old",
            "/home/anna and bo/x",
            "/home",
            "/",
            "/mnt/home/anna/x",
            // `hide` takes the home here for one, since it only sees text.
            "/mnt/a /home/anna/x",
            "home/anna",
        ] {
            assert_eq!(homes.short(Path::new(path)), None, "{path}");
        }
        assert_eq!(Homes::default().short(Path::new("/home/anna")), None);
    }

    /// A log at `level` in a new temp folder, with that folder as its home.
    fn log_in(tmp: &Path, level: LevelFilter) -> LogFile {
        let homes = Homes::new(&[tmp.to_path_buf()]);
        LogFile::start(tmp.join("logs"), level, homes, None)
    }

    fn line(log: &LogFile, target: &str, level: Level, text: std::fmt::Arguments) {
        log.log(
            &Record::builder()
                .target(target)
                .level(level)
                .args(text)
                .build(),
        );
    }

    /// What the log in `tmp` holds today.
    /// What the logs in `tmp` hold, oldest first. A test may run across midnight.
    fn written(tmp: &Path) -> String {
        let files = log_files(&tmp.join("logs")).unwrap_or_default();
        let texts = files
            .iter()
            .map(|(_, path, _)| fs::read_to_string(path).unwrap());
        texts.collect()
    }

    #[test]
    fn lines_have_the_time_the_level_and_the_message() {
        let tmp = tempfile::tempdir().unwrap();
        let log = log_in(tmp.path(), LevelFilter::Info);
        line(
            &log,
            "cerno_core::apply",
            Level::Info,
            format_args!("Moved a.jpg"),
        );
        line(
            &log,
            "cerno_app",
            Level::Error,
            format_args!("Two\nlines\n"),
        );
        log.flush();
        let text = written(tmp.path());
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 3, "{text}");
        let time = &lines[0][..23];
        DateTime::strptime("%Y-%m-%d %H:%M:%S%.3f", time).unwrap();
        assert_eq!(&lines[0][23..], " info  Moved a.jpg");
        assert_eq!(&lines[1][23..], " error Two");
        assert_eq!(lines[2], "    lines");
    }

    #[test]
    fn cerno_keeps_its_level_and_other_libraries_keep_warn_and_up() {
        let tmp = tempfile::tempdir().unwrap();
        let info = log_in(tmp.path(), LevelFilter::Info);
        let kept = |log: &LogFile, target, level| {
            log.enabled(&Metadata::builder().target(target).level(level).build())
        };
        assert!(kept(&info, "cerno", Level::Info));
        assert!(kept(&info, "cerno_core::cache", Level::Info));
        assert!(!kept(&info, "cerno_app::picture", Level::Debug));
        assert!(kept(&info, "wgpu_core", Level::Warn));
        assert!(!kept(&info, "wgpu_core", Level::Info));
        // A library whose name only starts like Cerno's is another library.
        assert!(!kept(&info, "cernovich", Level::Info));
        assert!(kept(&info, "cerno_export::run", Level::Info));
        // Its warnings are about letters, one line for each.
        assert!(!kept(&info, "usvg::text::layout", Level::Warn));
        assert!(kept(&info, "usvg::text::layout", Level::Error));

        let debug = log_in(tmp.path(), LevelFilter::Debug);
        assert!(kept(&debug, "cerno_app::picture", Level::Debug));
        assert!(!kept(&debug, "wgpu_core", Level::Info));
        let error = log_in(tmp.path(), LevelFilter::Error);
        assert!(!kept(&error, "cerno", Level::Warn));
        assert!(!kept(&error, "wgpu_core", Level::Warn));
        assert!(kept(&error, "wgpu_core", Level::Error));

        line(&info, "cerno_app", Level::Debug, format_args!("not kept"));
        line(&info, "wgpu_core", Level::Info, format_args!("not kept"));
        line(
            &info,
            "wgpu_core::instance",
            Level::Warn,
            format_args!("No adapter"),
        );
        info.flush();
        let text = written(tmp.path());
        assert!(text.ends_with(" warn  [wgpu_core] No adapter\n"), "{text}");
        assert!(!text.contains("not kept"), "{text}");
    }

    #[test]
    fn no_line_holds_the_home_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let log = log_in(home, LevelFilter::Info);
        // An error from the system that names a folder in the home folder.
        let missing = home.join("Photos/missing");
        let e = rusqlite::Connection::open(missing.join("cerno-cache.db")).unwrap_err();
        assert!(e.to_string().contains(home.to_str().unwrap()), "{e}");
        line(
            &log,
            "cerno_core::watch",
            Level::Warn,
            format_args!("Can't watch: {e}"),
        );
        line(
            &log,
            "notify",
            Level::Error,
            format_args!("{}", missing.display()),
        );
        line(
            &log,
            "cerno",
            Level::Info,
            format_args!("Opened {}", home.display()),
        );
        log.flush();

        let text = written(home);
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(!text.contains(home.to_str().unwrap()), "{text}");
        assert!(text.contains("~/Photos/missing"), "{text}");
        assert!(text.contains("[notify] ~/Photos/missing\n"), "{text}");
        assert!(text.ends_with("Opened ~\n"), "{text}");
    }

    /// A writer for `folder`, as `LogFile::start` makes it.
    fn writer(folder: &Path) -> Writer {
        Writer::new(folder.to_path_buf(), Homes::default(), None)
    }

    fn at(time: &str, text: &str) -> Line {
        let time = DateTime::strptime("%Y-%m-%d %H:%M", time).unwrap();
        Line {
            time: zone::local()
                .to_timestamp(time)
                .unwrap()
                .try_into()
                .unwrap(),
            level: Level::Info,
            library: None,
            text: text.to_owned(),
        }
    }

    #[test]
    fn a_line_starts_with_its_local_time_to_the_millisecond() {
        let tmp = tempfile::tempdir().unwrap();
        let mut writer = writer(tmp.path());
        let mut line = at("2027-01-05 09:04", "early");
        line.time += Duration::from_millis(7);
        writer.write(&line);
        writer.save();
        let text = fs::read_to_string(tmp.path().join("cerno-2027-01-05.log")).unwrap();
        assert_eq!(text, "2027-01-05 09:04:00.007 info  early\n");
    }

    #[test]
    fn a_new_day_starts_a_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut writer = writer(tmp.path());
        writer.write(&at("2027-01-05 23:59", "late"));
        writer.write(&at("2027-01-06 00:01", "early"));
        writer.save();
        let read = |day| fs::read_to_string(tmp.path().join(file_name(self::day(day)))).unwrap();
        assert!(read("2027-01-05").ends_with(" info  late\n"));
        assert!(read("2027-01-06").ends_with(" info  early\n"));
    }

    #[test]
    fn each_start_and_each_day_begins_with_the_details() {
        use crate::system_info::{Details, Graphics, Window};

        let tmp = tempfile::tempdir().unwrap();
        let latest = Latest::new(Details::gather(Some("1a2b3c4d5e6f"), None));
        let started = |latest: &Latest| {
            Writer::new(
                tmp.path().to_path_buf(),
                Homes::default(),
                Some(latest.clone()),
            )
        };
        let mut writer = started(&latest);
        writer.write(&at("2027-01-05 23:58", "first"));
        writer.write(&at("2027-01-05 23:59", "second"));
        // The window opens, and the next day's file has what it draws with.
        latest.set_window(Window {
            graphics: Some(Graphics {
                name: "Test card".into(),
                driver: None,
                api: "Vulkan".into(),
            }),
            screens: vec![1.0],
        });
        writer.write(&at("2027-01-06 00:01", "third"));
        writer.save();
        // Cerno starts again the same day, and adds to the file.
        let mut again = started(&latest);
        again.write(&at("2027-01-06 09:00", "fourth"));
        again.save();
        let read = |day| fs::read_to_string(tmp.path().join(file_name(self::day(day)))).unwrap();
        let version = format!("Cerno {}, commit 1a2b3c4d5e6f", env!("CARGO_PKG_VERSION"));
        let first = read("2027-01-05");
        assert!(
            first.starts_with("2027-01-05 23:58:00.000 info  "),
            "{first}"
        );
        assert_eq!(first.matches(&version).count(), 1, "{first}");
        let before = "\n    Graphics: not known before the window opens\n";
        assert!(first.contains(before), "{first}");
        assert!(first.ends_with(" info  first\n2027-01-05 23:59:00.000 info  second\n"));
        let second = read("2027-01-06");
        assert_eq!(second.matches(&version).count(), 2, "{second}");
        assert_eq!(
            second
                .matches("\n    Graphics: Test card, Vulkan\n")
                .count(),
            2
        );
        assert!(second.contains(" info  third\n2027-01-06 09:00:00.000 info  Cerno "));
        assert!(second.ends_with(" info  fourth\n"), "{second}");
    }

    #[test]
    fn an_earlier_days_line_goes_in_the_open_file() {
        let tmp = tempfile::tempdir().unwrap();
        let mut writer = writer(tmp.path());
        writer.write(&at("2027-01-06 00:00", "first"));
        writer.write(&at("2027-01-05 23:59", "queued late"));
        writer.save();
        let text = fs::read_to_string(tmp.path().join(file_name(day("2027-01-06")))).unwrap();
        assert!(text.ends_with(" info  queued late\n"), "{text}");
        assert!(text.contains(" info  first\n"), "{text}");
        assert!(!tmp.path().join(file_name(day("2027-01-05"))).exists());
    }

    #[test]
    fn a_full_day_gets_one_note() {
        let tmp = tempfile::tempdir().unwrap();
        // As a file left full by an earlier start, with its note.
        let path = log_of(tmp.path(), day("2027-01-05"), MOST_BYTES - 50);
        let mut writer = writer(tmp.path());
        writer.write(&at("2027-01-05 10:00", "doesn't fit"));
        writer.save();
        assert_eq!(fs::metadata(&path).unwrap().len(), MOST_BYTES - 50);
    }

    #[test]
    fn the_byte_count_stays_when_the_folder_cant_be_read() {
        let tmp = tempfile::tempdir().unwrap();
        let blocked = tmp.path().join("file");
        fs::write(&blocked, "").unwrap();
        let mut writer = writer(&blocked);
        writer.total = 123;
        writer.clean(day("2027-01-05"), MOST_BYTES);
        assert_eq!(writer.total, 123);
    }

    #[test]
    fn a_full_queue_drops_lines_and_counts_them() {
        let (send, receive) = mpsc::sync_channel(1);
        let log = LogFile {
            folder: PathBuf::new(),
            level: LevelFilter::Info,
            send,
            dropped: Arc::new(AtomicU64::new(0)),
        };
        for _ in 0..3 {
            line(&log, "cerno", Level::Info, format_args!("waiting"));
        }
        assert_eq!(log.dropped.load(Ordering::Relaxed), 2);
        drop(receive);
    }

    #[test]
    fn a_nearly_full_day_takes_the_line_without_the_details() {
        let tmp = tempfile::tempdir().unwrap();
        let before = MOST_BYTES - NOTE_ROOM - 100;
        let path = log_of(tmp.path(), day("2027-01-05"), before);
        let details = Latest::new(crate::system_info::Details::gather(None, None));
        let mut writer = Writer::new(tmp.path().to_path_buf(), Homes::default(), Some(details));
        writer.write(&at("2027-01-05 10:00", "fits"));
        writer.save();
        let bytes = fs::read(&path).unwrap();
        let end = String::from_utf8(bytes[before as usize..].to_vec()).unwrap();
        assert!(
            end.ends_with(" info  fits\n") && !end.contains("Cerno"),
            "{end}"
        );
    }

    #[test]
    fn a_full_day_says_so_and_then_stops() {
        let tmp = tempfile::tempdir().unwrap();
        let before = MOST_BYTES - NOTE_ROOM - 40;
        let path = log_of(tmp.path(), day("2027-01-05"), before);
        let mut writer = writer(tmp.path());
        writer.write(&at("2027-01-05 10:00", "fits"));
        writer.write(&at("2027-01-05 10:01", "doesn't fit"));
        writer.write(&at("2027-01-05 10:02", "after"));
        writer.save();
        let bytes = fs::read(&path).unwrap();
        assert!((bytes.len() as u64) < MOST_BYTES, "{}", bytes.len());
        let end = String::from_utf8(bytes[before as usize..].to_vec()).unwrap();
        let lines: Vec<&str> = end.lines().map(|line| &line[24..]).collect();
        assert_eq!(
            lines,
            [
                "info  fits",
                "warn  The log has reached 50 MB, so nothing more is written to it today"
            ]
        );
        // The next day starts again.
        writer.write(&at("2027-01-06 10:00", "next day"));
        writer.save();
        assert!(!path.exists());
        assert!(tmp.path().join(file_name(day("2027-01-06"))).exists());
    }

    #[test]
    fn dropped_lines_are_counted_in_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let writer = writer(tmp.path());
        writer.dropped.store(3, Ordering::Relaxed);
        let (send, receive) = mpsc::sync_channel(1);
        let now = zone::now();
        let line = Line {
            time: now.timestamp().try_into().unwrap(),
            ..at("2027-01-05 10:00", "kept")
        };
        send.send(Message::Line(line)).unwrap();
        drop(send);
        let dropped = writer.dropped.clone();
        writer.run(receive, now.date());
        assert_eq!(dropped.load(Ordering::Relaxed), 0);
        let text = fs::read_to_string(tmp.path().join(file_name(now.date()))).unwrap();
        assert!(text.contains(" info  kept\n"), "{text}");
        assert!(
            text.contains(" warn  3 lines were dropped because the disk fell behind\n"),
            "{text}"
        );
    }

    #[test]
    fn a_folder_that_cant_be_made_loses_the_lines_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let blocked = tmp.path().join("file");
        fs::write(&blocked, "").unwrap();
        let log = LogFile::start(
            blocked.join("logs"),
            LevelFilter::Info,
            Homes::default(),
            None,
        );
        line(&log, "cerno", Level::Info, format_args!("lost"));
        log.flush();
        assert!(blocked.is_file());
    }
}
