//! The changes in one or more versions, drawn as a list that scrolls (#184).

use cerno_update::changes::Line;
use eframe::egui;

use crate::{dialog, look};

/// The most height the list takes, however much room the window has.
const HEIGHT: f32 = 360.0;

/// The space before an item's text, which its dot sits in.
const INDENT: f32 = 16.0;

/// A version's changes, under its own heading when it has one.
pub struct Part {
    pub heading: Option<String>,
    pub lines: Vec<Line>,
}

/// Draws `parts`, up to `height` high, and `end` after them. A longer list scrolls, also with Page
/// Up, Page Down, Home and End.
pub fn show(ui: &mut egui::Ui, height: f32, parts: &[Part], end: impl FnOnce(&mut egui::Ui)) {
    egui::ScrollArea::vertical()
        .id_salt("changes")
        .max_height(height.clamp(0.0, HEIGHT))
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            dialog::scroll_with_keys(ui, false);
            for (i, part) in parts.iter().enumerate() {
                if i > 0 {
                    ui.add_space(12.0);
                }
                if let Some(heading) = &part.heading {
                    ui.heading(heading);
                }
                for line in &part.lines {
                    match line {
                        Line::Heading(text) => {
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(look::bold_text(text)).wrap());
                        }
                        Line::Item(text) => item(ui, text),
                        Line::Text(text) => {
                            ui.add(egui::Label::new(text).wrap());
                        }
                    }
                }
            }
            end(ui);
        });
}

/// Draws a list item, with a dot before it. The dot is a shape, so a screen reader reads only the
/// text.
fn item(ui: &mut egui::Ui, text: &str) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.add_space(INDENT);
        let line = ui.text_style_height(&egui::TextStyle::Body);
        let label = ui.add(egui::Label::new(text).wrap());
        let dot = label.rect.left_top() + egui::vec2(-INDENT / 2.0, line / 2.0);
        ui.painter()
            .circle_filled(dot, 2.0, ui.visuals().text_color());
    });
}
