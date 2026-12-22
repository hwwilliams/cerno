//! The Marking section of the Settings dialog: the move targets (D-17), and whether marking a photo
//! goes on to the next one (D-18).

use std::path::Path;

use cerno_core::settings::TARGETS;
use cerno_core::{MoveTarget, Settings, TargetProblem};
use eframe::egui;

use super::{Open, SettingsDialog};
use crate::look;

/// The width of the column with the targets' keys.
const KEY_WIDTH: f32 = 24.0;

/// The width of a target's Browse… button, with room to spare.
const BROWSE_WIDTH: f32 = 72.0;

/// The narrowest section that has a target's fields side by side.
const SIDE_BY_SIDE: f32 = 340.0;

/// The section's buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Click {
    /// Picks the folder of this target, counted from 0.
    Browse(usize),
}

impl SettingsDialog {
    pub(super) fn marking_clicked(&mut self, click: Click) {
        let Click::Browse(i) = click;
        let Some(open) = &mut self.open else { return };
        let folder = &mut open.draft.targets[i].folder;
        let from = Some(Path::new(folder.as_str())).filter(|from| from.is_absolute());
        let Some(picked) = (self.pick_folder)(from) else {
            return;
        };
        match picked.to_str() {
            Some(picked) => picked.clone_into(folder),
            None => {
                let why = "Can't use the folder picked, since its name isn't UTF-8 text.";
                open.problem = Some(why.to_owned());
            }
        }
    }
}

/// Takes the spaces around the names and folders typed. One written by hand stays as it is.
pub(super) fn trim_typed(targets: &mut [MoveTarget; TARGETS], saved: &[MoveTarget; TARGETS]) {
    for (target, saved) in targets.iter_mut().zip(saved) {
        for (text, saved) in [
            (&mut target.name, &saved.name),
            (&mut target.folder, &saved.folder),
        ] {
            if text != saved {
                *text = text.trim().to_owned();
            }
        }
    }
}

/// Whether a target in `settings` can't be used.
pub(super) fn has_problem(settings: &Settings) -> bool {
    (0..TARGETS).any(|i| settings.target_problem(i).is_some())
}

/// What to do about `problem`.
fn advice(problem: TargetProblem) -> String {
    match problem {
        TargetProblem::NoFolder => "Type a folder, or pick one.".to_owned(),
        TargetProblem::NotInside => "Name a folder inside the shoot, such as ./picks.".to_owned(),
        TargetProblem::NotFull => "Start the folder with ./, ~/ or /.".to_owned(),
        TargetProblem::SameAs(other) => format!("Target {} has this folder too.", other + 1),
    }
}

/// The field with the name of target `i`.
fn name_field(i: usize) -> egui::Id {
    egui::Id::unique("target name").with(i)
}

impl Open {
    pub(super) fn marking_section(&mut self, ui: &mut egui::Ui) -> Option<Click> {
        ui.label(look::bold_text("Move targets"));
        ui.weak(
            "Keys 1–9 mark a photo for a target. A folder that starts with ./ is inside the shoot. \
             A fixed folder starts with ~/ or /.",
        );
        ui.add_space(8.0);
        let clicked = self.targets(ui);
        if self.targets_listed < TARGETS && ui.button("Add a target").clicked() {
            ui.memory_mut(|memory| memory.request_focus(name_field(self.targets_listed)));
            self.targets_listed += 1;
        }

        ui.add_space(16.0);
        ui.label(look::bold_text("After marking"));
        ui.checkbox(&mut self.draft.go_to_next, "Go to the next photo");
        clicked
    }

    /// The targets up to the last one in use, and those added since the dialog opened. One that is
    /// cleared stays listed until the dialog closes.
    fn targets(&mut self, ui: &mut egui::Ui) -> Option<Click> {
        let in_use = |target: &MoveTarget| !target.is_empty();
        let last = self.draft.targets.iter().rposition(in_use);
        self.targets_listed = self.targets_listed.max(last.map_or(0, |last| last + 1));
        if self.targets_listed == 0 {
            return None;
        }

        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width();
        let side_by_side = width >= SIDE_BY_SIDE;
        let (name_width, folder_width) = if side_by_side {
            let fields = width - KEY_WIDTH - BROWSE_WIDTH - 3.0 * gap;
            (fields * 0.4, fields * 0.6)
        } else {
            let field = width - KEY_WIDTH - gap;
            (field, field)
        };
        if side_by_side {
            ui.horizontal(|ui| {
                for (title, width) in [
                    ("Key", KEY_WIDTH),
                    ("Name", name_width),
                    ("Folder", folder_width),
                ] {
                    let size = egui::vec2(width, ui.text_style_height(&egui::TextStyle::Body));
                    let left = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, left, |ui| {
                        ui.set_min_width(width);
                        ui.weak(title);
                    });
                }
            });
        }

