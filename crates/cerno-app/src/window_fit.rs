//! Opens the window at a size that fits on the screen, with its title bar and beside the taskbar (#349).
//! eframe limits a saved size to the whole screen, which leaves no room for either.

use eframe::egui::{Vec2, ViewportBuilder, vec2};

#[cfg(target_os = "linux")]
mod wayland;

/// The room kept for the title bar and the taskbar, in points, where the system doesn't say how much
/// they take.
const BARS: f32 = 120.0;
/// The part of [`BARS`] that the title bar takes.
const TITLE_BAR: f32 = 28.0;

/// The largest size for the inside of the window, in points, on a Wayland system. None on X11 and on a
/// Mac, where [`fit_to_screen`] does the work once the window is there.
pub fn room() -> Option<Vec2> {
    #[cfg(target_os = "linux")]
    return wayland::room();
    #[cfg(not(target_os = "linux"))]
    None
}

/// Limits the size that the window is about to open at, saved or not, to `room`.
pub fn limit(builder: ViewportBuilder, room: Vec2) -> ViewportBuilder {
    match builder.inner_size {
        Some(size) => builder.with_inner_size(size.min(room)),
        None => builder,
    }
}

/// Shrinks a window that's larger than its screen, and moves it so that both its title bar and its
/// bottom edge show. It's for X11 and the Mac, where the window hasn't shown yet at this point and
/// eframe hears of the new size.
pub fn fit_to_screen(cc: &eframe::CreationContext<'_>) {
    let window = cc
        .winit_window()
        .filter(|window| !window.is_maximized() && window.fullscreen().is_none());
    let Some(window) = window else {
        return;
    };
    let monitor = window
        .current_monitor()
        .or_else(|| window.primary_monitor())
        .or_else(|| window.available_monitors().next());
    let Some(monitor) = monitor else {
        return;
    };
    let (mut size, screen) = (window.inner_size(), monitor.size());
    let fitted = on_screen(
        vec2(size.width as f32, size.height as f32),
        vec2(screen.width as f32, screen.height as f32),
        window.scale_factor() as f32,
    );
    let Some((fitted, offset)) = fitted else {
        return;
    };
    log::info!("The window is larger than the screen, so it opens smaller");
    (size.width, size.height) = (fitted.x as u32, fitted.y as u32);
    let _ = window.request_inner_size(size);
    let mut place = monitor.position();
    place.x += offset.x as i32;
    place.y += offset.y as i32;
    window.set_outer_position(place);
}

/// The size and the place on `screen` for a window whose inside is `size`, both in pixels. None when the
/// window fits as it is. A window that did fit keeps its size, even when that leaves less than [`BARS`],
/// since the bars here may be smaller.
fn on_screen(size: Vec2, screen: Vec2, scale: f32) -> Option<(Vec2, Vec2)> {
    if size.x <= screen.x && size.y + TITLE_BAR * scale <= screen.y {
        return None;
    }
    let bars = BARS * scale;
    let fitted = size.min(vec2(screen.x, screen.y - bars));
    let left = (screen.x - fitted.x) / 2.0;
    // The same room above and below, for a taskbar at either edge.
    let top = (screen.y - fitted.y - TITLE_BAR * scale) / 2.0;
    Some((fitted, vec2(left, top)))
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

    #[test]
    fn a_window_that_fits_on_the_screen_stays_as_it_is() {
        let screen = vec2(2880.0, 1800.0);
        assert_eq!(on_screen(vec2(2400.0, 1600.0), screen, 2.0), None);
        // The full height beside a title bar, with the taskbar hidden.
        assert_eq!(on_screen(vec2(2880.0, 1744.0), screen, 2.0), None);
    }

    #[test]
    fn a_window_larger_than_the_screen_leaves_room_for_the_bars() {
        let screen = vec2(1280.0, 720.0);
        let (size, place) = on_screen(vec2(1200.0, 800.0), screen, 1.0).unwrap();
        assert_eq!((size, place), (vec2(1200.0, 600.0), vec2(40.0, 46.0)));
        let (size, place) = on_screen(vec2(5000.0, 4000.0), screen, 1.0).unwrap();
        assert_eq!((size, place), (vec2(1280.0, 600.0), vec2(0.0, 46.0)));
        // The bars are as many points high on a screen with more pixels.
        let (size, _) = on_screen(vec2(2400.0, 1600.0), vec2(2560.0, 1440.0), 2.0).unwrap();
        assert_eq!(size, vec2(2400.0, 1200.0));
    }
}
