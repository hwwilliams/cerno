//! Reads a damaged JPEG: alone, and paired with a RAF that's intact.

#![no_main]

use std::sync::LazyLock;

use cerno_fuzz::{camera_jpeg, crash_on_panics_outside_rawler, photo, raf, read};
use libfuzzer_sys::fuzz_target;

static RAF: LazyLock<Vec<u8>> = LazyLock::new(|| raf(&camera_jpeg(), Some((400, 300))));

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    read::everything(&photo("alone", &[("x.JPG", data)]));
    read::everything(&photo("pair", &[("x.JPG", data), ("x.RAF", &RAF)]));
});
