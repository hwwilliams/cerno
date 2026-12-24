//! Kills during settings saves.

use std::fs;
use std::path::Path;

use super::{Write, kill_tests};
use crate::Settings;

/// Where the settings file is in a run.
const FILE: &str = "cerno/settings.toml";

/// Whether `file` is a copy of the damaged settings file: `settings.toml.bak`, or `.bak2` and so on when
/// that name is taken.
fn is_copy(file: &Path) -> bool {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    name.starts_with("settings.toml.bak")
}

/// A settings file that isn't TOML, which the first save copies beside it (#60).
const DAMAGED: &str = "# My settings\n[marking\ngo_to_next = false\n";

/// Saves the settings several times over a damaged file.
struct Saves;

impl Write for Saves {
    fn setup(&self, run: &Path) {
        fs::create_dir(run.join("cerno")).unwrap();
        fs::write(run.join(FILE), DAMAGED).unwrap();
    }

    fn work(&self, run: &Path, step: &mut dyn FnMut()) {
        let path = run.join(FILE);
        let mut settings = Settings::default();
        for n in 0..8 {
            settings.cache_limit_mb = 100 + n;
            settings.artist = format!("Artist {n}");
            settings.save(&path).unwrap();
            step();
        }
    }

    fn leftover(&self, _run: &Path, file: &Path) -> Option<&'static str> {
        // The copy of the damaged file is written in place, since it never replaces anything. The
        // damaged file stays until the copy is whole, and the next save makes a whole one.
        let bytes = fs::read(file).ok()?;
        (is_copy(file) && DAMAGED.as_bytes().starts_with(&bytes))
            .then_some("a cut-off copy of the damaged settings file")
    }

    fn check(&self, run: &Path) -> Vec<&'static str> {
        let path = run.join(FILE);
        let mut left = Vec::new();
        let loaded = Settings::load(&path);
        if loaded.is_err() {
            // The damaged file, as it was, which the next save copies.
            assert_eq!(fs::read_to_string(&path).unwrap(), DAMAGED);
            left.push("the damaged settings file, not yet saved over");
        }
        // The next save works, and a whole copy of the damaged file is beside it.
        let mut settings = loaded.unwrap_or_default();
        settings.artist = "Next".to_owned();
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let copies = fs::read_dir(run.join("cerno")).unwrap();
        let whole = copies
            .map(|entry| entry.unwrap().path())
            .filter(|copy| is_copy(copy))
            .any(|copy| fs::read(copy).unwrap() == DAMAGED.as_bytes());
        assert!(whole, "no copy of the damaged file is whole");
        left
    }
}

kill_tests!(
    Saves,
    a_killed_settings_save_leaves_the_old_file_or_the_new,
    many_killed_settings_saves,
    "kills settings saves 10,000 times, or as many as CERNO_KILLS says"
);
