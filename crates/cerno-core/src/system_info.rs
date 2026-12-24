//! What a bug report needs to know about Cerno and the system it runs on (D-162). The same text
//! starts each crash report and each log file, and Settings › About copies it. It never holds a
//! folder or file name, a user or host name, or a setting other than the language and the cache's
//! limit.

use std::ffi::OsString;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};

use crate::Cache;
use crate::settings::megabytes;

/// The folder the Linux packages put the program in (D-175). Only the system's package manager puts
/// programs there, so a Cerno in it came from a package.
const PACKAGE_DIR: &str = "/usr/bin";

/// What the graphics and screens lines say before the window opens.
const BEFORE_WINDOW: &str = "not known before the window opens";

/// The details, as far as they're known.
#[derive(Debug, Clone, PartialEq)]
pub struct Details {
    /// The commit Cerno was built from. None for a build outside git.
    pub commit: Option<String>,
    pub install: Install,
    /// The system's name and version, such as "Fedora Linux 41, Linux 6.12.5" or "macOS 15.1".
    pub system: String,
    /// The processor type, such as `x86_64` or `aarch64`.
    pub arch: &'static str,
    /// How many cores Cerno can use. None when the system doesn't say.
    pub cores: Option<usize>,
    /// The memory, in bytes. None when the system doesn't say.
    pub memory: Option<u64>,
    /// The desktop and the session, on Linux. None on macOS.
    pub desktop: Option<Desktop>,
    /// What the window draws with. None before it opens.
    pub window: Option<Window>,
    /// The language of Cerno's text (D-133).
    pub language: &'static str,
    /// The cache's size and limit. None when Cerno runs without a cache.
    pub cache: Option<CacheUse>,
}

/// The latest details, which the crash reports and the log read while the window adds to them.
/// Clones share them.
#[derive(Debug, Clone)]
pub struct Latest(Arc<Mutex<Details>>);

impl Latest {
    pub fn new(details: Details) -> Latest {
        Latest(Arc::new(Mutex::new(details)))
    }

    /// Sets what the window draws with.
    pub fn set_window(&self, window: Window) {
        self.lock().window = Some(window);
    }

    /// Sets the scale of each screen, which can change while Cerno runs.
    pub fn set_screens(&self, screens: Vec<f64>) {
        let mut details = self.lock();
        match &mut details.window {
            Some(window) => window.screens = screens,
            None => {
                details.window = Some(Window {
                    graphics: None,
                    screens,
                })
            }
        }
    }

    /// Sets the cache's size and limit.
    pub fn set_cache(&self, cache: CacheUse) {
        self.lock().cache = Some(cache);
    }

    /// Sets the cache's size from a count started when Cerno did, unless a later count has set it
    /// already.
    pub fn set_first_count(&self, size: Option<u64>) {
        if let Some(cache) = &mut self.lock().cache
            && cache.size.is_none()
        {
            cache.size = size;
        }
    }

    /// Sets the cache's limit, as Settings saved it. Nothing changes when Cerno has no cache.
    pub fn set_cache_limit(&self, limit: u64) {
        if let Some(cache) = &mut self.lock().cache {
            cache.limit = limit;
        }
    }

    /// The details as text, as `Details::text` writes them.
    pub fn text(&self) -> String {
        self.lock().text()
    }

    /// A copy of the details as they are now.
    pub fn details(&self) -> Details {
        self.lock().clone()
    }

    /// The details. Nothing that holds the lock can panic, so a crash report never waits for it.
    fn lock(&self) -> std::sync::MutexGuard<'_, Details> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// How Cerno was installed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Install {
    /// The AppImage, which sets `$APPIMAGE` and runs from its own folder.
    AppImage,
    /// `Cerno.app`, the Mac's bundle.
    MacApp,
    /// One of the Linux packages (D-175).
    Package,
    /// Anything else, such as `cargo run`.
    Source,
}

/// The Linux desktop, such as `GNOME`, and the session, such as Wayland. Each is None when the
/// environment doesn't say.
#[derive(Debug, Clone, PartialEq)]
pub struct Desktop {
    pub name: Option<String>,
    pub session: Option<String>,
}

/// What the window draws with.
#[derive(Debug, Clone, PartialEq)]
pub struct Window {
    /// The graphics card and driver. None when the window draws without wgpu.
    pub graphics: Option<Graphics>,
    /// The scale of each screen, such as 1.5 for 150%. Empty when the system doesn't say.
    pub screens: Vec<f64>,
}

