//! Where this copy of Cerno lives, and whether it can replace itself with a new version (D-135).

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Error, System};

/// What the files an update leaves beside the copy it replaces start with.
const LEFTOVER: &str = ".Cerno-update-";

/// How old a leftover is before it's removed.
const LEFTOVER_AGE: std::time::Duration = std::time::Duration::from_secs(60 * 60);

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

    /// Where the download goes. It's a hidden file beside the copy it replaces, so putting it in
    /// place is a rename on the same disk. None when this copy can't update itself.
    pub fn download_path(&self) -> Option<PathBuf> {
        let extension = match self {
            Place::AppImage(_) => "AppImage",
            Place::App(_) => "dmg",
            Place::MoveToApplications | Place::Elsewhere => return None,
        };
        let name = format!("{LEFTOVER}{}.{extension}", std::process::id());
        Some(self.target()?.with_file_name(name))
    }

    /// Removes what an update that never finished left beside this copy, such as a download cut
    /// off when Cerno was killed. What changed in the last hour stays, since another Cerno may be
    /// downloading it.
    pub fn remove_leftovers(&self) {
        let Some(folder) = self.target().and_then(Path::parent) else {
            return;
        };
        let Ok(entries) = fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|time| time.elapsed().is_ok_and(|age| age < LEFTOVER_AGE));
            if recent || !entry.file_name().to_string_lossy().starts_with(LEFTOVER) {
                continue;
            }
            let path = entry.path();
            // Not through a link, which could lead anywhere.
            let _ = match entry.file_type() {
                Ok(kind) if kind.is_dir() => fs::remove_dir_all(&path),
                _ => fs::remove_file(&path),
            };
        }
    }

    /// Puts `downloaded`, the checked download from `download_path`, in place of this copy. The
    /// download is gone afterwards, whether this works or not. The running Cerno carries on as it
    /// is, and the new version runs from the next start. When this fails, the copy in place stays
    /// as it was.
    pub fn replace_with(&self, downloaded: &Path) -> Result<(), Error> {
        let result = match self {
            Place::AppImage(appimage) => replace_file(downloaded, appimage),
            Place::App(app) => replace_app(downloaded, app),
            Place::MoveToApplications | Place::Elsewhere => {
                Err(unsupported("this copy of Cerno can't replace itself"))
            }
        };
        let _ = fs::remove_file(downloaded);
        result.map_err(Error::Write)
    }

    /// Starts the copy at this place on `folder`, once this Cerno has closed. Without a folder it
    /// opens on the one open when Cerno last closed (D-77).
    pub fn relaunch(&self, folder: Option<&Path>) -> io::Result<()> {
        match self {
            Place::AppImage(appimage) => {
                Command::new(appimage).args(folder).spawn()?;
                Ok(())
            }
            Place::App(app) => {
                // A new copy, since this one is still closing.
                let mut open = Command::new("/usr/bin/open");
                open.arg("-n").arg(app);
                if let Some(folder) = folder {
                    open.arg("--args").arg(folder);
                }
                succeeded(open.status()?, "open")
            }
            Place::MoveToApplications | Place::Elsewhere => {
                Err(unsupported("this copy of Cerno wasn't updated"))
            }
        }
    }
}

/// Replaces the file `target` with `new`, which is beside it, in one step. The new file can run
/// as the old one could.
fn replace_file(new: &Path, target: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(target).map_or(0o755, |m| m.permissions().mode() | 0o111);
    fs::set_permissions(new, fs::Permissions::from_mode(mode & 0o7777))?;
    fs::rename(new, target)
}

