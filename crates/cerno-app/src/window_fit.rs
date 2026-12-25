//! Opens the window at a size that fits on the screen, with its title bar and beside the taskbar (#349).
//! eframe limits a saved size to the whole screen, which leaves no room for either.

use eframe::egui::{Rect, Vec2, ViewportBuilder, pos2, vec2};

use crate::app::MIN_SIZE;

#[cfg(target_os = "linux")]
mod wayland;

/// The name the system knows Cerno by, which eframe also names its folder after.
pub const APP_ID: &str = "cerno";
/// The room kept for the title bar and the taskbar, in points, where the system doesn't say how much
/// they take.
const BARS: f32 = 120.0;
/// The part of [`BARS`] that the title bar takes.
const TITLE_BAR: f32 = 28.0;

/// The largest size for the inside of the window on a Wayland system, in egui's points. None on X11,
/// where [`fit_to_screen`] needs the window first, and on a Mac.
pub fn room() -> Option<Vec2> {
    #[cfg(target_os = "linux")]
    return wayland::room().map(|room| room / saved_zoom());
    #[cfg(not(target_os = "linux"))]
    None
}

/// How much Ctrl and + had made everything bigger when Cerno closed. The saved size of the window is in
/// points that are this much larger than the system's. egui reads it back, but shows it to no one until
/// the window is there, so this reads it from the same file.
#[cfg(target_os = "linux")]
fn saved_zoom() -> f32 {
    eframe::storage_dir(APP_ID)
        .and_then(|folder| std::fs::read_to_string(folder.join("app.ron")).ok())
        .and_then(|saved| zoom_in(&saved))
        .unwrap_or(1.0)
}

/// The zoom in what eframe saved.
#[cfg(target_os = "linux")]
fn zoom_in(saved: &str) -> Option<f32> {
    let (_, rest) = saved.split_once("zoom_factor:")?;
    let (zoom, _) = rest.split_once(',')?;
    zoom.trim().parse().ok().filter(|zoom| *zoom > 0.0)
}

/// Limits the size that the window is about to open at, saved or not, to `room`.
pub fn limit(builder: ViewportBuilder, room: Vec2) -> ViewportBuilder {
    match builder.inner_size {
        Some(size) => builder.with_inner_size(size.min(room)),
        None => builder,
    }
}

/// Shrinks a window that's larger than its screen, and moves it so that both its title bar and its
/// bottom edge show. It's for X11, where the window hasn't shown yet at this point and eframe hears of
/// the new size. macOS fits a window beside the Dock and the menu bar by itself.
pub fn fit_to_screen(cc: &eframe::CreationContext<'_>) {
    let window = cc
        .winit_window()
        .filter(|window| !window.is_maximized() && window.fullscreen().is_none());
    let Some(window) = window else {
        return;
    };
    let mut size = window.inner_size();
    let inside = vec2(size.width as f32, size.height as f32);
    let place = window.outer_position().unwrap_or_default();
    let placed = Rect::from_min_size(pos2(place.x as f32, place.y as f32), inside);
    let screens = window.available_monitors().map(|monitor| {
        let (at, size) = (monitor.position(), monitor.size());
        let size = vec2(size.width as f32, size.height as f32);
        Rect::from_min_size(pos2(at.x as f32, at.y as f32), size)
    });
    let Some(screen) = screen_of(placed, screens) else {
        return;
    };
    let Some(fitted) = on_screen(inside, screen, window.scale_factor() as f32) else {
        return;
    };
    log::info!("The window is larger than the screen, so it opens smaller");
    (size.width, size.height) = (fitted.width() as u32, fitted.height() as u32);
    let _ = window.request_inner_size(size);
    let mut place = place;
    (place.x, place.y) = (fitted.min.x as i32, fitted.min.y as i32);
    window.set_outer_position(place);
}

/// The screen that holds the most of a window at `placed`, or the first one when none does. winit's own
/// answer is the screen under the mouse until the window shows.
fn screen_of(placed: Rect, screens: impl Iterator<Item = Rect>) -> Option<Rect> {
    let shared = |screen: &Rect| {
        // Apart, both sides are negative, and their product isn't.
        let size = placed.intersect(*screen).size().max(Vec2::ZERO);
        size.x * size.y
    };
    screens.reduce(|best, screen| {
        if shared(&screen) > shared(&best) {
            screen
        } else {
            best
        }
    })
}

