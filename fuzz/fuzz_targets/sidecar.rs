//! Reads a mark, a turn and a crop from any text, writes them into it, and checks the result
//! (`cerno_fuzz::sidecar`).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| cerno_fuzz::sidecar::check(data));
