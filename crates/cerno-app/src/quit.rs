//! What Cerno still finishes when a signal asks it to quit (D-157).

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use cerno_core::crash::{self, Marker};

use crate::marks::Unwritten;

/// The longest Cerno waits for the sidecars, so a drive that doesn't answer can't hold up a shutdown.
const WRITE_FOR: Duration = Duration::from_secs(30);

/// From now on, a signal that asks Cerno to quit ends `marker` as a normal close. Cerno then ends once
/// the marks made so far are in their sidecars. `unwritten` is filled once the window has its marks.
pub fn finish_on_signals(marker: Option<Arc<Marker>>, unwritten: Arc<OnceLock<Unwritten>>) {
    let finish = move || {
        // First, since the system may kill Cerno before the sidecars are written.
        if let Some(marker) = marker {
            marker.finish();
        }
        if let Some(unwritten) = unwritten.get()
            && !unwritten.wait(WRITE_FOR)
        {
            log::warn!("Some marks weren't written, since a sidecar took too long");
        }
    };
    if let Err(e) = crash::finish_on_signals(finish) {
        log::warn!("Can't listen for the signals that ask Cerno to quit: {e}");
    }
}
