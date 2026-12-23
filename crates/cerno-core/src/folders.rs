//! Finds the folders a system keeps for programs, such as the one for caches.

use std::ffi::OsString;
use std::path::PathBuf;

/// Cerno's folder in one of the system's folders. On macOS that is `mac` in the home folder. On
/// Linux it's the folder the variable `xdg` gives, or `linux` in the home folder when that isn't
/// set. `var` reads a variable. None when there is no home folder.
pub(crate) fn cerno_folder(
    macos: bool,
    mac: &str,
    linux: &str,
    xdg: &str,
    var: impl Fn(&str) -> Option<OsString>,
) -> Option<PathBuf> {
    let absolute = |name| absolute(&var, name);
    let folder = if macos {
        absolute("HOME")?.join(mac)
    } else {
        absolute(xdg).or_else(|| Some(absolute("HOME")?.join(linux)))?
    };
    Some(folder.join("cerno"))
}

/// The folder that the variable `name` gives, as `var` reads it. None when that isn't a full
/// path, since only a full path counts, as the XDG spec says.
pub(crate) fn absolute(var: &impl Fn(&str) -> Option<OsString>, name: &str) -> Option<PathBuf> {
    var(name).map(PathBuf::from).filter(|p| p.is_absolute())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Stands in for the system's variables, with only those in `set`.
    pub(crate) fn vars(set: &'static [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + Copy {
        move |name| {
            set.iter()
                .find(|(n, _)| *n == name)
                .map(|(_, v)| OsString::from(v))
        }
    }
}
