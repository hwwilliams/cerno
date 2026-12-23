//! The About section of the Settings dialog: the version of Cerno in use, and the check for a newer
//! one (D-134).

use eframe::egui;

use super::Open;
use crate::look;
use crate::update::Line;

/// Cerno and the version in use.
const NAME: &str = concat!("Cerno ", env!("CARGO_PKG_VERSION"));

/// The switch for the check at start.
const SWITCH: &str = "Check for a newer version when Cerno starts";

/// The button that checks at once.
const CHECK_NOW: &str = "Check now";

impl Open {
    /// Draws the section, with `line` saying how the last Check now went. Gives whether Check now
    /// was clicked.
    pub(super) fn about_section(
        &mut self,
        ui: &mut egui::Ui,
        can_save: bool,
        line: Option<&Line>,
    ) -> bool {
        ui.label(look::bold_text(NAME));
        ui.add_space(16.0);
        ui.label(look::bold_text("Updates"));
        ui.weak(
            "A check asks GitHub for the latest release. GitHub sees only your computer's IP address.",
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(can_save, |ui| {
            look::checkbox(ui, &mut self.draft.check_for_updates, SWITCH);
        });
        ui.add_space(8.0);
        let clicked = ui
            .horizontal(|ui| {
                // Left on while a check runs, so it keeps the keyboard's focus. A click then joins
                // that check.
                let clicked = ui.button(CHECK_NOW);
                match line {
                    None => {}
                    Some(Line::Checking) => {
                        ui.spinner();
                        ui.weak("Checking…");
                    }
                    Some(Line::UpToDate) => {
                        ui.label("Cerno is up to date.");
                    }
                    Some(Line::Newer(version)) => {
                        ui.label(format!("Cerno {version} is out."));
                    }
                    Some(Line::Failed(_)) => {}
                }
                clicked.clicked()
            })
            .inner;
        if let Some(Line::Failed(why)) = line {
            let text = format!("{}.", look::sentence(why));
            look::Warning::new(ui, &text, ui.available_width()).show(ui);
        }
        clicked
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{click, dialog, is_off, open_at, shown, switch_is_kept};
    use super::super::{Section, SettingsDialog};
    use cerno_update::Version;

    use super::*;

    #[test]
    fn the_check_at_start_can_be_turned_off_and_on() {
        switch_is_kept(Section::About, SWITCH, true, |settings| {
            settings.check_for_updates
        });
    }

    #[test]
    fn the_section_names_the_version_in_use() {
        let (_tmp, _file, harness) = open_at(Section::About, "");
        let name = format!("Cerno {}", Version::current());
        harness.get_by_label(&name);
    }

    #[test]
    fn check_now_asks_the_window_to_check() {
        let (_tmp, _file, mut harness) = open_at(Section::About, "");
        assert!(!harness.state().check_asked);
        click(&mut harness, CHECK_NOW);
        assert!(std::mem::take(&mut harness.state_mut().check_asked));
        // Clicked once, asked once.
        harness.run();
        assert!(!harness.state().check_asked);
    }

    /// The section showing `line`.
    fn showing(line: Line) -> egui_kittest::Harness<'static, SettingsDialog> {
        let (_tmp, _file, mut harness) = open_at(Section::About, "");
        harness.state_mut().update_line = Some(line);
        // The spinner of a check that runs asks for frames until it ends.
        harness.run_ok();
        harness
    }

    #[test]
    fn the_line_says_how_the_check_went() {
        let harness = showing(Line::UpToDate);
        harness.get_by_label("Cerno is up to date.");
        let harness = showing(Line::Newer(Version::parse("9.0.0").unwrap()));
        harness.get_by_label("Cerno 9.0.0 is out.");
        let harness = showing(Line::Failed("can't reach GitHub: timed out".into()));
        harness.get_by_label("Can't reach GitHub: timed out.");
    }

    #[test]
    fn check_now_keeps_the_focus_while_a_check_runs() {
        let mut harness = showing(Line::UpToDate);
        harness.get_by_label(CHECK_NOW).focus();
        harness.run_ok();
        harness.state_mut().update_line = Some(Line::Checking);
        harness.run_ok();
        harness.get_by_label("Checking…");
        assert!(
            harness
                .get_by_label(CHECK_NOW)
                .accesskit_node()
                .is_focused()
        );
    }

    #[test]
    fn with_no_home_folder_check_now_still_works() {
        let mut dialog = dialog(None, None, "/none".into());
        dialog.section = Section::About;
        let mut harness = shown(dialog);
        assert!(is_off(&harness, SWITCH));
        assert!(!is_off(&harness, CHECK_NOW));
        click(&mut harness, CHECK_NOW);
        assert!(harness.state().check_asked);
    }
}
