//! Zoom and pan of the full view's picture: fit to the window, or zoomed about a point, with
//! panning that stops at the photo's edges (D-35).
//!
//! Sizes are in points, as egui lays out. A photo's size is in its own pixels, the full size
//! the camera wrote, whatever size of picture is loaded at the moment.

use eframe::egui::{Pos2, Rect, Vec2, pos2};

/// The most a scroll or a pinch zooms in: 8 screen pixels to each photo pixel.
const MOST: f32 = 8.0;

/// How the picture sits in its space.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Zoom {
    /// None when fit to the space.
    zoomed: Option<Zoomed>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Zoomed {
    /// Screen pixels to each photo pixel: 1 at 100%.
    scale: f32,
    /// The point of the photo at the middle of the space, from (0, 0) at its top left to (1, 1)
    /// at its bottom right.
    centre: Pos2,
}

impl Zoom {
    pub fn is_fit(&self) -> bool {
        self.zoomed.is_none()
    }

    /// Screen pixels to each photo pixel, 1 at 100%. None at fit, where it's up to the photo.
    pub fn scale(&self) -> Option<f32> {
        self.zoomed.map(|z| z.scale)
    }

    /// Back to fit.
    pub fn fit(&mut self) {
        self.zoomed = None;
    }

    /// Where a photo `photo` pixels in size draws in `space`, at `ppp` screen pixels to each
    /// point.
    pub fn rect(&self, photo: Vec2, space: Rect, ppp: f32) -> Rect {
        let Some(Zoomed { scale, centre }) = self.zoomed.filter(|_| usable(ppp)) else {
            return Rect::from_center_size(space.center(), photo * fit_scale(photo, space));
        };
        let size = photo * scale / ppp;
        let centre = clamp(centre, size, space);
        Rect::from_min_size(space.center() - centre.to_vec2() * size, size)
    }

    /// Z: from fit to 100%, keeping the point of the photo under `at` there, or from any zoom
    /// back to fit.
    pub fn toggle(&mut self, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        if self.is_fit() {
            self.zoom_to(1.0, photo, space, ppp, at);
        } else {
            self.fit();
        }
    }

    /// Shift+Z: from fit or any zoom to 100%, with the photo's point `centre` in the middle of the
    /// space, or as near it as the photo's edges allow. The point is given as in `Zoomed::centre`.
    pub fn centre_on(&mut self, centre: Pos2, photo: Vec2, space: Rect, ppp: f32) {
        if fit_scale(photo, space) > 0.0 && usable(ppp) {
            self.zoomed = Some(Zoomed {
                scale: 1.0,
                centre: clamp(centre, photo / ppp, space),
            });
        }
    }

    /// Scrolling or a pinch: zooms by `factor`, keeping the point of the photo under `at` there.
    /// Zooming out past fit stops at fit, and zooming in stops at 8 screen pixels to a photo
    /// pixel. A photo zoomed smaller than fit, as 100% of a small photo is, zooms out no further.
    pub fn scroll(&mut self, factor: f32, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        if !usable(factor) || !usable(ppp) {
            return;
        }
        let fit = fit_scale(photo, space) * ppp;
        let now = self.zoomed.map_or(fit, |z| z.scale);
        let scale = (now * factor).min(MOST.max(fit));
        if factor < 1.0 && scale <= fit {
            if now > fit {
                self.fit();
            }
        } else if scale != now {
            self.zoom_to(scale, photo, space, ppp, at);
        }
    }

    /// A drag or a swipe by `delta` points moves the photo with it, up to its edges. At fit, it
    /// does nothing.
    pub fn pan(&mut self, delta: Vec2, photo: Vec2, space: Rect, ppp: f32) {
        let Some(zoomed) = self.zoomed.as_mut().filter(|_| usable(ppp)) else {
            return;
        };
        let size = photo * zoomed.scale / ppp;
        let centre = clamp(zoomed.centre, size, space) - delta / size;
        zoomed.centre = clamp(centre, size, space);
    }

    /// Zooms to `scale` screen pixels to a photo pixel, keeping the point of the photo under
    /// `at` there.
    fn zoom_to(&mut self, scale: f32, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        let before = self.rect(photo, space, ppp);
        if !before.is_positive() || !usable(scale) || !usable(ppp) {
            return;
        }
        // The point under `at`, as a part of the photo.
        let under = ((at - before.min) / before.size()).to_pos2();
        let size = photo * scale / ppp;
        let centre = under - (at - space.center()) / size;
        self.zoomed = Some(Zoomed {
            scale,
            centre: clamp(centre, size, space),
        });
    }
}

