//! Develops the raw in a damaged RAF. A develop takes far longer than the other readers, so it
//! has a test of its own.

#![no_main]

use cerno_fuzz::{crash_on_panics_outside_rawler, photo, read};
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    read::develop(&photo("raw", &[("x.RAF", data)]));
});
