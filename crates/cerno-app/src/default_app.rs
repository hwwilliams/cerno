//! Makes Cerno the system's default app for JPEG and Fujifilm RAF files, when the user asks for it in
//! Settings (D-176).

use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use std::{
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    process::Command,
};

use cerno_core::system_info::Install;
use eframe::egui;

use crate::task::Task;

/// Asks the system to change the default app. The error says why it didn't.
pub type MakeDefault = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

/// How to make this copy of Cerno the default app. None when the system can't start it by itself, as
/// with a build from source.
pub fn for_install(install: Install) -> Option<MakeDefault> {
    #[cfg(target_os = "macos")]
    let can = install == Install::MacApp;
    #[cfg(not(target_os = "macos"))]
    let can = matches!(install, Install::Package | Install::AppImage);
    can.then(|| Arc::new(move || make_default(install)) as MakeDefault)
}

/// The button's work and how it went.
#[derive(Default)]
pub(crate) struct DefaultApp {
    /// None when this copy of Cerno can't be made the default.
    pub(crate) make: Option<MakeDefault>,
    running: Option<Task<Result<(), String>>>,
    /// How the last try went.
    pub(crate) ended: Option<Result<(), String>>,
}

impl DefaultApp {
    /// Starts changing the default, unless that's under way.
    pub(crate) fn start(&mut self, ctx: &egui::Context) {
        let Some(make) = self.make.clone() else {
            return;
        };
        if self.running.is_none() {
            self.ended = None;
            self.running = Some(Task::start(ctx, "default app", move || make()));
        }
    }

    /// Takes in the work once it has ended.
    pub(crate) fn poll(&mut self) {
        let Some(result) = self.running.as_mut().and_then(Task::poll) else {
            return;
        };
        self.running = None;
        let ended = result.unwrap_or_else(|_| Err("it stopped partway".to_owned()));
        match &ended {
            Ok(()) => log::info!("Cerno is now the default app for JPEG and RAF files"),
            Err(why) => log::error!("Can't make Cerno the default app: {why}"),
        }
        self.ended = Some(ended);
    }

    pub(crate) fn is_running(&self) -> bool {
        self.running.is_some()
    }
}

#[cfg(target_os = "macos")]
fn make_default(_: Install) -> Result<(), String> {
    /// `CFBundleIdentifier` in `packaging/macos/Info.plist`.
    const BUNDLE: &str = "io.github.hwwilliams.cerno";
    cerno_mac_open::make_default(BUNDLE, &["public.jpeg", "com.fuji.raw-image"])
        .map_err(|code| format!("the system answered with error {code}"))
}

/// The entry that every Linux package installs (D-175).
#[cfg(not(target_os = "macos"))]
const ENTRY: &str = include_str!("../../../packaging/linux/cerno.desktop");

/// Its line that starts Cerno.
#[cfg(not(target_os = "macos"))]
const EXEC: &str = "Exec=cerno %F";

/// The line that marks an entry as one Cerno wrote, so it may write it again.
#[cfg(not(target_os = "macos"))]
const OURS: &str = "X-Cerno-Added=true";

#[cfg(not(target_os = "macos"))]
fn make_default(install: Install) -> Result<(), String> {
    let folder = |name, usual| {
        let home = crate::list::home().map(Path::to_path_buf);
        user_folder(std::env::var_os(name), home, usual).ok_or("there is no home folder")
    };
    if install == Install::Package {
        remove_entry(&folder("XDG_DATA_HOME", ".local/share")?)?;
    } else {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        let appimage = var("APPIMAGE").ok_or("the AppImage's path isn't known")?;
        let data = folder("XDG_DATA_HOME", ".local/share")?;
        add_entry(&data, &appimage, var("APPDIR").as_deref())?;
        // Lets "Open With" list Cerno. The default below works without it, so it may fail.
        let _ = Command::new("update-desktop-database")
            .arg(data.join("applications"))
            .status();
    }
    // `xdg-mime` keeps the defaults here. Without the folder, it drops the first type and still says
    // that all went well (xdg-utils 1.2.1).
    let config = folder("XDG_CONFIG_HOME", ".config")?;
    fs::create_dir_all(&config)
        .map_err(|e| format!("can't make the folder {}: {e}", config.display()))?;
    let desktops = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    set_types(&config, &desktops, |mime| {
        let mut command = Command::new("xdg-mime");
        command.args(["default", "cerno.desktop", mime]);
        crate::other_apps::run(&mut command, "xdg-mime couldn't set it").map_err(|e| e.to_string())
    })
}

