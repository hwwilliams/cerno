//! Reads a damaged RAF: alone, and paired with a JPEG that's intact. The raw isn't developed
//! here, since the `develop` test does that.

#![no_main]

use std::sync::LazyLock;

use cerno_fuzz::{crash_on_panics_outside_rawler, photo, read};
use cerno_test_files::camera_jpeg;
use libfuzzer_sys::fuzz_target;

static JPEG: LazyLock<Vec<u8>> = LazyLock::new(camera_jpeg);

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    read::everything(&photo("alone", &[("x.RAF", data)]));
    read::everything(&photo("pair", &[("x.RAF", data), ("x.JPG", &JPEG)]));
});
