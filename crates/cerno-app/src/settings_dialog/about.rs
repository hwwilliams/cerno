//! The About section of the Settings dialog: the version of Cerno in use, a link to the changelog
//! (D-172), a button that opens the log folder (D-147), one that copies the details for a bug
//! report (D-162), the button that makes Cerno the default app (D-176), and the check for a newer
//! version (D-134).

use eframe::egui;

use super::{Around, Button, Open};
use crate::default_app::DefaultApp;
use crate::look;
use crate::update::{CHANGELOG_PAGE, Line};

/// The button that opens the log folder.
const SHOW_LOGS: &str = "Show logs";

/// The button that copies Cerno's version and the system's details.
const COPY_SYSTEM_INFO: &str = "Copy system info";

/// The version of Cerno in use.
const VERSION: &str = concat!("Cerno ", env!("CARGO_PKG_VERSION"));

/// The link to the changelog on GitHub.
const WHATS_NEW: &str = "What's new";

/// The button that makes Cerno the default app.
const MAKE_DEFAULT: &str = "Make Cerno the default";

/// What it says once that's done.
const NOW_DEFAULT: &str = "Cerno now opens JPEG and RAF files.";

/// The switch for the check at start.
const SWITCH: &str = "Check for a newer version when Cerno starts";

/// The button that checks at once.
const CHECK_NOW: &str = "Check now";

impl Open {
    /// Draws the section, with Show logs off when Cerno runs without a log file. Gives the button
    /// clicked.
    pub(super) fn about_section(
        &mut self,
        ui: &mut egui::Ui,
        can_save: bool,
        around: &Around<'_>,
    ) -> Option<Button> {
        let line = around.update_line;
        let clicked = ui
            .horizontal_wrapped(|ui| {
                ui.label(look::bold_text(VERSION));
                ui.hyperlink_to(WHATS_NEW, CHANGELOG_PAGE);
                ui.add_space(8.0);
                let mut show_logs = ui.add_enabled(self.has_logs, egui::Button::new(SHOW_LOGS));
                // While a save runs, the button is off for that reason instead.
                if !self.has_logs {
                    show_logs =
                        show_logs.on_disabled_hover_text("Cerno has no log folder to show.");
                }
                let copy = ui.button(COPY_SYSTEM_INFO).on_hover_text(
                    "Copies Cerno's version and details of this computer for a bug report. They \
                     hold no folder or file names.",
                );
                (show_logs.clicked().then_some(Button::ShowLogs))
                    .or_else(|| copy.clicked().then_some(Button::CopySystemInfo))
            })
            .inner;
        let make_default = default_app(ui, around.default_app);
        ui.add_space(16.0);
        ui.label(look::bold_text("Updates"));
        ui.weak(
            "A check asks GitHub for Cerno's latest releases. GitHub sees only your computer's IP address.",
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(can_save, |ui| {
            look::checkbox(ui, &mut self.draft.check_for_updates, SWITCH);
        });
        ui.add_space(8.0);
        let check_now = ui
            .horizontal(|ui| {
                // Left on while a check runs, so it keeps the keyboard's focus. A click then joins
                // that check.
                let clicked = ui.button(CHECK_NOW);
                match line {
                    None | Some(Line::Failed(_)) => {}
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
                }
                clicked.clicked()
            })
            .inner;
        if let Some(Line::Failed(why)) = line {
            let text = format!("{}.", look::sentence(why));
            look::Warning::new(ui, &text, ui.available_width()).show(ui);
        }
        clicked
            .or(make_default.then_some(Button::MakeDefault))
            .or(check_now.then_some(Button::CheckNow))
    }
}

/// Draws the Default app part, when this copy of Cerno can be the default. Gives whether its button
/// was clicked.
fn default_app(ui: &mut egui::Ui, app: &DefaultApp) -> bool {
    if app.make.is_none() {
        return false;
    }
    ui.add_space(16.0);
    ui.label(look::bold_text("Default app"));
    ui.weak("Open your JPEG and Fujifilm RAF files in Cerno.");
    ui.add_space(8.0);
    let clicked = ui
        .horizontal(|ui| {
            // Left on while it runs, so it keeps the keyboard's focus. A click then does nothing.
            let clicked = ui.button(MAKE_DEFAULT).clicked();
            if app.is_running() {
                ui.spinner();
            } else if app.ended == Some(Ok(())) {
                ui.label(NOW_DEFAULT);
            }
            clicked
        })
        .inner;
    if let Some(Err(why)) = &app.ended {
        let text = format!("Can't make Cerno the default app: {why}.");
        look::Warning::new(ui, &text, ui.available_width()).show(ui);
    }
    clicked
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{click, dialog, is_off, open_at, shown, switch_is_kept};
    use super::super::{Section, SettingsDialog};
    use super::*;

    /// The dialog at the About section, with a log folder.
    fn with_logs(mut dialog: SettingsDialog) -> egui_kittest::Harness<'static, SettingsDialog> {
        dialog.section = Section::About;
        dialog.log_folder = Some("/logs".into());
        shown(dialog)
    }

