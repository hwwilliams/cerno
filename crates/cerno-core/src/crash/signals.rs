//! SIGTERM, SIGHUP and SIGINT count as a normal close (D-156). The system sends one when it asks
//! Cerno to quit, such as at a shutdown.

use std::io;
use std::sync::Arc;
use std::thread;

use signal_hook::consts::{SIGHUP, SIGINT, SIGTERM};
use signal_hook::iterator::Signals;
use signal_hook::low_level::{emulate_default_handler, signal_name};

use super::Marker;

/// The signals that ask Cerno to quit.
const QUIT: [i32; 3] = [SIGTERM, SIGHUP, SIGINT];

/// From now on, a signal that asks Cerno to quit ends `marker` as a normal close. Then the log is
/// written, and Cerno quits at once, as the signal made it do before.
pub fn finish_on_signals(marker: Arc<Marker>) -> io::Result<()> {
    let mut signals = Signals::new(QUIT)?;
    thread::Builder::new()
        .name("signals".into())
        .spawn(move || {
            let Some(signal) = signals.forever().next() else {
                return;
            };
            marker.finish();
            let name = signal_name(signal).unwrap_or("a signal");
            log::info!("Closed, since the system sent {name}");
            log::logger().flush();
            if let Err(e) = emulate_default_handler(signal) {
                eprintln!("cerno: can't quit on {name}: {e}");
                std::process::exit(128 + signal);
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::time::Duration;

    use crate::crash::hook::tests::{child_folder, run_child_with};
    use crate::crash::last_ending;

    #[test]
    fn a_signal_to_quit_is_a_normal_close() {
        if let Some(folder) = child_folder() {
            let marker = Marker::begin(&folder.join("crashes")).unwrap();
            finish_on_signals(Arc::new(marker)).unwrap();
            std::fs::write(folder.join(".ready"), "").unwrap();
            // Waits for the signal, which ends the process.
            thread::sleep(Duration::from_secs(60));
            return;
        }
        for signal in QUIT {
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
            assert!(!ended.success);
            let crashes = tmp.path().join("crashes");
            assert_eq!(last_ending(&crashes), None, "{}", ended.stderr);
            assert!(std::fs::read_dir(&crashes).unwrap().next().is_none());
        }
    }
}
