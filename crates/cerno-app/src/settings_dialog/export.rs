//! The Export section of the Settings dialog: the folder export starts with (D-45), how it names
//! files, and whether repeated names get a number (D-46).

use cerno_core::{FolderProblem, PatternProblem, Settings};
use eframe::egui;

use super::{BROWSE_WIDTH, Open, SettingsDialog, pick_into, typed_field};
use crate::look;

/// The field for the output folder.
pub(crate) const FOLDER: &str = "Output folder";

/// The field for the file-name pattern.
pub(crate) const PATTERN: &str = "File names";

/// The switch for numbering repeated names.
const NUMBER: &str = "Add a number to the end when file names repeat";

/// The section's buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Click {
    /// Picks the output folder.
    Browse,
}

impl SettingsDialog {
    pub(super) fn export_clicked(&mut self, click: Click) {
        let Click::Browse = click;
        let Some(open) = &mut self.open else { return };
        if pick_into(&self.pick_folder, &mut open.draft.export_folder) {
            open.typed.remove(&field_id(FOLDER));
        }
    }
}

/// Whether something in the Export section of `settings` can't be used.
pub(super) fn has_problem(settings: &Settings) -> bool {
    settings.export_folder_problem().is_some()
        || settings.pattern_problem().is_some()
        || settings
            .presets
            .iter()
            .any(|preset| preset.problem().is_some())
}

/// What to do about `problem` with the output folder.
pub(crate) fn folder_advice(problem: FolderProblem) -> &'static str {
    match problem {
        FolderProblem::Empty => "Type a folder, or pick one.",
        FolderProblem::NotText => {
            "The folder's name has a character Cerno can't save. Pick another folder."
        }
        FolderProblem::NotInside => {
            "Name a folder inside the photo's own folder, such as ./export."
        }
        FolderProblem::NotFull => "Start the folder with ./, ~/ or /.",
    }
}

/// What to do about `problem` with the file-name pattern.
pub(crate) fn pattern_advice(problem: &PatternProblem) -> String {
    match problem {
        PatternProblem::Empty => "Type a pattern, such as {name}_{preset}.".to_owned(),
        PatternProblem::Character('/') => "A file name can't hold /. Take it out.".to_owned(),
        PatternProblem::Character(_) => {
            "The pattern has a character a file name can't hold. Take it out.".to_owned()
        }
        PatternProblem::Unknown(tag) if tag == "}" => "Put a { before the }.".to_owned(),
        PatternProblem::Unknown(tag) if !tag.ends_with('}') => format!("Close {tag} with a }}."),
        PatternProblem::Unknown(tag) => {
            format!("Cerno doesn't know {tag}. Use {{name}}, {{preset}}, {{date}} or {{n}}.")
        }
    }
}

/// The field that holds the output folder or the file-name pattern, whichever `label` says.
pub(super) fn field_id(label: &str) -> egui::Id {
    egui::Id::unique("export").with(label)
}

impl Open {
    pub(super) fn export_section(&mut self, ui: &mut egui::Ui, can_save: bool) -> Option<Click> {
        if !can_save {
            ui.disable();
        }
        let edited = self.edited();
        let mut clicked = None;
        ui.label(look::bold_text("Size presets"));
        ui.weak(
            "Long side sets the resolution: how many pixels the photo has. Quality sets the JPEG \
             compression: how much detail is thrown away to make the file smaller. Max MB lowers \
             the quality until the file fits.",
        );
        ui.add_space(8.0);
        self.preset_rows(ui, &edited.presets);

        ui.add_space(16.0);
        ui.label(look::bold_text("Where and how files are saved"));
        ui.weak("The export dialog starts with these.");
        ui.add_space(8.0);
        let title = ui.label(FOLDER);
        ui.horizontal_wrapped(|ui| {
            let gap = ui.spacing().item_spacing.x;
            let width = (ui.available_width() - BROWSE_WIDTH - gap).max(80.0);
            let ids = (title.id, field_id(FOLDER));
            let folder = &mut self.draft.export_folder;
            typed_field(
                ui,
                &mut self.typed,
                ids,
                folder,
                "./export or ~/path",
                width,
            );
            let browse = ui.button("Browse…");
            look::name_for_readers(&browse, "Browse… for the output folder".to_owned());
            if browse.clicked() {
                clicked = Some(Click::Browse);
            }
        });
        ui.weak("./ means inside each photo's own folder. A fixed folder starts with ~/ or /.");
        if let Some(problem) = edited.export_folder_problem() {
            look::Warning::new(ui, folder_advice(problem), ui.available_width()).show(ui);
        }

        ui.add_space(8.0);
        let ids = (ui.label(PATTERN).id, field_id(PATTERN));
        let pattern = &mut self.draft.name_pattern;
        let width = ui.available_width();
        typed_field(ui, &mut self.typed, ids, pattern, "{name}_{preset}", width);
        ui.weak("Text and tags: {name}, {preset}, {date} and {n}.");
        if let Some(problem) = edited.pattern_problem() {
            look::Warning::new(ui, &pattern_advice(&problem), ui.available_width()).show(ui);
        }
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.number_repeated_names, NUMBER);
        ui.weak("When this is off, two photos that would get the same name stop the export.");
        clicked
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use egui_kittest::kittest::Queryable;

    use super::super::Section;
    use super::super::tests::{
        click, click_save, dialog, is_off, open_at, shown, switch_is_kept, type_in,
    };
    use super::*;

    fn saved(file: &Path) -> Settings {
        Settings::load(file).unwrap()
    }

