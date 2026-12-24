//! The panic hook that writes the reports (D-154, D-155).

use std::backtrace::Backtrace;
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::io::Write;
use std::panic::{self, PanicHookInfo};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, TryLockError, mpsc};
use std::thread;
use std::time::Duration;

use chrono::Local;

use super::{
    Marker, Panic, backtrace_section, keep_newest, log_section, report_text, write_report,
};
use crate::log_file::{self, Homes};
use crate::system_info::Latest;

/// How long the failing thread waits for its report (D-155).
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
    /// What starts each report: Cerno's version and the system's details, as they are when the
    /// report is written.
    pub system: Latest,
    /// The marker of the Cerno that runs, which lists the reports it writes (D-156).
    pub marker: Option<Arc<Marker>>,
}

/// What the hook keeps while Cerno runs.
struct Hook {
    reports: Reports,
    /// The places in the code that have written a report in this run (D-154).
    places: Mutex<HashSet<String>>,
}

impl Reports {
    /// Writes a report for each panic on any thread from now on, one for each place in the code
    /// (D-154). The usual message still goes to standard error first.
    pub fn install(self) {
        let hook = Arc::new(Hook {
            reports: self,
            places: Mutex::default(),
        });
        let previous = panic::take_hook();
        panic::set_hook(Box::new(move |info| {
            previous(info);
            if thread::current().name() != Some(THREAD) {
                hook.report(info);
            }
        }));
    }
}

impl Hook {
    /// Writes a report for the panic that `info` tells of. The report is written on a thread of
    /// its own, so a lock that the failing thread holds can't stop it. The failing thread waits for
    /// it for `WAIT` at most. A panic at a place that has a report from this run goes only to the
    /// log.
    fn report(self: &Arc<Self>, info: &PanicHookInfo) {
        let message = info.payload_as_str().unwrap_or("a panic with no message");
        let panic = Panic {
            message: message.to_owned(),
            place: info.location().map(ToString::to_string),
            thread: thread::current().name().unwrap_or("unnamed").to_owned(),
        };
        if !self.first_at(&panic) {
            log::error!(
                "Cerno hit the same error again on the thread {}: {}",
                panic.thread,
                panic.message.trim_end()
            );
            return;
        }
        // The names are looked up on the thread that writes. The standard library takes its lock
        // for backtraces here, which another report's thread may hold while it looks up names. That
        // wait ends when the lookup does.
        let backtrace = Backtrace::force_capture();
        let (send, done) = mpsc::channel();
        let hook = self.clone();
        let spawned = thread::Builder::new().name(THREAD.into()).spawn(move || {
            hook.write(&panic, &backtrace);
            let _ = send.send(());
        });
        match spawned {
            Ok(_) => {
                let _ = done.recv_timeout(WAIT);
            }
            Err(e) => eprintln!("cerno: can't start writing a crash report: {e}"),
        }
    }

    /// Whether `panic` is the first at its place in this run, which notes the place. Another
    /// failing thread may be noting one at the same moment, and this never waits for it.
    fn first_at(&self, panic: &Panic) -> bool {
        let place = panic.place.as_ref().unwrap_or(&panic.message).clone();
        match self.places.try_lock() {
            Ok(mut places) => places.insert(place),
            Err(TryLockError::Poisoned(places)) => places.into_inner().insert(place),
            Err(TryLockError::WouldBlock) => true,
        }
    }

