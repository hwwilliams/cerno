//! Cerno, a fast photo culling app. `cerno [folder or photo]` opens the folder, or the photo's folder at
//! that photo (D-176). With neither, it opens the last folder when Settings says so, or else a window
//! with none (D-77). On Linux, a Cerno that's already open opens it instead, and `--new-window` starts a
//! window of its own (D-140). Cerno also starts itself as a helper to draw an SVG (D-182).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use eframe::egui;
use eframe::wgpu::rwh::{HasDisplayHandle, RawDisplayHandle};

use cerno_app::app::App;
use cerno_app::installing::{Offer, Restart};
use cerno_app::list;
use cerno_app::run::Places;
use cerno_app::{update, window_fit};
use cerno_core::crash::{self, Ending, Marker, Reports};
use cerno_core::log_file::{self, Homes, LogFile};
use cerno_core::system_info::{Details, Latest};
use cerno_core::{Cache, Settings, Trash, settings, state, svg};
use cerno_update::{Place, Version, first_start_after_update};
use log::LevelFilter;

/// What the command line asks for.
#[derive(Debug, Default, PartialEq)]
struct Args {
    /// The folder or the photo to open.
    path: Option<PathBuf>,
    /// `--new-window`. The Mac has one Cerno.app at a time, so only Linux heeds it.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    new_window: bool,
    /// `--reopen`, which a closing Cerno gives the one it starts on a folder it never opened. It
    /// never hands that folder to another Cerno, since a folder asked for there is newer.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    reopen: bool,
}

impl Args {
    /// Reads `--new-window` wherever it is, and takes the first other argument as the path. A file
    /// manager gives every photo that was opened together, and the first one shows (D-176).
    fn parse(args: impl IntoIterator<Item = OsString>) -> Args {
        let mut parsed = Args::default();
        for arg in args {
            if arg == "--new-window" {
                parsed.new_window = true;
            } else if arg == "--reopen" {
                parsed.reopen = true;
            } else if parsed.path.is_none() && !arg.is_empty() {
                parsed.path = Some(full_path(PathBuf::from(arg)));
            }
        }
        parsed
    }
}

/// The full path, with `..` and links resolved as `real_path` does. One that doesn't exist stays as it
/// is. A window of this start's own then says it can't open it, and a Cerno that's already open refuses
/// it (D-141).
fn full_path(given: PathBuf) -> PathBuf {
    cerno_app::app::real_path(&given)
        .or_else(|_| std::path::absolute(&given))
        .unwrap_or(given)
}

