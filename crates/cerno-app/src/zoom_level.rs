//! How far full view is zoomed in, such as "100%", in its top right corner, and a note when a picture
//! is too big to show sharp. Both are only painted, so the mouse still acts on the picture under them.

use eframe::egui;

use crate::look;

/// The space between it and the window's edges. "Exit full view" has the same in the other corner.
const MARGIN: f32 = 8.0;

/// The space at each side of its text.
const PADDING: f32 = 10.0;

const ROUNDING: f32 = 4.0;

/// Draws `scale` in the top right corner of the picture's `space`, and gives the box it's in. It's in
/// screen pixels to each photo pixel, so 1 is 100%.
pub fn show(ui: &egui::Ui, space: egui::Rect, scale: f32) -> egui::Rect {
    let text = text(scale);
    let label = format!("Zoomed to {text}");
    boxed(ui, space, "zoom level", text, &label)
}

/// Draws that the picture is too big to show sharp at its zoom, in the top right corner of `space`.
/// In full view that's the space under the zoom level, and side by side it's a side's picture.
pub fn note_too_big(ui: &egui::Ui, space: egui::Rect) {
    let text = "Too big to show sharp";
    boxed(ui, space, "too big", text.to_owned(), text);
}

/// Draws `text` on a shade in the top right corner of `space`, and gives the shade's box. A screen
/// reader reads it as `label`.
fn boxed(ui: &egui::Ui, space: egui::Rect, name: &str, text: String, label: &str) -> egui::Rect {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter().with_clip_rect(space);
    let colour = ui.visuals().text_color();
    let galley = painter.layout_no_wrap(text, font, colour);
    // As high as the button in the other corner.
    let spacing = ui.spacing();
    let height = (galley.size().y + 2.0 * spacing.button_padding.y).max(spacing.interact_size.y);
    let size = egui::vec2(galley.size().x + 2.0 * PADDING, height);
    let corner = space.right_top() + egui::vec2(-MARGIN, MARGIN);
    let rect = egui::Align2::RIGHT_TOP.anchor_size(corner, size);
    painter.rect_filled(rect, ROUNDING, look::SHADE);
    painter.galley(rect.center() - galley.size() / 2.0, galley, colour);
    look::name_painted(ui, name, rect, egui::Role::Label, label);
    rect
}

/// `scale` as a percentage.
pub fn text(scale: f32) -> String {
    format!("{:.0}%", scale * 100.0)
}
