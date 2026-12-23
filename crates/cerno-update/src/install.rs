//! Where this copy of Cerno lives, and whether it can replace itself with a new version (D-135).

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use crate::System;

/// Where this copy of Cerno lives, as far as updating goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Place {
    /// An AppImage, which an update replaces with the new one.
    AppImage(PathBuf),
    /// `Cerno.app` in a folder Cerno can write to, which an update replaces with the new one.
    App(PathBuf),
    /// `Cerno.app` running from the `.dmg`, or from another place Cerno can't write to. It has to
    /// be moved to Applications before it can update.
    MoveToApplications,
    /// A Cerno that can't replace itself, such as one built from source. The release page is
    /// offered in place of Install.
    Elsewhere,
}

impl Place {
    /// Where this copy of Cerno lives.
    pub fn of_this_copy() -> Place {
        let exe = std::env::current_exe().ok();
        let appimage = std::env::var_os("APPIMAGE");
        Place::of(System::current(), appimage, exe.as_deref(), can_write)
    }

    /// Where a Cerno built for `system` lives. `appimage` is the `APPIMAGE` variable, which the
    /// AppImage sets to its own path. `exe` is the running program. `writable` says whether Cerno
    /// can make and remove files in a folder.
    fn of(
        system: Option<System>,
        appimage: Option<OsString>,
        exe: Option<&Path>,
        writable: impl Fn(&Path) -> bool,
    ) -> Place {
        match system {
            Some(System::Linux) => appimage
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map_or(Place::Elsewhere, Place::AppImage),
            Some(System::Mac) => {
                let Some(app) = exe.and_then(app_of) else {
                    return Place::Elsewhere;
                };
                match app.parent() {
                    Some(folder) if writable(folder) => Place::App(app.to_owned()),
                    _ => Place::MoveToApplications,
                }
            }
            None => Place::Elsewhere,
        }
    }

    /// The file or bundle an update replaces. None when there's none.
    pub fn target(&self) -> Option<&Path> {
        match self {
            Place::AppImage(path) | Place::App(path) => Some(path),
            Place::MoveToApplications | Place::Elsewhere => None,
        }
    }
}

/// The `.app` bundle that holds `exe`, the running program, as in
/// `/Applications/Cerno.app/Contents/MacOS/cerno`. None when it isn't in one.
fn app_of(exe: &Path) -> Option<&Path> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let app = contents.parent()?;
    let is_app = app.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app).then_some(app)
}

/// Whether Cerno can make and remove files in `folder`. A read-only disk, such as a mounted
/// `.dmg`, says no.
fn can_write(folder: &Path) -> bool {
    use rustix::fs::{Access, access};
    access(folder, Access::WRITE_OK | Access::EXEC_OK).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXE: &str = "/Applications/Cerno.app/Contents/MacOS/cerno";

    fn mac(exe: &str, writable: bool) -> Place {
        Place::of(Some(System::Mac), None, Some(Path::new(exe)), |_| writable)
    }

    fn linux(appimage: Option<&str>) -> Place {
        let exe = Path::new("/tmp/.mount_CernoXYZ/usr/bin/cerno");
        Place::of(
            Some(System::Linux),
            appimage.map(Into::into),
            Some(exe),
            |_| true,
        )
    }

    #[test]
    fn an_appimage_replaces_itself() {
        let path = "/home/ana/Apps/Cerno-0.1.0-x86_64.AppImage";
        assert_eq!(linux(Some(path)), Place::AppImage(path.into()));
        assert_eq!(Place::AppImage(path.into()).target(), Some(Path::new(path)));
    }

    #[test]
    fn any_other_cerno_on_linux_cant() {
        assert_eq!(linux(None), Place::Elsewhere);
        assert_eq!(linux(Some("")), Place::Elsewhere);
        assert_eq!(linux(Some("Cerno.AppImage")), Place::Elsewhere);
    }

    #[test]
    fn an_app_in_a_folder_cerno_can_write_replaces_itself() {
        assert_eq!(mac(EXE, true), Place::App("/Applications/Cerno.app".into()));
        assert_eq!(
            mac("/Users/ana/Apps/Cerno 2.app/Contents/MacOS/cerno", true),
            Place::App("/Users/ana/Apps/Cerno 2.app".into())
        );
    }

    #[test]
    fn an_app_cerno_cant_write_beside_has_to_move() {
        assert_eq!(mac(EXE, false), Place::MoveToApplications);
        assert_eq!(
            mac("/Volumes/Cerno 0.1.0/Cerno.app/Contents/MacOS/cerno", false),
            Place::MoveToApplications
        );
        assert_eq!(Place::MoveToApplications.target(), None);
    }

    #[test]
    fn a_mac_cerno_outside_an_app_cant() {
        for exe in [
            "/Users/ana/cerno/target/release/cerno",
            "/Applications/Cerno/Contents/MacOS/cerno",
            "/Applications/Cerno.app/Contents/Resources/cerno",
            "/cerno",
        ] {
            assert_eq!(mac(exe, true), Place::Elsewhere, "{exe}");
        }
        assert_eq!(
            Place::of(Some(System::Mac), None, None, |_| true),
            Place::Elsewhere
        );
    }

    #[test]
    fn a_system_with_no_release_files_cant() {
        let place = Place::of(
            None,
            Some("/a.AppImage".into()),
            Some(Path::new(EXE)),
            |_| true,
        );
        assert_eq!(place, Place::Elsewhere);
    }

    #[test]
    fn a_read_only_folder_cant_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        assert!(can_write(tmp.path()));
        let folder = tmp.path().join("locked");
        std::fs::create_dir(&folder).unwrap();
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o555)).unwrap();
        // Root can write anywhere, so the check only holds for anyone else.
        let root = std::fs::write(folder.join("probe"), b"").is_ok();
        assert_eq!(can_write(&folder), root);
        std::fs::set_permissions(&folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}
