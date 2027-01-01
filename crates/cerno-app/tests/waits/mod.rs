//! Waits for what Cerno does in the background, for the library tests and the tests in this folder.
//! They share one limit, which is long enough for a busy computer, and a wait ends as soon as it can. When it gives up, it says what never came and what the window shows (#476).

#![allow(dead_code, reason = "not every test binary uses every wait")]

use std::fmt::Debug;
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::Rect;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// How long a wait goes on before the test fails. A test that passes never waits this long, so a
/// longer limit costs nothing. Moving or emptying the cache waits for the disk several times in a row,
/// which can take most of a minute on a busy computer.
pub const PATIENCE: Duration = Duration::from_secs(120);

/// Drops `value` on a thread of its own, and fails the test when that doesn't come back. `what` says
/// what the drop would wait for.
#[track_caller]
pub fn until_dropped<T: Send + 'static>(value: T, what: &str) {
    let (send, dropped) = std::sync::mpsc::channel();
    thread::spawn(move || {
        drop(value);
        send.send(())
    });
    dropped.recv_timeout(PATIENCE).expect(what);
}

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

/// Draws frames until something labelled `label` shows, is on, and has stayed in its place for 20 frames.
/// A dialog moves as its content changes, and a click goes to where a button was before.
#[track_caller]
pub fn until_still<State>(harness: &mut Harness<'_, State>, label: &str) {
    let (mut place, mut still) = (Rect::NOTHING, 0);
    until(harness, label, |harness| {
        let node = harness.query_by_label(label);
        let node = node.filter(|node| !node.accesskit_node().is_disabled());
        let now = node.map_or(Rect::NOTHING, |node| node.rect());
        let same = now != Rect::NOTHING && now == place;
        still = if same { still + 1 } else { 0 };
        place = now;
        still == 20
    });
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

/// Waits as `until_true` does, but for less long, and gives whether it came. It's for a stand-in that runs
/// on a thread of Cerno's, where a panic would hide what the test is about.
pub fn comes(mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + PATIENCE / 4;
    while !done() {
        if Instant::now() >= deadline {
            return false;
        }
        #[expect(clippy::disallowed_methods, reason = "this is the shared wait")]
        thread::sleep(Duration::from_millis(1));
    }
    true
}

/// Asks `now` until it gives `expected`, for a test that knows the whole answer. When it gives up, it
/// says what came instead. `now` takes in the news itself, as with `until_true`.
#[track_caller]
pub fn until_equal<T, E>(what: &str, expected: &E, mut now: impl FnMut() -> T)
where
    T: PartialEq<E> + Debug,
    E: Debug + ?Sized,
{
    let deadline = Instant::now() + PATIENCE;
    loop {
        let came = now();
        if came == *expected {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "{what:?} never came to {expected:?}. The last was {came:?}"
        );
        #[expect(clippy::disallowed_methods, reason = "this is the shared wait")]
        thread::sleep(Duration::from_millis(1));
    }
}
