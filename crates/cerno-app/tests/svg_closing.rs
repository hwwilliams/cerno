//! Closes Cerno while its helper draws a slow SVG. That ends the helpers for the whole process, so
//! this file holds one test.

use std::fs;
use std::thread;
use std::time::{Duration, Instant};

use cerno_core::{Size, load_picture, pair, svg};

#[test]
fn closing_cerno_doesnt_wait_for_a_slow_svg() {
    svg::use_helper(env!("CARGO_BIN_EXE_cerno"));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.svg");
    let slow = cerno_test_files::slow_svg_parts();
    fs::write(&path, cerno_test_files::svg(200, 100, &slow)).unwrap();
    let photo = pair([path]).remove(0);
    let drawing = thread::spawn(move || load_picture(&photo, Size::long_side(4096)));
    #[expect(
        clippy::disallowed_methods,
        reason = "the drawing has to be under way, which nothing tells"
    )]
    thread::sleep(Duration::from_millis(300));
    assert!(!drawing.is_finished());
    let closed = Instant::now();
    svg::stop_helpers();
    assert!(drawing.join().unwrap().is_err());
    // The helper would go on for 5 seconds of a core.
    assert!(closed.elapsed() < Duration::from_secs(3));
}
