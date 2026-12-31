//! SIGTERM, SIGHUP and SIGINT count as a normal close (D-157). The system sends one when it asks
//! Cerno to quit, such as at a shutdown.

use std::fs;
use std::io;
use std::sync::mpsc;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use signal_hook::low_level::{emulate_default_handler, signal_name};

/// From now on, a signal that asks Cerno to quit calls `finish`, on a thread of its own. If Cerno is
/// still there afterward, the log is written, and the signal ends Cerno as it did before. A signal that
/// was ignored when Cerno started stays ignored.
pub fn finish_on_signals(finish: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let wanted = wanted(fs::read_to_string("/proc/self/status").ok().as_deref());
    let (send, started) = mpsc::channel();
    // The signals are taken on the thread that hears them. Taken here, a thread that failed to start
    // would leave them ignored.
    thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            let mut signals = match Signals::new(&wanted) {
                Ok(signals) => signals,
                Err(e) => return drop(send.send(Err(e))),
            };
            let _ = send.send(Ok(()));
            let Some(signal) = signals.forever().next() else {
                return;
            };
            let name = signal_name(signal).unwrap_or("a signal");
            log::info!("Closing, since the system sent {name}");
            finish();
            log::logger().flush();
            let _ = emulate_default_handler(signal);
            // Only a signal whose usual action doesn't end a program gets here.
            std::process::exit(128 + signal);
        })?;
    started
        .recv()
        .unwrap_or_else(|_| Err(io::Error::other("the thread for signals ended")))
}

/// The signals to hear (D-157), from the text of `/proc/self/status`. That's SIGTERM, SIGHUP and
/// SIGINT, less any that were ignored when Cerno started, as `nohup` and a shell's background job
/// ignore some. Without that text, which macOS doesn't have, it's SIGTERM alone.
fn wanted(status: Option<&str>) -> Vec<i32> {
    let ignored = status
        .and_then(|text| text.lines().find_map(|line| line.strip_prefix("SigIgn:")))
        .and_then(|mask| u64::from_str_radix(mask.trim(), 16).ok());
    let Some(ignored) = ignored else {
        return vec![SIGTERM];
    };
    [SIGTERM, SIGHUP, SIGINT]
        .into_iter()
        .filter(|signal| ignored & (1 << (signal - 1)) == 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    use crate::crash::hook::tests::{child_folder, run_child_with};
    use crate::crash::{Marker, last_ending};

    #[test]
    fn a_signal_to_quit_is_a_normal_close() {
        if let Some(folder) = child_folder() {
            let marker = Marker::begin(&folder.join("crashes")).unwrap();
            finish_on_signals(move || marker.finish()).unwrap();
            std::fs::write(folder.join(".ready"), "").unwrap();
            // Waits for the signal, which ends the process.
            thread::sleep(Duration::from_secs(60));
            return;
        }
        let status = fs::read_to_string("/proc/self/status").ok();
        for signal in wanted(status.as_deref()) {
            let tmp = tempfile::tempdir().unwrap();
            let ready = tmp.path().join(".ready");
            let name = "a_signal_to_quit_is_a_normal_close";
            let ended = run_child_with(module_path!(), name, tmp.path(), |child| {
                for _ in 0..3000 {
                    if ready.exists() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(10));
                }
                let pid = rustix::process::Pid::from_child(child);
                let sent = rustix::process::Signal::from_named_raw(signal).unwrap();
                rustix::process::kill_process(pid, sent).unwrap();
            });
            assert_eq!(ended.signal, Some(signal), "{}", ended.stderr);
            let crashes = tmp.path().join("crashes");
            assert_eq!(last_ending(&crashes), None, "{}", ended.stderr);
            assert!(fs::read_dir(&crashes).unwrap().next().is_none());
        }
    }

    #[test]
    fn a_signal_ignored_at_start_stays_ignored() {
        let status = "Name:\tcerno\nSigIgn:\t0000000000000001\nSigCgt:\t0\n";
        assert_eq!(wanted(Some(status)), [SIGTERM, SIGINT]);
        let none = "SigIgn:\t0000000000000000\n";
        assert_eq!(wanted(Some(none)), [SIGTERM, SIGHUP, SIGINT]);
        let all = "SigIgn:\t0000000000004003\n";
        assert_eq!(wanted(Some(all)), Vec::<i32>::new());
        assert_eq!(wanted(None), [SIGTERM]);
        assert_eq!(wanted(Some("SigIgn:\tzz\n")), [SIGTERM]);
    }
}