/// The graphics card the window draws with, as wgpu tells of it.
#[derive(Debug, Clone, PartialEq)]
pub struct Graphics {
    /// The card, such as "NVIDIA GeForce RTX 4070" or "Apple M2".
    pub name: String,
    /// The driver and its version, such as "NVIDIA 565.77". None when wgpu doesn't say.
    pub driver: Option<String>,
    /// The graphics API, such as Vulkan or Metal.
    pub api: String,
}

/// How much the cache holds, and its limit (D-55).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CacheUse {
    /// The bytes it holds. None before it's counted, or when it can't be.
    pub size: Option<u64>,
    /// The limit, in bytes.
    pub limit: u64,
}

impl CacheUse {
    /// Counts what `cache` holds, which can take a moment on a big cache.
    pub fn count(cache: &Cache, limit: u64) -> CacheUse {
        CacheUse {
            size: cache.size().ok(),
            limit,
        }
    }
}

impl Details {
    /// The details that are quick to read: everything but the window and the cache's size. The cache
    /// has `limit` when Cerno has one.
    pub fn gather(commit: Option<&str>, limit: Option<u64>) -> Details {
        // With links resolved, as `$APPDIR` is below, since the Mac can give a link's path.
        let exe = std::env::current_exe().ok().map(|exe| real(&exe));
        let var = |name: &str| match name {
            "APPDIR" => std::env::var_os(name).map(|dir| real(Path::new(&dir)).into_os_string()),
            _ => std::env::var_os(name),
        };
        Details::gather_from(commit, limit, var, exe.as_deref())
    }

    /// As `gather`, with the environment from `var` and the program at `exe`.
    fn gather_from(
        commit: Option<&str>,
        limit: Option<u64>,
        var: impl Fn(&str) -> Option<OsString>,
        exe: Option<&Path>,
    ) -> Details {
        let macos = cfg!(target_os = "macos");
        Details {
            commit: commit.map(str::to_owned),
            install: install_from(&var, exe),
            system: system_name(),
            arch: std::env::consts::ARCH,
            cores: std::thread::available_parallelism().ok().map(usize::from),
            memory: memory(),
            desktop: (!macos).then(|| desktop_from(&var)),
            window: None,
            language: LANGUAGE,
            cache: limit.map(|limit| CacheUse { size: None, limit }),
        }
    }

    /// The details as plain text, one fact a line, with no line break at the end.
    pub fn text(&self) -> String {
        let mut lines = vec![
            format!(
                "Cerno {}, commit {}",
                env!("CARGO_PKG_VERSION"),
                self.commit.as_deref().unwrap_or("unknown")
            ),
            format!("Installed: {}", self.install.text()),
            format!("System: {}", self.system),
            match self.cores {
                Some(1) => format!("Processor: {}, 1 core", self.arch),
                Some(n) => format!("Processor: {}, {n} cores", self.arch),
                None => format!("Processor: {}", self.arch),
            },
            match self.memory {
                // In binary gigabytes, as systems give memory.
                Some(bytes) => format!("Memory: {:.1} GB", bytes as f64 / GIB),
                None => "Memory: unknown".to_owned(),
            },
        ];
        if let Some(desktop) = &self.desktop {
            let name = desktop.name.as_deref().unwrap_or("unknown");
            let session = desktop.session.as_deref().unwrap_or("unknown");
            lines.push(format!("Desktop: {name}, session {session}"));
        }
        lines.push(self.graphics_line());
        lines.push(self.screens_line());
        lines.push(format!("Language: {}", self.language));
        lines.push(match self.cache {
            Some(CacheUse {
                size: Some(size),
                limit,
            }) => format!("Cache: {} of {}", megabytes(size), megabytes(limit)),
            Some(CacheUse { size: None, limit }) => {
                format!("Cache: size not known, limit {}", megabytes(limit))
            }
            None => "Cache: none".to_owned(),
        });
        lines.join("\n")
    }

    /// The line on the graphics card the window draws with.
    pub fn graphics_line(&self) -> String {
        let Some(window) = &self.window else {
            return format!("Graphics: {BEFORE_WINDOW}");
        };
        match &window.graphics {
            Some(Graphics {
                name,
                driver: Some(driver),
                api,
            }) => format!("Graphics: {name}, driver {driver}, {api}"),
            Some(Graphics { name, api, .. }) => format!("Graphics: {name}, {api}"),
            None => "Graphics: unknown".to_owned(),
        }
    }

