//! A line of text whose parts stay put while the numbers in them change. The typeface's digits
//! differ in width (D-110), so each such part gets a slot: a fixed width, or its own if it's wider.

use eframe::egui::{
    self, Color32, FontId,
    text::{LayoutJob, TextFormat},
};

/// The typeface's widest digit.
const WIDEST_DIGIT: char = '0';

/// How wide `text` is in `font`, or would be with the widest digits in place of its own. Texts that
/// differ only in their digits all fit in it.
pub fn width(ui: &egui::Ui, text: &str, font: &FontId) -> f32 {
    ui.fonts_mut(|fonts| {
        text.chars()
            .map(|c| if c.is_ascii_digit() { WIDEST_DIGIT } else { c })
            .map(|c| fonts.glyph_width(font, c))
            .sum()
    })
}

/// The line, built from left to right.
pub struct Slots<'a> {
    ui: &'a egui::Ui,
    job: LayoutJob,
    /// What the last part left of its slot.
    left: f32,
}

impl<'a> Slots<'a> {
    pub fn new(ui: &'a egui::Ui) -> Slots<'a> {
        Slots {
            ui,
            job: LayoutJob::default(),
            left: 0.0,
        }
    }

    /// Adds `text` at the left of a slot `slot` wide. With a slot of 0, the text takes its own
    /// width.
    pub fn add(&mut self, text: &str, slot: f32, font: &FontId, colour: Color32) {
        let spare = (slot - self.width_of(text, font)).max(0.0);
        self.append(text, 0.0, font, colour);
        self.left = spare;
    }

    /// Adds the number `n` at the right of a slot that fits any number with as many digits.
    pub fn add_number(&mut self, n: usize, font: &FontId, colour: Color32) {
        let text = n.to_string();
        let slot = width(self.ui, &text, font);
        let spare = (slot - self.width_of(&text, font)).max(0.0);
        self.append(&text, spare, font, colour);
    }

    /// The line, to show as one label.
    pub fn finish(self) -> LayoutJob {
        self.job
    }

    fn append(&mut self, text: &str, before: f32, font: &FontId, colour: Color32) {
        let space = std::mem::take(&mut self.left) + before;
        let format = TextFormat::simple(font.clone(), colour);
        self.job.append(text, space, format);
    }

    fn width_of(&self, text: &str, font: &FontId) -> f32 {
        let galley = self.ui.fonts_mut(|fonts| {
            fonts.layout_no_wrap(text.to_owned(), font.clone(), Color32::PLACEHOLDER)
        });
        galley.size().x
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::look;

    /// Runs `test` in a window with Cerno's look.
    fn in_a_window(mut test: impl FnMut(&egui::Ui)) {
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
        slots.add("|", 0.0, font, Color32::WHITE);
        let job = slots.finish();
        ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
    }

    #[test]
    fn text_after_a_slot_stays_put_whatever_the_digits() {
        in_a_window(|ui| {
            for font in fonts() {
                let slot = width(ui, "DSCF0000", &font);
                let end = |name: &str| {
                    end(ui, &font, |slots| {
                        slots.add(name, slot, &font, Color32::WHITE);
                    })
                };
                for name in ["DSCF1111", "DSCF4847", "DSCF7171", "DSCF0000", "a"] {
                    let off = (end(name) - end("DSCF0000")).abs();
                    assert!(off < 0.1, "{name} is off by {off} in {font:?}");
                }
                assert!(end("DSCF0000-edited") > end("DSCF0000") + 10.0);
            }
        });
    }

    #[test]
    fn text_after_a_number_stays_put_until_it_gets_another_digit() {
        in_a_window(|ui| {
            let [font, _] = fonts();
            let end = |n: usize| {
                end(ui, &font, |slots| {
                    slots.add_number(n, &font, Color32::WHITE);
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
