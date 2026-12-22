//! Cerno, a fast photo culling app. `cerno [folder]` opens the folder, or else the folder open
//! when Cerno last closed (D-77).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;

use cerno_app::app::{App, LAST_FOLDER};
use cerno_app::run::Places;
use cerno_core::{Cache, Settings, Trash, settings};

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
            let settings = load_settings(file.as_deref());
            let cache = open_cache(&settings).map(Arc::new);
            let app = App::new(&cc.egui_ctx, given.or(last), cache);
            let app = app.with_settings(file, settings, cc.storage);
            Ok(Box::new(app.with_places(Places {
                trash: Some(Trash::system()),
                home: home(),
            })))
        }),
    )
}

/// The user's home folder. Only a full path counts.
fn home() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    home.filter(|home| home.is_absolute())
}

/// The settings from the last time (D-114), or the defaults when the file can't be used. The file
/// stays as it is until the next save, which keeps a copy of it.
fn load_settings(path: Option<&Path>) -> Settings {
    let Some(path) = path else {
        return Settings::default();
    };
    Settings::load(path).unwrap_or_else(|e| {
        eprintln!("cerno: can't use the settings in {}: {e}", path.display());
        Settings::default()
    })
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
    fn the_window_icon_decodes() {
        let icon = super::window_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
    }
}
