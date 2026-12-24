//! Kills while Cerno writes the files that the next start reads: the log (D-148), the marker that says
//! how Cerno ended, and a crash report (D-154 to D-159).

use std::fs;
use std::io::Write as _;
use std::path::Path;

use chrono::Local;
use log::{Level, LevelFilter, Log, Record};

use super::{Write, kill_tests};
use crate::crash::{Ending, Marker, last_ending, log_section, reports, write_report};
use crate::log_file::{Homes, LogFile, clean, last_lines, newest};

/// The folders of the log and the crash reports in a run.
const LOGS: &str = "logs";
const CRASHES: &str = "crashes";

/// Writes the log, the marker and a crash report as a Cerno does that hits an error and closes.
struct Start;

/// A crash report long enough to be cut partway. It has letters of more than one byte, which a cut may
/// split.
fn report_text() -> String {
    "Cerno crash report, written now\n\nError: can't load ~/Fotos/Café/a.jpg\n".repeat(300)
}

/// Writes `count` lines to `log` and waits until they're written.
fn log_lines(log: &LogFile, count: usize) {
    for n in 0..count {
        log.log(
            &Record::builder()
                .args(format_args!("Opened ~/Fotos/Café/{n}.jpg"))
                .level(Level::Info)
                .target("cerno_core")
                .build(),
        );
    }
    log.flush();
}

impl Write for Start {
    fn setup(&self, _run: &Path) {}

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        let marker = Marker::begin(&run.join(CRASHES)).unwrap();
        step();
        let log = LogFile::start(run.join(LOGS), LevelFilter::Info, Homes::default(), None);
        log_lines(&log, 200);
        step();
        let time = Local::now().naive_local();
        let report = write_report(&run.join(CRASHES), time, &report_text()).unwrap();
        let name = report.file_name().unwrap().to_str().unwrap();
        marker.note_report(name);
        step();
        // The end of the log goes on the report afterwards, as the panic hook adds it.
        let section = log_section(newest(&run.join(LOGS)).as_deref(), &Homes::default());
        let mut file = fs::OpenOptions::new().append(true).open(&report).unwrap();
        file.write_all(section.as_bytes()).unwrap();
        step();
        log_lines(&log, 200);
        step();
        marker.finish();
        step();
    }

    fn compares_states(&self) -> bool {
        false
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        let (logs, crashes) = (run.join(LOGS), run.join(CRASHES));
        let mut left = Vec::new();
        let names = |folder: &Path| -> Vec<String> {
            let entries = fs::read_dir(folder).into_iter().flatten();
            entries
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect()
        };
        if names(&crashes)
            .iter()
            .any(|name| name.starts_with(".starting-"))
        {
            left.push("a half-made marker");
        }
        let found = reports(&crashes).unwrap_or_default();
        let whole = report_text();
        for report in &found {
            let text = fs::read(report).unwrap();
            let (start, end) = text.split_at(text.len().min(whole.len()));
            assert!(whole.as_bytes().starts_with(start));
            if end.is_empty() {
                left.push(match start.len() < whole.len() {
                    true => "a crash report cut short",
                    false => "a crash report without the end of the log",
                });
            } else if !end.starts_with(b"\nThe last ") || !end.ends_with(b"\n") {
                left.push("a crash report with the end of the log cut short");
            }
        }
        if let Some(log) = newest(&logs)
            && !fs::read(&log).unwrap().ends_with(b"\n")
        {
            left.push("a log line cut short");
        }
        // The next start reads how this one ended. A marker that no one holds is deleted, and a
        // half-made one is left until it's a minute old.
        match last_ending(&crashes) {
            None | Some(Ending::NotClosed) | Some(Ending::HitError(_)) => {}
            Some(Ending::ClosedOnError(report)) => assert!(found.contains(&report)),
        }
        assert!(
            !names(&crashes)
                .iter()
                .any(|name| name.starts_with(".running-"))
        );
        // Then it starts its own marker and log, and reads the end of the log for a report.
        let marker = Marker::begin(&crashes).unwrap();
        let log = LogFile::start(logs.clone(), LevelFilter::Info, Homes::default(), None);
        log_lines(&log, 1);
        let newest = newest(&logs).unwrap();
        assert!(last_lines(&newest, 200).unwrap().ends_with(".jpg\n"));
        assert!(log_section(Some(&newest), &Homes::default()).contains("The last "));
        clean(&logs, Local::now().date_naive()).unwrap();
        marker.finish();
        left
    }
}

kill_tests!(
    Start,
    a_killed_cerno_leaves_files_the_next_start_reads,
    many_killed_starts,
    "kills the writes of the log, the marker and a crash report as many times as CERNO_KILLS says"
);
