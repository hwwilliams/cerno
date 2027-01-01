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
        // Real paths, so a link to the program still finds its AppImage or its bundle.
        let real = |path: PathBuf| fs::canonicalize(&path).unwrap_or(path);
        let exe = std::env::current_exe().ok().map(real);
        let appdir = std::env::var_os("APPDIR").map(PathBuf::from).map(real);
        let appimage = AppImage {
            path: std::env::var_os("APPIMAGE"),
            appdir,
        };
        Place::of(System::current(), appimage, exe.as_deref(), can_write)
    }

    /// Where a Cerno built for `system` lives. `exe` is the running program. `writable` says
    /// whether Cerno can make and remove files in a folder.
    fn of(
        system: Option<System>,
        appimage: AppImage,
        exe: Option<&Path>,
        writable: impl Fn(&Path) -> bool,
    ) -> Place {
        match system {
            Some(System::Linux) => {
                // A program started from another AppImage, such as a terminal in an editor, has
                // that AppImage's variables too. Only the program inside the AppImage is it.
                let inside = appimage
                    .appdir
                    .as_deref()
                    .zip(exe)
                    .is_some_and(|(appdir, exe)| appdir.is_absolute() && exe.starts_with(appdir));
                // One in a folder Cerno can't write to, such as /opt, is offered the release page.
                let replaceable = |path: &Path| path.parent().is_some_and(&writable);
                match appimage.path.map(PathBuf::from) {
                    Some(path) if inside && path.is_absolute() && replaceable(&path) => {
                        Place::AppImage(path)
                    }
                    _ => Place::Elsewhere,
                }
            }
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
            // A time in the future counts as recent too.
            let recent = entry
                .metadata()
                .and_then(|m| m.modified())
                .is_ok_and(|time| time.elapsed().map_or(true, |age| age < LEFTOVER_AGE));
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

    /// Starts the copy at this place on `folder`, at once. Call it after this Cerno's window has
    /// closed and its files are saved. Without a folder the new copy starts as it does when
    /// none is given (D-77).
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

/// Replaces the file `target` with `new`, which is beside it, in one step. The new file has the
/// old one's permissions, and its owner can run it.
fn replace_file(new: &Path, target: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = fs::metadata(target).map_or(0o755, |m| m.permissions().mode() & 0o777 | 0o100);
    fs::set_permissions(new, fs::Permissions::from_mode(mode))?;
    fs::rename(new, target)
}

/// Replaces the bundle `app` with the `Cerno.app` inside `dmg`. The new bundle is copied beside
/// the old one, and the two swap places in one step.
#[cfg(target_os = "macos")]
fn replace_app(dmg: &Path, app: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};

    let id = std::process::id();
    // A new folder for each try, since one whose image didn't detach may still be in use.
    let mount = new_folder(&std::env::temp_dir(), &format!("cerno-update-{id}-"))?;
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
    // ditto adds to a bundle already there, such as one a killed update left.
    let cleared = match fs::remove_dir_all(&new) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };
    let copied = cleared
        .and_then(|()| {
            Command::new("/usr/bin/ditto")
                .arg(mount.join("Cerno.app"))
                .arg(&new)
                .status()
        })
        .and_then(|status| succeeded(status, "ditto"))
        // ditto keeps the bundle's time from the build, which remove_leftovers would take for old.
        .and_then(|()| fs::File::open(&new)?.set_modified(std::time::SystemTime::now()));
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

/// Makes a new folder in `parent`, named `prefix` and a number, and gives its path.
#[cfg(target_os = "macos")]
fn new_folder(parent: &Path, prefix: &str) -> io::Result<PathBuf> {
    for n in 0u32.. {
        let path = parent.join(format!("{prefix}{n}"));
        match fs::create_dir(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            result => return result.map(|()| path),
        }
    }
    Err(io::Error::other("no free name for a folder"))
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

/// What the AppImage runtime tells the program it starts.
struct AppImage {
    /// The `APPIMAGE` variable: the AppImage's own path.
    path: Option<OsString>,
    /// The `APPDIR` variable: where the AppImage's contents are mounted while it runs.
    appdir: Option<PathBuf>,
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
        Place::of(
            Some(System::Mac),
            no_appimage(),
            Some(Path::new(exe)),
            |_| writable,
        )
    }

    fn no_appimage() -> AppImage {
        AppImage {
            path: None,
            appdir: None,
        }
    }

    const MOUNT: &str = "/tmp/.mount_CernoXYZ";

    /// Where a Linux Cerno lives, given its `APPIMAGE` and `APPDIR` and the running program.
    fn linux_with(appimage: Option<&str>, appdir: Option<&str>, exe: &str) -> Place {
        let appimage = AppImage {
            path: appimage.map(Into::into),
            appdir: appdir.map(Into::into),
        };
        Place::of(Some(System::Linux), appimage, Some(Path::new(exe)), |_| {
            true
        })
    }

    #[test]
    fn an_appimage_in_a_folder_cerno_cant_write_is_offered_the_release_page() {
        let appimage = AppImage {
            path: Some("/opt/Cerno.AppImage".into()),
            appdir: Some(MOUNT.into()),
        };
        let exe = format!("{MOUNT}/usr/bin/cerno");
        let place = Place::of(
            Some(System::Linux),
            appimage,
            Some(Path::new(&exe)),
            |folder| folder != Path::new("/opt"),
        );
        assert_eq!(place, Place::Elsewhere);
    }

    /// The same, for a program inside the AppImage.
    fn linux(appimage: Option<&str>) -> Place {
        linux_with(appimage, Some(MOUNT), &format!("{MOUNT}/usr/bin/cerno"))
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
    fn another_appimages_variables_dont_count() {
        // A Cerno built from source, started in a terminal inside an editor's AppImage.
        let editor = Some("/home/ana/Apps/Editor.AppImage");
        let exe = "/home/ana/cerno/target/release/cerno";
        assert_eq!(linux_with(editor, Some(MOUNT), exe), Place::Elsewhere);
        let cerno = Some("/home/ana/Apps/Cerno.AppImage");
        let inside = &format!("{MOUNT}/usr/bin/cerno");
        assert_eq!(linux_with(cerno, None, inside), Place::Elsewhere);
        assert_eq!(linux_with(cerno, Some(""), inside), Place::Elsewhere);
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
            Place::of(Some(System::Mac), no_appimage(), None, |_| true),
            Place::Elsewhere
        );
    }

    #[test]
    fn a_system_with_no_release_files_cant() {
        let appimage = AppImage {
            path: Some("/a.AppImage".into()),
            appdir: Some("/".into()),
        };
        let place = Place::of(None, appimage, Some(Path::new(EXE)), |_| true);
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
        assert_eq!(mode & 0o7777, 0o750);
        assert_eq!(names_in(tmp.path()), ["Cerno.AppImage"]);
    }

    #[test]
    fn a_failed_replace_keeps_the_old_appimage_and_drops_the_download() {
        let tmp = tempfile::tempdir().unwrap();
        // A file can't be renamed over a folder that has something in it.
        let target = tmp.path().join("Cerno.AppImage");
        fs::create_dir(&target).unwrap();
        fs::write(target.join("kept"), b"0.1.0").unwrap();
        let place = Place::AppImage(target.clone());
        let download = place.download_path().unwrap();
        fs::write(&download, b"0.2.0").unwrap();
        let result = place.replace_with(&download);
        assert!(matches!(result, Err(Error::Write(_))), "{result:?}");
        assert_eq!(fs::read(target.join("kept")).unwrap(), b"0.1.0");
        assert!(!download.exists());
    }

    #[test]
    fn a_copy_that_cant_update_refuses() {
        let tmp = tempfile::tempdir().unwrap();
        let download = tmp.path().join("x");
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
        // Another Cerno's download, still arriving, and one with a clock set ahead.
        fs::write(path(".Cerno-update-3.AppImage"), b"arriving").unwrap();
        fs::write(path(".Cerno-update-4.AppImage"), b"ahead").unwrap();
        let ahead = std::time::SystemTime::now() + LEFTOVER_AGE;
        let file = fs::File::open(path(".Cerno-update-4.AppImage")).unwrap();
        file.set_modified(ahead).unwrap();
        place.remove_leftovers();
        assert_eq!(
            names_in(tmp.path()),
            [
                ".Cerno-update-3.AppImage",
                ".Cerno-update-4.AppImage",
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

    /// Makes a `.dmg` at `dmg` that holds what's in `stage`. `hdiutil create` fails now and then, so
    /// it gets several tries (#575).
    #[cfg(target_os = "macos")]
    fn make_dmg(stage: &Path, dmg: &Path) {
        use std::io::Write;
        const TRIES: u32 = 5;
        for attempt in 1..=TRIES {
            // Over what a failed try left.
            let output = Command::new("/usr/bin/hdiutil")
                .args(["create", "-ov", "-format", "UDZO", "-srcfolder"])
                .arg(stage)
                .arg(dmg)
                .output()
                .unwrap();
            if output.status.success() {
                return;
            }
            let why = String::from_utf8_lossy(&output.stderr);
            // Not eprintln!, whose text the test runner drops when the test passes.
            let status = output.status;
            let _ = writeln!(
                io::stderr(),
                "hdiutil create, try {attempt}: {status}: {}",
                why.trim_end()
            );
            std::thread::sleep(std::time::Duration::from_secs(2));
        }
        panic!("hdiutil create failed {TRIES} times, for the reasons above");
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