fn main() -> eframe::Result {
    // Before anything else, since a helper is no Cerno of its own: it has no window, log or marker.
    if let Some(code) = svg::run_helper(std::env::args_os().skip(1)) {
        std::process::exit(code);
    }
    svg::use_helper(this_program());
    let args = Args::parse(std::env::args_os().skip(1));
    #[cfg(target_os = "linux")]
    let one_window = {
        // Only here, so that no test reaches the user's own Cerno.
        let runtime = cerno_core::instance::folder(std::env::var_os("XDG_RUNTIME_DIR"));
        match one_window::begin(&args, runtime) {
            one_window::Begin::Window(claimed) => one_window::OneWindow::serve(claimed),
            one_window::Begin::Quit(code) => std::process::exit(code),
        }
    };
    #[cfg(target_os = "linux")]
    let (requests, waker) = (one_window.mailbox(), one_window.waker());
    #[cfg(target_os = "macos")]
    let (requests, waker) = mac_open();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let (requests, waker) = (
        cerno_core::instance::Mailbox::default(),
        Arc::<std::sync::OnceLock<egui::Context>>::default(),
    );
    // Read before the log starts, since they give its level. The log then says how the read went.
    let file = settings::default_path();
    let loaded = file.as_deref().map(Settings::load);
    let settings = saved(loaded.as_ref()).cloned().unwrap_or_default();
    // What starts each log file and each crash report (D-162). The window adds to it once it opens.
    let has_cache = settings.cache_folder_or_default().is_some();
    let limit = has_cache.then(|| settings.cache_limit());
    let details = Latest::new(Details::gather(cerno_app::system_info::commit(), limit));
    let log_folder = start_log(settings.log_level, &details);
    report_settings(file.as_deref(), loaded.as_ref());
    let settings_read = saved(loaded.as_ref()).is_some();
    // A start that handed its path to the open Cerno has quit by now, so it never reads or makes a
    // marker (D-156).
    let (ending, marker) = start_crash_reports(log_folder.clone(), details.clone());
    let finish = marker.clone();
    let opened = Arc::new(AtomicBool::new(false));
    let opens = opened.clone();
    let given = args.path;
    // Asked before the window is made, because eframe only knows how large the whole screen is (#349).
    let room = window_fit::room();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cerno")
            .with_app_id(window_fit::APP_ID)
            // The window's icon, where the system takes it from the window (D-96).
            .with_icon(window_icon())
            .with_inner_size([1200.0, 800.0])
            .with_min_inner_size(cerno_app::app::MIN_SIZE)
            .with_clamp_size_to_monitor_size(room.is_none()),
        window_builder: room.map(|room| -> eframe::WindowBuilderHook {
            Box::new(move |builder| window_fit::limit(builder, room))
        }),
        ..Default::default()
    };
    // Asked for what the window never opened, once it has closed.
    let closing = requests.clone();
    let place = Place::of_this_copy();
    let offer = Offer::at(&place);
    let restart = Restart::default();
    let asked = restart.clone();
    let ended = eframe::run_native(
        "Cerno",
        options,
        Box::new(move |cc| {
            opens.store(true, Ordering::Relaxed);
            add_window(&details, cc);
            let display = cc.display_handle();
            let wayland = display.is_ok_and(|display| on_wayland(&display.as_raw()));
            if cfg!(target_os = "linux") && !wayland {
                window_fit::fit_to_screen(cc);
            }
            #[cfg(target_os = "macos")]
            cerno_app::menu::show();
            let cache = open_cache(&settings).map(Arc::new);
            if let Some(cache) = &cache {
                count_cache(&details, cache.clone());
            }
            // A folder the Mac sent with Cerno's start, as from the Dock, comes from the mailbox (D-160).
            if given.is_none() {
                log::info!("No folder or photo was given");
            }
            let app = App::new(&cc.egui_ctx, given, cache);
            let _ = waker.set(cc.egui_ctx.clone());
            let app = app.with_settings(file, settings, cc.storage);
            let app = app
                .with_requests(requests)
                .with_last_folder(cc.storage)
                .with_drops(!wayland);
            let mut app = app
                .with_checker(update::github())
                .with_install(offer, asked);
            if !settings_read {
                app = app.with_unread_settings();
            }
            if starts_updated() {
                app = app.after_update();
            }
            let app = app.with_places(Places {
                trash: Some(Trash::system()),
                home: list::home().map(Path::to_path_buf),
            });
            let app = app.with_homes(Homes::of_user());
            let app = app.with_crashes(ending, marker).with_details(details);
            Ok(Box::new(app.with_log_folder(log_folder)))
        }),
    );
    let opened = opened.load(Ordering::Relaxed);
    match &ended {
        Err(e) if opened => log::error!("The window closed on an error: {e}"),
        Err(e) => log::error!("Can't open the window: {e}"),
        Ok(()) => {}
    }
    // The window has closed, or never opened, or lost its Wayland session, which ends its event loop
    // (D-157). The window marks it closed as it goes, and this covers the others. A window that its
    // graphics ended didn't close normally, so its marker stays open (D-156).
    let normal = match &ended {
        Ok(()) | Err(eframe::Error::WinitEventLoop(_)) => true,
        Err(_) => !opened,
    };
    if normal && let Some(marker) = &finish {
        marker.finish();
    }
    // Later starts reach this Cerno until its window closes.
    #[cfg(target_os = "linux")]
    drop(one_window);
    // Once the window has closed and its files are saved, the new version opens on the same folder
    // (D-135). This comes after the socket closes, so the new version doesn't hand its folder to
    // this one, and after the marker is finished, so it doesn't report a crash.
    // A folder that was accepted and hasn't opened when the window closes opens in a new one (#491),
    // even after an error. Only on Linux does a later start quit once its folder is accepted.
    if let Some(path) = closing.left_over().filter(|_| cfg!(target_os = "linux")) {
        if let Err(e) = reopen_command(&place, args.new_window, &path).spawn() {
            log::error!("Can't open {} in a new window: {e}", path.display());
        }
    } else if ended.is_ok()
        && let Some(folder) = restart.take()
        && let Err(e) = place.relaunch(folder.as_deref())
    {
        log::error!("Can't start the new version: {e}");
    }
    // The window logs "Closed" as it goes, so this is for a window that never opened.
    log::logger().flush();
    ended
}

