//! Reads a mark and a turn from any text, writes a mark and a turn into it, and checks the result
//! (`cerno_fuzz::sidecar`).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| cerno_fuzz::sidecar::check(data));
