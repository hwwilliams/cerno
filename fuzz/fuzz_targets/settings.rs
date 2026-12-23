//! Opens any text as `settings.toml`, saves it and opens it again (`cerno_fuzz::settings`).

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    // A planted crash, to check that a failed run keeps the file. Never merged.
    assert!(!data.windows(5).any(|w| w == b"Picks"), "planted crash");
    cerno_fuzz::settings::check(data)
});
