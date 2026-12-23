//! The small square drawn where the camera focused (D-98).

use eframe::egui;

use crate::{look, overlay};

/// The square's side, and the side on a narrow picture.
const SIDE: f32 = 28.0;
const SMALL_SIDE: f32 = 16.0;

/// Draws the square around `at`, a point on the window, where it's in the picture's `space`. It's
/// only painted, so the mouse still acts on the picture under it.
pub fn show(ui: &mut egui::Ui, space: egui::Rect, at: egui::Pos2) {
    let side = if overlay::is_small(space) {
        SMALL_SIDE
    } else {
        SIDE
    };
    let square = egui::Rect::from_center_size(at, egui::Vec2::splat(side));
    if !space.intersects(square) {
        return;
    }
    let painter = ui.painter().with_clip_rect(space);
    // The light line has a dark one around it, so the square shows on a white photo too.
    for (width, colour) in [(4.0, look::SHADE), (2.0, look::FOCUS)] {
        let stroke = egui::Stroke::new(width, colour);
        painter.rect_stroke(square, 0.0, stroke, egui::StrokeKind::Middle);
    }
    let id = ui.make_persistent_id("focus point");
    let response = ui.interact(square.intersect(space), id, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Focus point"));
}
