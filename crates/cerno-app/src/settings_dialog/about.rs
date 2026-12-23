//! The About section of the Settings dialog: the version of Cerno in use, a button that opens the
//! log folder (D-147), and one that copies the details for a bug report (D-162).

use eframe::egui;

use super::Open;
use crate::look;

/// The button that opens the log folder.
const SHOW_LOGS: &str = "Show logs";

/// The button that copies Cerno's version and the system's details.
const COPY_SYSTEM_INFO: &str = "Copy system info";

/// The version of Cerno in use.
const VERSION: &str = concat!("Cerno ", env!("CARGO_PKG_VERSION"));

/// The section's buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Click {
    /// Opens the log folder in the file manager.
    ShowLogs,
    /// Copies Cerno's version and the system's details.
    CopySystemInfo,
}

impl Open {
    /// Draws the section, with Show logs off when Cerno runs without a log file. Gives the button
    /// clicked.
    pub(super) fn about_section(&self, ui: &mut egui::Ui) -> Option<Click> {
        ui.horizontal(|ui| {
            ui.label(look::bold_text(VERSION));
            ui.add_space(8.0);
            let mut show_logs = ui.add_enabled(self.has_logs, egui::Button::new(SHOW_LOGS));
            // While a save runs, the button is off for that reason instead.
            if !self.has_logs {
                show_logs = show_logs.on_disabled_hover_text("Cerno has no log folder to show.");
            }
            let copy = ui.button(COPY_SYSTEM_INFO).on_hover_text(
                "Copies Cerno's version and details of this computer for a bug report. They hold \
                 no folder or file names.",
            );
            if show_logs.clicked() {
                Some(Click::ShowLogs)
            } else {
                copy.clicked().then_some(Click::CopySystemInfo)
            }
        })
        .inner
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{click, dialog, is_off, open_at, shown};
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
    fn show_logs_asks_the_window_to_open_the_log_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        let mut harness = with_logs(dialog(Some(file), None, tmp.path().join("cache")));
        assert!(!harness.state().logs_asked);
        click(&mut harness, SHOW_LOGS);
        assert!(std::mem::take(&mut harness.state_mut().logs_asked));
        // Clicked once, asked once.
        harness.run();
        assert!(!harness.state().logs_asked);
    }

    #[test]
    fn copy_system_info_asks_the_window_to_copy_them() {
        let (_tmp, _file, mut harness) = open_at(Section::About, "");
        assert!(!harness.state().copy_asked);
        click(&mut harness, COPY_SYSTEM_INFO);
        assert!(std::mem::take(&mut harness.state_mut().copy_asked));
        harness.run();
        assert!(!harness.state().copy_asked);
    }

    #[test]
    fn with_no_log_file_show_logs_is_off() {
        let (_tmp, _file, harness) = open_at(Section::About, "");
        assert!(is_off(&harness, SHOW_LOGS));
    }

    #[test]
    fn with_no_home_folder_show_logs_still_works() {
        let mut harness = with_logs(dialog(None, None, "/none".into()));
        assert!(!is_off(&harness, SHOW_LOGS));
        click(&mut harness, SHOW_LOGS);
        assert!(harness.state().logs_asked);
    }
}