/// Sets each type with `set`, and then checks the lists under `config` that the desktops named in
/// `desktops` read. `xdg-mime` says that all went well even when it wrote nothing, and on LXQt it
/// takes only one type at a time.
#[cfg(not(target_os = "macos"))]
fn set_types(
    config: &Path,
    desktops: &str,
    set: impl Fn(&str) -> Result<(), String>,
) -> Result<(), String> {
    const TYPES: [(&str, &str); 2] = [("image/jpeg", "JPEG"), ("image/x-fuji-raf", "RAF")];
    for (mime, _) in TYPES {
        set(mime)?;
    }
    // A desktop's own list counts before the one that all desktops share.
    let own = desktops.split(':').filter(|desktop| !desktop.is_empty());
    let lists: Vec<PathBuf> = own
        .map(|desktop| config.join(format!("{}-mimeapps.list", desktop.to_lowercase())))
        .chain([config.join("mimeapps.list")])
        .collect();
    for (mime, name) in TYPES {
        let chosen = lists.iter().find_map(|list| {
            let app = default_in(&fs::read_to_string(list).ok()?, mime)?;
            Some((list, app))
        });
        match chosen {
            Some((_, app)) if app == "cerno.desktop" => {}
            Some((list, _)) => {
                let list = list.display();
                return Err(format!("{list} still picks another app for {name} files"));
            }
            None => {
                let list = config.join("mimeapps.list");
                return Err(format!("nothing was written to {}", list.display()));
            }
        }
    }
    Ok(())
}

/// The app that the list `text` picks for `mime`.
#[cfg(not(target_os = "macos"))]
fn default_in(text: &str, mime: &str) -> Option<String> {
    let mut defaults = false;
    text.lines().map(str::trim).find_map(|line| {
        if line.starts_with('[') {
            defaults = line == "[Default Applications]";
        }
        let (key, apps) = line.split_once('=').filter(|_| defaults)?;
        let app = apps.split(';').next()?.trim();
        (key.trim() == mime).then(|| app.to_owned())
    })
}

/// One of the user's XDG folders: the one the variable names, or `usual` in the home folder.
#[cfg(not(target_os = "macos"))]
fn user_folder(xdg: Option<OsString>, home: Option<PathBuf>, usual: &str) -> Option<PathBuf> {
    let xdg = xdg.map(PathBuf::from).filter(|dir| dir.is_absolute());
    xdg.or_else(|| home.map(|home| home.join(usual)))
}

/// Adds the AppImage at `appimage` to the system's list of apps, under `data`, with its icon from
/// `appdir`. An entry that someone else wrote stays as it is.
#[cfg(not(target_os = "macos"))]
fn add_entry(data: &Path, appimage: &Path, appdir: Option<&Path>) -> Result<(), String> {
    const ICON: &str = "icons/hicolor/scalable/apps/cerno.svg";
    let entry = data.join("applications/cerno.desktop");
    if let Ok(there) = fs::read_to_string(&entry)
        && !is_ours(&there)
    {
        if starts(&there, appimage) {
            return Ok(());
        }
        let entry = entry.display();
        return Err(format!(
            "{entry} wasn't written by Cerno and doesn't open photos with this AppImage, so Cerno \
             left it. Delete it and try again"
        ));
    }
    let write = |to: &Path, bytes: &[u8]| {
        to.parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| fs::write(to, bytes))
            .map_err(|e| format!("can't write {}: {e}", to.display()))
    };
    // The icon is only a nicety, so an AppImage without one is still added.
    if let Some(icon) = appdir.and_then(|dir| fs::read(dir.join("usr/share").join(ICON)).ok()) {
        write(&data.join(ICON), &icon)?;
    }
    write(&entry, entry_for(appimage)?.as_bytes())
}

#[cfg(not(target_os = "macos"))]
fn is_ours(entry: &str) -> bool {
    entry.lines().any(|line| line == OURS)
}

/// Whether `entry` starts `appimage` and hands it the files.
#[cfg(not(target_os = "macos"))]
fn starts(entry: &str, appimage: &Path) -> bool {
    let takes_files = |line: &str| {
        ["%f", "%F", "%u", "%U"]
            .iter()
            .any(|code| line.contains(code))
    };
    let path = appimage.to_string_lossy();
    (entry.lines().filter(|line| line.starts_with("Exec=")))
        .any(|line| line.contains(path.as_ref()) && takes_files(line))
}

