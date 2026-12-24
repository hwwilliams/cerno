//! Short messages at the bottom of the window, over everything else. Each goes away by itself. A new
//! one takes the place of the last, but a warning stays its time.

use eframe::egui::{self, accesskit};

use crate::look;

/// How long a message stays, in seconds.
const STAYS: f64 = 2.8;

/// How long a warning stays. It tells of something that went wrong, which may be a few photos back.
const WARNING_STAYS: f64 = 8.0;

/// How long it takes to fade out at the end.
const FADE: f64 = 0.3;

/// The space under it.
pub(crate) const ABOVE_BOTTOM: f32 = 64.0;

/// The least space between it and the window's sides.
pub(crate) const AROUND: f32 = 16.0;

/// The space between its edges and its text.
const MARGIN: egui::Margin = egui::Margin::symmetric(16, 9);

/// The space between two messages.
pub(crate) const BETWEEN: f32 = 8.0;

/// The most warnings shown at once.
const WARNINGS: usize = 3;

/// The messages shown now, oldest first.
#[derive(Default)]
pub struct Notice {
    shown: Vec<Shown>,
    /// How many messages there have been. Each one's number tells it apart.
    count: u64,
}

struct Shown {
    number: u64,
    text: String,
    warning: bool,
    /// When it goes, in egui's time. None while it isn't drawn.
    until: Option<f64>,
}

impl Notice {
    /// Shows `text` in place of the last ordinary message.
    pub fn say(&mut self, text: impl Into<String>) {
        self.shown.retain(|shown| shown.warning);
        self.add(text.into(), false);
    }

    /// Takes away the message with `text`, once what it said is over.
    pub fn withdraw(&mut self, text: &str) {
        self.shown.retain(|shown| shown.text != text);
    }

    /// Says that something went wrong. It stays when another message comes.
    pub fn warn(&mut self, text: impl Into<String>) {
        let text = text.into();
        // The log keeps each one, since it goes away by itself (D-150).
        log::warn!("{text}");
        self.shown.retain(|shown| shown.text != text);
        let warnings = self.shown.iter().filter(|shown| shown.warning).count();
        if warnings >= WARNINGS
            && let Some(oldest) = self.shown.iter().position(|shown| shown.warning)
        {
            self.shown.remove(oldest);
        }
        self.add(text, true);
    }

    fn add(&mut self, text: String, warning: bool) {
        self.count += 1;
        self.shown.push(Shown {
            number: self.count,
            text,
            warning,
            until: None,
        });
    }

    /// Draws the messages, the newest at the bottom, `below` higher than they'd be alone. When the
    /// window has no room for them all, the older ones wait until there is. With something below
    /// them, the newest waits too, so it never covers that. Call it last in the frame, so they're
    /// over everything else.
    pub fn show(&mut self, ctx: &egui::Context, below: f32) {
        let now = ctx.input(|i| i.time);
        self.shown
            .retain(|shown| shown.until.is_none_or(|until| until > now));
        let window = ctx.content_rect();
        let bottom = ABOVE_BOTTOM + below;
        let mut above = bottom;
        let mut full = false;
        for shown in self.shown.iter_mut().rev() {
            let id = egui::Id::unique("notice").with(shown.number);
            // egui doesn't show an area in the pass that first measures it, so one that turns out
            // not to fit is never seen.
            let size = egui::AreaState::load(ctx, id).and_then(|state| state.size);
            let top = above + size.map_or(0.0, |size| size.y);
            full |= (above > bottom || below > 0.0) && top > window.height();
            if full {
                shown.until = None;
                continue;
            }
            let stays = if shown.warning { WARNING_STAYS } else { STAYS };
            let left = *shown.until.get_or_insert(now + stays) - now;
            // Over a dialog too, since a write can fail while one is open.
            let area = egui::Area::new(id)
                .order(egui::Order::Tooltip)
                .interactable(false)
                .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -above])
                .constrain_to(window);
            let area = area.show(ctx, |ui| {
                ui.set_max_width((window.width() - 2.0 * AROUND).max(0.0));
                ui.set_opacity((left / FADE).min(1.0) as f32);
                announce(ctx, &shown.contents(ui));
            });
            above += area.response.rect.height() + BETWEEN;
            // Wakes for the fade, if nothing else does first.
            ctx.request_repaint_after_secs((left - FADE).max(0.0) as f32);
        }
    }
}

impl Shown {
    fn contents(&self, ui: &mut egui::Ui) -> egui::Response {
        if self.warning {
            let show = |ui: &mut egui::Ui| {
                look::Warning::new(ui, &self.text, ui.available_width()).show(ui)
            };
            return warning_frame(ui).show(ui, show).inner;
        }
        let text = egui::RichText::new(&self.text).color(look::ON_NOTICE);
        let show = |ui: &mut egui::Ui| ui.add(egui::Label::new(text).wrap());
        frame().fill(look::NOTICE).show(ui, show).inner
    }
}

