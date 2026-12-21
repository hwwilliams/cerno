//! Cerno, a fast photo culling app. `cerno [folder]` opens the folder, or else the folder open
//! when Cerno last closed (D-77).

use std::path::PathBuf;

use eframe::egui;

use cerno_app::app::{App, LAST_FOLDER};
use cerno_core::{Cache, DEFAULT_LIMIT, cache};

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
            .with_inner_size([1200.0, 800.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Cerno",
        options,
        Box::new(move |cc| {
            let last = cc
                .storage
                .and_then(|s| s.get_string(LAST_FOLDER))
                .map(PathBuf::from);
            Ok(Box::new(App::new(
                &cc.egui_ctx,
                given.or(last),
                open_cache(),
            )))
        }),
    )
}

/// The thumbnail cache in the system's cache folder (D-95). Without one, Cerno still runs and
/// makes each thumbnail when it's shown.
fn open_cache() -> Option<Cache> {
    let path = cache::default_path()?;
    Cache::open(&path, DEFAULT_LIMIT)
        .inspect_err(|e| eprintln!("cerno: can't open the cache at {}: {e}", path.display()))
        .ok()
}