/// In a package, removes the entry of an AppImage that's gone. It has the same name as the package's
/// entry, so it would keep Cerno out of the system's list of apps.
pub fn remove_stale_entry(install: Install) {
    #[cfg(not(target_os = "macos"))]
    if install == Install::Package {
        let home = crate::list::home().map(Path::to_path_buf);
        let data = user_folder(std::env::var_os("XDG_DATA_HOME"), home, ".local/share");
        if let Some(Err(why)) = data.map(|data| remove_if_stale(&data)) {
            log::warn!("{why}");
        }
    }
    #[cfg(target_os = "macos")]
    let _ = install;
}

/// `remove_entry`, when the file that the entry starts is gone.
#[cfg(not(target_os = "macos"))]
fn remove_if_stale(data: &Path) -> Result<(), String> {
    let there = fs::read_to_string(data.join("applications/cerno.desktop")).unwrap_or_default();
    let mut lines = there.lines();
    match lines.find_map(|line| line.strip_prefix("TryExec=")) {
        Some(path) if !Path::new(&path.replace(r"\\", r"\")).exists() => remove_entry(data),
        _ => Ok(()),
    }
}

/// Removes the entry an AppImage added under `data`. It would hide a package's entry, which has the
/// same name, once the AppImage is gone.
#[cfg(not(target_os = "macos"))]
fn remove_entry(data: &Path) -> Result<(), String> {
    let entry = data.join("applications/cerno.desktop");
    if !fs::read_to_string(&entry).is_ok_and(|there| is_ours(&there)) {
        return Ok(());
    }
    fs::remove_file(&entry).map_err(|e| format!("can't remove {}: {e}", entry.display()))
}

/// `ENTRY` for the AppImage at `appimage`. `TryExec` hides it once that file is gone.
#[cfg(not(target_os = "macos"))]
fn entry_for(appimage: &Path) -> Result<String, String> {
    let path = appimage
        .to_str()
        .filter(|path| !path.contains(char::is_control))
        .ok_or("the AppImage's path has characters that an app entry can't hold")?;
    // A backslash is escaped in every value.
    let plain = path.replace('\\', r"\\");
    // In `Exec`, quotes keep spaces, and `%` would start a field code. The four characters that
    // quotes don't cover get a backslash, which is then escaped as one in any value.
    let mut quoted = String::new();
    for c in path.chars() {
        match c {
            '\\' => quoted.push_str(r"\\\\"),
            '"' | '`' | '$' => {
                quoted.push_str(r"\\");
                quoted.push(c);
            }
            '%' => quoted.push_str("%%"),
            c => quoted.push(c),
        }
    }
    // `xdg-open` and `xdg-mime` read quotes as part of the program's name, so a path that needs none
    // gets none.
    let reserved = |c: char| " \"'\\><~|&;$*?#()`=%".contains(c);
    let exec = if path.contains(reserved) {
        format!("\"{quoted}\"")
    } else {
        path.to_owned()
    };
    let lines = format!("Exec={exec} %F\nTryExec={plain}\n{OURS}");
    Ok(ENTRY.replace(EXEC, &lines))
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::*;

    #[test]
    fn only_an_installed_copy_can_be_the_default() {
        assert!(for_install(Install::Source).is_none());
        let mac = cfg!(target_os = "macos");
        assert_eq!(for_install(Install::MacApp).is_some(), mac);
        assert_eq!(for_install(Install::Package).is_some(), !mac);
        assert_eq!(for_install(Install::AppImage).is_some(), !mac);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_bundle_has_the_identifier_that_is_asked_for() {
        let plist = include_str!("../../../packaging/macos/Info.plist");
        assert!(plist.contains("<string>io.github.hwwilliams.cerno</string>"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_entry_starts_the_appimage_whatever_its_name() {
        let entry = entry_for(Path::new(r#"/a b/$5 "x" 100%\.AppImage"#)).unwrap();
        let line = |key| entry.lines().find(|line| line.starts_with(key)).unwrap();
        assert_eq!(
            line("Exec="),
            r#"Exec="/a b/\\$5 \\"x\\" 100%%\\\\.AppImage" %F"#
        );
        assert_eq!(line("TryExec="), r#"TryExec=/a b/$5 "x" 100%\\.AppImage"#);
        assert!(entry.contains("MimeType=image/jpeg;image/x-fuji-raf;"));
        assert!(entry_for(Path::new("/a\nb.AppImage")).is_err());
        let plain = entry_for(Path::new("/apps/Cerno-1.0.AppImage")).unwrap();
        assert!(plain.contains("Exec=/apps/Cerno-1.0.AppImage %F\n"));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn an_entry_is_written_again_only_when_cerno_wrote_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (data, appdir) = (tmp.path().join("data"), tmp.path().join("appdir"));
        let icon = "icons/hicolor/scalable/apps/cerno.svg";
        fs::create_dir_all(appdir.join("usr/share").join(icon).parent().unwrap()).unwrap();
        fs::write(appdir.join("usr/share").join(icon), "<svg/>").unwrap();
        let entry = data.join("applications/cerno.desktop");
        let read = || fs::read_to_string(&entry).unwrap();

        add_entry(&data, Path::new("/old.AppImage"), Some(&appdir)).unwrap();
        assert_eq!(fs::read_to_string(data.join(icon)).unwrap(), "<svg/>");
        add_entry(&data, Path::new("/new.AppImage"), None).unwrap();
        assert!(read().contains("TryExec=/new.AppImage"));

        remove_entry(&data).unwrap();
        assert!(!entry.exists(), "a package takes the AppImage's entry out");

        // Its AppImage is still there, and then it's gone.
        let appimage = tmp.path().join(r"a\b.AppImage");
        fs::write(&appimage, "").unwrap();
        add_entry(&data, &appimage, None).unwrap();
        remove_if_stale(&data).unwrap();
        assert!(entry.exists());
        fs::remove_file(&appimage).unwrap();
        remove_if_stale(&data).unwrap();
        assert!(!entry.exists());

        for (own, works) in [
            ("Exec=/new.AppImage %F", true),
            ("Exec=/new.AppImage", false),
            ("Exec=/old.AppImage %F", false),
        ] {
            fs::write(&entry, own).unwrap();
            remove_entry(&data).unwrap();
            let added = add_entry(&data, Path::new("/new.AppImage"), None);
            assert_eq!(added.is_ok(), works, "{own}");
            assert_eq!(read(), own);
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_default_counts_only_when_the_desktop_will_read_it() {
        let tmp = tempfile::tempdir().unwrap();
        let config = tmp.path();
        let shared = config.join("mimeapps.list");
        let set = |mime: &str| {
            let mut text = fs::read_to_string(&shared)
                .unwrap_or_else(|_| "[Default Applications]\n".to_owned());
            text.push_str(&format!("{mime}=cerno.desktop;\n"));
            fs::write(&shared, text).map_err(|e| e.to_string())
        };
        // Nothing was written, though nothing failed either.
        let nothing = set_types(config, "KDE", |_| Ok(())).unwrap_err();
        assert!(nothing.starts_with("nothing was written"), "{nothing}");
        assert_eq!(set_types(config, "KDE", set), Ok(()));
        let own = "[Added Associations]\nimage/x-fuji-raf=a.desktop\n\
                   [Default Applications]\nimage/x-fuji-raf=b.desktop\n";
        fs::write(config.join("kde-mimeapps.list"), own).unwrap();
        let outranked = set_types(config, "KDE", set).unwrap_err();
        assert!(
            outranked.ends_with("another app for RAF files"),
            "{outranked}"
        );
        assert_eq!(set_types(config, "GNOME", set), Ok(()));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn a_relative_xdg_folder_is_not_used() {
        let home = Some(PathBuf::from("/home/ana"));
        let usual = Some(PathBuf::from("/home/ana/.local/share"));
        let folder =
            |xdg: Option<&str>| user_folder(xdg.map(OsString::from), home.clone(), ".local/share");
        assert_eq!(folder(None), usual);
        assert_eq!(folder(Some("here")), usual);
        assert_eq!(folder(Some("/data")), Some("/data".into()));
    }

    #[test]
    fn the_work_runs_once_at_a_time_and_says_how_it_went() {
        let ctx = egui::Context::default();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        let wait = std::sync::Mutex::new(wait);
        let runs = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = runs.clone();
        let mut app = DefaultApp {
            make: Some(Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
                let _ = wait.lock().unwrap().recv_timeout(crate::waits::PATIENCE);
                Err("why".to_owned())
            })),
            ..DefaultApp::default()
        };
        app.start(&ctx);
        app.start(&ctx);
        release.send(()).unwrap();
        crate::waits::until_true("the end of the work", || {
            app.poll();
            !app.is_running()
        });
        assert_eq!(runs.load(Ordering::Relaxed), 1);
        assert_eq!(app.ended, Some(Err("why".to_owned())));
    }
}
