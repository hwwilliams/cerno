//! How far full view is zoomed in, such as "100%", in its top right corner. It's only painted, so the
//! mouse still acts on the picture under it.

use eframe::egui;

use crate::look;

/// The space between it and the window's edges. "Exit full view" has the same in the other corner.
const MARGIN: f32 = 8.0;

/// The space at each side of its text.
const PADDING: f32 = 10.0;

const ROUNDING: f32 = 4.0;

/// Draws `scale` in the top right corner of the picture's `space`. It's in screen pixels to each photo
/// pixel, so 1 is 100%.
pub fn show(ui: &egui::Ui, space: egui::Rect, scale: f32) {
    let text = text(scale);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter().with_clip_rect(space);
    let colour = ui.visuals().text_color();
    let galley = painter.layout_no_wrap(text.clone(), font, colour);
    // As high as the button in the other corner.
    let spacing = ui.spacing();
    let height = (galley.size().y + 2.0 * spacing.button_padding.y).max(spacing.interact_size.y);
    let size = egui::vec2(galley.size().x + 2.0 * PADDING, height);
    let corner = space.right_top() + egui::vec2(-MARGIN, MARGIN);
    let rect = egui::Align2::RIGHT_TOP.anchor_size(corner, size);
    painter.rect_filled(rect, ROUNDING, look::SHADE);
    painter.galley(rect.center() - galley.size() / 2.0, galley, colour);
    let id = ui.make_persistent_id("zoom level");
    let response = ui.interact(rect, id, egui::Sense::hover());
    let label = format!("Zoomed to {text}");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}

/// `scale` as a percentage.
pub fn text(scale: f32) -> String {
    format!("{:.0}%", scale * 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scale_shows_in_whole_percent() {
        for (scale, expected) in [
            (1.0, "100%"),
            (0.256, "26%"),
            (0.99999, "100%"),
            (8.0, "800%"),
        ] {
            assert_eq!(text(scale), expected);
        }
    }
}