/// Points to each photo pixel that fit the whole photo in the space. 0 when either has no
/// size.
fn fit_scale(photo: Vec2, space: Rect) -> f32 {
    if !usable(photo.x) || !usable(photo.y) {
        return 0.0;
    }
    let scale = (space.width() / photo.x).min(space.height() / photo.y);
    if scale.is_finite() {
        scale.max(0.0)
    } else {
        0.0
    }
}

/// Whether `x` is a size or ratio to work with: finite and more than 0.
fn usable(x: f32) -> bool {
    x.is_finite() && x > 0.0
}

/// Keeps a photo `size` points big covering its space wherever it's bigger than it, and in the
/// middle wherever it's smaller, so the view never shows past its edges.
fn clamp(centre: Pos2, size: Vec2, space: Rect) -> Pos2 {
    let axis = |c: f32, size: f32, space: f32| {
        let half = space / 2.0 / size;
        if !half.is_finite() || half >= 0.5 {
            0.5
        } else {
            c.clamp(half, 1.0 - half)
        }
    };
    pos2(
        axis(centre.x, size.x, space.width()),
        axis(centre.y, size.y, space.height()),
    )
}

#[cfg(test)]
mod tests {
    use eframe::egui::vec2;

    use super::*;

    /// The camera's full size.
    const PHOTO: Vec2 = vec2(7728.0, 5152.0);