    #[test]
    fn the_section_names_the_version_in_use() {
        let (_tmp, _file, harness) = open_at(Section::About, "");
        harness.get_by_label(VERSION);
        assert!(VERSION.ends_with(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn whats_new_opens_the_changelog_on_github() {
        let (_tmp, _file, mut harness) = open_at(Section::About, "");
        harness.get_by_label(WHATS_NEW).click();
        // The page is asked for in the frame that has the click.
        let asked = (0..10).any(|_| {
            harness.step();
            let commands = &harness.output().platform_output.commands;
            commands.iter().any(|command| {
                matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == CHANGELOG_PAGE)
            })
        });
        assert!(asked);
    }

    #[test]
    fn with_no_log_file_show_logs_is_off() {
        let (_tmp, _file, harness) = open_at(Section::About, "");
        assert!(is_off(&harness, SHOW_LOGS));
    }

    #[test]
    fn with_no_home_folder_show_logs_still_works() {
        let mut harness = with_logs(dialog(None, None));
        assert!(!is_off(&harness, SHOW_LOGS));
        click(&mut harness, SHOW_LOGS);
        assert!(harness.state().logs_asked);
    }

    #[test]
    fn the_default_app_button_shows_only_where_it_works() {
        let (_tmp, _file, harness) = open_at(Section::About, "");
        assert!(harness.query_by_label(MAKE_DEFAULT).is_none());
    }

    #[test]
    fn the_default_app_button_says_how_it_went() {
        for (answer, shows) in [
            (Ok(()), NOW_DEFAULT),
            (
                Err("why".to_owned()),
                "Can't make Cerno the default app: why.",
            ),
        ] {
            let mut dialog = dialog(None, None);
            dialog.section = Section::About;
            dialog.default_app.make = Some(Arc::new(move || answer.clone()));
            let mut harness = shown(dialog);
            click(&mut harness, MAKE_DEFAULT);
            crate::waits::until(&mut harness, shows, |harness| {
                harness.query_by_label(shows).is_some()
            });
        }
    }

    #[test]
    fn opening_the_dialog_again_forgets_how_the_last_try_went() {
        let mut dialog = dialog(None, None);
        dialog.default_app.ended = Some(Ok(()));
        dialog.close();
        dialog.open();
        assert_eq!(dialog.default_app.ended, None);
    }

    #[test]
    fn the_check_at_start_can_be_turned_off_and_on() {
        switch_is_kept(Section::About, SWITCH, true, |settings| {
            settings.check_for_updates
        });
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
        let harness = showing(Line::Newer(cerno_update::Version::parse("9.0.0").unwrap()));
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
        let mut dialog = dialog(None, None);
        dialog.section = Section::About;
        let mut harness = shown(dialog);
        assert!(is_off(&harness, SWITCH));
        assert!(!is_off(&harness, CHECK_NOW));
        click(&mut harness, CHECK_NOW);
        assert!(harness.state().check_asked);
    }
}
