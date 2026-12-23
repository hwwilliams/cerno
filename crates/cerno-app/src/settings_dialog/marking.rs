//! The Marking section of the Settings dialog: the move targets (D-17), whether marking a photo goes on
//! to the next one (D-18), and how a photo marked for delete shows (D-111).

use std::path::PathBuf;

use cerno_core::settings::TARGETS;
use cerno_core::{DeleteMark, MoveTarget, Settings, TargetProblem};
use eframe::egui;

use super::{Open, SettingsDialog};
use crate::{list, look};

/// The width of the column with the targets' keys.
const KEY_WIDTH: f32 = 24.0;

/// The width of a target's Browse… button, with room to spare.
const BROWSE_WIDTH: f32 = 72.0;

/// The narrowest section that has a target's fields side by side.
const SIDE_BY_SIDE: f32 = 340.0;

/// What the section calls `mark`.
fn name(mark: DeleteMark) -> &'static str {
    match mark {
        DeleteMark::Dot => "A red dot in its corner",
        DeleteMark::Cross => "A red cross over the photo",
    }
}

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
        let from = match folder.strip_prefix("~/") {
            Some(rest) => std::env::home_dir().map(|home| home.join(rest)),
            None => Some(PathBuf::from(folder.as_str())),
        };
        let from = from.filter(|from| from.is_absolute());
        if let Some(picked) = (self.pick_folder)(from.as_deref()) {
            // A name that isn't UTF-8 text gets a sign that `target_problem` finds.
            *folder = picked.to_string_lossy().into_owned();
            open.typed.remove(&field_id(i, "folder"));
        }
    }
}

/// Whether a target in `settings` can't be used.
pub(super) fn has_problem(settings: &Settings) -> bool {
    (0..TARGETS).any(|i| settings.target_problem(i, list::home()).is_some())
}

/// What to do about `problem`.
fn advice(problem: TargetProblem) -> String {
    match problem {
        TargetProblem::NoFolder => "Type a folder, or pick one.".to_owned(),
        TargetProblem::BadCharacter => {
            "The folder's name has a character Cerno can't save. Pick another folder.".to_owned()
        }
        TargetProblem::NotInside => "Name a folder inside the shoot, such as ./picks.".to_owned(),
        TargetProblem::NotFull => "Start the folder with ./, ~/ or /.".to_owned(),
        TargetProblem::SameAs(other) => format!("Target {} has this folder too.", other + 1),
    }
}

/// The field that holds the name or the folder of target `i`, whichever `what` says.
fn field_id(i: usize, what: &str) -> egui::Id {
    egui::Id::unique("target").with((i, what))
}

impl Open {
    /// Drops the spaces around the names and folders typed. One picked, or written by hand, keeps
    /// its own.
    pub(super) fn trim_typed(&self, targets: &mut [MoveTarget; TARGETS]) {
        for (i, target) in targets.iter_mut().enumerate() {
            for (what, text) in [("name", &mut target.name), ("folder", &mut target.folder)] {
                if self.typed.contains(&field_id(i, what)) {
                    *text = text.trim().to_owned();
                }
            }
        }
    }