    /// The line on the screens and the scale of each.
    pub fn screens_line(&self) -> String {
        let Some(window) = &self.window else {
            return format!("Screens: {BEFORE_WINDOW}");
        };
        let scales = &window.screens;
        let percents: Vec<String> = scales.iter().map(|scale| percent(*scale)).collect();
        let at = match percents.split_last() {
            None => return "Screens: unknown".to_owned(),
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
        };
        format!("Screens: {}, at {at}", scales.len())
    }
}

impl Install {
    fn text(self) -> &'static str {
        match self {
            Install::AppImage => "AppImage",
            Install::MacApp => "Cerno.app",
            Install::Package => "package",
            Install::Source => "built from source",
        }
    }
}

/// How Cerno was installed, from the environment in `var` and the program at `exe`. The AppImage
/// sets `$APPIMAGE` and `$APPDIR`, and its program is inside `$APPDIR`, which a program it starts
/// isn't. A package's program is in `/usr/bin`, and the Mac's at `Cerno.app/Contents/MacOS/cerno`.
fn install_from(var: &impl Fn(&str) -> Option<OsString>, exe: Option<&Path>) -> Install {
    let Some(exe) = exe else {
        return Install::Source;
    };
    let app_dir = var("APPDIR").filter(|dir| !dir.is_empty());
    if var("APPIMAGE").is_some() && app_dir.is_some_and(|dir| exe.starts_with(dir)) {
        return Install::AppImage;
    }
    if exe.parent() == Some(Path::new(PACKAGE_DIR)) {
        return Install::Package;
    }
    let mut up = exe.ancestors().skip(1);
    let (macos, contents, bundle) = (up.next(), up.next(), up.next());
    let named =
        |dir: Option<&Path>, name: &str| dir.and_then(Path::file_name).is_some_and(|n| n == name);
    let is_bundle = bundle
        .and_then(Path::extension)
        .is_some_and(|ext| ext == "app");
    if named(macos, "MacOS") && named(contents, "Contents") && is_bundle {
        return Install::MacApp;
    }
    Install::Source
}

/// `path` with its links resolved, or as it is when that fails.
fn real(path: &Path) -> std::path::PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// The desktop and the session, from `$XDG_CURRENT_DESKTOP` and `$XDG_SESSION_TYPE`.
fn desktop_from(var: &impl Fn(&str) -> Option<OsString>) -> Desktop {
    let read = |name| var(name).as_deref().and_then(one_line);
    Desktop {
        name: read("XDG_CURRENT_DESKTOP"),
        session: read("XDG_SESSION_TYPE").map(|session| match session.as_str() {
            "wayland" => "Wayland".to_owned(),
            "x11" => "X11".to_owned(),
            _ => session,
        }),
    }
}

/// A variable's value on one line, cut to 60 characters. None when it's empty.
fn one_line(value: &std::ffi::OsStr) -> Option<String> {
    let value = value.to_string_lossy();
    let text: String = value
        .trim()
        .chars()
        .filter(|c| !c.is_control())
        .take(60)
        .collect();
    (!text.is_empty()).then_some(text)
}

/// A binary gigabyte.
const GIB: f64 = (1u64 << 30) as f64;

/// A screen's scale as a percent, such as 150% or 112.5%.
fn percent(scale: f64) -> String {
    let percent = (scale * 1000.0).round() / 10.0;
    if percent.fract() == 0.0 {
        format!("{percent:.0}%")
    } else {
        format!("{percent:.1}%")
    }
}

/// The language of Cerno's text (D-133). It has only English for now (#114).
const LANGUAGE: &str = "English";

/// The system's memory in bytes.
fn memory() -> Option<u64> {
    #[cfg(target_os = "macos")]
    {
        Some(objc2_foundation::NSProcessInfo::processInfo().physicalMemory())
    }
    #[cfg(not(target_os = "macos"))]
    {
        memory_from(&fs::read_to_string("/proc/meminfo").ok()?)
    }
}

/// The memory in bytes, from the text of `/proc/meminfo`.
#[cfg_attr(target_os = "macos", allow(dead_code))]
fn memory_from(meminfo: &str) -> Option<u64> {
    let line = meminfo.lines().find_map(|l| l.strip_prefix("MemTotal:"))?;
    let kb = line.trim().strip_suffix("kB")?.trim().parse::<u64>().ok()?;
    Some(kb * 1024)
}

