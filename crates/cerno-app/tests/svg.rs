//! Draws SVGs in the real helper, which is the built Cerno started again (D-182).

use std::fs;
use std::io;
use std::time::{Duration, Instant};

use cerno_core::{Picture, Size, load_picture, make_thumbnail, pair, svg};
use cerno_test_files::svg as file;

/// The picture of an SVG that holds `parts`, drawn by the helper.
fn drawn(parts: &str, long: u32) -> io::Result<Picture> {
    svg::use_helper(env!("CARGO_BIN_EXE_cerno"));
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.svg");
    fs::write(&path, file(200, 100, parts)).unwrap();
    load_picture(&pair([path]).remove(0), Size::long_side(long))
}

#[test]
fn the_helper_draws_a_picture_and_a_thumbnail() {
    let red = r#"<path fill="red" d="M0 0H200V100H0Z"/>"#;
    let picture = drawn(red, 1000).unwrap();
    assert_eq!((picture.rgb.width, picture.rgb.height), (1000, 500));
    assert_eq!(picture.full, (4096, 2048));
    assert!(picture.rgb.pixels.chunks(3).all(|p| p == [255, 0, 0]));

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("a.svg");
    fs::write(&path, file(200, 100, red)).unwrap();
    let thumbnail = make_thumbnail(&pair([path]).remove(0)).unwrap();
    assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
}

#[test]
fn the_helper_says_what_is_wrong_with_a_damaged_svg() {
    let e = drawn("<g>", 100).unwrap_err().to_string();
    assert!(!e.contains("drawn") && !e.contains("too long"), "{e}");
}

/// Groups in groups, `deep` of them, each see-through. Every one is drawn on a layer of its own.
fn nested(deep: usize) -> String {
    let start = r#"<g opacity=".99"><path d="M0 0H200V100H0Z"/>"#.repeat(deep);
    start + &"</g>".repeat(deep)
}

#[test]
fn an_svg_that_takes_too_long_is_stopped() {
    // Shapes in thousands, each as big as the picture and blurred.
    let blurred = r##"<path filter="url(#b)" d="M0 0H200V100H0Z"/>"##.repeat(5000);
    let blur = r#"<filter id="b"><feGaussianBlur stdDeviation="50"/></filter>"#;
    let start = Instant::now();
    let e = drawn(&format!("{blur}{blurred}"), 4096).unwrap_err();
    assert_eq!(
        e.to_string(),
        "the SVG takes too long or too much memory to draw"
    );
    // The helper has 5 seconds of a core. Cerno itself gives up after 20, and this leaves it time.
    assert!(start.elapsed() < Duration::from_secs(40));
}

#[cfg(target_os = "linux")]
#[test]
fn an_svg_that_takes_too_much_memory_is_stopped() {
    // Layers of 32 MB each, all held at the same time.
    let e = drawn(&nested(300), 4096).unwrap_err();
    assert_eq!(
        e.to_string(),
        "the SVG takes too long or too much memory to draw"
    );
}
