//! How many cases each property test tries (#231). The counts keep `cargo test` quick on GitHub, and
//! `PROPTEST_CASES` sets a higher one for a longer run on the desktop.

use proptest::test_runner::Config;

/// The config of a property test that tries `cases` cases, or as many as `PROPTEST_CASES` says.
pub fn config(cases: u32) -> Config {
    let set = std::env::var("PROPTEST_CASES").ok();
    Config {
        cases: set.and_then(|n| n.parse().ok()).unwrap_or(cases),
        // Each try of a smaller case writes its files again, so a long hunt would take minutes.
        max_shrink_iters: 512,
        ..Config::default()
    }
}
