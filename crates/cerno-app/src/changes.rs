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

/// The list, in a dialog that has just opened or was drawn before.
#[derive(Default)]
pub struct List {
    parts: Vec<Part>,
    /// It has been drawn, so it stays where it's scrolled to.
    drawn: bool,
    /// The height of all of it, once it has been drawn.
    all: Option<f32>,
}

impl List {
    /// A list of the `parts` that have any lines. It starts at its top.
    pub fn new(parts: impl IntoIterator<Item = Part>) -> List {
        let parts = parts.into_iter().filter(|part| !part.lines.is_empty());
        List {
            parts: parts.collect(),
            drawn: false,
            all: None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// The height the list takes when it can be `height` high at most.
    pub fn height(&self, height: f32) -> f32 {
        match self.is_empty() {
            true => 0.0,
            false => self.all.unwrap_or(HEIGHT).min(HEIGHT).min(height),
        }
    }

    /// Draws the list, up to `height` high. A longer one scrolls, also with Page Up, Page Down,
    /// Home and End.
    pub fn show(&mut self, ui: &mut egui::Ui, height: f32) {
        let mut area = dialog::list_area(height.min(HEIGHT)).id_salt("changes");
        // egui keeps where the last dialog's list was scrolled to, also between starts.
        if !std::mem::replace(&mut self.drawn, true) {
            area = area.vertical_scroll_offset(0.0);
        }
        let drawn = area.show(ui, |ui| {
            dialog::scroll_with_keys(ui, false);
            for (i, part) in self.parts.iter().enumerate() {
                if i > 0 {
                    ui.add_space(12.0);
                }
                part.show(ui);
            }
        });
        self.all = Some(drawn.content_size.y);
    }
}

impl Part {
    fn show(&self, ui: &mut egui::Ui) {
        if let Some(heading) = &self.heading {
            ui.heading(heading);
        }
        for line in &self.lines {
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
