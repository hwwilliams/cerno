//! How a photo's saved crop shows: a dashed outline over its picture, and a badge under its thumbnail
//! (D-111).

use cerno_core::Crop;
use eframe::egui;

use crate::look;

/// The length of a dash and of the gap after it.
const DASH: f32 = 6.0;
const GAP: f32 = 4.0;

/// The width of the outline, and of the dark line under it.
pub const WIDTH: f32 = 1.5;
pub const SHADE_WIDTH: f32 = 3.5;

/// Draws the outline of `crop`, as the photo shows, over its `picture`, where that's in `space`. It's
/// only painted, so the mouse still acts on the picture under it.
pub fn show(ui: &mut egui::Ui, space: egui::Rect, picture: egui::Rect, crop: Crop) {
    let [left, top, right, bottom] = crop.edges().map(|edge| edge as f32);
    let corner = |x, y| picture.lerp_inside(egui::vec2(x, y));
    let kept = egui::Rect::from_min_max(corner(left, top), corner(right, bottom));
    let shown = kept.intersect(space);
    if !shown.is_positive() {
        return;
    }
    let painter = ui.painter().with_clip_rect(space);
    // Inside the crop, so an edge that is also the picture's shows. A crop too thin for that gets one line.
    let line = kept.shrink2((kept.size() / 2.0).min(egui::Vec2::splat(SHADE_WIDTH / 2.0)));
    // The light dashes are on a dark line, so they show on a white photo too.
    let shade = egui::Stroke::new(SHADE_WIDTH, look::SHADE);
    painter.rect_stroke(line, 0.0, shade, egui::StrokeKind::Middle);
    let stroke = egui::Stroke::new(WIDTH, look::FOCUS);
    for y in [line.top(), line.bottom()] {
        for x in dashes(line.x_range(), space.x_range()) {
            painter.hline(x, y, stroke);
        }
    }
    for x in [line.left(), line.right()] {
        for y in dashes(line.y_range(), space.y_range()) {
            painter.vline(x, y, stroke);
        }
    }
    let id = ui.make_persistent_id("saved crop");
    let response = ui.interact(shown, id, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Saved crop"));
}

/// The dashes of a `line`, of which only the part in `shown` is needed. A photo zoomed in can be many
/// thousands of points wide. The dashes stay in their places on the photo as it's panned.
fn dashes(line: egui::Rangef, shown: egui::Rangef) -> impl Iterator<Item = egui::Rangef> {
    let step = DASH + GAP;
    let first = ((shown.min - line.min) / step).floor().max(0.0);
    let start = line.min + first * step;
    let end = line.max.min(shown.max);
    let count = ((end - start) / step).ceil().max(0.0) as usize;
    (0..count).map(move |i| {
        let from = start + i as f32 * step;
        egui::Rangef::new(from, (from + DASH).min(line.max))
    })
}

/// The width of the badge that `badge` draws in a line `height` high.
pub fn badge_width(height: f32) -> f32 {
    (height * 0.75).round()
}

/// Draws the badge of a cropped photo at `left` in the `line`: two corners that cross, as crop buttons
/// have. The fonts have no such sign.
pub fn badge(painter: &egui::Painter, line: egui::Rect, left: f32, colour: egui::Color32) {
    let side = badge_width(line.height());
    let square = egui::Rect::from_min_size(
        egui::pos2(left, (line.center().y - side / 2.0).round()),
        egui::Vec2::splat(side),
    );
    let at = |x: f32, y: f32| square.lerp_inside(egui::vec2(x, y));
    let stroke = egui::Stroke::new(1.25, colour);
    for corner in [
        [at(0.0, 0.25), at(0.75, 0.25), at(0.75, 1.0)],
        [at(0.25, 0.0), at(0.25, 0.75), at(1.0, 0.75)],
    ] {
        painter.line(corner.to_vec(), stroke);
    }
}

pub const BORDER_BADGE_WIDTH: f32 = 10.0;

pub fn border_badge(painter: &egui::Painter, line: egui::Rect, left: f32, colour: egui::Color32) {
    let top = (line.center().y - BORDER_BADGE_WIDTH / 2.0).round();
    let square =
        egui::Rect::from_min_size(egui::pos2(left, top), egui::Vec2::splat(BORDER_BADGE_WIDTH));
    painter.rect_stroke(
        square,
        0.0,
        egui::Stroke::new(2.0, colour),
        egui::StrokeKind::Inside,
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_dashes_in_view_are_drawn_and_they_stay_in_place() {
        let line = egui::Rangef::new(5.0, 100_000.0);
        let all: Vec<_> = dashes(line, line).collect();
        assert_eq!(all[0], egui::Rangef::new(5.0, 11.0));
        assert_eq!(all.last().unwrap().max, 100_000.0);
        let shown = egui::Rangef::new(50_000.0, 50_100.0);
        let some: Vec<_> = dashes(line, shown).collect();
        assert!(some.len() <= 11, "{}", some.len());
        assert!(some.iter().all(|dash| all.contains(dash)));
        assert!(some[0].min <= shown.min && some[some.len() - 1].max + GAP >= shown.max);
        // A line that ends before what's in view, or starts after it.
        assert_eq!(dashes(egui::Rangef::new(0.0, 10.0), shown).count(), 0);
        assert_eq!(dashes(egui::Rangef::new(6e4, 7e4), shown).count(), 0);
    }
}