/// The command that opens `left_over` once this window has closed.
fn reopen_command(place: &Place, new_window: bool, left_over: &Path) -> Command {
    let program = match place {
        // The running program is inside the AppImage's mount.
        Place::AppImage(appimage) => appimage.clone(),
        // The file by its own name, so the process isn't called `exe`, unless it has been replaced.
        _ => std::env::current_exe()
            .ok()
            .filter(|file| file.exists())
            .unwrap_or_else(this_program),
    };
    let mut command = Command::new(program);
    command.arg("--reopen");
    if new_window {
        command.arg("--new-window");
    }
    command.arg(left_over);
    command
}

/// What starts this same Cerno again. On Linux, it still does after an update has replaced the file.
fn this_program() -> PathBuf {
    if cfg!(target_os = "linux") {
        return "/proc/self/exe".into();
    }
    std::env::current_exe().unwrap_or_else(|_| "cerno".into())
}

/// Hands the window what the Mac asks Cerno to open, as a later start does on Linux (D-160). Gives
/// the window's mailbox, and the place for the window to leave its context, so a request wakes it.
#[cfg(target_os = "macos")]
fn mac_open() -> (
    cerno_core::instance::Mailbox,
    Arc<std::sync::OnceLock<egui::Context>>,
) {
    use cerno_core::instance::{Mailbox, Request};
    let requests = Mailbox::default();
    let waker = Arc::new(std::sync::OnceLock::<egui::Context>::new());
    let (mailbox, wake) = (requests.clone(), waker.clone());
    cerno_mac_open::listen(move |paths| {
        // Of several, only the first opens, as on the window (D-161).
        let Some(path) = paths.into_iter().next() else {
            return;
        };
        log::info!("The system asks to open {}", path.display());
        // The context isn't there yet while Cerno starts, and the window takes the request once it
        // opens.
        if mailbox.put(Request::Open(path))
            && let Some(ctx) = wake.get()
        {
            ctx.request_repaint();
        }
    });
    (requests, waker)
}

/// Whether this is the first start after an update. When the state folder can't tell, it isn't.
fn starts_updated() -> bool {
    let Some(folder) = state::default_folder() else {
        return false;
    };
    let current = Version::current();
    match first_start_after_update(&folder, current) {
        Ok(updated) => {
            if updated {
                log::info!("This is the first start after an update to {current}");
            }
            updated
        }
        Err(e) => {
            let folder = folder.display();
            log::warn!("Can't keep the newest version that has run in {folder}: {e}");
            false
        }
    }
}

/// Hands this start's folder or photo to a Cerno that's already open, or listens for later starts (D-140).
#[cfg(target_os = "linux")]
mod one_window {
    use std::path::PathBuf;
    use std::sync::{Arc, OnceLock};
    use std::time::Duration;

    use cerno_core::instance::{self, Claimed, Mailbox, Request, Server, Start};
    use eframe::egui;

    use super::Args;

    /// How long a later start waits for the open Cerno to take its folder.
    const WAIT: Duration = Duration::from_secs(5);

