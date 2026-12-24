//! Exports a damaged JPEG or RAF, alone and paired with an intact file, with the choices that the
//! input's first bytes make. Then it checks each exported file (`cerno_fuzz::export`).

#![no_main]

use cerno_fuzz::crash_on_panics_outside_rawler;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    crash_on_panics_outside_rawler();
    cerno_fuzz::export::check(data);
});