        let mut clicked = None;
        let edited = self.edited();
        for (i, target) in self.draft.targets[..self.targets_listed]
            .iter_mut()
            .enumerate()
        {
            let key = i + 1;
            ui.horizontal_wrapped(|ui| {
                let height = ui.spacing().interact_size.y;
                ui.add_sized([KEY_WIDTH, height], egui::Label::new(key.to_string()));
                for (id, what, text, hint, width) in [
                    (name_field(i), "name", &mut target.name, "Name", name_width),
                    (
                        egui::Id::unique("target folder").with(i),
                        "folder",
                        &mut target.folder,
                        "./folder or ~/path",
                        folder_width,
                    ),
                ] {
                    let field = egui::TextEdit::singleline(text)
                        .id(id)
                        .hint_text(hint)
                        .desired_width(width);
                    let field = look::text_box(ui, field);
                    look::name_for_readers(&field, format!("Target {key} {what}"));
                }
                let browse = ui.button("Browse…");
                look::name_for_readers(&browse, format!("Browse… for target {key}"));
                if browse.clicked() {
                    clicked = Some(Click::Browse(i));
                }
            });
            if let Some(problem) = edited.target_problem(i) {
                ui.horizontal(|ui| {
                    if side_by_side {
                        ui.add_space(KEY_WIDTH + name_width + 2.0 * gap);
                    }
                    look::Warning::new(ui, &advice(problem), ui.available_width()).show(ui);
                });
            }
        }
        clicked
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{click, click_outside, click_save, dialog, shown};
    use super::super::{Section, tests};
    use super::*;

