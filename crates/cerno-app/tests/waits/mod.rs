//! Waits for what Cerno does in the background, for the library tests and the tests in this folder.
//! Every wait has the same limit, which is long enough for a busy computer, and a wait ends as soon
//! as it can. When it gives up, it says what never came and what the window shows (#476).

#![allow(dead_code, reason = "not every test binary uses both waits")]

use std::thread;
use std::time::{Duration, Instant};

use egui_kittest::Harness;

/// How long a wait goes on before the test fails. A test that passes never waits this long, so a
/// longer limit costs nothing.
const PATIENCE: Duration = Duration::from_secs(60);

/// Draws frames until `done`. `what` says what the test waits for.
#[track_caller]
pub fn until<'a, State>(
    harness: &mut Harness<'a, State>,
    what: &str,
    mut done: impl FnMut(&mut Harness<'a, State>) -> bool,
) {
    let deadline = Instant::now() + PATIENCE;
    while !done(harness) {
        assert!(
            Instant::now() < deadline,
            "{what:?} never came. The window shows: {:#?}",
            harness.root()
        );
        harness.step();
        thread::sleep(Duration::from_millis(5));
    }
}

/// Tries `done` until it holds, for a test without a window. `done` takes in the news itself, as a
/// frame would. `what` says what the test waits for.
#[track_caller]
pub fn until_true(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done() {
        assert!(Instant::now() < deadline, "{what:?} never came");
        thread::sleep(Duration::from_millis(1));
    }
}
