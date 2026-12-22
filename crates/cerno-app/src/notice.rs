//! A short message at the bottom of the window, over everything else. It goes away by itself, and a
//! new one takes the place of the last.

use eframe::egui::{self, accesskit};

use crate::look;

/// How long a message stays, in seconds.
const STAYS: f64 = 2.8;

/// How long a warning stays. It tells of something that went wrong, which may be a few photos back.
const WARNING_STAYS: f64 = 8.0;

/// How long it takes to fade out at the end.
const FADE: f64 = 0.3;

/// The space under it.
const ABOVE_BOTTOM: f32 = 64.0;

/// The least space between it and the window's sides.
const AROUND: f32 = 16.0;

/// The space between its edges and its text.
const MARGIN: egui::Margin = egui::Margin::symmetric(16, 9);

/// The message, when there is one.
#[derive(Default)]
pub struct Notice {
    shown: Option<Shown>,
}

struct Shown {
    text: String,
    warning: bool,
    /// When it goes, in egui's time, once it has been drawn.
    until: Option<f64>,
}

impl Notice {
    pub fn say(&mut self, text: impl Into<String>) {
        self.set(text.into(), false);
    }

    /// Says that something went wrong.
    pub fn warn(&mut self, text: impl Into<String>) {
        self.set(text.into(), true);
    }

    fn set(&mut self, text: String, warning: bool) {
        self.shown = Some(Shown {
            text,
            warning,
            until: None,
        });
    }

    /// Draws the message when there is one. Call it last in the frame, so it's over everything else.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        let now = ctx.input(|i| i.time);
        let stays = if shown.warning { WARNING_STAYS } else { STAYS };
        let left = *shown.until.get_or_insert(now + stays) - now;
        if left <= 0.0 {
            self.shown = None;
            return;
        }
        let window = ctx.content_rect();
        let room = window.width() - 2.0 * AROUND - MARGIN.sum().x;
        // Over a dialog too, since a write can fail while one is open.
        let area = egui::Area::new(egui::Id::unique("notice"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -ABOVE_BOTTOM])
            .constrain_to(window);
        area.show(ctx, |ui| {
            ui.set_max_width(room.max(0.0));
            ui.set_opacity((left / FADE).min(1.0) as f32);
            let label = shown.contents(ui);
            // A screen reader says it, though nothing has the focus.
            ctx.accesskit_node_builder(label.id, |node| {
                node.set_live(accesskit::Live::Polite);
            });
        });
        // Wakes for the fade, if nothing else does first.
        ctx.request_repaint_after_secs((left - FADE).max(0.0) as f32);
    }
}

impl Shown {
    fn contents(&self, ui: &mut egui::Ui) -> egui::Response {
        let frame = egui::Frame::NONE.corner_radius(8.0).inner_margin(MARGIN);
        if self.warning {
            let frame = frame
                .fill(ui.visuals().window_fill)
                .stroke(ui.visuals().window_stroke);
            let show = |ui: &mut egui::Ui| {
                look::Warning::new(ui, &self.text, ui.available_width()).show(ui)
            };
            return frame.show(ui, show).inner;
        }
        let text = egui::RichText::new(&self.text).color(look::ON_NOTICE);
        let show = |ui: &mut egui::Ui| ui.add(egui::Label::new(text).wrap());
        frame.fill(look::NOTICE).show(ui, show).inner
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    fn window(size: [f32; 2]) -> Harness<'static, Notice> {
        let mut looks = false;
        Harness::builder().with_size(size).build_ui_state(
            move |ui, notice: &mut Notice| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                notice.show(ui.ctx());
            },
            Notice::default(),
        )
    }

    /// Draws frames for `seconds`.
    fn wait(harness: &mut Harness<'_, Notice>, seconds: f64) {
        let until = harness.ctx.input(|i| i.time) + seconds;
        while harness.ctx.input(|i| i.time) < until {
            harness.step();
        }
    }

    #[test]
    fn a_message_goes_after_a_while_and_a_warning_stays_longer() {
        let mut harness = window([600.0, 400.0]);
        harness.state_mut().say("Said");
        wait(&mut harness, 2.0);
        harness.get_by_label("Said");
        wait(&mut harness, 1.5);
        assert!(harness.query_by_label("Said").is_none());
        harness.state_mut().warn("Warned");
        wait(&mut harness, 7.0);
        harness.get_by_label("Warned");
        wait(&mut harness, 2.0);
        assert!(harness.query_by_label("Warned").is_none());
    }

    #[test]
    fn a_new_message_takes_the_place_of_the_last_for_its_own_time() {
        let mut harness = window([600.0, 400.0]);
        harness.state_mut().say("First");
        wait(&mut harness, 2.0);
        harness.state_mut().say("Second");
        wait(&mut harness, 2.0);
        assert!(harness.query_by_label("First").is_none());
        harness.get_by_label("Second");
    }

    #[test]
    fn it_stays_inside_the_window_at_the_bottom() {
        let text =
            "Can't save the mark of DSCF0001: the sidecar kept changing while Cerno wrote it";
        for size in [[900.0, 400.0], [260.0, 300.0]] {
            for warning in [false, true] {
                let mut harness = window(size);
                harness.state_mut().set(text.to_owned(), warning);
                harness.run_steps(5);
                let rect = harness.get_by_label(text).rect();
                let sides = size[0] - rect.right();
                assert!((sides - rect.left()).abs() < 2.0, "{size:?}: {rect:?}");
                assert!(sides >= AROUND, "{size:?}: {rect:?}");
                assert!(rect.bottom() < size[1] - ABOVE_BOTTOM && rect.top() > 0.0);
            }
        }
    }
}
