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

/// How many ids the messages take turns with, since egui keeps each id's layer until Cerno closes.
/// It's twice the most messages shown at once, so one is always free that wasn't on screen in the
/// last frame.
const SLOTS: usize = 2 * (WARNINGS + 1);

/// The messages shown now, oldest first.
#[derive(Default)]
pub struct Notice {
    shown: Vec<Shown>,
}

struct Shown {
    /// Which of the ids it has. None until it's first drawn.
    slot: Option<usize>,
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

    /// Warns of `text` in place of `last`, an earlier warning about the same thing, and keeps it there.
    pub fn warn_again(&mut self, last: &mut String, text: String) {
        self.withdraw(last);
        self.warn(&text);
        *last = text;
    }

    /// The messages shown now, oldest first.
    #[cfg(test)]
    pub(crate) fn texts(&self) -> impl Iterator<Item = &str> {
        self.shown.iter().map(|shown| &*shown.text)
    }

    fn add(&mut self, text: String, warning: bool) {
        self.shown.push(Shown {
            slot: None,
            text,
            warning,
            until: None,
        });
    }

    /// Draws the messages, the newest at the bottom, `below` higher than they'd be alone. With `over`, they
    /// stay in that part of the window's height, and only one shows when it has room for no more. When the
    /// window has no room for them all, the older ones wait until there is. With something below
    /// them, the newest waits too, so it never covers that. Call it last in the frame, so they're
    /// over everything else.
    pub fn show(&mut self, ctx: &egui::Context, below: f32, over: Option<egui::Rangef>) {
        let now = ctx.input(|i| i.time);
        self.shown
            .retain(|shown| shown.until.is_none_or(|until| until > now));
        let window = ctx.content_rect();
        let (bottom, most) = match over {
            Some(over) => (
                window.bottom() - over.max + BETWEEN,
                window.bottom() - over.min,
            ),
            None => (ABOVE_BOTTOM + below, window.height()),
        };
        let mut above = bottom;
        let mut full = false;
        let mut taken: Vec<_> = self.shown.iter().filter_map(|shown| shown.slot).collect();
        for shown in self.shown.iter_mut().rev() {
            // egui doesn't show an area in the pass that first measures it, so one that turns out
            // not to fit is never seen.
            let size = shown
                .slot
                .and_then(|slot| egui::AreaState::load(ctx, slot_id(slot))?.size);
            let top = above + size.map_or(0.0, |size| size.y);
            full |= (above > bottom || below > 0.0) && top > most;
            if full {
                shown.until = None;
                continue;
            }
            // The last message with the id may have had another size, so a new one is measured first.
            let slot = shown.slot.unwrap_or_else(|| free_slot(ctx, &taken));
            let is_new = shown.slot.replace(slot).is_none();
            taken.push(slot);
            let stays = if shown.warning { WARNING_STAYS } else { STAYS };
            let left = *shown.until.get_or_insert(now + stays) - now;
            // Over a dialog too, since a write can fail while one is open.
            let area = egui::Area::new(slot_id(slot))
                .order(egui::Order::Tooltip)
                .interactable(false)
                .sizing_pass(is_new)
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

fn slot_id(slot: usize) -> egui::Id {
    egui::Id::unique("notice").with(slot)
}

/// A slot that isn't `taken` and wasn't on screen in the last frame. So a new message fades in, and a
/// screen reader says it even when its text is that of the last one.
fn free_slot(ctx: &egui::Context, taken: &[usize]) -> usize {
    let on_screen = |slot| {
        let layer = egui::LayerId::new(egui::Order::Tooltip, slot_id(slot));
        ctx.memory(|memory| memory.areas().is_visible(&layer))
    };
    let free = (0..SLOTS).filter(|slot| !taken.contains(slot));
    free.min_by_key(|&slot| on_screen(slot)).unwrap_or(0)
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

/// The frame a warning or a bar sits in, with the window's fill and edge.
fn warning_frame(ui: &egui::Ui) -> egui::Frame {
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
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;

    fn window(size: [f32; 2]) -> Harness<'static, Notice> {
        let mut looks = false;
        crate::one_device::builder().with_size(size).build_ui_state(
            move |ui, notice: &mut Notice| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                notice.show(ui.ctx(), 0.0, None);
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
    fn a_warning_about_the_same_thing_takes_the_place_of_its_last_one() {
        let mut notice = Notice::default();
        let mut last = String::new();
        notice.warn_again(&mut last, "Tries again".to_owned());
        notice.warn("Another");
        notice.warn_again(&mut last, "Stopped".to_owned());
        assert_eq!(notice.texts().collect::<Vec<_>>(), ["Another", "Stopped"]);
        assert_eq!(last, "Stopped");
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
    fn a_thousand_messages_leave_no_more_layers_than_ten() {
        let mut harness = window([600.0, 400.0]);
        let mut show = |count: usize| {
            for i in 0..count {
                let text = format!("Message {i}");
                match i % 3 {
                    0 => harness.state_mut().warn(text),
                    _ => harness.state_mut().say(text),
                }
                harness.run_steps(2);
            }
            harness.ctx.memory(|memory| memory.layer_ids().len())
        };
        let after_ten = show(10);
        assert_eq!(show(1000), after_ten);
    }

    #[test]
    fn a_new_message_is_never_drawn_at_the_size_of_an_old_one() {
        let long = "A folder with a long name went away while Cerno read it. ".repeat(4);
        let size = [400.0, 400.0];
        let mut alone = window(size);
        alone.state_mut().say("Short");
        alone.run_steps(5);
        let own = alone.get_by_label("Short").rect();
        let mut harness = window(size);
        for _ in 0..12 {
            harness.state_mut().say(long.as_str());
            harness.run_steps(3);
            harness.state_mut().say("Short");
            let mut seen = 0;
            for _ in 0..4 {
                harness.step();
                if let Some(short) = harness.query_by_label("Short") {
                    assert_eq!(short.rect(), own);
                    seen += 1;
                }
            }
            assert!(seen >= 3, "it shows from the frame after it's measured");
        }
    }

    #[test]
    fn a_message_said_again_is_new_to_a_screen_reader() {
        let mut harness = window([600.0, 400.0]);
        let mut last = None;
        for _ in 0..12 {
            harness.state_mut().say("Nothing to undo");
            harness.run_steps(3);
            let id = harness
                .get_by_label("Nothing to undo")
                .accesskit_node()
                .id();
            assert_ne!(last.replace(id), Some(id));
        }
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
