//! The panic hook that writes the reports (D-153, D-154).

use std::backtrace::Backtrace;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::Duration;

use chrono::Local;

use super::{Panic, keep_newest, log_section, report_text, write_report};
use crate::log_file::{self, Homes};

/// How long the failing thread waits for its report (D-154).
pub const WAIT: Duration = Duration::from_secs(2);

/// The name of the thread that writes a report. A panic there writes no report, so a report that
/// can't be written never leads to another.
const THREAD: &str = "crash report";

/// Where reports go, and what they hold besides the panic.
#[derive(Debug, Clone)]
pub struct Reports {
    pub folder: PathBuf,
    /// The folder of the log files, whose newest file ends each report. None when Cerno has no
    /// log file.
    pub log_folder: Option<PathBuf>,
    /// The home folders that a report shows as `~`.
    pub homes: Homes,
    /// What starts each report, as `system_details` gives it.
    pub system: String,
}

/// A panic as the failing thread sees it. The backtrace is taken there, and its names are looked up
/// on the thread that writes, which may have to wait for them.
struct Caught {
    message: String,
    place: Option<String>,
    thread: String,
    backtrace: Backtrace,
}

impl Caught {
    fn of(info: &PanicHookInfo) -> Caught {
        Caught {
            message: info
                .payload_as_str()
                .unwrap_or("a panic with no message")
                .to_owned(),
            place: info.location().map(ToString::to_string),
            thread: thread::current().name().unwrap_or("unnamed").to_owned(),
            backtrace: Backtrace::force_capture(),
        }
    }
}