    fn space() -> Rect {
        Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 800.0))
    }

    fn near(a: Pos2, b: Pos2) -> bool {
        (a - b).length() < 0.01
    }

    #[test]
    fn fit_shows_the_whole_photo_in_the_middle() {
        let rect = Zoom::default().rect(PHOTO, space(), 1.0);
        assert!((rect.width() - 1000.0).abs() < 0.01);
        assert!((rect.height() - 1000.0 * 5152.0 / 7728.0).abs() < 0.01);
        assert!(near(rect.center(), space().center()));
    }

    #[test]
    fn z_zooms_to_100_percent_about_the_mouse_and_back() {
        let mut zoom = Zoom::default();
        // A point a quarter of the way across the fitted photo.
        let fitted = zoom.rect(PHOTO, space(), 1.0);
        let at = fitted.lerp_inside(vec2(0.25, 0.5));
        zoom.toggle(PHOTO, space(), 1.0, at);
        let rect = zoom.rect(PHOTO, space(), 1.0);
        assert_eq!(rect.size(), PHOTO, "a point to each photo pixel");
        // The same point of the photo is still under the mouse.
        assert!(near(rect.lerp_inside(vec2(0.25, 0.5)), at));
        zoom.toggle(PHOTO, space(), 1.0, at);
        assert!(zoom.is_fit());
    }

    #[test]
    fn shift_z_puts_a_point_in_the_middle_at_100_percent_from_any_zoom() {
        let at = |rect: Rect| rect.lerp_inside(vec2(0.3, 0.6));
        for start in [1.0, 2.0, 100.0] {
            let mut zoom = Zoom::default();
            zoom.scroll(start, PHOTO, space(), 2.0, space().left_top());
            zoom.centre_on(pos2(0.3, 0.6), PHOTO, space(), 2.0);
            let rect = zoom.rect(PHOTO, space(), 2.0);
            assert_eq!(rect.size(), PHOTO / 2.0);
            assert!(near(at(rect), space().center()), "{rect:?}");
        }
    }

    #[test]
    fn shift_z_on_a_point_at_the_edge_keeps_the_view_inside_the_photo() {
        let mut zoom = Zoom::default();
        zoom.centre_on(pos2(0.0, 1.0), PHOTO, space(), 1.0);
        let rect = zoom.rect(PHOTO, space(), 1.0);
        assert!(near(rect.left_bottom(), space().left_bottom()));
        // A photo with no size, or a space with none, stays at fit.
        let mut zoom = Zoom::default();
        zoom.centre_on(pos2(0.5, 0.5), Vec2::ZERO, space(), 1.0);
        zoom.centre_on(pos2(0.5, 0.5), PHOTO, Rect::ZERO, 1.0);
        assert!(zoom.is_fit());
    }

    #[test]
    fn at_100_percent_a_photo_pixel_is_a_screen_pixel() {
        let mut zoom = Zoom::default();
        zoom.toggle(PHOTO, space(), 2.0, space().center());
        assert_eq!(zoom.rect(PHOTO, space(), 2.0).size(), PHOTO / 2.0);
    }

    #[test]
    fn zooming_at_a_corner_keeps_the_view_inside_the_photo() {
        let mut zoom = Zoom::default();
        // The fitted photo's top left corner is in the space's left edge, below its top.
        let fitted = zoom.rect(PHOTO, space(), 1.0);
        zoom.toggle(PHOTO, space(), 1.0, fitted.left_top());
        let rect = zoom.rect(PHOTO, space(), 1.0);
        assert!(near(rect.left_top(), space().left_top()));
    }

    #[test]
    fn panning_stops_at_the_photos_edges() {
        let mut zoom = Zoom::default();
        zoom.toggle(PHOTO, space(), 1.0, space().center());
        for delta in [
            vec2(1e6, 0.0),
            vec2(-1e6, 0.0),
            vec2(0.0, 1e6),
            vec2(0.0, -1e6),
        ] {
            zoom.pan(delta, PHOTO, space(), 1.0);
            let rect = zoom.rect(PHOTO, space(), 1.0);
            assert!(rect.contains_rect(space()), "{delta:?} showed past an edge");
        }
        // A drag right shows more of the left, up to the left edge.
        zoom.pan(vec2(1e6, 0.0), PHOTO, space(), 1.0);
        assert_eq!(zoom.rect(PHOTO, space(), 1.0).left(), space().left());
        zoom.pan(vec2(-100.0, 0.0), PHOTO, space(), 1.0);
        assert_eq!(
            zoom.rect(PHOTO, space(), 1.0).left(),
            space().left() - 100.0
        );
    }

    #[test]
    fn a_photo_smaller_than_the_space_stays_in_the_middle() {
        let small = vec2(400.0, 300.0);
        let mut zoom = Zoom::default();
        // 100% is smaller than fit here.
        zoom.toggle(small, space(), 1.0, pos2(0.0, 0.0));
        assert_eq!(zoom.rect(small, space(), 1.0).size(), small);
        zoom.pan(vec2(500.0, 500.0), small, space(), 1.0);
        let rect = zoom.rect(small, space(), 1.0);
        assert!(near(rect.center(), space().center()));
    }

    #[test]
    fn scrolling_zooms_in_and_out_to_fit_and_no_further() {
        let mut zoom = Zoom::default();
        let at = space().center();
        zoom.scroll(1.5, PHOTO, space(), 1.0, at);
        assert!(!zoom.is_fit());
        let wide = zoom.rect(PHOTO, space(), 1.0).width();
        assert!((wide - 1500.0).abs() < 0.1, "1.5 times the fit");
        zoom.scroll(1.0 / 1.4, PHOTO, space(), 1.0, at);
        assert!(!zoom.is_fit());
        zoom.scroll(1.0 / 1.2, PHOTO, space(), 1.0, at);
        assert!(zoom.is_fit(), "out past fit stops at fit");
        for _ in 0..100 {
            zoom.scroll(2.0, PHOTO, space(), 1.0, at);
        }
        assert_eq!(zoom.rect(PHOTO, space(), 1.0).size(), PHOTO * MOST);
    }

    #[test]
    fn the_point_in_view_stays_as_the_space_resizes() {
        let mut zoom = Zoom::default();
        let fitted = zoom.rect(PHOTO, space(), 1.0);
        zoom.toggle(PHOTO, space(), 1.0, fitted.lerp_inside(vec2(0.3, 0.6)));
        // The part of the photo at the middle of the space.
        let middle = |rect: Rect, space: Rect| (space.center() - rect.min) / rect.size();
        let before = middle(zoom.rect(PHOTO, space(), 1.0), space());
        let bigger = Rect::from_min_size(pos2(0.0, 0.0), vec2(1200.0, 900.0));
        let after = middle(zoom.rect(PHOTO, bigger, 1.0), bigger);
        assert!(
            (before - after).length() < 1e-4,
            "{before:?} then {after:?}"
        );
    }

    #[test]
    fn growing_the_space_at_an_edge_keeps_the_view_inside_the_photo() {
        let mut zoom = Zoom::default();
        let fitted = zoom.rect(PHOTO, space(), 1.0);
        zoom.toggle(PHOTO, space(), 1.0, fitted.left_top());
        let bigger = Rect::from_min_size(pos2(0.0, 0.0), vec2(3000.0, 2000.0));
        let rect = zoom.rect(PHOTO, bigger, 1.0);
        assert!(rect.contains_rect(bigger), "{rect:?}");
        assert!(near(rect.left_top(), bigger.left_top()));
    }

    #[test]
    fn zoom_and_pan_work_in_points_on_a_high_density_screen() {
        // 2 screen pixels to a point, in a space away from the window's corner.
        let space = Rect::from_min_size(pos2(100.0, 50.0), vec2(1000.0, 800.0));
        let mut zoom = Zoom::default();
        let fitted = zoom.rect(PHOTO, space, 2.0);
        let at = fitted.lerp_inside(vec2(0.3, 0.6));
        zoom.toggle(PHOTO, space, 2.0, at);
        let rect = zoom.rect(PHOTO, space, 2.0);
        assert_eq!(rect.size(), PHOTO / 2.0);
        assert!(near(rect.lerp_inside(vec2(0.3, 0.6)), at));
        // A drag moves the photo as far as the pointer went.
        zoom.pan(vec2(-40.0, 30.0), PHOTO, space, 2.0);
        let moved = zoom.rect(PHOTO, space, 2.0);
        assert!(near(moved.min, rect.min + vec2(-40.0, 30.0)));
        // Scrolling from fit zooms by the factor, about the mouse.
        let mut zoom = Zoom::default();
        zoom.scroll(1.5, PHOTO, space, 2.0, at);
        let rect = zoom.rect(PHOTO, space, 2.0);
        assert!((rect.width() - fitted.width() * 1.5).abs() < 0.1);
        assert!(near(rect.lerp_inside(vec2(0.3, 0.6)), at));
    }

    #[test]
    fn a_photo_zoomed_smaller_than_fit_scrolls_from_there() {
        let small = vec2(400.0, 300.0);
        let mut zoom = Zoom::default();
        zoom.toggle(small, space(), 1.0, space().center());
        // Out stays put, rather than jumping up to fit.
        zoom.scroll(0.8, small, space(), 1.0, space().center());
        assert_eq!(zoom.rect(small, space(), 1.0).size(), small);
        // In grows it by the factor.
        zoom.scroll(1.2, small, space(), 1.0, space().center());
        let grown = zoom.rect(small, space(), 1.0).size();
        assert!((grown - small * 1.2).length() < 0.01, "{grown:?}");
    }

    #[test]
    fn a_scroll_or_screen_that_isnt_a_number_changes_nothing() {
        let mut zoom = Zoom::default();
        for factor in [f32::NAN, f32::INFINITY, 0.0, -2.0] {
            zoom.scroll(factor, PHOTO, space(), 1.0, space().center());
            assert!(zoom.is_fit(), "{factor}");
        }
        zoom.toggle(PHOTO, space(), 0.0, space().center());
        zoom.scroll(2.0, PHOTO, space(), f32::NAN, space().center());
        assert!(zoom.is_fit());
    }

    #[test]
    fn an_empty_space_or_photo_doesnt_break() {
        let empty = Rect::from_min_size(pos2(0.0, 0.0), Vec2::ZERO);
        let finite = |rect: Rect| rect.min.is_finite() && rect.max.is_finite();
        for photo in [Vec2::ZERO, vec2(0.0, 100.0), vec2(100.0, 0.0)] {
            assert_eq!(Zoom::default().rect(photo, space(), 1.0).size(), Vec2::ZERO);
            // Zoomed first, so the zoomed paths run too.
            let mut zoom = Zoom::default();
            zoom.toggle(PHOTO, space(), 1.0, space().center());
            zoom.pan(vec2(5.0, 5.0), photo, space(), 1.0);
            zoom.scroll(2.0, photo, space(), 1.0, pos2(0.0, 0.0));
            assert!(finite(zoom.rect(photo, space(), 1.0)), "{photo:?}");
            assert!(finite(zoom.rect(PHOTO, empty, 1.0)), "{photo:?}");
            assert!(finite(zoom.rect(PHOTO, space(), 0.0)), "{photo:?}");
        }
        let mut zoom = Zoom::default();
        zoom.toggle(PHOTO, empty, 1.0, pos2(0.0, 0.0));
        assert!(zoom.is_fit());
    }
}