    /// What this start does.
    #[derive(Debug)]
    pub enum Begin {
        /// It opens a window. It holds the lock and the socket when no other Cerno is open.
        Window(Option<Claimed>),
        /// The open Cerno took the folder, or refused it, and this start ends with the code.
        Quit(i32),
    }

    /// Sends the path in `args` to the Cerno that's open, using the lock and the socket in `runtime`.
    /// Without `runtime`, or with `--new-window`, it opens a window of its own.
    pub fn begin(args: &Args, runtime: Option<PathBuf>) -> Begin {
        let Some(runtime) = runtime.filter(|_| !args.new_window) else {
            return Begin::Window(None);
        };
        if args.reopen {
            let claimed = instance::claim(&runtime)
                .inspect_err(|e| eprintln!("cerno: can't listen for later starts: {e}"));
            return Begin::Window(claimed.ok().flatten());
        }
        let request = match &args.path {
            Some(path) => Request::Open(path.clone()),
            None => Request::Front,
        };
        match instance::start(&runtime, &request, WAIT) {
            Ok(Start::First(claimed)) => Begin::Window(Some(claimed)),
            Ok(Start::Sent(Ok(()))) => Begin::Quit(0),
            Ok(Start::Sent(Err(why))) => {
                match &args.path {
                    Some(path) => {
                        eprintln!("cerno: the open Cerno can't open {}: {why}", path.display());
                    }
                    None => eprintln!("cerno: the open Cerno refused to come to the front: {why}"),
                }
                Begin::Quit(1)
            }
            Err(e) => {
                eprintln!("cerno: can't reach the open Cerno, so this one opens a window: {e}");
                Begin::Window(None)
            }
        }
    }

    /// The socket that later starts send their folders to, while this Cerno runs.
    pub struct OneWindow {
        server: Option<Server>,
        /// The window's context, once it's there, which a request wakes.
        ctx: Arc<OnceLock<egui::Context>>,
    }

    impl OneWindow {
        pub fn serve(claimed: Option<Claimed>) -> OneWindow {
            let ctx = Arc::new(OnceLock::<egui::Context>::new());
            let wake = {
                let ctx = ctx.clone();
                move || ctx.get().iter().for_each(|ctx| ctx.request_repaint())
            };
            let server = claimed.and_then(|claimed| {
                (claimed.serve(wake))
                    .inspect_err(|e| eprintln!("cerno: can't listen for later starts: {e}"))
                    .ok()
            });
            OneWindow { server, ctx }
        }

        /// Where the requests come. Nothing comes when this Cerno doesn't listen.
        pub fn mailbox(&self) -> Mailbox {
            self.server
                .as_ref()
                .map_or_else(Mailbox::default, Server::mailbox)
        }

        /// Where the window puts its context, which a request then wakes. A request that comes before the
        /// window has put it there waits in the mailbox for the first frame. The window takes this rather than the socket, which has to
        /// stay open until `main` ends.
        pub fn waker(&self) -> Arc<OnceLock<egui::Context>> {
            self.ctx.clone()
        }
    }
}

/// Starts writing the log, in the system's folder for logs (D-147), and gives that folder. Each file
/// starts with `details`. With no home folder to hold it, warnings and errors go to the terminal
/// instead.
fn start_log(level: LevelFilter, details: &Latest) -> Option<PathBuf> {
    let installed = log_file::default_folder().and_then(|folder| {
        LogFile::start(folder, level, Homes::of_user(), Some(details.clone()))
            .install()
            .ok()
    });
    if installed.is_none() && log::set_logger(&Terminal).is_ok() {
        log::set_max_level(LevelFilter::Warn);
    }
    installed.map(|log| log.folder().to_path_buf())
}

