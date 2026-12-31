//! Cerno closes its window when a signal asks it to quit (D-157).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread;
use std::time::Duration;

use cerno_core::crash::{self, Marker};
use eframe::egui::{Context, ViewportCommand, ViewportId};

/// The longest the window may take to close, so a drive that doesn't answer can't hold up a shutdown.
const CLOSE_FOR: Duration = Duration::from_secs(30);

/// From now on, a signal that asks Cerno to quit ends `marker` as a normal close. The window then closes
/// as when the user closes it, which finishes what must not be left half done. `window` is filled once
/// the window is there, and before that Cerno ends at once. Gives whether a signal has come.
pub fn finish_on_signals(
    marker: Option<Arc<Marker>>,
    window: Arc<OnceLock<Context>>,
) -> Arc<AtomicBool> {
    let asked = Arc::new(AtomicBool::new(false));
    let told = asked.clone();
    let finish = move || {
        told.store(true, Ordering::Relaxed);
        // First, since the system may kill Cerno before the window has closed.
        if let Some(marker) = marker {
            marker.finish();
        }
        if let Some(window) = window.get() {
            window.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            #[expect(
                clippy::disallowed_methods,
                reason = "Cerno ends during it, once the window has closed"
            )]
            thread::sleep(CLOSE_FOR);
            log::warn!("The window took too long to close, so the last marks may be lost");
        }
    };
    if let Err(e) = crash::finish_on_signals(finish) {
        log::warn!("Can't listen for the signals that ask Cerno to quit: {e}");
    }
    asked
}
