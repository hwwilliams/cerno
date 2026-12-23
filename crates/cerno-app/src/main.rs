//! Cerno, a fast photo culling app. `cerno [folder]` opens the folder, or else the folder open
//! when Cerno last closed (D-77).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

use cerno_app::app::{App, LAST_FOLDER};
use cerno_app::list;
use cerno_app::run::Places;
use cerno_core::log_file::{self, Homes, LogFile};
use cerno_core::{Cache, Settings, Trash, settings};
use log::LevelFilter;

fn main() -> eframe::Result {
    // Read first, since they give the log's level. The log then says how the read went.
    let file = settings::default_path();
    let loaded = file.as_deref().map(Settings::load);
    let settings = loaded
        .as_ref()
        .and_then(|loaded| loaded.as_ref().ok().cloned())
        .unwrap_or_default();
    let log_folder = start_log(settings.log_level);
    log::info!(
        "Cerno {} on {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    report_settings(file.as_deref(), loaded.as_ref());

    // The full path, with `..` and links resolved, so the tree and the title show real names.
    // A folder that doesn't exist keeps its path, and the window says it can't open it.
    let given = std::env::args_os()
        .nth(1)
        .filter(|a| !a.is_empty())
        .map(PathBuf::from)
        .map(|a| {
            std::fs::canonicalize(&a)
                .or_else(|_| std::path::absolute(&a))
                .unwrap_or(a)
        });
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Cerno")
            .with_app_id("cerno")
            // The window's icon, where the system takes it from the window (D-96).
            .with_icon(window_icon())
            .with_inner_size([1200.0, 800.0]),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Cerno",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            cerno_app::menu::show();
            let last = cc
                .storage
                .and_then(|s| s.get_string(LAST_FOLDER))
                .map(PathBuf::from);
            let cache = open_cache(&settings).map(Arc::new);
            let folder = given.or(last);
            match &folder {
                Some(folder) => log::info!("Opening {}", folder.display()),
                None => log::info!("No folder to open"),
            }
            let app = App::new(&cc.egui_ctx, folder, cache);
            let app = app.with_settings(file, settings, cc.storage);
            let mut app = app.with_places(Places {
                trash: Some(Trash::system()),
                home: list::home().map(Path::to_path_buf),
            });
            if let Some(folder) = log_folder {
                app = app.with_log_folder(folder);
            }
            Ok(Box::new(app))
        }),
    );
    if let Err(e) = &result {
        log::error!("Can't open the window: {e}");
    }
    // The window logs "Closed" as it goes, so this is for a window that never opened.
    log::logger().flush();
    result
}

/// Starts writing the log, in the system's folder for logs (D-140), and gives that folder. With no
/// home folder to hold it, warnings and errors go to the terminal instead.
fn start_log(level: LevelFilter) -> Option<PathBuf> {
    let installed = log_file::default_folder().and_then(|folder| {
        LogFile::start(folder, level, Homes::of_user())
            .install()
            .ok()
    });
    if installed.is_none() && log::set_logger(&Terminal).is_ok() {
        log::set_max_level(LevelFilter::Warn);
    }
    installed.map(|log| log.folder().to_path_buf())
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
    fn the_window_icon_decodes() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
