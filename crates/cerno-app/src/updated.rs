//! The message at the first start after an update, and the What's new dialog it opens (D-174).

use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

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

/// The file in Cerno's state folder that holds the newest version that has run.
const NEWEST_RUN: &str = "newest-version";

/// The button that opens the dialog, and the one that closes the message or the dialog.
pub const WHATS_NEW: &str = "What's new";
pub const CLOSE: &str = "Close";

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 460.0;

/// Whether this is the first start of `current` after an older version ran, as the file in
/// `folder` tells. The file then holds `current`, so each version has one such start. When the
/// file is missing, as at a first install, or can't be read or written, this is false.
pub fn first_start_after_update(folder: &Path, current: Version) -> bool {
    let path = folder.join(NEWEST_RUN);
    match note_run(&path, current) {
        Ok(updated) => updated,
        Err(e) => {
            log::warn!("Can't keep the newest version in {}: {e}", path.display());
            false
        }
    }
}

/// Writes `current` to the file at `path` when it holds no newer version, and gives whether it
/// held an older one.
fn note_run(path: &Path, current: Version) -> io::Result<bool> {
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    // Of two windows that start together, the one with the lock shows the message.
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(false),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    // Longer than any version, so a file that holds something else isn't read whole.
    let mut held = Vec::new();
    (&file).take(100).read_to_end(&mut held)?;
    let last = std::str::from_utf8(&held)
        .ok()
        .and_then(|text| Version::parse(text.trim_end()));
    if last.is_some_and(|last| last >= current) {
        return Ok(false);
    }
    file.rewind()?;
    file.set_len(0)?;
    file.write_all(format!("{current}\n").as_bytes())?;
    Ok(last.is_some())
}

/// The message and the dialog, each open or closed.
#[derive(Default)]
pub struct Updated {
    message: bool,
    dialog: bool,
    /// This version's changes. Empty for a build whose version isn't in the changelog yet.
    changes: List,
}

impl Updated {
    /// The message for the first start after an update.
    pub fn new() -> Updated {
        Updated::with(CHANGELOG)
    }

    fn with(changelog: &str) -> Updated {
        Updated {
            message: true,
            dialog: false,
            changes: List::new([Part {
                heading: None,
                lines: lines(&of_version(changelog, Version::current())),
            }]),
        }
    }

    pub fn is_dialog_open(&self) -> bool {
        self.dialog
    }

    /// Draws the message near the bottom of the window until it's closed, and gives the room it
    /// takes there, which the messages go above.
    pub fn show_message(&mut self, ctx: &egui::Context) -> f32 {
        if !self.message {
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
            self.message = false;
            self.dialog = whats_new;
            ctx.request_repaint();
        }
        room
    }

    /// Draws the dialog when it's open. Call it after the window, so it's over that.
    pub fn show_dialog(&mut self, ctx: &egui::Context) {
        if !self.dialog {
            return;
        }
        dialog::only_new_presses(ctx);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "whats new", |ui| self.contents(ui, room));
        if modal.should_close() || modal.inner {
            self.dialog = false;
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

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// The file in `folder`, once `version` has started there.
    fn after(folder: &Path, version: &str) -> (bool, String) {
        let updated = first_start_after_update(folder, v(version));
        let held = fs::read_to_string(folder.join(NEWEST_RUN)).unwrap();
        (updated, held.trim_end().to_owned())
    }

    #[test]
    fn only_the_first_start_after_an_update_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        // Cerno makes the folder.
        let folder = tmp.path().join("state/cerno");
        for (version, updated, held) in [
            ("0.9.0", false, "0.9.0"), // a first install
            ("0.9.0", false, "0.9.0"),
            ("0.10.0", true, "0.10.0"),
            ("0.10.0", false, "0.10.0"),
            ("0.9.0", false, "0.10.0"), // a downgrade
            ("0.10.0", false, "0.10.0"),
            ("0.10.1", true, "0.10.1"),
        ] {
            assert_eq!(after(&folder, version), (updated, held.to_owned()));
        }
    }

    #[test]
    fn a_file_with_something_else_in_it_is_replaced_and_says_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let long = "0".repeat(100_000);
        for held in ["", "\n", "0.1", "nonsense", "\u{0}\u{0}", long.as_str()] {
            fs::write(tmp.path().join(NEWEST_RUN), held).unwrap();
            assert_eq!(after(tmp.path(), "0.2.0"), (false, "0.2.0".to_owned()));
        }
        fs::write(tmp.path().join(NEWEST_RUN), [0xff, 0xfe]).unwrap();
        assert_eq!(after(tmp.path(), "0.2.0"), (false, "0.2.0".to_owned()));
    }

    #[test]
    fn a_file_that_cant_be_kept_says_nothing_at_every_start() {
        let tmp = tempfile::tempdir().unwrap();
        // A folder where the file goes, and a file where the folder goes.
        fs::create_dir(tmp.path().join(NEWEST_RUN)).unwrap();
        assert!(!first_start_after_update(tmp.path(), v("0.2.0")));
        fs::write(tmp.path().join("file"), "").unwrap();
        assert!(!first_start_after_update(
            &tmp.path().join("file"),
            v("0.2.0")
        ));
        // A file that can be read and not written would say it each time.
        let folder = tmp.path().join("read-only");
        assert!(!after(&folder, "0.1.0").0);
        let path = folder.join(NEWEST_RUN);
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(!first_start_after_update(&folder, v("0.2.0")));
    }

    #[test]
    fn a_window_that_starts_beside_another_leaves_the_message_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!after(tmp.path(), "0.1.0").0);
        let other = File::open(tmp.path().join(NEWEST_RUN)).unwrap();
        other.try_lock().unwrap();
        assert!(!first_start_after_update(tmp.path(), v("0.2.0")));
        drop(other);
        assert!(first_start_after_update(tmp.path(), v("0.2.0")));
    }

    fn window(size: [f32; 2], changelog: &str) -> Harness<'static, Updated> {
        let mut looks = false;
        Harness::builder().with_size(size).build_ui_state(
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
    fn close_takes_the_message_away() {
        let mut harness = window([700.0, 500.0], &changelog("- A change."));
        harness.run_ok();
        harness.get_by_label(CLOSE).click();
        harness.run_ok();
        assert!(harness.query_by_label(&message()).is_none());
        assert!(!harness.state().is_dialog_open());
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