    pub(super) fn marking_section(&mut self, ui: &mut egui::Ui, can_save: bool) -> Option<Click> {
        if !can_save {
            ui.disable();
        }
        ui.label(look::bold_text("Move targets"));
        ui.weak(
            "Keys 1–9 mark a photo for a target. A folder that starts with ./ is inside the shoot. \
             A fixed folder starts with ~/ or /.",
        );
        ui.add_space(8.0);
        let clicked = self.targets(ui);
        if self.targets_listed < TARGETS && ui.button("Add a target").clicked() {
            ui.memory_mut(|memory| memory.request_focus(field_id(self.targets_listed, "name")));
            self.targets_listed += 1;
        }

        ui.add_space(16.0);
        ui.label(look::bold_text("After marking"));
        look::checkbox(ui, &mut self.draft.go_to_next, "Go to the next photo");

        ui.add_space(16.0);
        ui.label(look::bold_text("A photo marked for delete shows"));
        for mark in DeleteMark::ALL {
            look::radio(ui, &mut self.draft.delete_mark, mark, name(mark));
        }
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
            (width - KEY_WIDTH - gap, width)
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
        let targets = self.draft.targets.iter_mut().take(self.targets_listed);
        for (i, target) in targets.enumerate() {
            let key = i + 1;
            ui.horizontal_wrapped(|ui| {
                let height = ui.spacing().interact_size.y;
                ui.add_sized([KEY_WIDTH, height], egui::Label::new(key.to_string()));
                for (what, text, hint, width) in [
                    ("name", &mut target.name, "Name", name_width),
                    (
                        "folder",
                        &mut target.folder,
                        "./folder or ~/path",
                        folder_width,
                    ),
                ] {
                    let id = field_id(i, what);
                    let field = egui::TextEdit::singleline(text)
                        .id(id)
                        .hint_text(hint)
                        .desired_width(width);
                    let field = look::text_box(ui, field);
                    look::name_for_readers(&field, format!("Target {key} {what}"));
                    if field.changed() {
                        self.typed.insert(id);
                    }
                }
                let browse = ui.button("Browse…");
                look::name_for_readers(&browse, format!("Browse… for target {key}"));
                if browse.clicked() {
                    clicked = Some(Click::Browse(i));
                }
            });
            if let Some(problem) = edited.target_problem(i, list::home()) {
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
    use std::path::Path;

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::Section;
    use super::super::tests::{
        click, click_outside, click_save, dialog, is_off, is_ticked, open_at, shown, type_in,
    };
    use super::*;

    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        open_at(Section::Marking, text)
    }

    const THREE: &str = "[marking.targets]\n\
        1 = { name = \"Picks\", folder = \"./picks\" }\n\
        2 = { name = \"Family\", folder = \"./family\" }\n\
        3 = { name = \"Prints\", folder = \"/photos/prints\" }\n";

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
            assert!(is_off(&harness, "Save"), "with {folder:?}");
        }
        harness.get_by_label("Target 2 has this folder too.");

        // The other sections show where the problem is.
        click(&mut harness, "Cache");
        assert!(is_off(&harness, "Save"));
        click(&mut harness, "Marking, to be corrected");
        type_in(&mut harness, "Target 2 folder", "./family");
        assert!(!is_off(&harness, "Save"));
        harness.get_by_label("Marking");
    }

