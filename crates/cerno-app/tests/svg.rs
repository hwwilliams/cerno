//! Draws SVGs in the real helper, which is the built Cerno started again (D-182).

use std::fs;
use std::io;
use std::os::unix::process::ExitStatusExt;
use std::process::{Command, Stdio};

use cerno_core::{Photo, Picture, Size, load_picture, make_thumbnail, pair, picture_to_copy, svg};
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
fn an_svg_is_copied_at_its_size_at_100_percent() {
    let (_tmp, photo) = photo(RED);
    let copied = picture_to_copy(&photo, photo.images().next().unwrap()).unwrap();
    assert_eq!((copied.width, copied.height), (4096, 2048));
    assert!(copied.pixels.chunks(3).all(|p| p == [255, 0, 0]));
}

#[test]
fn the_helper_says_what_is_wrong_with_a_damaged_svg() {
    let e = drawn("<g>", 100).unwrap_err().to_string();
    assert!(e.contains("tag"), "{e}");
}

/// The signal that ends the helper when Cerno doesn't stop it, so when a limit of its own does.
fn ended_by(parts: &str) -> Option<i32> {
    let (tmp, _photo) = photo(parts);
    Command::new(env!("CARGO_BIN_EXE_cerno"))
        .args(["--draw-svg", "4096,4096,1", "1073741824"])
        .stdin(fs::File::open(tmp.path().join("a.svg")).unwrap())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .unwrap()
        .signal()
}

#[test]
fn an_svg_that_takes_too_long_is_stopped() {
    let slow = cerno_test_files::slow_svg_parts();
    assert_eq!(drawn(&slow, 4096).unwrap_err().to_string(), STOPPED);
    let signal = ended_by(&slow);
    // SIGKILL, or SIGXCPU, which is for a program at its time limit.
    assert!(matches!(signal, Some(9 | 24)), "{signal:?}");
}

/// macOS doesn't hold a program to a memory limit.
#[cfg(target_os = "linux")]
#[test]
fn an_svg_that_takes_too_much_memory_is_stopped() {
    // Each group is see-through, so it's drawn on a layer of its own. A layer takes 32 MB, and all of
    // them are held at the same time.
    let group = format!(r#"<g opacity=".99">{RED}"#).repeat(300);
    let parts = group + &"</g>".repeat(300);
    assert_eq!(drawn(&parts, 4096).unwrap_err().to_string(), STOPPED);
    // SIGABRT, since the helper aborts when it can't get more memory.
    assert_eq!(ended_by(&parts), Some(6));
}