    /// Writes the report for `panic`. The parts go in one at a time, so a report that runs out of
    /// time still has the error, and then the backtrace. Then the error goes in the log, and this
    /// waits for the log's thread to write it (D-155). The last lines of the log go at the end.
    fn write(&self, panic: &Panic, backtrace: &Backtrace) {
        let reports = &self.reports;
        let now = Local::now();
        let text = report_text(&reports.system.text(), panic, now, &reports.homes);
        let path = match write_report(&reports.folder, now.naive_local(), &text) {
            Ok(path) => path,
            Err(e) => return eprintln!("cerno: can't write a crash report: {e}"),
        };
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(marker) = &reports.marker {
            marker.note_report(&name);
        }
        let section = backtrace_section(&format!("{backtrace:#}"), &reports.homes);
        if let Err(e) = append(&path, &section) {
            eprintln!("cerno: can't add the backtrace to the crash report {name}: {e}");
        }
        log::error!(
            "Cerno hit an error on the thread {}, and saved the crash report {name}: {}",
            panic.thread,
            panic.message.trim_end(),
        );
        // Nothing would write the queued lines while their own thread waits for this.
        if panic.thread != log_file::THREAD {
            log::logger().flush();
        }
        let log = reports.log_folder.as_deref().and_then(log_file::newest);
        let section = log_section(log.as_deref(), &reports.homes);
        if let Err(e) = append(&path, &section) {
            eprintln!("cerno: can't add the log to the crash report {name}: {e}");
        }
        keep_newest(&reports.folder);
    }
}

