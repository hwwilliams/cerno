//! Waits for what Cerno does in the background, for the library tests and the tests in this folder.
//! They share one limit, which is long enough for a busy computer, and a wait ends as soon as it can. When it gives up, it says what never came and what the window shows (#476).

#![allow(dead_code, reason = "not every test binary uses both waits")]

use std::thread;
use std::time::{Duration, Instant};

use egui_kittest::Harness;

/// How long a wait goes on before the test fails. A test that passes never waits this long, so a
/// longer limit costs nothing. Moving or emptying the cache waits for the disk several times in a row,
/// which can take most of a minute on a busy computer.
pub const PATIENCE: Duration = Duration::from_secs(120);

/// The fewest frames that `until` draws before it gives up. A slow computer may draw only a few in
/// `PATIENCE`, and some of what tests wait for takes time on the window's own clock.
const LEAST_FRAMES: usize = 120;

/// Draws frames until `done`. `what` says what the test waits for.
#[track_caller]
pub fn until<'a, State>(
    harness: &mut Harness<'a, State>,
    what: &str,
    mut done: impl FnMut(&mut Harness<'a, State>) -> bool,
) {
    let deadline = Instant::now() + PATIENCE;
    let mut frames = 0;
    while !done(harness) {
        assert!(
            Instant::now() < deadline || frames < LEAST_FRAMES,
            "{what:?} never came. The window shows: {:#?}",
            harness.root()
        );
        harness.step();
        frames += 1;
        #[expect(clippy::disallowed_methods, reason = "this is the shared wait")]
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
        #[expect(clippy::disallowed_methods, reason = "this is the shared wait")]
        thread::sleep(Duration::from_millis(1));
    }
}