    #[test]
    fn a_problem_written_by_hand_is_no_change() {
        let (_tmp, _file, mut harness) = open("[marking.targets]\n1 = { name = \"Picks\" }\n");
        harness.get_by_label_contains("Type a folder");
        assert!(is_off(&harness, "Save"));
        click_outside(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn spaces_around_what_is_typed_are_dropped() {
        let by_hand = "[marking.targets]\n1 = { name = \" Picks \", folder = \"./picks \" }\n";
        let (_tmp, file, mut harness) = open(by_hand);
        click(&mut harness, "Add a target");
        type_in(&mut harness, "Target 2 name", "family ");
        // One key at a time, from the start of the field.
        harness.key_press(egui::Key::Home);
        for key in [" ", "M", "y", " "] {
            harness.event(egui::Event::Text(key.into()));
            harness.run();
        }
        type_in(&mut harness, "Target 2 folder", " ./family ");
        assert!(!is_off(&harness, "Save"));
        click_save(&mut harness);
        let targets = saved(&file).targets;
        assert_eq!(targets[0], target(" Picks ", "./picks "));
        assert_eq!(targets[1], target("My family", "./family"));
    }

    #[test]
    fn a_folder_picked_keeps_a_space_at_its_end() {
        let (_tmp, file, mut harness) = open(THREE);
        harness.state_mut().pick_folder = Box::new(|_| Some("/photos/best ".into()));
        // The field is typed in before, and has the keyboard focus before and after.
        type_in(&mut harness, "Target 1 folder", "./best");
        click(&mut harness, "Browse… for target 1");
        harness.get_by_label("Target 1 folder").focus();
        harness.run();
        click_save(&mut harness);
        assert_eq!(saved(&file).targets[0].folder, "/photos/best ");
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
    fn how_a_photo_marked_for_delete_shows_can_be_picked() {
        let (_tmp, file, mut harness) = open("");
        let on = |harness: &_| DeleteMark::ALL.map(|mark| is_ticked(harness, name(mark)));
        assert_eq!(on(&harness), [true, false], "it's a dot by default");
        for (picked, expected) in [
            (DeleteMark::Cross, [false, true]),
            (DeleteMark::Dot, [true, false]),
        ] {
            click(&mut harness, name(picked));
            click_save(&mut harness);
            assert_eq!(saved(&file).delete_mark, picked);
            harness.state_mut().open();
            harness.run();
            assert_eq!(on(&harness), expected);
        }
    }

    #[test]
    fn a_checkbox_and_a_choice_have_an_outline() {
        let _turn = crate::graphics_turn::wait();
        // Neither is on, since a tick has pixels like the outline's.
        let (_tmp, _file, mut harness) = open("[marking]\ngo_to_next = false\n");
        for label in ["Go to the next photo", name(DeleteMark::Cross)] {
            let row = harness.get_by_label(label).rect();
            let image = harness.render().unwrap();
            // The box or circle is 14 points wide, at the left of the row.
            let (left, middle) = (row.left() as u32, row.center().y as u32);
            let near = |pixel: &[u8; 4]| pixel[0].abs_diff(look::EDGE.r()) < 32;
            let pixels = (left..left + 14)
                .flat_map(|x| (middle - 7..middle + 7).map(move |y| (x, y)))
                .map(|(x, y)| image.get_pixel(x, y).0);
            let count = pixels.filter(near).count();
            assert!(count > 10, "{label}: {count}");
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
    fn a_clash_with_a_target_changed_by_hand_is_shown_after_the_save() {
        let (_tmp, file, mut harness) = open(THREE);
        fs::write(&file, THREE.replace("./picks", "./best")).unwrap();
        type_in(&mut harness, "Target 2 folder", "./best");
        click_save(&mut harness);
        assert_eq!(saved(&file).targets[1].folder, "./best");
        harness.get_by_label_contains("changed by hand");
        harness.get_by_label("Target 2 has this folder too.");
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[test]
    fn browse_starts_at_the_targets_folder_when_it_is_a_full_path() {
        let four = format!("{THREE}4 = {{ folder = \"~/Best\" }}\n");
        let (_tmp, _file, mut harness) = open(&four);
        let home = std::env::home_dir().map(|home| home.join("Best"));
        for (key, start) in [(1, None), (3, Some("/photos/prints".into())), (4, home)] {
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
    fn a_folder_picked_that_isnt_utf8_cant_be_saved() {
        use std::os::unix::ffi::OsStrExt;
        let (_tmp, _file, mut harness) = open(THREE);
        let picked = std::ffi::OsStr::from_bytes(b"/photos/caf\xe9");
        harness.state_mut().pick_folder = Box::new(move |_| Some(picked.into()));
        // The test's fonts have no sign for the part that isn't text, so it isn't drawn.
        harness.state_mut().marking_clicked(Click::Browse(0));
        let edited = harness.state().open.as_ref().unwrap().edited();
        assert_eq!(
            edited.target_problem(0, None),
            Some(TargetProblem::BadCharacter)
        );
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
        let mut dialog = dialog(None, None, "/none".into());
        dialog.section = Section::Marking;
        let harness = shown(dialog);
        for label in [
            "Add a target",
            "Go to the next photo",
            name(DeleteMark::Cross),
        ] {
            assert!(is_off(&harness, label), "{label}");
        }
    }
}