/// The place on `screen` for a window whose inside is `size`, both in pixels. The size it gives is the
/// inside's, and the place is the title bar's. None when the window fits as it is. A window that did
/// fit keeps its size, even when that leaves less than [`BARS`], since the bars here may be smaller.
fn on_screen(size: Vec2, screen: Rect, scale: f32) -> Option<Rect> {
    let title_bar = TITLE_BAR * scale;
    if size.x <= screen.width() && size.y + title_bar <= screen.height() {
        return None;
    }
    let room = vec2(screen.width(), screen.height() - BARS * scale);
    let fitted = size.min(room.max(Vec2::from(MIN_SIZE) * scale));
    // The same room above and below, for a taskbar at either edge.
    let left_over = screen.size() - fitted - vec2(0.0, title_bar);
    let place = screen.min + (left_over / 2.0).max(Vec2::ZERO);
    Some(Rect::from_min_size(place, fitted))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_size_larger_than_the_room_is_cut_to_it() {
        let open = |size| {
            let builder = ViewportBuilder::default().with_inner_size(size);
            limit(builder, vec2(1280.0, 648.0)).inner_size
        };
        assert_eq!(open([1200.0, 800.0]), Some(vec2(1200.0, 648.0)));
        assert_eq!(open([5000.0, 4000.0]), Some(vec2(1280.0, 648.0)));
        assert_eq!(open([900.0, 600.0]), Some(vec2(900.0, 600.0)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_zoom_is_read_from_what_eframe_saves() {
        let ctx = eframe::egui::Context::default();
        ctx.options_mut(|options| options.zoom_factor = 1.25);
        let mut saved = Saved::default();
        ctx.memory(|memory| eframe::set_value(&mut saved, "egui", memory));
        assert_eq!(zoom_in(&saved.0), Some(1.25));
        assert_eq!(zoom_in("{}"), None);
        assert_eq!(zoom_in("zoom_factor:0.0,"), None);
    }

    /// Keeps the last text saved.
    #[cfg(target_os = "linux")]
    #[derive(Default)]
    struct Saved(String);

    #[cfg(target_os = "linux")]
    impl eframe::Storage for Saved {
        fn get_string(&self, _: &str) -> Option<String> {
            None
        }
        fn set_string(&mut self, _: &str, value: String) {
            self.0 = value;
        }
        fn remove_string(&mut self, _: &str) {}
        fn flush(&mut self) {}
    }

    fn screen(x: f32, y: f32, width: f32, height: f32) -> Rect {
        Rect::from_min_size(pos2(x, y), vec2(width, height))
    }

    #[test]
    fn a_window_that_fits_on_the_screen_stays_as_it_is() {
        let screen = screen(0.0, 0.0, 2880.0, 1800.0);
        assert_eq!(on_screen(vec2(2400.0, 1600.0), screen, 2.0), None);
        // The full height beside a title bar, with the taskbar hidden.
        assert_eq!(on_screen(vec2(2880.0, 1744.0), screen, 2.0), None);
    }

    #[test]
    fn a_window_larger_than_the_screen_leaves_room_for_the_bars() {
        let small = screen(0.0, 0.0, 1280.0, 720.0);
        let open = |size, on| on_screen(size, on, 1.0).unwrap();
        let expected = screen(40.0, 46.0, 1200.0, 600.0);
        assert_eq!(open(vec2(1200.0, 800.0), small), expected);
        let expected = screen(0.0, 46.0, 1280.0, 600.0);
        assert_eq!(open(vec2(5000.0, 4000.0), small), expected);
        // On a second screen, it opens on that one.
        let second = small.translate(vec2(2560.0, 100.0));
        let expected = screen(2600.0, 146.0, 1200.0, 600.0);
        assert_eq!(open(vec2(1200.0, 800.0), second), expected);
        // The bars are as many points high on a screen with more pixels.
        let sharp = screen(0.0, 0.0, 2560.0, 1440.0);
        let fitted = on_screen(vec2(2400.0, 1600.0), sharp, 2.0).unwrap();
        assert_eq!(fitted.size(), vec2(2400.0, 1200.0));
    }

    #[test]
    fn a_tiny_screen_shows_the_top_of_the_smallest_window() {
        let fitted = on_screen(vec2(1200.0, 800.0), screen(0.0, 0.0, 800.0, 500.0), 1.0);
        assert_eq!(fitted, Some(screen(0.0, 0.0, 800.0, 480.0)));
    }

    #[test]
    fn the_screen_is_the_one_that_holds_most_of_the_window() {
        let left = screen(0.0, 0.0, 1920.0, 1080.0);
        let right = screen(1920.0, 0.0, 2560.0, 1440.0);
        let of = |window| screen_of(window, [left, right].into_iter());
        assert_eq!(of(screen(1800.0, 0.0, 2400.0, 1300.0)), Some(right));
        assert_eq!(of(screen(100.0, 100.0, 2400.0, 1300.0)), Some(left));
        assert_eq!(of(screen(9000.0, 9000.0, 100.0, 100.0)), Some(left));
        assert_eq!(screen_of(left, std::iter::empty()), None);
    }
}
