//! Draws SVGs in the real helper, which is the built Cerno started again (D-182).

use std::fs;
use std::io;
use std::time::{Duration, Instant};

use cerno_core::{Photo, Picture, Size, load_picture, make_thumbnail, pair, svg};
use tempfile::TempDir;

const RED: &str = r#"<path fill="red" d="M0 0H200V100H0Z"/>"#;
const STOPPED: &str = "the SVG takes too long or too much memory to draw";

/// A photo that is an SVG with `parts` in it, for the helper to draw.
fn photo(parts: &str) -> (TempDir, Photo) {
    svg::use_helper(env!("CARGO_BIN_EXE_cerno"));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.svg");
    fs::write(&path, cerno_test_files::svg(200, 100, parts)).unwrap();
    (tmp, pair([path]).remove(0))
}

fn drawn(parts: &str, long: u32) -> io::Result<Picture> {
    let (_tmp, photo) = photo(parts);
    load_picture(&photo, Size::long_side(long))
}

#[test]
fn the_helper_draws_a_picture_and_a_thumbnail() {
    let (_tmp, photo) = photo(RED);
    let picture = load_picture(&photo, Size::long_side(1000)).unwrap();
    assert_eq!((picture.rgb.width, picture.rgb.height), (1000, 500));
    assert_eq!(picture.full, (4096, 2048));
    assert!(picture.rgb.pixels.chunks(3).all(|p| p == [255, 0, 0]));
    let thumbnail = make_thumbnail(&photo).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
}

#[test]
fn the_helper_says_what_is_wrong_with_a_damaged_svg() {
    let e = drawn("<g>", 100).unwrap_err().to_string();
    assert!(e.contains("tag"), "{e}");
}

#[test]
fn an_svg_that_takes_too_long_is_stopped() {
    let start = Instant::now();
    let e = drawn(&cerno_test_files::slow_svg_parts(), 4096).unwrap_err();
    assert_eq!(e.to_string(), STOPPED);
    // The helper has 5 seconds of a core. Cerno itself gives up after 20, and this leaves it time.
    assert!(start.elapsed() < Duration::from_secs(40));
}

/// macOS doesn't hold a program to a memory limit.
#[cfg(target_os = "linux")]
#[test]
fn an_svg_that_takes_too_much_memory_is_stopped() {
    // Each group is see-through, so it's drawn on a layer of its own. A layer takes 32 MB, and all of
    // them are held at the same time.
    let group = format!(r#"<g opacity=".99">{RED}"#).repeat(300);
    let e = drawn(&(group + &"</g>".repeat(300)), 4096).unwrap_err();
    assert_eq!(e.to_string(), STOPPED);
}
