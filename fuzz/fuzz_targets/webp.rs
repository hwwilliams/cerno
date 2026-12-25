//! Reads a damaged WebP.

#![no_main]

use cerno_fuzz::{crash_on_panics_outside_rawler, photo, read};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    read::everything(&photo("webp", &[("x.webp", data)]));
});