/// Replaces the bundle `app` with the `Cerno.app` inside `dmg`. The new bundle is copied beside
/// the old one, and the two swap places in one step.
#[cfg(target_os = "macos")]
fn replace_app(dmg: &Path, app: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    let id = std::process::id();
    let mount = std::env::temp_dir().join(format!("cerno-update-{id}"));
    fs::create_dir_all(&mount)?;
    let hdiutil = "/usr/bin/hdiutil";
    let attach = Command::new(hdiutil)
        // No checksum of its own, since the file has passed its signature check.
        .args([
            "attach",
            "-nobrowse",
            "-readonly",
            "-noautoopen",
            "-noverify",
            "-quiet",
        ])
        .arg("-mountpoint")
        .arg(&mount)
        .arg(dmg)
        .status();
    if let Err(e) = attach.and_then(|status| succeeded(status, "hdiutil attach")) {
        let _ = fs::remove_dir(&mount);
        return Err(e);
    }
    let new = app.with_file_name(format!("{LEFTOVER}{id}.app"));
    let copied = Command::new("/usr/bin/ditto")
        .arg(mount.join("Cerno.app"))
        .arg(&new)
        .status()
        .and_then(|status| succeeded(status, "ditto"));
    let detach = Command::new(hdiutil)
        .args(["detach", "-quiet", "-force"])
        .arg(&mount)
        .status();
    if detach
        .and_then(|status| succeeded(status, "hdiutil detach"))
        .is_ok()
    {
        let _ = fs::remove_dir(&mount);
    }
    let swapped = copied
        .and_then(|()| {
            if new.join("Contents/MacOS/cerno").is_file() {
                Ok(())
            } else {
                Err(io::Error::other("the .dmg holds no Cerno.app"))
            }
        })
        .and_then(|()| Ok(renameat_with(CWD, &new, CWD, app, RenameFlags::EXCHANGE)?));
    // After the swap the old bundle has the new one's name. Either way it goes.
    let _ = fs::remove_dir_all(&new);
    swapped
}

#[cfg(not(target_os = "macos"))]
fn replace_app(_: &Path, _: &Path) -> io::Result<()> {
    Err(unsupported("Cerno.app is only replaced on a Mac"))
}

fn unsupported(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::Unsupported, why)
}