    /// The dialog, open at the Marking section on the settings in `text`, and the file that holds
    /// them.
    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let mut dialog = dialog(Some(file.clone()), None, tmp.path().join("cache"));
        dialog.section = Section::Marking;
        (tmp, file, shown(dialog))
    }

    const THREE: &str = "[marking.targets]\n\
        1 = { name = \"Picks\", folder = \"./picks\" }\n\
        2 = { name = \"Family\", folder = \"./family\" }\n\
        3 = { name = \"Prints\", folder = \"/photos/prints\" }\n";

    /// Types `text` over what the field called `label` holds.
    fn type_in(harness: &mut Harness<'_, SettingsDialog>, label: &str, text: &str) {
        harness.get_by_label(label).focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.key_press(egui::Key::Backspace);
        harness.run();
        if !text.is_empty() {
            harness.get_by_label(label).type_text(text);
            harness.run();
        }
    }

    fn target(name: &str, folder: &str) -> MoveTarget {
        MoveTarget {
            name: name.into(),
            folder: folder.into(),
        }
    }

    fn saved(file: &Path) -> Settings {
        Settings::load(file).unwrap()
    }

    /// How many targets are listed.
    fn listed(harness: &Harness<'_, SettingsDialog>) -> usize {
        let is_listed = |key: &usize| {
            let label = format!("Target {key} name");
            harness.query_by_label(&label).is_some()
        };
        (1..=TARGETS).filter(is_listed).count()
    }

    fn save_is_off(harness: &Harness<'_, SettingsDialog>) -> bool {
        harness.get_by_label("Save").accesskit_node().is_disabled()
    }

    #[test]
    fn targets_are_saved_as_written() {
        let (_tmp, file, mut harness) = open("");
        assert_eq!(listed(&harness), 0);
        click(&mut harness, "Add a target");
        // The keyboard is in the new target's name, and Tab goes on to its folder.
        harness.event(egui::Event::Text("Picks".into()));
        harness.run();
        harness.key_press(egui::Key::Tab);
        harness.run();
        harness.event(egui::Event::Text("./picks".into()));
        harness.run();

        click(&mut harness, "Add a target");
        type_in(&mut harness, "Target 2 name", "Prints");
        harness.state_mut().pick_folder = Box::new(|_| Some("/photos/été/prints".into()));
        click(&mut harness, "Browse… for target 2");

        click(&mut harness, "Add a target");
        type_in(&mut harness, "Target 3 folder", "~/Pictures/Best of");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        let targets = saved(&file).targets;
        assert_eq!(targets[0], target("Picks", "./picks"));
        assert_eq!(targets[1], target("Prints", "/photos/été/prints"));
        assert_eq!(targets[2], target("", "~/Pictures/Best of"));
        assert!(targets[3..].iter().all(MoveTarget::is_empty));
    }

    #[test]
    fn clearing_a_target_leaves_the_numbers_of_the_others() {
        let (_tmp, file, mut harness) = open(THREE);
        for key in [2, 3] {
            type_in(&mut harness, &format!("Target {key} name"), "");
            type_in(&mut harness, &format!("Target {key} folder"), "");
            // The row stays while the dialog is open.
            assert_eq!(listed(&harness), 3);
            click_save(&mut harness);
            let targets = saved(&file).targets;
            assert_eq!(targets[0], target("Picks", "./picks"));
            assert!(targets[1].is_empty());
            assert_eq!(targets[2].is_empty(), key == 3);

            harness.state_mut().open();
            harness.run();
            // The empty one in the middle is listed, and those after the last in use aren't.
            assert_eq!(listed(&harness), if key == 2 { 3 } else { 1 });
        }
    }

    #[test]
    fn targets_can_be_added_up_to_the_last_key() {
        let (_tmp, _file, mut harness) = open(THREE);
        for count in 4..=TARGETS {
            click(&mut harness, "Add a target");
            assert_eq!(listed(&harness), count);
        }
        assert!(harness.query_by_label("Add a target").is_none());
        // Empty ones are nothing to save.
        click_outside(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn a_folder_that_cant_be_used_says_why_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open(THREE);
        for (folder, problem) in [
            ("", "Type a folder, or pick one."),
            ("./", "Name a folder inside the shoot"),
            ("family", "Start the folder with"),
            ("./picks/", "Target 1 has this folder too."),
        ] {
            type_in(&mut harness, "Target 2 folder", folder);
            harness.get_by_label_contains(problem);
            assert!(save_is_off(&harness), "with {folder:?}");
        }
        harness.get_by_label("Target 2 has this folder too.");

        // The other sections show where the problem is.
        click(&mut harness, "Cache");
        assert!(save_is_off(&harness));
        click(&mut harness, "Marking, to be corrected");
        type_in(&mut harness, "Target 2 folder", "./family");
        assert!(!save_is_off(&harness));
        harness.get_by_label("Marking");
    }

    #[test]
    fn a_problem_written_by_hand_is_no_change() {
        let (_tmp, _file, mut harness) = open("[marking.targets]\n1 = { name = \"Picks\" }\n");
        harness.get_by_label_contains("Type a folder");
        assert!(save_is_off(&harness));
        click_outside(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn spaces_around_what_is_typed_are_dropped() {
        let by_hand = "[marking.targets]\n1 = { name = \" Picks \", folder = \"./picks \" }\n";
        let (_tmp, file, mut harness) = open(by_hand);
        click(&mut harness, "Add a target");
        type_in(&mut harness, "Target 2 name", " My family ");
        type_in(&mut harness, "Target 2 folder", " ./family ");
        click_save(&mut harness);
        let targets = saved(&file).targets;
        assert_eq!(targets[0], target(" Picks ", "./picks "));
        assert_eq!(targets[1], target("My family", "./family"));
    }

    #[test]
    fn going_to_the_next_photo_can_be_turned_off_and_on() {
        let (_tmp, file, mut harness) = open("");
        for on in [false, true] {
            click(&mut harness, "Go to the next photo");
            click_save(&mut harness);
            assert_eq!(saved(&file).go_to_next, on);
            harness.state_mut().open();
            harness.run();
        }
    }

    #[test]
    fn a_target_changed_by_hand_while_the_dialog_is_open_stays() {
        let (_tmp, file, mut harness) = open(THREE);
        let by_hand = THREE.replace("./picks", "./best").replace("Family", "Us");
        fs::write(&file, by_hand).unwrap();
        type_in(&mut harness, "Target 2 folder", "./us");
        click_save(&mut harness);
        let targets = saved(&file).targets;
        assert_eq!(targets[0], target("Picks", "./best"));
        assert_eq!(targets[1], target("Us", "./us"));
    }

    #[test]
    fn browse_starts_at_the_targets_folder_when_it_is_a_full_path() {
        let (_tmp, _file, mut harness) = open(THREE);
        for (key, start) in [(1, None), (3, Some(PathBuf::from("/photos/prints")))] {
            harness.state_mut().pick_folder = Box::new(move |from| {
                assert_eq!(from.map(Path::to_path_buf), start);
                None
            });
            click(&mut harness, &format!("Browse… for target {key}"));
        }
        // Nothing picked is nothing changed.
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_picked_that_isnt_utf8_says_so() {
        use std::os::unix::ffi::OsStrExt;
        let (_tmp, _file, mut harness) = open(THREE);
        let picked = std::ffi::OsStr::from_bytes(b"/photos/caf\xe9");
        harness.state_mut().pick_folder = Box::new(move |_| Some(picked.into()));
        click(&mut harness, "Browse… for target 1");
        harness.get_by_label_contains("isn't UTF-8 text");
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[test]
    fn in_a_small_window_every_control_can_be_reached() {
        let (_tmp, _file, mut harness) = open(THREE);
        for width in [900.0, 600.0, 400.0] {
            harness.set_size([width, 600.0].into());
            harness.run();
            for label in ["Target 1 name", "Target 1 folder", "Browse… for target 1"] {
                let rect = harness.get_by_label(label).rect();
                assert!(rect.right() < width - 16.0, "{label} at {width}: {rect:?}");
                assert!(rect.width() > 40.0, "{label} at {width}: {rect:?}");
            }
        }
    }

    #[test]
    fn with_no_home_folder_nothing_can_be_changed() {
        let mut dialog = tests::dialog(None, None, "/none".into());
        dialog.section = Section::Marking;
        let harness = shown(dialog);
        for label in ["Add a target", "Go to the next photo"] {
            let node = harness.get_by_label(label);
            assert!(node.accesskit_node().is_disabled(), "{label}");
        }
    }
}
