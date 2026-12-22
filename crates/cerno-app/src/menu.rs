//! The menu bar on macOS (D-123). The toolkit's own has no Window menu, and macOS finds Cmd+M
//! and Cmd+W through the menu bar.

use muda::{Menu, PredefinedMenuItem as Item, Result, Submenu};

/// Puts Cerno's menus in place of the toolkit's. Called once the app is running, on the main
/// thread.
pub fn show() {
    match build() {
        // The menu bar lasts as long as the app does.
        Ok(menu) => std::mem::forget(menu),
        Err(e) => eprintln!("cerno: can't make the menu bar: {e}"),
    }
}

fn build() -> Result<Menu> {
    let app = Submenu::with_items(
        "Cerno",
        true,
        &[
            &Item::about(Some("About Cerno"), None),
            &Item::separator(),
            &Item::services(None),
            &Item::separator(),
            &Item::hide(Some("Hide Cerno")),
            &Item::hide_others(None),
            &Item::show_all(None),
            &Item::separator(),
            &Item::quit(Some("Quit Cerno")),
        ],
    )?;
    // Closing the window quits Cerno, since it's the only one.
    let window = Submenu::with_items(
        "Window",
        true,
        &[
            &Item::minimize(Some("Minimise")),
            &Item::close_window(Some("Close")),
            &Item::separator(),
            // The same words in and out of full screen, since muda's items keep their text.
            &Item::fullscreen(Some("Toggle Full Screen")),
        ],
    )?;
    let menu = Menu::with_items(&[&app, &window])?;
    menu.init_for_nsapp();
    window.set_as_windows_menu_for_nsapp();
    Ok(menu)
}
