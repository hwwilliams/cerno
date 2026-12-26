//! The message at the first start after an update, and the What's new dialog it opens (D-174).

use cerno_update::Version;
use cerno_update::changes::{lines, of_version};
use eframe::egui;

use crate::changes::{List, Part};
use crate::dialog;
use crate::look;
use crate::notice;
use crate::update::{CHANGELOG_LINK, CHANGELOG_PAGE};

/// The changelog as it was when this Cerno was built.
const CHANGELOG: &str = include_str!("../../../CHANGELOG.md");

/// The button that opens the dialog, and the one that closes the message or the dialog.
pub const WHATS_NEW: &str = "What's new";
pub const CLOSE: &str = "Close";

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 460.0;

/// The message and the dialog it opens.
#[derive(Default)]
pub struct Updated {
    showing: Showing,
    /// This version's changes. Empty for a build whose version isn't in the changelog yet.
    changes: List,
}

#[derive(Default, PartialEq, Eq)]
enum Showing {
    #[default]
    Nothing,
    Message,
    Dialog,
}

impl Updated {
    /// The message for the first start after an update.
    pub fn new() -> Updated {
        Updated::with(CHANGELOG)
    }

    pub(crate) fn with(changelog: &str) -> Updated {
        Updated {
            showing: Showing::Message,
            changes: List::new([Part {
                heading: None,
                lines: lines(&of_version(changelog, Version::current())),
            }]),
        }
    }

    pub fn is_dialog_open(&self) -> bool {
        self.showing == Showing::Dialog
    }

    /// Closes the dialog when it's open. The message stays.
    pub fn close_dialog(&mut self) {
        if self.is_dialog_open() {
            self.showing = Showing::Nothing;
        }
    }

    /// Draws the message near the bottom of the window until it's closed, and gives the room it
    /// takes there, which the messages go above.
    pub fn show_message(&mut self, ctx: &egui::Context) -> f32 {
        if self.showing != Showing::Message {
            return 0.0;
        }
        let ((whats_new, close), room) = notice::bar(ctx, "updated", |ui| {
            let label = ui.label(format!("Updated to {}", Version::current()));
            notice::announce(ctx, &label);
            ui.horizontal(|ui| {
                let whats_new = !self.changes.is_empty() && ui.button(WHATS_NEW).clicked();
                (whats_new, ui.button(CLOSE).clicked())
            })
            .inner
        });
        if whats_new || close {
            self.showing = if whats_new {
                Showing::Dialog
            } else {
                Showing::Nothing
            };
            ctx.request_repaint();
        }
        room
    }

    /// Draws the dialog when it's open. Call it after the window, so it's over that.
    pub fn show_dialog(&mut self, ctx: &egui::Context) {
        if !self.is_dialog_open() {
            return;
        }
        dialog::only_new_presses(ctx);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "whats new", |ui| self.contents(ui, room));
        if modal.should_close() || modal.inner {
            self.close_dialog();
        }
    }

    /// Draws what's in the dialog, no bigger than `room`. Gives whether Close was clicked.
    fn contents(&mut self, ui: &mut egui::Ui, room: egui::Vec2) -> bool {
        let top = ui.cursor().top();
        ui.set_width(room.x.min(WIDTH));
        ui.heading(format!("What's new in {}", Version::current()));
        ui.hyperlink_to(CHANGELOG_LINK, CHANGELOG_PAGE);
        ui.separator();
        let height = dialog::list_height(ui, room, top);
        self.changes.show(ui, height);
        ui.separator();
        let close = |ui: &mut egui::Ui| {
            let close = ui.add(look::finish_button(CLOSE));
            // A focus the user moved elsewhere stays.
            if ui.ctx().memory(egui::Memory::focused).is_none() {
                close.request_focus();
            }
            close.clicked()
        };
        egui::Sides::new().show(ui, |_| {}, close).1
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    fn window(size: [f32; 2], changelog: &str) -> Harness<'static, Updated> {
        let mut looks = false;
        crate::one_device::builder().with_size(size).build_ui_state(
            move |ui, updated: &mut Updated| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                updated.show_dialog(ui.ctx());
                updated.show_message(ui.ctx());
            },
            Updated::with(changelog),
        )
    }

    /// A changelog that lists `changes` for this version, after what isn't released.
    fn changelog(changes: &str) -> String {
        let current = Version::current();
        format!(
            "# Changelog\n\n## Unreleased\n\n- Not yet.\n\n## {current} – 2027-01-10\n\n{changes}\n\n\
             ## 0.0.1 – 2027-01-01\n\n- Old.\n"
        )
    }

    fn message() -> String {
        format!("Updated to {}", Version::current())
    }

    #[test]
    fn whats_new_lists_this_versions_changes_alone() {
        let mut harness = window([700.0, 500.0], &changelog("### Fixed\n\n- A crash."));
        harness.run_ok();
        harness.get_by_label(&message());
        harness.get_by_label(WHATS_NEW).click();
        harness.run_ok();
        assert!(harness.query_by_label(&message()).is_none());
        harness.get_by_label(&format!("What's new in {}", Version::current()));
        harness.get_by_label("Fixed");
        harness.get_by_label("A crash.");
        for other in ["Not yet.", "Old."] {
            assert!(harness.query_by_label(other).is_none(), "{other}");
        }
        harness.key_press(egui::Key::Enter);
        harness.run_ok();
        assert!(!harness.state().is_dialog_open());
        assert!(harness.query_by_label(&message()).is_none());
    }

    #[test]
    fn a_version_the_changelog_doesnt_have_offers_no_whats_new() {
        let mut harness = window([700.0, 500.0], "## Unreleased\n\n- Not yet.\n");
        harness.run_ok();
        harness.get_by_label(&message());
        assert!(harness.query_by_label(WHATS_NEW).is_none());
    }

    #[test]
    fn both_fit_a_small_window() {
        let size = [300.0, 220.0];
        let mut harness = window(size, &changelog(&"- A change.\n".repeat(100)));
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
        harness.run_ok();
        for button in [WHATS_NEW, CLOSE] {
            assert!(window.contains_rect(harness.get_by_label(button).rect()));
        }
        harness.get_by_label(WHATS_NEW).click();
        harness.run_ok();
        assert!(window.contains_rect(harness.get_by_label(CLOSE).rect()));
    }
}