impl Reports {
    /// Writes a report for each panic on any thread from now on. The usual message still goes to
    /// standard error first.
    pub fn install(self) {
        let reports = Arc::new(self);
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            previous(info);
            if thread::current().name() != Some(THREAD) {
                reports.report(info);
            }
        }));
    }

    /// Writes a report for the panic that `info` tells of, and gives its path. The report is
    /// written on a thread of its own, so a lock that the failing thread holds can't stop it. The
    /// failing thread waits for it for `WAIT` at most, and then gives None.
    fn report(self: &Arc<Self>, info: &PanicHookInfo) -> Option<PathBuf> {
        let caught = Caught::of(info);
        // Nothing would write the queued lines while their own thread waits here.
        let wait_for_log = caught.thread != log_file::THREAD;
        let (send, done) = mpsc::channel();
        let reports = self.clone();
        let spawned = thread::Builder::new().name(THREAD.into()).spawn(move || {
            let _ = send.send(reports.write(caught, wait_for_log));
        });
        if let Err(e) = spawned {
            eprintln!("cerno: can't start writing a crash report: {e}");
            return None;
        }
        done.recv_timeout(WAIT).ok().flatten()
    }

    /// Writes the report for `caught`, and gives its path. The part up to the log is written
    /// first, so a report that runs out of time still has it. Then the error goes in the log,
    /// which this waits to be written when `wait_for_log` is true (D-154). The last lines of the
    /// log go at the end.
    fn write(&self, caught: Caught, wait_for_log: bool) -> Option<PathBuf> {
        let now = Local::now();
        let panic = Panic {
            message: caught.message,
            place: caught.place,
            thread: caught.thread,
            backtrace: caught.backtrace.to_string(),
        };
        let text = report_text(&self.system, &panic, now, &self.homes);
        let path = write_report(&self.folder, now.naive_local(), &text)
            .inspect_err(|e| eprintln!("cerno: can't write a crash report: {e}"))
            .ok()?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        log::error!(
            "Cerno hit an error on the thread {}, and saved the crash report {name}: {}",
            panic.thread,
            panic.message.trim_end(),
        );
        if wait_for_log {
            log::logger().flush();
        }
        let log = self.log_folder.as_deref().and_then(log_file::newest);
        let section = log_section(log.as_deref(), &self.homes);
        if let Err(e) = append(&path, &section) {
            eprintln!("cerno: can't add the log to the crash report {name}: {e}");
        }
        keep_newest(&self.folder);
        Some(path)
    }
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::fs;
    use std::process::{Command, Output};
    use std::time::Instant;

    use log::LevelFilter;

    use crate::crash::{reports, system_details};
    use crate::log_file::LogFile;

    /// Set in a child copy of the test binary, to the temp folder that it works in.
    const CHILD: &str = "CERNO_CRASH_TEST";

    /// The temp folder, when this is the child copy.
    pub(crate) fn child_folder() -> Option<PathBuf> {
        std::env::var_os(CHILD).map(PathBuf::from)
    }

    /// Runs the test `name` in `module` alone, in a child copy of this test binary, with `folder`
    /// as its temp folder. A panic hook there never reaches the other tests.
    pub(crate) fn run_child(module: &str, name: &str, folder: &Path) -> Output {
        // Test names leave out the crate's name.
        let (_, module) = module.split_once("::").unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
            .args(["--test-threads", "1"])
            .env(CHILD, folder)
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("running 1 test"), "{stdout}");
        output
    }

    /// Reports written to `folder`/crashes, with the home folder `folder`.
    fn reports_in(folder: &Path) -> Reports {
        Reports {
            folder: folder.join("crashes"),
            log_folder: Some(folder.join("logs")),
            homes: Homes::new(&[folder.to_path_buf()]),
            system: system_details(),
        }
    }

    #[test]
    fn a_panic_on_any_thread_writes_a_report() {
        if let Some(folder) = child_folder() {
            let homes = Homes::new(std::slice::from_ref(&folder));
            let log = LogFile::start(folder.join("logs"), LevelFilter::Info, homes);
            log.install().unwrap();
            log::info!("Opened {}", folder.join("Photos").display());
            reports_in(&folder).install();
            let photo = folder.join("Photos/a.jpg");
            let loader = thread::Builder::new().name("loader".into());
            let ended = loader.spawn(move || panic!("can't load {}", photo.display()));
            assert!(ended.unwrap().join().is_err());
            panic!("stopped in {}", folder.display());
        }
        let tmp = tempfile::tempdir().unwrap();
        let output = run_child(
            module_path!(),
            "a_panic_on_any_thread_writes_a_report",
            tmp.path(),
        );
        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("panicked at"), "{stderr}");

        let found = reports(&tmp.path().join("crashes")).unwrap();
        assert_eq!(found.len(), 2, "{stderr}");
        let texts: Vec<String> = found
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect();
        let home = tmp.path().to_str().unwrap();
        for (text, (thread, message)) in texts.iter().zip([
            ("loader", "can't load ~/Photos/a.jpg"),
            (
                "crash::hook::tests::a_panic_on_any_thread_writes_a_report",
                "stopped in ~",
            ),
        ]) {
            assert!(!text.contains(home), "{text}");
            let version = format!("\n\nCerno {}\nSystem: ", env!("CARGO_PKG_VERSION"));
            assert!(text.contains(&version), "{text}");
            assert!(text.contains(&format!("\nError: {message}\n")), "{text}");
            assert!(
                text.contains("\nPlace: crates/cerno-core/src/crash/hook.rs:"),
                "{text}"
            );
            assert!(text.contains(&format!("\nThread: {thread}\n")), "{text}");
            assert!(text.contains("\nBacktrace:\n   0: "), "{text}");
            assert!(text.contains(" info  Opened ~/Photos\n"), "{text}");
            let logged = format!(" error Cerno hit an error on the thread {thread}, and saved");
            assert!(text.contains(&logged), "{text}");
        }
    }

    /// A log whose `flush` takes ten seconds.
    struct SlowLog;

    impl log::Log for SlowLog {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, _: &log::Record) {}
        fn flush(&self) {
            thread::sleep(Duration::from_secs(10));
        }
    }

    /// Sets off a panic on a thread named `name`, and gives how long its hook took.
    fn timed_panic(name: &str) -> Duration {
        let start = Instant::now();
        let thread = thread::Builder::new().name(name.into());
        assert!(
            thread
                .spawn(|| panic!("on purpose"))
                .unwrap()
                .join()
                .is_err()
        );
        start.elapsed()
    }

    #[test]
    fn a_log_that_holds_the_report_up_holds_the_failing_thread_two_seconds_at_most() {
        if let Some(folder) = child_folder() {
            log::set_logger(&SlowLog).unwrap();
            log::set_max_level(LevelFilter::Info);
            let mut reports = reports_in(&folder);
            reports.log_folder = None;
            reports.install();
            let took = timed_panic("loader");
            assert!(took >= WAIT && took < WAIT * 2, "{took:?}");
            // On the log's own thread, the report doesn't wait for the log.
            let took = timed_panic(log_file::THREAD);
            assert!(took < WAIT, "{took:?}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_log_that_holds_the_report_up_holds_the_failing_thread_two_seconds_at_most";
        let output = run_child(module_path!(), name, tmp.path());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        let found = reports(&tmp.path().join("crashes")).unwrap();
        assert_eq!(found.len(), 2);
        // Each has its part up to the log, and the one that didn't wait has the end too.
        let texts: Vec<String> = found
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect();
        let first = texts.iter().find(|t| t.contains("Thread: loader")).unwrap();
        assert!(first.contains("\nBacktrace:\n"), "{first}");
        let log_thread = format!("Thread: {}\n", log_file::THREAD);
        let second = texts.iter().find(|t| t.contains(&log_thread)).unwrap();
        assert!(
            second.ends_with("\nThere's no log file to add.\n"),
            "{second}"
        );
    }

    #[test]
    fn a_report_that_cant_be_written_is_told_on_the_terminal() {
        if let Some(folder) = child_folder() {
            let mut reports = reports_in(&folder);
            // A file stands where the folder would be made.
            reports.folder = folder.join("file");
            fs::write(&reports.folder, "").unwrap();
            reports.install();
            timed_panic("loader");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_report_that_cant_be_written_is_told_on_the_terminal";
        let output = run_child(module_path!(), name, tmp.path());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stderr}");
        assert!(
            stderr.contains("cerno: can't write a crash report: "),
            "{stderr}"
        );
    }
}
