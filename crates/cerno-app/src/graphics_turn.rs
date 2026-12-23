//! Lets one test at a time use the graphics card. NVIDIA's Linux driver can crash when several
//! threads of one program start and stop their own graphics devices at once. Every library test that
//! calls `Harness::render` needs a turn.

use std::sync::{Mutex, MutexGuard, PoisonError};

static TURN: Mutex<()> = Mutex::new(());

/// Waits for this test's turn. Take it before making the harness, so that the harness and its
/// graphics device are gone before the next test starts.
pub(crate) fn wait() -> MutexGuard<'static, ()> {
    // A test that failed during its turn doesn't stop the others.
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}
