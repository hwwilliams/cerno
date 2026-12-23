//! Cerno, a fast photo culling app. `cerno [folder]` opens the folder, or else the folder open
//! when Cerno last closed (D-77).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

use cerno_app::app::{App, LAST_FOLDER};
use cerno_app::installing::{self, Offer, Restart};
use cerno_app::list;
use cerno_app::run::Places;
use cerno_app::update;
use cerno_core::{Cache, Settings, Trash, settings};
use cerno_update::Place;

fn main() -> eframe::Result {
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
    let place = Place::of_this_copy();
    let offer = Offer::at(&place, installing::PUBLIC_KEY);
    let restart = Restart::default();
    let asked = restart.clone();
    eframe::run_native(
        "Cerno",
        options,
        Box::new(move |cc| {
            #[cfg(target_os = "macos")]
            cerno_app::menu::show();
            let last = cc
                .storage
                .and_then(|s| s.get_string(LAST_FOLDER))
                .map(PathBuf::from);
            let file = settings::default_path();
            let loaded = load_settings(file.as_deref());
            // Without the user's own settings, the switch for the check at start is unknown.
            let check_at_start = loaded.is_some();
            let settings = loaded.unwrap_or_default();
            let cache = open_cache(&settings).map(Arc::new);
            let app = App::new(&cc.egui_ctx, given.or(last), cache);
            let app = app.with_settings(file, settings, cc.storage);
            let mut app = app
                .with_checker(update::github())
                .with_install(offer, asked);
            if !check_at_start {
                app = app.without_check_at_start();
            }
            Ok(Box::new(app.with_places(Places {
                trash: Some(Trash::system()),
                home: list::home().map(Path::to_path_buf),
            })))
        }),
    )?;
    // Once the window has closed and its files are saved, the new version opens on the same folder
    // (D-135).
    if let Some(folder) = restart.take()
        && let Err(e) = place.relaunch(folder.as_deref())
    {
        eprintln!("cerno: can't start the new version: {e}");
    }
    Ok(())
}

/// The settings from the last time (D-114), or None when there's no file to keep them in or it
/// can't be used. Cerno then runs with the defaults. The file stays as it is until the next save,
/// which keeps a copy of it.
fn load_settings(path: Option<&Path>) -> Option<Settings> {
    let path = path?;
    Settings::load(path)
        .inspect_err(|e| eprintln!("cerno: can't use the settings in {}: {e}", path.display()))
        .ok()
}

/// The thumbnail cache, in the folder and with the limit that `settings` give (D-115). When the
/// folder can't be used, Cerno still runs and makes each thumbnail when it's shown.
fn open_cache(settings: &Settings) -> Option<Cache> {
    let folder = settings.cache_folder_or_default()?;
    let limit = settings.cache_limit();
    let cache = Cache::new(&folder, limit);
    // Opens it, and drops what's over a limit made smaller by hand since the last time.
    if let Err(e) = cache.set_limit(limit) {
        eprintln!("cerno: can't open the cache in {}: {e}", folder.display());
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
    fn settings_that_cant_be_used_give_none_so_the_check_at_start_is_left_out() {
        assert_eq!(load_settings(None), None);
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        std::fs::write(
            &file,
            "[about]\ncheck_for_updates = false\n[cache]\nlimit_mb = -1\n",
        )
        .unwrap();
        assert_eq!(load_settings(Some(&file)), None);
        std::fs::write(&file, "[about]\ncheck_for_updates = false\n").unwrap();
        assert!(!load_settings(Some(&file)).unwrap().check_for_updates);
    }

    #[test]
    fn the_window_icon_decodes() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
