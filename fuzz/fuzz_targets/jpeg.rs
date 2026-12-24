//! Reads a damaged JPEG: alone, and paired with a RAF that's intact.

#![no_main]

use std::sync::LazyLock;

use cerno_fuzz::{crash_on_panics_outside_rawler, photo, read};
use cerno_test_files::camera_raf;
use libfuzzer_sys::fuzz_target;

static RAF: LazyLock<Vec<u8>> = LazyLock::new(camera_raf);

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    read::everything(&photo("alone", &[("x.JPG", data)]));
    read::everything(&photo("pair", &[("x.JPG", data), ("x.RAF", &RAF)]));
});
