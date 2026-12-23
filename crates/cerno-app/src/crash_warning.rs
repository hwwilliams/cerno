//! The warning at the start that says how the last Cerno ended (D-158). It stays near the bottom of
//! the window until it's closed, and the messages go above it.

use std::path::PathBuf;

use cerno_core::crash::Ending;
use eframe::egui::{self, accesskit};

use crate::look;
use crate::notice::{ABOVE_BOTTOM, AROUND, BETWEEN, MARGIN};

pub const SHOW_IN_FOLDER: &str = "Show in folder";
pub const CLOSE: &str = "Close";

/// The warning, until it's closed.
#[derive(Debug, Default)]
pub struct CrashWarning {
    ending: Option<Ending>,
}

impl CrashWarning {
    /// The warning for `ending`, and none when the last Cerno closed normally. The log keeps it
    /// (D-151).
    pub fn new(ending: Option<Ending>) -> CrashWarning {
        if let Some(ending) = &ending {
            log::warn!("{}", text(ending));
        }
        CrashWarning { ending }
    }

    pub fn is_open(&self) -> bool {
        self.ending.is_some()
    }

    /// Draws it, and gives the report to show when Show in folder was clicked. Also gives the room
    /// it takes above the bottom of the window, which the messages go above.
    pub fn show(&mut self, ctx: &egui::Context) -> (Option<PathBuf>, f32) {
        let Some(ending) = &self.ending else {
            return (None, 0.0);
        };
        let window = ctx.content_rect();
        let area = egui::Area::new(egui::Id::unique("crash warning"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_BOTTOM, [0.0, -ABOVE_BOTTOM])
            .constrain_to(window);
        let mut show = false;
        let mut close = false;
        let area = area.show(ctx, |ui| {
            ui.set_max_width((window.width() - 2.0 * AROUND).max(0.0));
            let frame = egui::Frame::NONE
                .corner_radius(8.0)
                .inner_margin(MARGIN)
                .fill(ui.visuals().window_fill)
                .stroke(ui.visuals().window_stroke);
            frame.show(ui, |ui| {
                let text = text(ending);
                let label = look::Warning::new(ui, text, ui.available_width()).show(ui);
                // A screen reader says it, though nothing has the focus.
                ctx.accesskit_node_builder(label.id, |node| {
                    node.set_live(accesskit::Live::Polite);
                });
                ui.horizontal(|ui| {
                    if ending.report().is_some() {
                        show = ui.button(SHOW_IN_FOLDER).clicked();
                    }
                    close = ui.button(CLOSE).clicked();
                });
            });
        });
        let report = show.then(|| ending.report().map(PathBuf::from)).flatten();
        let room = area.response.rect.height() + BETWEEN;
        if close {
            self.ending = None;
            ctx.request_repaint();
        }
        (report, room)
    }
}

/// What the warning says for `ending` (D-158).
pub fn text(ending: &Ending) -> &'static str {
    match ending {
        Ending::ClosedOnError(_) => "Cerno closed on an error last time, and saved a report.",
        Ending::HitError(_) => "Cerno hit an error last time, and saved a report.",
        Ending::NotClosed => "Cerno didn't close properly last time.",
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    /// The warning in a window of `size`, with what its last frame gave.
    fn window(
        size: [f32; 2],
        ending: Option<Ending>,
    ) -> Harness<'static, (CrashWarning, Vec<PathBuf>)> {
        let mut looks = false;
        Harness::builder().with_size(size).build_ui_state(
            move |ui, (warning, shown): &mut (CrashWarning, Vec<PathBuf>)| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                shown.extend(warning.show(ui.ctx()).0);
            },
            (CrashWarning::new(ending), Vec::new()),
        )
    }

    #[test]
    fn each_ending_has_its_words() {
        let report = PathBuf::from("/crashes/crash-2027-01-05-143012.txt");
        for (ending, says, button) in [
            (
                Ending::ClosedOnError(report.clone()),
                "Cerno closed on an error last time, and saved a report.",
                true,
            ),
            (
                Ending::HitError(report.clone()),
                "Cerno hit an error last time, and saved a report.",
                true,
            ),
            (
                Ending::NotClosed,
                "Cerno didn't close properly last time.",
                false,
            ),
        ] {
            let mut harness = window([600.0, 400.0], Some(ending));
            harness.run_steps(3);
            harness.get_by_label(says);
            assert_eq!(harness.query_by_label(SHOW_IN_FOLDER).is_some(), button);
            harness.get_by_label(CLOSE);
        }
        let mut harness = window([600.0, 400.0], None);
        harness.run_steps(3);
        assert!(harness.query_by_label(CLOSE).is_none());
    }

    #[test]
    fn show_in_folder_gives_the_report_and_close_takes_it_away() {
        let report = PathBuf::from("/crashes/crash-2027-01-05-143012.txt");
        let mut harness = window([600.0, 400.0], Some(Ending::HitError(report.clone())));
        harness.run_steps(3);
        harness.get_by_label(SHOW_IN_FOLDER).click();
        harness.run_steps(2);
        assert_eq!(harness.state().1, [report]);
        harness.get_by_label(CLOSE).click();
        harness.run_steps(2);
        assert!(!harness.state().0.is_open());
        assert!(harness.query_by_label(SHOW_IN_FOLDER).is_none());
    }

    #[test]
    fn it_stays_inside_the_window_at_the_bottom() {
        for size in [[900.0, 400.0], [260.0, 300.0]] {
            let mut harness = window(size, Some(Ending::NotClosed));
            harness.run_steps(3);
            let rect = harness.get_by_label(CLOSE).rect();
            assert!(
                rect.bottom() <= size[1] - ABOVE_BOTTOM,
                "{size:?}: {rect:?}"
            );
            let text = harness.get_by_label(text(&Ending::NotClosed)).rect();
            assert!(text.left() >= AROUND && text.right() <= size[0] - AROUND);
        }
    }
}
