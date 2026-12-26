//! What the settings fuzz test checks: Cerno opens any text as `settings.toml`, saves it and opens it
//! again, and gets back what it saved.

use cerno_core::Settings;

/// Checks a settings file holding `data`. Settings that load are saved as they are, then saved
/// with changes, and each save loads back the same. A file that won't load is saved over with the
/// defaults.
pub fn check(data: &[u8]) {
    check_in(&crate::scratch().join("settings"), data);
}

/// Checks a settings file holding `data`, as `check` does, in the folder `dir`.
fn check_in(dir: &std::path::Path, data: &[u8]) {
    // The copies Cerno keeps of damaged files would pile up.
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("the folder can be made");
    let path = dir.join("settings.toml");
    std::fs::write(&path, data).expect("the file can be written");

    let Ok(loaded) = Settings::load(&path) else {
        let defaults = Settings::default();
        defaults
            .save(&path)
            .expect("the defaults save over a damaged file");
        assert_eq!(load(&path), defaults, "the defaults load back");
        let kept = std::fs::read(dir.join("settings.toml.bak"));
        assert_eq!(kept.ok().as_deref(), Some(data), "the damaged file is kept");
        return;
    };
    loaded.save(&path).expect("settings that load also save");
    assert_eq!(load(&path), loaded, "the saved settings load back");

    let edited = edited(&loaded);
    let saved = edited.save_changes(&path, &loaded).expect("a change saves");
    assert_eq!(saved, edited, "the file had no other changes to keep");
    assert_eq!(load(&path), saved, "the changes load back");
}

fn load(path: &std::path::Path) -> Settings {
    Settings::load(path).expect("the settings Cerno saved load")
}

/// `settings` with a value of each kind changed, with characters TOML has to escape.
fn edited(settings: &Settings) -> Settings {
    let mut edited = settings.clone();
    edited.go_to_next = !edited.go_to_next;
    edited.artist = format!("{} \"Ana\" \\ é\t\n", edited.artist);
    edited.targets[0].folder = "./picks 'one'".to_owned();
    // A TOML number holds no more than `i64::MAX`.
    edited.cache_limit_mb ^= 1;
    edited
}

/// The settings files the fuzz test starts from, made here.
pub(crate) const SEEDS: [(&str, &str); 3] = [
    (
        "comments.toml",
        "# Kept through a save.\n[marking]\ngo_to_next = false # and this\n\n[marking.targets]\n1 = { name = \"Picks\", folder = \"./picks\" }\n\n[cache]\nlimit_mb = 2048\n",
    ),
    (
        "inline.toml",
        "export = { folder = \"~/out\", name_pattern = \"{name}\", presets = [] }\nmetadata = { artist = \"A\" }\n",
    ),
    (
        "recipes.toml",
        "# Mine\n[[recipes]]\nname = \"Street\" # and this\nfilm_simulation = \"Classic Chrome\"\ndynamic_range = 200\nhighlight = -1.5\ngrain = \"weak_small\"\nwhite_balance = 5200\nwhite_balance_red = 2\n",
    ),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_seeds_load_and_pass() {
        for (name, text) in SEEDS {
            let path = crate::scratch().join(name);
            std::fs::write(&path, text).unwrap();
            Settings::load(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
            check_in(&crate::scratch().join("settings-seeds"), text.as_bytes());
        }
    }

    #[test]
    fn a_file_that_isnt_toml_passes() {
        check_in(
            &crate::scratch().join("settings-damaged"),
            b"go_to_next = [",
        );
    }
}
