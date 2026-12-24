//! The folder for what Cerno keeps between starts that is neither a setting nor a log.

use std::ffi::OsString;
use std::path::PathBuf;

use crate::folders::cerno_folder;

/// The folder: `~/Library/Application Support/cerno` on macOS, and on Linux
/// `$XDG_STATE_HOME/cerno`, or `~/.local/state/cerno` when that isn't set. None when there is no
/// home folder.
pub fn default_folder() -> Option<PathBuf> {
    folder_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

pub(crate) fn folder_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let mac = "Library/Application Support";
    cerno_folder(macos, mac, ".local/state", "XDG_STATE_HOME", var)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::folders::tests::vars;

    #[test]
    fn each_system_has_its_own_folder() {
        let folder = |macos, set| folder_from(macos, vars(set));
        let home = &[("HOME", "/home/u")];
        let state = &[("HOME", "/home/u"), ("XDG_STATE_HOME", "/state")];
        assert_eq!(
            folder(false, home),
            Some("/home/u/.local/state/cerno".into())
        );
        assert_eq!(folder(false, state), Some("/state/cerno".into()));
        let mac = "/home/u/Library/Application Support/cerno";
        assert_eq!(folder(true, state), Some(mac.into()));
        assert_eq!(folder(true, &[]), None);
        assert_eq!(folder(false, &[]), None);
    }
}