/// The rounded frame a message sits in.
fn frame() -> egui::Frame {
    egui::Frame::NONE.corner_radius(8.0).inner_margin(MARGIN)
}

/// Draws `contents` in a frame near the bottom of the window, where it stays until the caller stops
/// drawing it. Gives what `contents` gave, and the room it takes, which the messages go above.
pub(crate) fn bar<T>(
    ctx: &egui::Context,
    name: &str,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> (T, f32) {
    let window = ctx.content_rect();
    let area = egui::Area::new(egui::Id::unique(name))
        .order(egui::Order::Foreground)
        .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -ABOVE_BOTTOM])
        .constrain_to(window);
    let area = area.show(ctx, |ui| {
        ui.set_max_width((window.width() - 2.0 * AROUND).max(0.0));
        warning_frame(ui).show(ui, contents).inner
    });
    (area.inner, area.response.rect.height() + BETWEEN)
}

/// The frame a warning sits in, with the window's fill and edge.
pub(crate) fn warning_frame(ui: &egui::Ui) -> egui::Frame {
    frame()
        .fill(ui.visuals().window_fill)
        .stroke(ui.visuals().window_stroke)
}

/// Has a screen reader say `label`, though nothing has the focus.
pub(crate) fn announce(ctx: &egui::Context, label: &egui::Response) {
    ctx.accesskit_node_builder(label.id, |node| {
        node.set_live(accesskit::Live::Polite);
    });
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
                notice.show(ui.ctx(), 0.0);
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
    fn warnings_stay_when_a_message_comes_and_the_oldest_gives_way_to_a_fourth() {
        let mut harness = window([600.0, 400.0]);
        for text in ["One", "Two", "Three", "Three"] {
            harness.state_mut().warn(text);
        }
        harness.state_mut().say("Said");
        harness.run_steps(5);
        let rects = ["One", "Two", "Three", "Said"].map(|text| harness.get_by_label(text).rect());
        assert!(rects.windows(2).all(|two| two[0].bottom() < two[1].top()));
        harness.state_mut().warn("Four");
        harness.run_steps(5);
        assert!(harness.query_by_label("One").is_none());
        for text in ["Two", "Three", "Said", "Four"] {
            harness.get_by_label(text);
        }
    }

    #[test]
    fn warnings_with_no_room_wait_until_there_is() {
        let texts = ["1", "2", "3"].map(|n| {
            format!("Can't save the mark of {n}: the sidecar kept changing while Cerno wrote it")
        });
        let mut harness = window([260.0, 200.0]);
        for text in &texts {
            harness.state_mut().warn(text.as_str());
        }
        let mut seen = std::collections::HashSet::new();
        harness.run_steps(5);
        assert!(harness.query_by_label(&texts[2]).is_some(), "the newest");
        assert!(harness.query_by_label(&texts[0]).is_none());
        for _ in 0..4 {
            let shown = (texts.iter().rev())
                .filter_map(|text| Some((text, harness.query_by_label(text)?.rect())));
            let shown: Vec<_> = shown.collect();
            for (text, rect) in &shown {
                assert!(
                    rect.top() > 0.0 && rect.bottom() < 200.0,
                    "{text}: {rect:?}"
                );
                seen.insert(text.to_string());
            }
            assert!(
                shown
                    .windows(2)
                    .all(|two| two[1].1.bottom() < two[0].1.top())
            );
            wait(&mut harness, WARNING_STAYS);
            harness.run_steps(5);
        }
        assert_eq!(seen.len(), 3, "each has its turn");
    }

    #[test]
    fn it_stays_inside_the_window_at_the_bottom() {
        let text =
            "Can't save the mark of DSCF0001: the sidecar kept changing while Cerno wrote it";
        for size in [[900.0, 400.0], [260.0, 300.0]] {
            for warning in [false, true] {
                let mut harness = window(size);
                harness.state_mut().add(text.to_owned(), warning);
                harness.run_steps(5);
                let rect = harness.get_by_label(text).rect();
                // The text is inside the edges by the margin.
                let rect = rect.expand2(egui::vec2(MARGIN.leftf(), MARGIN.topf()));
                let sides = size[0] - rect.right();
                assert!((sides - rect.left()).abs() < 2.0, "{size:?}: {rect:?}");
                assert!(sides >= AROUND, "{size:?}: {rect:?}");
                assert!(rect.bottom() <= size[1] - ABOVE_BOTTOM && rect.top() > 0.0);
            }
        }
    }
}