/// The system's name and version, such as "Fedora Linux 41, Linux 6.12.5" or "macOS 15.1".
fn system_name() -> String {
    if cfg!(target_os = "macos") {
        let plist = "/System/Library/CoreServices/SystemVersion.plist";
        let text = fs::read_to_string(plist).unwrap_or_default();
        let name = plist_string(&text, "ProductName").unwrap_or("macOS");
        match plist_string(&text, "ProductVersion") {
            Some(version) => format!("{name} {version}"),
            None => name.to_owned(),
        }
    } else {
        let release = fs::read_to_string("/etc/os-release")
            .or_else(|_| fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
        linux_name(&release, kernel.trim())
    }
}

/// The distribution's name from the text of `/etc/os-release`, and the kernel's version.
fn linux_name(os_release: &str, kernel: &str) -> String {
    let pretty = os_release.lines().find_map(|line| {
        let value = line.strip_prefix("PRETTY_NAME=")?.trim();
        Some(value.trim_matches(|c| c == '"' || c == '\'').to_owned())
    });
    let distro = pretty.filter(|name| !name.is_empty());
    let kernel = (!kernel.is_empty()).then(|| format!("Linux {kernel}"));
    match (distro, kernel) {
        (Some(distro), Some(kernel)) => format!("{distro}, {kernel}"),
        (Some(name), None) | (None, Some(name)) => name,
        (None, None) => "Linux".to_owned(),
    }
}

/// The string that follows `<key>name</key>` in a property list's text.
fn plist_string<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let after = &text[text.find(&format!("<key>{name}</key>"))?..];
    let start = after.find("<string>")? + "<string>".len();
    let end = after[start..].find("</string>")?;
    Some(after[start..start + end].trim())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::folders::tests::vars;
    use crate::settings::MB;

    /// Details with every fact known, on Linux.
    fn known() -> Details {
        Details {
            commit: Some("1a2b3c4d5e6f".into()),
            install: Install::AppImage,
            system: "Fedora Linux 41, Linux 6.12.5".into(),
            arch: "x86_64",
            cores: Some(16),
            memory: Some(33_384_939_520),
            desktop: Some(Desktop {
                name: Some("GNOME".into()),
                session: Some("Wayland".into()),
            }),
            window: Some(Window {
                graphics: Some(Graphics {
                    name: "NVIDIA GeForce RTX 4070".into(),
                    driver: Some("NVIDIA 565.77".into()),
                    api: "Vulkan".into(),
                }),
                screens: vec![1.0, 1.5],
            }),
            language: "English",
            cache: Some(CacheUse {
                size: Some(123_400_000),
                limit: 1_000_000_000,
            }),
        }
    }

    #[test]
    fn the_text_has_one_fact_a_line() {
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            known().text(),
            format!(
                "Cerno {version}, commit 1a2b3c4d5e6f\n\
                 Installed: AppImage\n\
                 System: Fedora Linux 41, Linux 6.12.5\n\
                 Processor: x86_64, 16 cores\n\
                 Memory: 31.1 GB\n\
                 Desktop: GNOME, session Wayland\n\
                 Graphics: NVIDIA GeForce RTX 4070, driver NVIDIA 565.77, Vulkan\n\
                 Screens: 2, at 100% and 150%\n\
                 Language: English\n\
                 Cache: 123 MB of 1000 MB"
            )
        );
    }

    #[test]
    fn what_isnt_known_says_so() {
        let details = Details {
            commit: None,
            install: Install::Source,
            cores: None,
            memory: None,
            desktop: Some(Desktop {
                name: None,
                session: Some("X11".into()),
            }),
            window: None,
            cache: Some(CacheUse {
                size: None,
                limit: 500_000_000,
            }),
            ..known()
        };
        let text = details.text();
        assert!(text.starts_with("Cerno ") && text.contains(", commit unknown\n"));
        for line in [
            "Installed: built from source",
            "Processor: x86_64\n",
            "Memory: unknown",
            "Desktop: unknown, session X11",
            "Graphics: not known before the window opens",
            "Screens: not known before the window opens",
            "Cache: size not known, limit 500 MB",
        ] {
            assert!(text.contains(line), "{line} isn't in:\n{text}");
        }
        // The Mac has no desktop line, and Cerno may run without a cache.
        let mac = Details {
            desktop: None,
            install: Install::MacApp,
            cache: None,
            ..known()
        };
        let text = mac.text();
        assert!(!text.contains("Desktop"), "{text}");
        assert!(text.contains("Installed: Cerno.app\n") && text.ends_with("\nCache: none"));
    }

    #[test]
    fn the_screens_are_counted_with_the_scale_of_each() {
        let screens = |screens: Vec<f64>| {
            let mut details = known();
            details.window.as_mut().unwrap().screens = screens;
            details.screens_line()
        };
        assert_eq!(screens(vec![2.0]), "Screens: 1, at 200%");
        assert_eq!(
            screens(vec![1.0, 1.125, 1.5]),
            "Screens: 3, at 100%, 112.5% and 150%"
        );
        assert_eq!(screens(vec![1.333_333]), "Screens: 1, at 133.3%");
        assert_eq!(screens(vec![]), "Screens: unknown");
        let mut details = known();
        details.window.as_mut().unwrap().graphics = Some(Graphics {
            name: "Apple M2".into(),
            driver: None,
            api: "Metal".into(),
        });
        assert_eq!(details.graphics_line(), "Graphics: Apple M2, Metal");
        details.window.as_mut().unwrap().graphics = None;
        assert_eq!(details.graphics_line(), "Graphics: unknown");
    }

    #[test]
    fn a_clone_of_the_latest_details_sees_each_change() {
        let latest = Latest::new(Details {
            window: None,
            cache: None,
            ..known()
        });
        let shared = latest.clone();
        assert!(
            shared
                .text()
                .contains("Graphics: not known before the window opens")
        );
        latest.set_window(known().window.unwrap());
        latest.set_cache(known().cache.unwrap());
        assert_eq!(shared.text(), known().text());
        assert_eq!(shared.details(), known());
        latest.set_screens(vec![2.0]);
        assert!(shared.text().contains("\nScreens: 1, at 200%\n"));
        assert!(
            shared
                .text()
                .contains("\nGraphics: NVIDIA GeForce RTX 4070, ")
        );
    }

    #[test]
    fn a_count_from_the_start_never_replaces_a_later_one() {
        let latest = Latest::new(Details {
            cache: Some(CacheUse {
                size: None,
                limit: 500 * MB,
            }),
            ..known()
        });
        latest.set_first_count(Some(10 * MB));
        assert!(latest.text().ends_with("\nCache: 10 MB of 500 MB"));
        latest.set_cache(CacheUse {
            size: Some(20 * MB),
            limit: 500 * MB,
        });
        latest.set_first_count(Some(10 * MB));
        latest.set_cache_limit(800 * MB);
        assert!(latest.text().ends_with("\nCache: 20 MB of 800 MB"));
        let none = Latest::new(Details {
            cache: None,
            ..known()
        });
        none.set_first_count(Some(MB));
        none.set_cache_limit(MB);
        assert!(none.text().ends_with("\nCache: none"));
    }

    #[test]
    fn the_install_is_told_by_the_appimage_or_the_bundle() {
        let appimage = vars(&[
            ("APPIMAGE", "/home/ana/Apps/Cerno.AppImage"),
            ("APPDIR", "/tmp/.mount_CernoAb"),
        ]);
        let inside = Path::new("/tmp/.mount_CernoAb/usr/bin/cerno");
        assert_eq!(install_from(&appimage, Some(inside)), Install::AppImage);
        // A program the AppImage starts inherits the variables, from somewhere else.
        let other = Path::new("/home/ana/src/cerno/target/debug/cerno");
        assert_eq!(install_from(&appimage, Some(other)), Install::Source);
        let none = vars(&[]);
        assert_eq!(install_from(&none, Some(inside)), Install::Source);
        let bundle = Path::new("/Applications/Cerno.app/Contents/MacOS/cerno");
        assert_eq!(install_from(&none, Some(bundle)), Install::MacApp);
        let loose = Path::new("/Applications/Cerno/Contents/MacOS/cerno");
        assert_eq!(install_from(&none, Some(loose)), Install::Source);
        assert_eq!(install_from(&none, None), Install::Source);
    }

    #[test]
    fn a_program_in_usr_bin_came_from_a_package() {
        let none = vars(&[]);
        let package = Path::new("/usr/bin/cerno");
        assert_eq!(install_from(&none, Some(package)), Install::Package);
        // Started in a terminal inside an editor's AppImage.
        let editor = vars(&[
            ("APPIMAGE", "/home/ana/Apps/Editor.AppImage"),
            ("APPDIR", "/tmp/.mount_EditorAb"),
        ]);
        assert_eq!(install_from(&editor, Some(package)), Install::Package);
        for by_hand in ["/usr/local/bin/cerno", "/home/ana/.cargo/bin/cerno"] {
            let by_hand = Path::new(by_hand);
            assert_eq!(install_from(&none, Some(by_hand)), Install::Source);
        }
    }

    #[test]
    fn the_desktop_and_session_come_from_the_environment() {
        let desktop = desktop_from(&vars(&[
            ("XDG_CURRENT_DESKTOP", "KDE"),
            ("XDG_SESSION_TYPE", "wayland"),
        ]));
        assert_eq!(desktop.name.as_deref(), Some("KDE"));
        assert_eq!(desktop.session.as_deref(), Some("Wayland"));
        let x11 = desktop_from(&vars(&[("XDG_SESSION_TYPE", "x11")]));
        assert_eq!((x11.name, x11.session.as_deref()), (None, Some("X11")));
        let odd = desktop_from(&vars(&[
            ("XDG_CURRENT_DESKTOP", "  "),
            ("XDG_SESSION_TYPE", "tty\nsecond line"),
        ]));
        assert_eq!(
            (odd.name, odd.session.as_deref()),
            (None, Some("ttysecond line"))
        );
    }

    #[test]
    fn the_memory_comes_from_meminfo() {
        let meminfo = "MemTotal:       32601232 kB\nMemFree:         1000 kB\n";
        assert_eq!(memory_from(meminfo), Some(32_601_232 * 1024));
        assert_eq!(memory_from("MemFree: 1000 kB\n"), None);
        assert_eq!(memory_from("MemTotal: lots\n"), None);
    }

    #[test]
    fn the_system_is_named_by_its_release_and_kernel() {
        let release = "NAME=\"Fedora Linux\"\nPRETTY_NAME=\"Fedora Linux 41 (Workstation)\"\n";
        assert_eq!(
            linux_name(release, "6.12.5"),
            "Fedora Linux 41 (Workstation), Linux 6.12.5"
        );
        assert_eq!(linux_name("PRETTY_NAME=Arch\n", ""), "Arch");
        assert_eq!(linux_name("PRETTY_NAME=\"\"", "6.1"), "Linux 6.1");
        assert_eq!(linux_name("", ""), "Linux");
        let plist = "<dict>\n\t<key>ProductName</key>\n\t<string>macOS</string>\n\t<key>ProductVersion</key>\n\t<string>15.1</string>\n</dict>";
        assert_eq!(plist_string(plist, "ProductVersion"), Some("15.1"));
        assert_eq!(plist_string(plist, "ProductName"), Some("macOS"));
        assert_eq!(plist_string(plist, "BuildVersion"), None);
    }

    #[test]
    fn the_text_holds_no_folder_file_or_user_name() {
        let tmp = tempfile::tempdir().unwrap();
        let cache_folder = tmp.path().join("cache-folder-spotted");
        let cache = Cache::new(&cache_folder, 50 * MB);
        let var = vars(&[
            ("HOME", "/home/home-folder-spotted"),
            ("USER", "user-name-spotted"),
            ("APPIMAGE", "/home/home-folder-spotted/Cerno.AppImage"),
            ("APPDIR", "/tmp/.mount_appdir-spotted"),
            ("XDG_CURRENT_DESKTOP", "GNOME"),
            ("XDG_SESSION_TYPE", "wayland"),
        ]);
        let exe = PathBuf::from("/tmp/.mount_appdir-spotted/usr/bin/cerno");
        let mut details = Details::gather_from(Some("1a2b3c4d5e6f"), None, var, Some(&exe));
        details.cache = Some(CacheUse::count(&cache, 50 * MB));
        let text = details.text();
        assert!(text.contains("Installed: AppImage\n"), "{text}");
        assert!(text.ends_with(" MB of 50 MB"), "{text}");
        assert!(!text.contains("spotted"), "{text}");
        assert!(
            !text.contains(".AppImage") && !text.contains("/tmp"),
            "{text}"
        );
        // As run here, with the real environment.
        let text = Details::gather(None, Some(MB)).text();
        let home = std::env::var("HOME").unwrap_or_default();
        assert!(home.is_empty() || !text.contains(&home), "{text}");
        assert!(text.contains(std::env::consts::ARCH), "{text}");
    }
}
