//! Zoom and pan of the full view's picture: fit to the window, or zoomed about a point, with
//! panning that stops at the photo's edges (D-35).
//!
//! Side by side zooms two photos together. Both sit in the middle of one frame, which is as wide as
//! the wider photo and as high as the higher one, and `Zoom` zooms and pans the frame as it would one
//! photo. So a photo pixel is as big on both sides, and a drag moves both by as much. Where a photo
//! ends before the frame does, it stops at its own edge while the other goes on. It moves again once
//! the other is back, so the two never get out of step.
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
    /// Whether it went straight to 100%, by Z or Shift+Z. In side by side, a photo that fit enlarges past
    /// 100% then shows at 100% beside a big one, and otherwise it stays at fit until the zoom reaches that.
    from_100: bool,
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
        let Some(Zoomed { scale, centre, .. }) = self.zoomed.filter(|_| usable(ppp)) else {
            return Rect::from_center_size(space.center(), photo * fit_scale(photo, space));
        };
        let size = photo * scale / ppp;
        let centre = clamp(centre, size, space);
        Rect::from_min_size(space.center() - centre.to_vec2() * size, size)
    }

    /// Where a photo `photo` pixels in size draws in `space` when it sits in the middle of `frame`, whose
    /// size is in the same pixels.
    pub fn rect_in(&self, frame: Vec2, photo: Vec2, space: Rect, ppp: f32) -> Rect {
        let own = self.alone(frame, photo, space, ppp);
        own.rect(photo, space, ppp)
    }

    /// The zoom that shows a photo by itself as it shows in the middle of `frame`.
    pub fn alone(&self, frame: Vec2, photo: Vec2, space: Rect, ppp: f32) -> Zoom {
        let zoomed = self.zoomed.and_then(|zoomed| {
            let scale = self.scale_in(photo, space, ppp)?;
            Some(Zoomed { scale, ..zoomed })
        });
        let mut own = Zoom { zoomed };
        own.reframe(frame, photo);
        own
    }

    /// `scale` for a photo that sits in a frame. None when it's at fit, where it stays until the zoom
    /// reaches the scale it has there. So zooming in never makes a photo smaller.
    pub fn scale_in(&self, photo: Vec2, space: Rect, ppp: f32) -> Option<f32> {
        let Zoomed {
            scale, from_100, ..
        } = self.zoomed?;
        let fit = fit_scale(photo, space) * ppp;
        if from_100 && fit > 1.0 {
            Some(scale.max(1.0))
        } else {
            (scale >= fit).then_some(scale)
        }
    }

    /// Goes on in a photo or a frame `to` pixels in size, after one of `from`. What's in the middle of
    /// the space is then as many pixels from the middle of the new one as it was from that of the old.
    pub fn reframe(&mut self, from: Vec2, to: Vec2) {
        if let Some(zoomed) = &mut self.zoomed
            && usable(to.x)
            && usable(to.y)
        {
            let middle = Vec2::splat(0.5);
            zoomed.centre = ((zoomed.centre.to_vec2() - middle) * from / to + middle).to_pos2();
        }
    }

    /// Z: from fit to 100%, keeping the point of the photo under `at` there, or from any zoom
    /// back to fit.
    pub fn toggle(&mut self, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        let under = self.under(photo, space, ppp, at);
        self.toggle_about(under, photo, space, ppp, at);
    }

    /// `toggle` for a `photo` in the middle of `frame`, keeping the point of that photo under `at` there.
    pub fn toggle_in(&mut self, frame: Vec2, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        let under = self.under_in(frame, photo, space, ppp, at);
        self.toggle_about(under, frame, space, ppp, at);
    }

    fn toggle_about(&mut self, under: Option<Vec2>, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        if self.is_fit() {
            self.zoom_to(1.0, under, photo, space, ppp, at);
            if let Some(zoomed) = &mut self.zoomed {
                zoomed.from_100 = true;
            }
        } else {
            self.fit();
        }
    }

    /// Shift+Z: from fit or any zoom to 100%, with the photo's point `centre` in the middle of the
    /// space, or as near it as the photo's edges allow. The point is given from (0, 0) at the
    /// photo's top left to (1, 1) at its bottom right.
    pub fn centre_on(&mut self, centre: Pos2) {
        self.zoomed = Some(Zoomed {
            scale: 1.0,
            centre,
            from_100: true,
        });
    }

    /// Scrolling or a pinch: zooms by `factor`, keeping the point of the photo under `at` there.
    /// Zooming out past fit stops at fit, and zooming in stops at 8 screen pixels to a photo
    /// pixel. A photo zoomed smaller than fit, as 100% of a small photo is, zooms out no further.
    pub fn scroll(&mut self, factor: f32, photo: Vec2, space: Rect, ppp: f32, at: Pos2) {
        let under = self.under(photo, space, ppp, at);
        self.scroll_about(under, factor, photo, space, ppp, at);
    }

    /// `scroll` for a `photo` in the middle of `frame`, keeping the point of that photo under `at` there.
    pub fn scroll_in(
        &mut self,
        factor: f32,
        frame: Vec2,
        photo: Vec2,
        space: Rect,
        ppp: f32,
        at: Pos2,
    ) {
        let under = self.under_in(frame, photo, space, ppp, at);
        self.scroll_about(under, factor, frame, space, ppp, at);
    }

    fn scroll_about(
        &mut self,
        under: Option<Vec2>,
        factor: f32,
        photo: Vec2,
        space: Rect,
        ppp: f32,
        at: Pos2,
    ) {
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
            self.zoom_to(scale, under, photo, space, ppp, at);
        }
    }

    /// The point of the photo under `at`, in photo pixels from its middle. None when it has no size.
    fn under(&self, photo: Vec2, space: Rect, ppp: f32, at: Pos2) -> Option<Vec2> {
        let rect = self.rect(photo, space, ppp);
        rect.is_positive()
            .then(|| (at - rect.center()) * photo / rect.size())
    }

    /// The point of a `photo` in the middle of `frame` that's under `at`, in pixels from the middle of both.
    /// It goes by where that photo draws, which its fit and its edges can keep from where the frame is.
    fn under_in(&self, frame: Vec2, photo: Vec2, space: Rect, ppp: f32, at: Pos2) -> Option<Vec2> {
        let own = self.alone(frame, photo, space, ppp);
        own.under(photo, space, ppp, at)
    }

    /// A drag or a swipe by `delta` points moves the photo with it, up to its edges. At fit, it
    /// does nothing. Without a move, the zoom keeps its place past the edges of a smaller photo, for the
    /// next photo that's as big as the last.
    pub fn pan(&mut self, delta: Vec2, photo: Vec2, space: Rect, ppp: f32) {
        if delta == Vec2::ZERO {
            return;
        }
        let Some(zoomed) = self.zoomed.as_mut().filter(|_| usable(ppp)) else {
            return;
        };
        let size = photo * zoomed.scale / ppp;
        let centre = clamp(zoomed.centre, size, space) - delta / size;
        zoomed.centre = clamp(centre, size, space);
    }

    /// Zooms to `scale` screen pixels to a photo pixel, with the photo's point `under` at `at`. It's in
    /// photo pixels from the middle.
    fn zoom_to(
        &mut self,
        scale: f32,
        under: Option<Vec2>,
        photo: Vec2,
        space: Rect,
        ppp: f32,
        at: Pos2,
    ) {
        let Some(under) = under.filter(|_| usable(scale) && usable(ppp)) else {
            return;
        };
        let size = photo * scale / ppp;
        let centre = pos2(0.5, 0.5) + under / photo - (at - space.center()) / size;
        self.zoomed = Some(Zoomed {
            scale,
            centre: clamp(centre, size, space),
            from_100: self.zoomed.is_some_and(|zoomed| zoomed.from_100),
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
            zoom.centre_on(pos2(0.3, 0.6));
            let rect = zoom.rect(PHOTO, space(), 2.0);
            assert_eq!(rect.size(), PHOTO / 2.0);
            assert!(near(at(rect), space().center()), "{rect:?}");
        }
    }

    #[test]
    fn shift_z_on_a_point_at_the_edge_keeps_the_view_inside_the_photo() {
        let mut zoom = Zoom::default();
        zoom.centre_on(pos2(0.0, 1.0));
        let rect = zoom.rect(PHOTO, space(), 1.0);
        assert!(near(rect.left_bottom(), space().left_bottom()));
        // A drag moves it at once, from where it shows.
        zoom.pan(vec2(-10.0, 0.0), PHOTO, space(), 1.0);
        let left = zoom.rect(PHOTO, space(), 1.0).left();
        assert!((left - space().left() + 10.0).abs() < 0.01, "{left}");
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

    /// The camera's full size, held upright.
    const UPRIGHT: Vec2 = vec2(5152.0, 7728.0);

    /// The frame that both sit in.
    const FRAME: Vec2 = vec2(7728.0, 7728.0);

    /// Where each photo draws in side by side.
    fn both(zoom: Zoom, space: Rect, ppp: f32) -> [Rect; 2] {
        [PHOTO, UPRIGHT].map(|photo| zoom.rect_in(FRAME, photo, space, ppp))
    }

    #[test]
    fn a_smaller_photo_between_two_bigger_ones_leaves_the_place_as_it_was() {
        let mut zoom = Zoom::default();
        zoom.toggle(UPRIGHT, space(), 1.0, space().center());
        zoom.pan(vec2(0.0, -10_000.0), UPRIGHT, space(), 1.0);
        let before = zoom.rect(UPRIGHT, space(), 1.0);
        // A frame without a drag, on a photo that ends higher up.
        zoom.pan(Vec2::ZERO, PHOTO, space(), 1.0);
        assert_eq!(zoom.rect(UPRIGHT, space(), 1.0), before);
    }

    #[test]
    fn a_landscape_and_a_portrait_photo_zoom_and_pan_by_the_same_amount() {
        let space = Rect::from_min_size(pos2(100.0, 50.0), vec2(600.0, 500.0));
        let ppp = 2.0;
        let mut zoom = Zoom::default();
        let fits = [PHOTO, UPRIGHT].map(|photo| Zoom::default().rect(photo, space, ppp));
        assert_eq!(both(zoom, space, ppp), fits, "each fits its own space");
        zoom.toggle(FRAME, space, ppp, space.center());
        let sizes = both(zoom, space, ppp).map(|rect| rect.size());
        assert_eq!(sizes, [PHOTO / ppp, UPRIGHT / ppp], "both at 100%");
        for delta in [vec2(-120.0, 80.0), vec2(300.0, -200.0), vec2(5.0, 0.0)] {
            let before = both(zoom, space, ppp);
            zoom.pan(delta, FRAME, space, ppp);
            for (now, was) in both(zoom, space, ppp).into_iter().zip(before) {
                assert!((now.min - was.min - delta).length() < 0.05, "{delta:?}");
            }
        }
        let before = both(zoom, space, ppp);
        zoom.scroll(1.5, FRAME, space, ppp, space.lerp_inside(vec2(0.2, 0.7)));
        for (now, was) in both(zoom, space, ppp).into_iter().zip(before) {
            assert!((now.width() / was.width() - 1.5).abs() < 1e-3);
            assert!((now.height() / was.height() - 1.5).abs() < 1e-3);
        }
    }

    #[test]
    fn a_photo_stops_at_its_edge_while_the_other_goes_on_and_comes_back_in_step() {
        let mut zoom = Zoom::default();
        zoom.toggle(FRAME, space(), 1.0, space().center());
        let start = both(zoom, space(), 1.0);
        // The portrait photo has 2076 points to go to the right, and the landscape one 3364.
        zoom.pan(vec2(-3000.0, 0.0), FRAME, space(), 1.0);
        let [landscape, portrait] = both(zoom, space(), 1.0);
        assert!((landscape.left() - start[0].left() + 3000.0).abs() < 0.01);
        assert!((portrait.right() - space().right()).abs() < 0.01);
        zoom.pan(vec2(3000.0, 0.0), FRAME, space(), 1.0);
        for (now, was) in both(zoom, space(), 1.0).into_iter().zip(start) {
            assert!((now.min - was.min).length() < 0.05, "{now:?} for {was:?}");
        }
        // Past both edges, the way back starts at once.
        zoom.pan(vec2(-1e6, 1e6), FRAME, space(), 1.0);
        let [landscape, portrait] = both(zoom, space(), 1.0);
        assert!((landscape.right() - space().right()).abs() < 0.01);
        assert!((portrait.top() - space().top()).abs() < 0.01);
        for rect in [landscape, portrait] {
            assert!(rect.contains_rect(space()), "{rect:?} showed past an edge");
        }
        zoom.pan(vec2(10.0, -10.0), FRAME, space(), 1.0);
        let [now, _] = both(zoom, space(), 1.0);
        assert!((now.right() - landscape.right() - 10.0).abs() < 0.01);
    }

    #[test]
    fn a_photo_bigger_at_fit_waits_there_until_the_zoom_reaches_it() {
        // Fit shows the landscape photo at 12.9%, and the portrait one at 10.4%.
        let mut zoom = Zoom::default();
        let fits = both(zoom, space(), 1.0);
        let mut before = fits;
        for _ in 0..40 {
            zoom.scroll(1.1, FRAME, space(), 1.0, space().center());
            let now = both(zoom, space(), 1.0);
            for (now, was) in now.into_iter().zip(before) {
                assert!(now.width() >= was.width() - 0.01, "zooming in shrank it");
            }
            before = now;
        }
        let mut zoom = Zoom::default();
        zoom.scroll(1.1, FRAME, space(), 1.0, space().center());
        let [landscape, portrait] = both(zoom, space(), 1.0);
        assert_eq!(landscape, fits[0]);
        assert!((portrait.width() / fits[1].width() - 1.1).abs() < 1e-3);
        assert_eq!(zoom.scale_in(PHOTO, space(), 1.0), None);
        assert!(zoom.scale_in(UPRIGHT, space(), 1.0).is_some());
        // Back out, both fit again.
        zoom.scroll(0.9, FRAME, space(), 1.0, space().center());
        assert!(zoom.is_fit());
    }

    #[test]
    fn a_small_photo_beside_a_big_one_never_shrinks_while_zooming_in() {
        // Fit shows it at 250%.
        let small = vec2(400.0, 300.0);
        let width = |zoom: Zoom| zoom.rect_in(PHOTO, small, space(), 1.0).width();
        let mut zoom = Zoom::default();
        for _ in 0..50 {
            let before = width(zoom);
            zoom.scroll_in(1.1, PHOTO, small, space(), 1.0, space().center());
            assert!(
                width(zoom) >= before - 0.01,
                "{} after {before}",
                width(zoom)
            );
        }
        assert!((width(zoom) - 3200.0).abs() < 0.1, "both at 800%");
        // Z shows both at 100%, as it does by itself. From there, it zooms like the other.
        for start in [small, PHOTO] {
            let mut zoom = Zoom::default();
            zoom.toggle_in(PHOTO, start, space(), 1.0, space().center());
            assert_eq!(width(zoom), 400.0);
            zoom.scroll_in(1.5, PHOTO, start, space(), 1.0, space().center());
            assert!((width(zoom) - 600.0).abs() < 0.01);
            zoom.scroll_in(0.5, PHOTO, start, space(), 1.0, space().center());
            assert_eq!(width(zoom), 400.0, "it zooms out no further");
        }
    }

    #[test]
    fn a_photo_bigger_at_fit_zooms_about_the_point_under_the_mouse() {
        let at = pos2(400.0, 420.0);
        let part = |zoom: Zoom, photo: Vec2| {
            let rect = zoom.rect_in(FRAME, photo, space(), 1.0);
            (at - rect.min) / rect.size()
        };
        let near = |a: Vec2, b: Vec2| (a - b).length() < 1e-4;
        for photo in [PHOTO, UPRIGHT] {
            let under = part(Zoom::default(), photo);
            let mut zoom = Zoom::default();
            zoom.toggle_in(FRAME, photo, space(), 1.0, at);
            assert!(near(part(zoom, photo), under), "Z on {photo:?}");
            let mut zoom = Zoom::default();
            for _ in 0..30 {
                zoom.scroll_in(1.1, FRAME, photo, space(), 1.0, at);
            }
            // Along its other side it stays in the middle until it fills the space, as by itself.
            let along = match photo == PHOTO {
                true => vec2(1.0, 0.0),
                false => vec2(0.0, 1.0),
            };
            let (now, was) = (part(zoom, photo) * along, under * along);
            assert!(near(now, was), "scrolled on {photo:?}");
        }
    }

    #[test]
    fn a_new_frame_leaves_the_photo_in_it_where_it_was() {
        let mut zoom = Zoom::default();
        zoom.toggle(PHOTO, space(), 1.0, space().lerp_inside(vec2(0.3, 0.6)));
        let alone = zoom.rect(PHOTO, space(), 1.0);
        zoom.reframe(PHOTO, FRAME);
        let framed = zoom.rect_in(FRAME, PHOTO, space(), 1.0);
        assert!((framed.min - alone.min).length() < 0.05, "{framed:?}");
        zoom = zoom.alone(FRAME, PHOTO, space(), 1.0);
        let back = zoom.rect(PHOTO, space(), 1.0);
        assert!((back.min - alone.min).length() < 0.05, "{back:?}");
        // At fit there's nothing to keep, and a size of nothing changes nothing.
        let mut fitted = Zoom::default();
        fitted.reframe(PHOTO, FRAME);
        assert!(fitted.is_fit());
        zoom.reframe(PHOTO, Vec2::ZERO);
        assert_eq!(zoom.rect(PHOTO, space(), 1.0), back);
        // A photo that's still at fit in the frame is at fit by itself.
        let mut zoom = Zoom::default();
        zoom.scroll(1.1, FRAME, space(), 1.0, space().center());
        assert!(zoom.alone(FRAME, PHOTO, space(), 1.0).is_fit());
        assert!(!zoom.alone(FRAME, UPRIGHT, space(), 1.0).is_fit());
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