/// Adds `text` to the end of the report at `path`.
pub(crate) fn append(path: &Path, text: &str) -> std::io::Result<()> {
    OpenOptions::new()
        .append(true)
        .open(path)?
        .write_all(text.as_bytes())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::fs;
    use std::process::Command;
    use std::time::Instant;

    use log::LevelFilter;

    use std::time::SystemTime;

    use crate::crash::{KEEP, reports};
    use crate::log_file::LogFile;

    /// Set in a child copy of the test binary, to the temp folder that it works in.
    const CHILD: &str = "CERNO_TEST_CHILD";

    /// The temp folder, when this is the child copy.
    pub(crate) fn child_folder() -> Option<PathBuf> {
        std::env::var_os(CHILD).map(PathBuf::from)
    }

    /// How a child copy of the test binary ended.
    pub(crate) struct Ended {
        pub success: bool,
        /// The signal that ended it, if one did.
        pub signal: Option<i32>,
        pub stderr: String,
    }

    /// Held while a child starts. A child holds a copy of each open file until it starts its
    /// program, and with it the lock on a marker, so a test that checks for a lock holds this.
    static SPAWN: Mutex<()> = Mutex::new(());

    /// Keeps any child from starting until it's dropped.
    pub(crate) fn no_spawns() -> std::sync::MutexGuard<'static, ()> {
        SPAWN
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The command that runs the test `name` in `module` alone, in a child copy of this test binary,
    /// with `folder` as its temp folder. An ignored test runs too. The child starts in the root
    /// folder.
    pub(crate) fn child_command(module: &str, name: &str, folder: &Path) -> Command {
        // Test names leave out the crate's name.
        let (_, module) = module.split_once("::").unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([&format!("{module}::{name}"), "--exact", "--nocapture"])
            .args(["--include-ignored", "--test-threads", "1"])
            .env(CHILD, folder)
            .current_dir("/");
        command
    }

    /// Runs the test `name` in `module` alone, in a child copy of this test binary, as
    /// `child_command` does. A panic hook there never reaches the other tests. The child fails
    /// when it takes over a minute.
    pub(crate) fn run_child(module: &str, name: &str, folder: &Path) -> Ended {
        run_child_with(module, name, folder, |_| {})
    }

    /// Runs a child as `run_child` does, and calls `meanwhile` with it once it has started.
    pub(crate) fn run_child_with(
        module: &str,
        name: &str,
        folder: &Path,
        meanwhile: impl FnOnce(&std::process::Child),
    ) -> Ended {
        let (out, err) = (folder.join(".stdout"), folder.join(".stderr"));
        let spawning = no_spawns();
        let mut child = child_command(module, name, folder)
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .spawn()
            .unwrap();
        drop(spawning);
        meanwhile(&child);
        let until = Instant::now() + Duration::from_secs(60);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > until {
                let _ = child.kill();
                panic!("{name} didn't end within a minute");
            }
            thread::sleep(Duration::from_millis(20));
        };
        let stdout = fs::read_to_string(&out).unwrap();
        assert!(stdout.contains("running 1 test"), "{stdout}");
        Ended {
            success: status.success(),
            signal: std::os::unix::process::ExitStatusExt::signal(&status),
            stderr: fs::read_to_string(&err).unwrap(),
        }
    }

    fn read_all(paths: &[PathBuf]) -> Vec<String> {
        paths
            .iter()
            .map(|p| fs::read_to_string(p).unwrap())
            .collect()
    }

    /// Reports written to `folder`/crashes, with the home folder `folder`.
    fn reports_in(folder: &Path) -> Reports {
        Reports {
            folder: folder.join("crashes"),
            log_folder: Some(folder.join("logs")),
            homes: Homes::new(&[folder.to_path_buf()]),
            system: Latest::new(crate::system_info::Details::gather(None, None)),
            marker: None,
        }
    }

    #[test]
    fn a_panic_on_any_thread_writes_a_report() {
        // The folder of this crate stands for a home folder in the backtrace's paths.
        let source = env!("CARGO_MANIFEST_DIR");
        if let Some(folder) = child_folder() {
            let homes = Homes::new(std::slice::from_ref(&folder));
            let log = LogFile::start(folder.join("logs"), LevelFilter::Info, homes, None);
            log.install().unwrap();
            log::info!("Opened {}", folder.join("Photos").display());
            let mut reports = reports_in(&folder);
            reports.homes = Homes::new(&[folder.clone(), source.into()]);
            reports.install();
            let photo = folder.join("Photos/a.jpg");
            let loader = thread::Builder::new().name("loader".into());
            let ended = loader.spawn(move || panic!("can't load {}", photo.display()));
            assert!(ended.unwrap().join().is_err());
            panic!("stopped in {}", folder.display());
        }
        let tmp = tempfile::tempdir().unwrap();
        let ended = run_child(
            module_path!(),
            "a_panic_on_any_thread_writes_a_report",
            tmp.path(),
        );
        assert!(!ended.success);
        let stderr = ended.stderr;
        assert!(stderr.contains("panicked at"), "{stderr}");

        let found = reports(&tmp.path().join("crashes")).unwrap();
        assert_eq!(found.len(), 2, "{stderr}");
        let texts = read_all(&found);
        let home = tmp.path().to_str().unwrap();
        for (text, (thread, message)) in texts.iter().zip([
            ("loader", "can't load ~/Photos/a.jpg"),
            (
                "crash::hook::tests::a_panic_on_any_thread_writes_a_report",
                "stopped in ~",
            ),
        ]) {
            assert!(!text.contains(home) && !text.contains(source), "{text}");
            // The child started in the root folder, and still each path is whole.
            assert!(text.contains(" at ~/src/crash/hook.rs:"), "{text}");
            let version = format!("\n\nCerno {}, commit ", env!("CARGO_PKG_VERSION"));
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

    /// Runs `panics` on a thread named `name`, and gives how long it took with its hook.
    fn timed(name: &str, panics: impl FnOnce() + Send + 'static) -> Duration {
        let start = Instant::now();
        let thread = thread::Builder::new().name(name.into());
        assert!(thread.spawn(panics).unwrap().join().is_err());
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
            let took = timed("loader", || panic!("on purpose"));
            assert!(took >= WAIT && took < WAIT * 2, "{took:?}");
            // On the log's own thread, the report doesn't wait for the log.
            let took = timed(log_file::THREAD, || panic!("on purpose too"));
            assert!(took < WAIT, "{took:?}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_log_that_holds_the_report_up_holds_the_failing_thread_two_seconds_at_most";
        let ended = run_child(module_path!(), name, tmp.path());
        assert!(ended.success, "{}", ended.stderr);
        let found = reports(&tmp.path().join("crashes")).unwrap();
        assert_eq!(found.len(), 2);
        // Each has its part up to the log, and the one that didn't wait has the end too.
        let texts = read_all(&found);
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
            timed("loader", || panic!("on purpose"));
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_report_that_cant_be_written_is_told_on_the_terminal";
        let ended = run_child(module_path!(), name, tmp.path());
        let stderr = ended.stderr;
        assert!(ended.success, "{stderr}");
        assert!(
            stderr.contains("cerno: can't write a crash report: "),
            "{stderr}"
        );
    }

    #[test]
    fn a_place_writes_one_report_in_a_run_and_its_later_panics_go_to_the_log() {
        if let Some(folder) = child_folder() {
            let homes = Homes::new(std::slice::from_ref(&folder));
            let log = LogFile::start(folder.join("logs"), LevelFilter::Info, homes, None);
            log.install().unwrap();
            reports_in(&folder).install();
            let damaged = |n: u32| move || panic!("damaged file {n}");
            for n in 0..3 {
                timed("loader", damaged(n));
            }
            timed("loader", || panic!("another place"));
            log::logger().flush();
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_place_writes_one_report_in_a_run_and_its_later_panics_go_to_the_log";
        let ended = run_child(module_path!(), name, tmp.path());
        assert!(ended.success, "{}", ended.stderr);
        let texts = read_all(&reports(&tmp.path().join("crashes")).unwrap());
        assert_eq!(texts.len(), 2);
        assert!(
            texts[0].contains("\nError: damaged file 0\n"),
            "{}",
            texts[0]
        );
        assert!(
            texts[1].contains("\nError: another place\n"),
            "{}",
            texts[1]
        );
        let log = log_file::newest(&tmp.path().join("logs")).unwrap();
        let log = fs::read_to_string(log).unwrap();
        let again = " error Cerno hit the same error again on the thread loader: damaged file";
        assert_eq!(log.matches(again).count(), 2, "{log}");
    }

    #[test]
    fn a_new_report_leaves_the_ten_newest() {
        if let Some(folder) = child_folder() {
            let crashes = folder.join("crashes");
            let old = SystemTime::now() - Duration::from_secs(3600);
            for n in 0..KEEP as u64 {
                let at = Local::now().naive_local() - chrono::Duration::hours(1);
                let path = write_report(&crashes, at, "old").unwrap();
                let file = fs::File::options().write(true).open(&path).unwrap();
                file.set_modified(old + Duration::from_secs(n)).unwrap();
            }
            reports_in(&folder).install();
            timed("loader", || panic!("new"));
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let ended = run_child(
            module_path!(),
            "a_new_report_leaves_the_ten_newest",
            tmp.path(),
        );
        assert!(ended.success, "{}", ended.stderr);
        let texts = read_all(&reports(&tmp.path().join("crashes")).unwrap());
        assert_eq!(texts.len(), KEEP);
        assert!(texts[KEEP - 1].contains("\nError: new\n"));
        assert_eq!(texts.iter().filter(|text| *text == "old").count(), KEEP - 1);
    }

    /// A log whose `flush` panics, so the thread that writes a report panics too.
    struct PanickingLog;

    impl log::Log for PanickingLog {
        fn enabled(&self, _: &log::Metadata) -> bool {
            true
        }
        fn log(&self, _: &log::Record) {}
        fn flush(&self) {
            panic!("the log broke");
        }
    }

    #[test]
    fn a_panic_while_writing_a_report_writes_no_other() {
        if let Some(folder) = child_folder() {
            log::set_logger(&PanickingLog).unwrap();
            log::set_max_level(LevelFilter::Info);
            reports_in(&folder).install();
            let took = timed("loader", || panic!("first"));
            assert!(took < WAIT, "{took:?}");
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let name = "a_panic_while_writing_a_report_writes_no_other";
        let ended = run_child(module_path!(), name, tmp.path());
        assert!(ended.success, "{}", ended.stderr);
        let found = reports(&tmp.path().join("crashes")).unwrap();
        assert_eq!(found.len(), 1);
        assert!(ended.stderr.contains("the log broke"), "{}", ended.stderr);
    }
}
