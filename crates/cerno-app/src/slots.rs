//! A line of text whose parts stay put while the numbers in them change. The typeface's digits
//! differ in width (D-110), so each such part gets a slot: a fixed width, or its own if it's wider.

use eframe::egui::{
    self, Color32, FontId,
    text::{LayoutJob, TextFormat},
};

/// The typeface's widest digit.
const WIDEST_DIGIT: char = '0';

/// The slot that fits `text` in `font`, whatever its digits.
pub fn fit(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    let widest: String = text.chars().map(with_widest_digit).collect();
    width(ui, widest, font)
}

fn with_widest_digit(c: char) -> char {
    if c.is_ascii_digit() { WIDEST_DIGIT } else { c }
}

fn width(ui: &egui::Ui, text: String, font: &FontId) -> f32 {
    ui.fonts_mut(|fonts| fonts.layout_no_wrap(text, font.clone(), Color32::PLACEHOLDER))
        .size()
        .x
}

/// The line, built from left to right.
pub struct Slots<'a> {
    ui: &'a egui::Ui,
    job: LayoutJob,
    /// The space before the next part, which the last one left of its slot.
    before: f32,
}

impl<'a> Slots<'a> {
    pub fn new(ui: &'a egui::Ui) -> Slots<'a> {
        Slots {
            ui,
            job: LayoutJob::default(),
            before: 0.0,
        }
    }

    /// Adds `text` in its own width.
    pub fn text(&mut self, text: &str, font: &FontId, colour: Color32) {
        let before = std::mem::take(&mut self.before);
        let format = TextFormat::simple(font.clone(), colour);
        self.job.append(text, before, format);
    }

    /// Adds the number `n` at the right of a slot that fits any number with as many digits.
    pub fn number(&mut self, n: usize, font: &FontId, colour: Color32) {
        let text = n.to_string();
        self.before += self.spare(&text, fit(self.ui, &text, font), font);
        self.text(&text, font, colour);
    }

    /// The line, to show as one label.
    pub fn finish(self) -> LayoutJob {
        self.job
    }

    /// What `text` leaves of a slot `slot` wide.
    fn spare(&self, text: &str, slot: f32, font: &FontId) -> f32 {
        (slot - width(self.ui, text.to_owned(), font)).max(0.0)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::look;

    /// Runs `test` in a window with Cerno's look.
    pub(crate) fn in_a_window(mut test: impl FnMut(&egui::Ui)) {
        let ctx = egui::Context::default();
        look::apply(&ctx);
        let output = ctx.run_ui(Default::default(), |ui| test(ui));
        // Nothing draws this frame, and egui wants to hear that its textures aren't needed.
        { output }.textures_delta.clear();
    }

    fn fonts() -> [FontId; 2] {
        [FontId::proportional(14.0), FontId::new(14.0, look::bold())]
    }

    #[test]
    fn no_digit_is_wider_than_the_widest() {
        in_a_window(|ui| {
            for font in fonts() {
                let width = |c| ui.fonts_mut(|fonts| fonts.glyph_width(&font, c));
                for digit in '0'..='9' {
                    assert!(width(digit) <= width(WIDEST_DIGIT), "{digit} in {font:?}");
                }
            }
        });
    }

    /// Where the "|" at the end of the line that `fill` starts is.
    fn end(ui: &egui::Ui, font: &FontId, fill: impl FnOnce(&mut Slots<'_>)) -> f32 {
        let mut slots = Slots::new(ui);
        fill(&mut slots);
        slots.text("|", font, Color32::WHITE);
        let job = slots.finish();
        ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
    }

    #[test]
    fn text_after_a_number_stays_put_until_it_gets_another_digit() {
        in_a_window(|ui| {
            let [font, _] = fonts();
            let end = |n: usize| {
                end(ui, &font, |slots| {
                    slots.number(n, &font, Color32::WHITE);
                })
            };
            for n in [11, 47, 71] {
                let off = (end(n) - end(80)).abs();
                assert!(off < 0.1, "{n} is off by {off}");
            }
            assert!(end(100) > end(99) + 5.0);
        });
    }
}