/// Reads how the last Cerno ended, makes this one's marker, and writes a report for each panic
/// from now on (D-154 to D-159), each starting with `details`. Gives the ending, and the marker to
/// mark closed when this Cerno closes normally. With no home folder to hold them, there are no
/// reports.
fn start_crash_reports(
    log_folder: Option<PathBuf>,
    details: Latest,
) -> (Option<Ending>, Option<Arc<Marker>>) {
    let Some(folder) = crash::default_folder() else {
        return (None, None);
    };
    // Before the ending is read, so the report it names is one that's kept.
    crash::keep_newest(&folder);
    let last = crash::last_ending(&folder);
    if let Some(last) = &last {
        let text = cerno_app::crash_warning::text(last);
        match last.report() {
            Some(report) => log::warn!("{text} ({})", report.display()),
            None => log::warn!("{text}"),
        }
    }
    let marker = Marker::begin(&folder)
        .inspect_err(|e| log::warn!("Can't keep a marker in {}: {e}", folder.display()))
        .ok()
        .map(Arc::new);
    if let Some(marker) = &marker
        && let Err(e) = crash::finish_on_signals(marker.clone())
    {
        log::warn!("Can't listen for the signals that ask Cerno to quit: {e}");
    }
    Reports {
        folder,
        log_folder,
        homes: Homes::of_user(),
        system: details,
        marker: marker.clone(),
    }
    .install();
    (last, marker)
}

/// Adds what the window draws with to `details`, and says so in the log (D-162).
fn add_window(details: &Latest, cc: &eframe::CreationContext<'_>) {
    let adapter = cc
        .wgpu_render_state
        .as_ref()
        .map(|state| state.adapter.get_info());
    let screens = cc.winit_window().map_or_else(Vec::new, |window| {
        let monitors = window.available_monitors();
        monitors.map(|monitor| monitor.scale_factor()).collect()
    });
    details.set_window(cerno_app::system_info::window(adapter.as_ref(), screens));
    let now = details.details();
    log::info!("{}\n{}", now.graphics_line(), now.screens_line());
}

/// Whether `display` is Wayland's. There winit gives the window no drops (D-161), and the window can't
/// choose its place.
fn on_wayland(display: &RawDisplayHandle) -> bool {
    matches!(display, RawDisplayHandle::Wayland(_))
}

/// Counts what `cache` holds for `details`, on a thread of its own, since a big cache takes a
/// moment (D-162).
fn count_cache(details: &Latest, cache: Arc<Cache>) {
    let details = details.clone();
    let counting = std::thread::Builder::new()
        .name("cache count".into())
        .spawn(move || details.set_first_count(cache.size().ok()));
    if let Err(e) = counting {
        log::warn!("Can't count what the cache holds: {e}");
    }
}

/// Writes warnings and errors to the terminal, for a Cerno with no log file.
struct Terminal;

impl log::Log for Terminal {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("cerno: {}", record.args());
        }
    }

    fn flush(&self) {}
}

/// The settings from the last time (D-114), or None when there's no file to keep them in or it
/// can't be used. Cerno then runs with the defaults. It leaves out the check at start and keeps the last
/// folder saved, since the switches for them are unknown (D-134, D-77).
fn saved(loaded: Option<&std::io::Result<Settings>>) -> Option<&Settings> {
    loaded?.as_ref().ok()
}

/// Says in the log which settings file Cerno read, and how that went (D-125). A file that can't be
/// used stays as it is until the next save, which keeps a copy of it (D-114).
fn report_settings(path: Option<&Path>, loaded: Option<&std::io::Result<Settings>>) {
    match (path, loaded) {
        // A file that isn't there has the defaults, as `Settings::load` gives them.
        (Some(path), Some(Ok(_))) if !path.try_exists().unwrap_or(true) => log::info!(
            "There's no settings file at {}, so Cerno uses the defaults",
            path.display()
        ),
        (Some(path), Some(Ok(_))) => log::info!("Read the settings in {}", path.display()),
        (Some(path), Some(Err(e))) => log::warn!(
            "Can't use the settings in {}, so Cerno uses the defaults: {e}",
            path.display()
        ),
        _ => log::warn!("There's no home folder, so Cerno uses the default settings"),
    }
}

