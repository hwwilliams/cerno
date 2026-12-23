//! Opens any text as `settings.toml`, saves it and opens it again (`cerno_fuzz::settings`).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| cerno_fuzz::settings::check(data));