    #[test]
    fn the_folder_and_pattern_are_saved_as_typed() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        type_in(&mut harness, FOLDER, " ~/Exports ");
        type_in(&mut harness, PATTERN, "{date}_{name} ");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        let settings = saved(&file);
        assert_eq!(settings.export_folder, "~/Exports");
        assert_eq!(settings.name_pattern, "{date}_{name}");
    }

    #[test]
    fn a_folder_or_pattern_that_cant_be_used_says_why_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, "");
        for (label, text, problem) in [
            (FOLDER, "", "Type a folder, or pick one."),
            (FOLDER, "./../out", "inside the photo's own folder"),
            (FOLDER, "export", "Start the folder with"),
            (PATTERN, "", "Type a pattern"),
            (PATTERN, "a/{name}", "can't hold /"),
            (PATTERN, "{size}", "Cerno doesn't know {size}."),
            (PATTERN, "{name", "Close {name with a }."),
            (PATTERN, "name}", "Put a { before the }."),
        ] {
            type_in(&mut harness, label, text);
            harness.get_by_label_contains(problem);
            assert!(is_off(&harness, "Save"), "with {text:?}");
            let fixed = if label == FOLDER {
                "./export"
            } else {
                "{name}"
            };
            type_in(&mut harness, label, fixed);
            assert!(!is_off(&harness, "Save"), "after {text:?}");
        }

        // The other sections show where the problem is.
        type_in(&mut harness, PATTERN, "");
        click(&mut harness, "Cache");
        assert!(is_off(&harness, "Save"));
        click(&mut harness, "Export, to be corrected");
        harness.get_by_label_contains("Type a pattern");
    }

    #[test]
    fn spaces_written_by_hand_stay() {
        let text = "[export]\nfolder = \"./out \"\nname_pattern = \"{n} \"\n";
        let (_tmp, file, mut harness) = open_at(Section::Export, text);
        click(&mut harness, NUMBER);
        click_save(&mut harness);
        let settings = saved(&file);
        assert_eq!(settings.export_folder, "./out ");
        assert_eq!(settings.name_pattern, "{n} ");
    }

    #[test]
    fn a_folder_picked_keeps_a_space_at_its_end() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        harness.state_mut().pick_folder = Box::new(|_| Some("/photos/out ".into()));
        type_in(&mut harness, FOLDER, "./best");
        click(&mut harness, "Browse… for the output folder");
        click_save(&mut harness);
        assert_eq!(saved(&file).export_folder, "/photos/out ");
    }

    #[test]
    fn a_pattern_broken_by_hand_is_shown_after_the_save() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        fs::write(&file, "[export]\nname_pattern = \"{size}\"\n").unwrap();
        type_in(&mut harness, FOLDER, "./out");
        click_save(&mut harness);
        assert_eq!(saved(&file).export_folder, "./out");
        harness.get_by_label_contains("changed by hand");
        harness.get_by_label_contains("Cerno doesn't know {size}.");
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[test]
    fn the_photos_own_folder_can_be_the_output_folder() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        type_in(&mut harness, FOLDER, "./");
        click_save(&mut harness);
        assert_eq!(saved(&file).export_folder, "./");
    }

    #[test]
    fn numbering_repeated_names_can_be_turned_off_and_on() {
        switch_is_kept(Section::Export, NUMBER, true, |settings| {
            settings.number_repeated_names
        });
    }

    #[test]
    fn browse_picks_the_folder_starting_at_the_one_there() {
        let (_tmp, file, mut harness) =
            open_at(Section::Export, "[export]\nfolder = \"/photos/out\"\n");
        harness.state_mut().pick_folder = Box::new(|from| {
            assert_eq!(from, Some(Path::new("/photos/out")));
            Some("/photos/été/out".into())
        });
        click(&mut harness, "Browse… for the output folder");
        click_save(&mut harness);
        assert_eq!(saved(&file).export_folder, "/photos/été/out");

        // A second / after ~ changes nothing, as in a save.
        harness.state_mut().open();
        harness.run();
        type_in(&mut harness, FOLDER, "~//Exports");
        let home = std::env::home_dir().map(|home| home.join("Exports"));
        harness.state_mut().pick_folder = Box::new(move |from| {
            assert_eq!(from.map(Path::to_path_buf), home);
            None
        });
        click(&mut harness, "Browse… for the output folder");
    }

    #[test]
    fn a_value_changed_by_hand_while_the_dialog_is_open_stays() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        fs::write(&file, "[export]\nname_pattern = \"{n}\"\n").unwrap();
        type_in(&mut harness, FOLDER, "./out");
        click_save(&mut harness);
        let settings = saved(&file);
        assert_eq!(settings.export_folder, "./out");
        assert_eq!(settings.name_pattern, "{n}");
    }

    #[test]
    fn in_a_small_window_every_control_can_be_reached() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, "");
        for width in [900.0, 600.0, 400.0] {
            harness.set_size([width, 600.0].into());
            harness.run();
            for label in [FOLDER, "Browse… for the output folder", PATTERN] {
                let rect = harness.get_by_label(label).rect();
                assert!(rect.right() < width - 16.0, "{label} at {width}: {rect:?}");
                assert!(rect.width() > 40.0, "{label} at {width}: {rect:?}");
            }
        }
    }

    #[test]
    fn with_no_home_folder_nothing_can_be_changed() {
        let mut dialog = dialog(None, None, "/none".into());
        dialog.section = Section::Export;
        let harness = shown(dialog);
        for label in [FOLDER, PATTERN, NUMBER, "Browse… for the output folder"] {
            assert!(is_off(&harness, label), "{label}");
        }
    }
}