/// The thumbnail cache, in the folder and with the limit that `settings` give (D-115). When the
/// folder can't be used, Cerno still runs and makes each thumbnail when it's shown.
fn open_cache(settings: &Settings) -> Option<Cache> {
    let folder = settings.cache_folder_or_default()?;
    let limit = settings.cache_limit();
    let cache = Cache::new(&folder, limit);
    // Opens it, and drops what's over a limit made smaller by hand since the last time.
    if let Err(e) = cache.set_limit(limit) {
        log::warn!("Can't open the cache in {}: {e}", folder.display());
    }
    Some(cache)
}

fn window_icon() -> egui::IconData {
    eframe::icon_data::from_png_bytes(include_bytes!(
        "../../../assets/logo/png/cerno-icon-256.png"
    ))
    .expect("the icon is a PNG")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Args {
        Args::parse(args.iter().map(OsString::from))
    }

    #[test]
    fn a_left_over_folder_reopens_with_the_flags_the_window_had() {
        let args = |command: Command| command.get_args().map(OsString::from).collect::<Vec<_>>();
        let appimage = Place::AppImage("/apps/Cerno.AppImage".into());
        let command = reopen_command(&appimage, false, Path::new("/shoot"));
        assert_eq!(command.get_program(), "/apps/Cerno.AppImage");
        assert_eq!(args(command), ["--reopen", "/shoot"]);
        let command = reopen_command(&Place::Elsewhere, true, Path::new("/shoot"));
        assert_eq!(command.get_program(), std::env::current_exe().unwrap());
        assert_eq!(args(command), ["--reopen", "--new-window", "/shoot"]);
        assert!(parse(&["--reopen", "/shoot"]).reopen);
    }

    #[test]
    fn new_window_counts_wherever_it_is_and_the_first_other_argument_is_the_path() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().to_str().unwrap();
        assert_eq!(parse(&[]), Args::default());
        assert_eq!(parse(&[""]), Args::default());
        let args = parse(&["--new-window", folder, "other"]);
        // The Mac's temp folder is under /var, a link to /private/var, and links are resolved.
        let real = std::fs::canonicalize(tmp.path()).unwrap();
        assert_eq!(args.path, Some(real));
        assert!(args.new_window);
        assert_eq!(parse(&[folder, "--new-window"]), args);
        // A folder that isn't there keeps its full path.
        let gone = parse(&["gone"]).path.unwrap();
        assert_eq!(gone, std::env::current_dir().unwrap().join("gone"));
    }

    #[cfg(target_os = "linux")]
    mod one_window {
        use super::super::one_window::{Begin, OneWindow, begin};
        use super::*;
        use cerno_core::instance::Request;

        /// A runtime folder of the test's own, never the user's.
        fn runtime(tmp: &tempfile::TempDir) -> Option<PathBuf> {
            Some(tmp.path().join("cerno"))
        }

        #[test]
        fn the_first_start_listens_and_a_later_one_hands_over_its_path_and_quits() {
            let tmp = tempfile::tempdir().unwrap();
            let shoot = tmp.path().join("shoot");
            std::fs::create_dir(&shoot).unwrap();
            let Begin::Window(claimed @ Some(_)) = begin(&Args::default(), runtime(&tmp)) else {
                panic!("the first start doesn't listen");
            };
            let open = OneWindow::serve(claimed);
            let photo = shoot.join("Été #1.jpg");
            std::fs::write(&photo, b"").unwrap();
            for path in [shoot, photo] {
                let args = Args {
                    path: Some(path.clone()),
                    ..Args::default()
                };
                assert!(matches!(begin(&args, runtime(&tmp)), Begin::Quit(0)));
                assert_eq!(open.mailbox().take(), Some(Request::Open(path)));
            }
            assert!(matches!(
                begin(&Args::default(), runtime(&tmp)),
                Begin::Quit(0)
            ));
            assert_eq!(open.mailbox().take(), Some(Request::Front));
            // One that isn't there is refused.
            let args = Args {
                path: Some(tmp.path().join("gone")),
                ..Args::default()
            };
            assert!(matches!(begin(&args, runtime(&tmp)), Begin::Quit(1)));
        }

        #[test]
        fn a_reopened_folder_is_never_handed_to_a_cerno_that_has_opened_meanwhile() {
            let tmp = tempfile::tempdir().unwrap();
            let args = Args {
                path: Some(tmp.path().to_path_buf()),
                reopen: true,
                ..Args::default()
            };
            let Begin::Window(claimed @ Some(_)) = begin(&args, runtime(&tmp)) else {
                panic!("the only start didn't get the lock");
            };
            let open = OneWindow::serve(claimed);
            assert!(matches!(begin(&args, runtime(&tmp)), Begin::Window(None)));
            assert_eq!(open.mailbox().take(), None);
        }

        #[test]
        fn new_window_or_no_runtime_folder_opens_a_window_without_the_socket() {
            let tmp = tempfile::tempdir().unwrap();
            let args = Args {
                path: None,
                new_window: true,
                ..Args::default()
            };
            assert!(matches!(begin(&args, runtime(&tmp)), Begin::Window(None)));
            assert!(!tmp.path().join("cerno").exists());
            let started = begin(&Args::default(), None);
            assert!(matches!(started, Begin::Window(None)));
            assert_eq!(OneWindow::serve(None).mailbox().take(), None);
        }
    }

    #[test]
    fn only_wayland_counts_as_wayland() {
        use eframe::wgpu::rwh::{AppKitDisplayHandle, WaylandDisplayHandle, XlibDisplayHandle};
        let wayland = WaylandDisplayHandle::new(std::ptr::NonNull::dangling());
        assert!(on_wayland(&wayland.into()));
        assert!(!on_wayland(&XlibDisplayHandle::new(None, 0).into()));
        assert!(!on_wayland(&AppKitDisplayHandle::new().into()));
    }

    #[test]
    fn the_cache_opens_where_the_settings_say() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        let settings = Settings {
            cache_folder: Some(folder.clone()),
            ..Settings::default()
        };
        let cache = open_cache(&settings).unwrap();
        assert_eq!(cache.size().unwrap(), 0);
        assert!(folder.join("cerno-cache.db").exists());
    }

    #[test]
    fn a_limit_made_smaller_by_hand_holds_from_the_start() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.jpg");
        let pixels = [200, 0, 0].repeat(64 * 48);
        let image = turbojpeg::Image {
            pixels: pixels.as_slice(),
            width: 64,
            pitch: 64 * 3,
            height: 48,
            format: turbojpeg::PixelFormat::RGB,
        };
        let jpeg = turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2).unwrap();
        std::fs::write(&path, &jpeg).unwrap();
        let photo = cerno_core::pair([path]).remove(0);

        let mut settings = Settings {
            cache_folder: Some(tmp.path().join("cache")),
            ..Settings::default()
        };
        let cache = open_cache(&settings).unwrap();
        cache.thumbnail(&photo).unwrap();
        drop(cache);
        // Under the same limit it's still there.
        assert!(open_cache(&settings).unwrap().size().unwrap() > 0);
        settings.cache_limit_mb = 0;
        assert_eq!(open_cache(&settings).unwrap().size().unwrap(), 0);
    }

    #[test]
    fn settings_that_cant_be_used_give_none_so_the_check_at_start_is_left_out() {
        assert_eq!(saved(None), None);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        std::fs::write(
            &file,
            "[about]\ncheck_for_updates = false\n[cache]\nlimit_mb = -1\n",
        )
        .unwrap();
        assert_eq!(saved(Some(&Settings::load(&file))), None);
        std::fs::write(&file, "[about]\ncheck_for_updates = false\n").unwrap();
        let loaded = Settings::load(&file);
        assert!(!saved(Some(&loaded)).unwrap().check_for_updates);
    }

    #[test]
    fn the_window_icon_decodes() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
