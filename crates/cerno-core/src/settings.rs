//! The choices made in Settings, and where they're kept (D-114).

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::path::PathBuf;

use crate::cache::DEFAULT_LIMIT;
use crate::file::home_folder;

/// How many move targets there are: one for each of the keys 1–9 (D-17).
pub const TARGETS: usize = 9;

/// A megabyte, as the cache's limit counts it.
const MB: u64 = 1_000_000;

/// Where the settings are kept: `settings.toml` in the system's folder for settings (D-114). That
/// is `~/Library/Application Support/cerno` on macOS, and on Linux `$XDG_CONFIG_HOME/cerno`, or
/// `~/.config/cerno` when that isn't set. None when there is no home folder.
pub fn default_path() -> Option<PathBuf> {
    path_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn path_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = if macos {
        home_folder("Library/Application Support", None, var)
    } else {
        home_folder(".config", Some("XDG_CONFIG_HOME"), var)
    }?;
    Some(folder.join("cerno").join("settings.toml"))
}

/// The choices made in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The move targets, for the keys 1–9 in order. One not in use is empty.
    pub targets: [MoveTarget; TARGETS],
    /// Whether marking a photo goes on to the next one (D-18).
    pub go_to_next: bool,
    /// The shot details the overlay shows (D-117).
    pub overlay: BTreeSet<Detail>,
    /// The folder the cache is in. None for the default one (D-115).
    pub cache_folder: Option<PathBuf>,
    /// The cache's size limit, in megabytes (D-55).
    pub cache_limit_mb: u64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            targets: Default::default(),
            go_to_next: true,
            overlay: BTreeSet::from([Detail::FileName, Detail::Exposure]),
            cache_folder: None,
            cache_limit_mb: DEFAULT_LIMIT / MB,
        }
    }
}

impl Settings {
    /// The cache's size limit, in bytes.
    pub fn cache_limit(&self) -> u64 {
        self.cache_limit_mb.saturating_mul(MB)
    }
}

/// A folder that a number key marks photos to move to (D-17).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveTarget {
    pub name: String,
    /// The folder as written: inside the shoot, such as `./picks`, or a full path (D-41).
    pub folder: String,
}

impl MoveTarget {
    /// Whether the target isn't in use.
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.folder.is_empty()
    }
}

/// A shot detail the overlay can show, in the order they're listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Detail {
    FileName,
    /// RAF+JPG, JPG or RAF.
    FileKind,
    /// Shutter, aperture and ISO.
    Exposure,
    FocalLength,
    Lens,
    FilmSimulation,
    /// Capture date and time.
    CaptureTime,
}

impl Detail {
    pub const ALL: [Detail; 7] = [
        Detail::FileName,
        Detail::FileKind,
        Detail::Exposure,
        Detail::FocalLength,
        Detail::Lens,
        Detail::FilmSimulation,
        Detail::CaptureTime,
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_live_in_the_systems_settings_folder() {
        let vars = |set: &'static [(&str, &str)]| {
            move |name: &str| {
                set.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        let both = vars(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/etc/u")]);
        let at = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            path_from(false, vars(&[("HOME", "/home/u")])),
            at("/home/u/.config/cerno/settings.toml")
        );
        assert_eq!(path_from(false, both), at("/etc/u/cerno/settings.toml"));
        // macOS has no XDG folders.
        assert_eq!(
            path_from(true, both),
            at("/home/u/Library/Application Support/cerno/settings.toml")
        );
        assert_eq!(path_from(false, vars(&[])), None);
    }

    #[test]
    fn the_defaults_are_the_designs() {
        let settings = Settings::default();
        assert!(settings.targets.iter().all(MoveTarget::is_empty));
        assert!(settings.go_to_next);
        let shown: Vec<Detail> = settings.overlay.iter().copied().collect();
        assert_eq!(shown, [Detail::FileName, Detail::Exposure]);
        assert_eq!(settings.cache_folder, None);
        assert_eq!(settings.cache_limit(), DEFAULT_LIMIT);
    }
}