/// An error unless `status`, from `program`, says it worked.
fn succeeded(status: std::process::ExitStatus, program: &str) -> io::Result<()> {
    if status.success() {
        Ok(())
    } else {
        Err(io::Error::other(format!("{program} failed: {status}")))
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
    use std::os::unix::fs::PermissionsExt;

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

    /// An AppImage at `tmp/Cerno.AppImage` holding `bytes`, with permissions `mode`.
    fn appimage_in(tmp: &Path, bytes: &[u8], mode: u32) -> Place {
        let path = tmp.join("Cerno.AppImage");
        fs::write(&path, bytes).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(mode)).unwrap();
        Place::AppImage(path)
    }

    /// Makes a stand-in `Cerno.app` of `version` in `folder`, and gives its program's path.
    #[cfg(target_os = "macos")]
    fn make_app(folder: &Path, version: &str) -> PathBuf {
        let macos = folder.join("Cerno.app/Contents/MacOS");
        fs::create_dir_all(&macos).unwrap();
        fs::write(macos.join("cerno"), version).unwrap();
        macos.join("cerno")
    }

    /// The names in `folder`, sorted.
    fn names_in(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn the_download_goes_hidden_beside_the_copy_it_replaces() {
        let appimage = Place::AppImage("/home/ana/Apps/Cerno.AppImage".into());
        let path = appimage.download_path().unwrap();
        assert_eq!(path.parent(), Some(Path::new("/home/ana/Apps")));
        let name = path.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(".Cerno-update-") && name.ends_with(".AppImage"));
        let app = Place::App("/Applications/Cerno.app".into());
        assert!(
            app.download_path()
                .unwrap()
                .to_str()
                .unwrap()
                .ends_with(".dmg")
        );
        assert_eq!(Place::Elsewhere.download_path(), None);
        assert_eq!(Place::MoveToApplications.download_path(), None);
    }

    #[test]
    fn an_appimage_is_replaced_and_still_runs() {
        let tmp = tempfile::tempdir().unwrap();
        let place = appimage_in(tmp.path(), b"0.1.0", 0o750);
        let download = place.download_path().unwrap();
        fs::write(&download, b"0.2.0").unwrap();
        place.replace_with(&download).unwrap();
        let target = place.target().unwrap();
        assert_eq!(fs::read(target).unwrap(), b"0.2.0");
        let mode = fs::metadata(target).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o751);
        assert_eq!(names_in(tmp.path()), ["Cerno.AppImage"]);
    }

    #[test]
    fn a_failed_replace_keeps_the_old_appimage_and_drops_the_download() {
        let tmp = tempfile::tempdir().unwrap();
        let place = appimage_in(tmp.path(), b"0.1.0", 0o750);
        // A folder where the download should be can't be renamed over a file.
        let download = place.download_path().unwrap();
        fs::create_dir(&download).unwrap();
        let result = place.replace_with(&download);
        assert!(matches!(result, Err(Error::Write(_))), "{result:?}");
        assert_eq!(fs::read(place.target().unwrap()).unwrap(), b"0.1.0");
    }

    #[test]
    fn a_copy_that_cant_update_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let download = tmp.path().join("x");
        fs::write(&download, b"0.2.0").unwrap();
        for place in [Place::Elsewhere, Place::MoveToApplications] {
            let result = place.replace_with(&download);
            assert!(matches!(result, Err(Error::Write(_))), "{result:?}");
            assert!(place.relaunch(None).is_err());
        }
    }

    #[test]
    fn old_leftovers_beside_the_copy_are_removed_and_nothing_else() {
        let tmp = tempfile::tempdir().unwrap();
        let place = appimage_in(tmp.path(), b"0.1.0", 0o750);
        let path = |name: &str| tmp.path().join(name);
        fs::write(path(".Cerno-update-1.AppImage"), b"cut off").unwrap();
        fs::create_dir(path(".Cerno-update-2.app")).unwrap();
        fs::write(path(".Cerno-update-2.app/x"), b"").unwrap();
        fs::write(path("Cerno-update-notes.txt"), b"mine").unwrap();
        let two_hours_ago = std::time::SystemTime::now() - 2 * LEFTOVER_AGE;
        for name in [
            ".Cerno-update-1.AppImage",
            ".Cerno-update-2.app",
            "Cerno-update-notes.txt",
        ] {
            let file = fs::File::open(path(name)).unwrap();
            file.set_modified(two_hours_ago).unwrap();
        }
        // Another Cerno's download, still arriving.
        fs::write(path(".Cerno-update-3.AppImage"), b"arriving").unwrap();
        place.remove_leftovers();
        assert_eq!(
            names_in(tmp.path()),
            [
                ".Cerno-update-3.AppImage",
                "Cerno-update-notes.txt",
                "Cerno.AppImage"
            ]
        );
    }

    #[test]
    fn a_relaunched_appimage_opens_on_the_folder() {
        use std::time::{Duration, Instant};
        let tmp = tempfile::tempdir().unwrap();
        // Stands in for the AppImage: it writes the folder it was given.
        let heard = tmp.path().join("heard");
        let script = format!(
            "#!/bin/sh\nprintf '%s' \"$1\" > '{}.part'\nmv '{0}.part' '{0}'\n",
            heard.display()
        );
        let place = appimage_in(tmp.path(), script.as_bytes(), 0o755);
        place.relaunch(Some(Path::new("/photos/a shoot"))).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !heard.exists() {
            assert!(Instant::now() < deadline, "the AppImage never ran");
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(fs::read_to_string(&heard).unwrap(), "/photos/a shoot");
    }

    /// Makes a `.dmg` at `dmg` that holds what's in `stage`.
    #[cfg(target_os = "macos")]
    fn make_dmg(stage: &Path, dmg: &Path) {
        let status = Command::new("/usr/bin/hdiutil")
            .args(["create", "-quiet", "-format", "UDZO", "-srcfolder"])
            .arg(stage)
            .arg(dmg)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn an_app_is_replaced_from_the_dmg() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("Applications");
        let cerno = make_app(&apps, "0.1.0");
        let stage = tmp.path().join("stage");
        make_app(&stage, "0.2.0");
        let place = Place::App(apps.join("Cerno.app"));
        let dmg = place.download_path().unwrap();
        make_dmg(&stage, &dmg);
        place.replace_with(&dmg).unwrap();
        assert_eq!(fs::read_to_string(cerno).unwrap(), "0.2.0");
        assert_eq!(names_in(&apps), ["Cerno.app"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_dmg_without_cerno_leaves_the_app_as_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = tmp.path().join("Applications");
        let cerno = make_app(&apps, "0.1.0");
        let stage = tmp.path().join("stage");
        fs::create_dir_all(&stage).unwrap();
        fs::write(stage.join("readme"), "no app").unwrap();
        let place = Place::App(apps.join("Cerno.app"));
        let dmg = place.download_path().unwrap();
        make_dmg(&stage, &dmg);
        assert!(matches!(place.replace_with(&dmg), Err(Error::Write(_))));
        assert_eq!(fs::read_to_string(cerno).unwrap(), "0.1.0");
        assert_eq!(names_in(&apps), ["Cerno.app"]);
    }

    #[test]
    fn a_read_only_folder_cant_be_written() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        assert!(can_write(tmp.path()));
        let folder = tmp.path().join("locked");
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
        // Root can write anywhere, so the check only holds for anyone else.
        let root = fs::write(folder.join("probe"), b"").is_ok();
        assert_eq!(can_write(&folder), root);
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    }
}
