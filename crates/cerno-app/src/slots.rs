//! A line of text whose parts stay put while the numbers in them change. The typeface's digits
//! differ in width (D-110), so each such part gets a slot that fits it whatever its digits.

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

/// Adds the number `n` to `line`, at the right of a slot that fits any number with as many digits.
pub fn add_number(ui: &egui::Ui, line: &mut LayoutJob, n: usize, format: TextFormat) {
    let text = n.to_string();
    let spare = fit(ui, &text, &format.font_id) - width(ui, text.clone(), &format.font_id);
    line.append(&text, spare.max(0.0), format);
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

    #[test]
    fn text_after_a_number_stays_put_until_it_gets_another_digit() {
        in_a_window(|ui| {
            let [font, _] = fonts();
            // Where a "|" after the number ends.
            let end = |n| {
                let format = TextFormat::simple(font.clone(), Color32::WHITE);
                let mut line = LayoutJob::default();
                add_number(ui, &mut line, n, format.clone());
                line.append("|", 0.0, format);
                ui.fonts_mut(|fonts| fonts.layout_job(line)).size().x
            };
            for n in [11, 47, 71] {
                let off = (end(n) - end(80)).abs();
                assert!(off < 0.1, "{n} is off by {off}");
            }
            assert!(end(100) > end(99) + 5.0);
        });
    }
}
