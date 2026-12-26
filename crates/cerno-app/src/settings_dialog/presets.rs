//! The size presets in the Export section of the Settings dialog: each with a name, a long side, a
//! JPEG quality and a maximum file size (D-48, D-49).

use cerno_core::{Preset, PresetProblem};
use eframe::egui;

use super::Open;
use crate::look;

/// The number fields: long side, quality and maximum size. Each has its title over the list, its
/// title beside it, and its least width.
const NUMBERS: [(&str, &str, f32); 3] = [
    ("Long side (px, 0 = full)", "Long side", 64.0),
    ("Quality", "Quality", 56.0),
    ("Max MB", "Max MB", 64.0),
];

/// The buttons of a preset's row.
const BUTTONS: [&str; 3] = ["Up", "Down", "Remove"];

/// The narrowest name field that a preset's line can hold. A narrower window puts the numbers on a
/// line of their own.
const LEAST_NAME: f32 = 120.0;

/// A preset as the dialog shows it, with its numbers as typed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    /// Stays with the row when it moves, so that its fields keep their state and whether they were
    /// typed in.
    key: u64,
    name: String,
    long_side: String,
    quality: String,
    max_mb: String,
}

impl Row {
    fn new(key: u64, preset: &Preset) -> Row {
        let [long_side, quality, max_mb] = typed_numbers(preset);
        Row {
            key,
            name: preset.name.clone(),
            long_side,
            quality,
            max_mb,
        }
    }

    /// The preset the row holds, with `name` for its name. A number that can't be read is 0, and
    /// `problem` says so.
    fn preset(&self, name: String) -> Preset {
        fn read<T: TryFrom<i64> + Default>(text: &str) -> T {
            whole(text).flatten().unwrap_or_default()
        }
        Preset {
            name,
            long_side: read(&self.long_side),
            quality: read(&self.quality),
            max_mb: read(&self.max_mb),
        }
    }

    /// What's wrong with the numbers as typed. None when each can be read.
    fn number_problem(&self) -> Option<Problem> {
        if whole::<u32>(&self.long_side).is_none() {
            Some(Problem::LongSide)
        } else if whole::<u32>(&self.quality).flatten().is_none() {
            Some(Problem::Preset(PresetProblem::Quality))
        } else if whole::<u64>(&self.max_mb).is_none() {
            Some(Problem::MaxMb)
        } else {
            None
        }
    }
}

/// The whole number in `text`, with the spaces around it left out. Some(None) when it's empty,
/// and None when it isn't a whole number that `T` and the file can hold.
fn whole<T: TryFrom<i64>>(text: &str) -> Option<Option<T>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    // The file's numbers are signed.
    T::try_from(text.parse::<i64>().ok()?).ok().map(Some)
}

/// Why a preset's row can't be saved.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Problem {
    LongSide,
    MaxMb,
    Preset(PresetProblem),
}

/// What to do about `problem`.
fn advice(problem: Problem) -> &'static str {
    match problem {
        Problem::LongSide => "Type the long side as a whole number of pixels, or 0 for full size.",
        Problem::MaxMb => "Type the most MB as a whole number, or leave it empty for no limit.",
        Problem::Preset(PresetProblem::NoName) => "Give the preset a name.",
        Problem::Preset(PresetProblem::Character('/')) => {
            "File names hold the preset's name, so it can't hold /. Take it out."
        }
        Problem::Preset(PresetProblem::Character(_)) => {
            "The name has a character a file name can't hold. Take it out."
        }
        Problem::Preset(PresetProblem::Quality) => "Type a quality from 50 to 100.",
    }
}

/// The preset called `name`, with its long side, quality and maximum MB as typed. Gives what to do
/// about the first problem when it can't be used.
pub(crate) fn typed_preset(
    name: &str,
    [long_side, quality, max_mb]: [&str; 3],
) -> Result<Preset, &'static str> {
    let row = Row {
        key: 0,
        name: name.to_owned(),
        long_side: long_side.to_owned(),
        quality: quality.to_owned(),
        max_mb: max_mb.to_owned(),
    };
    let preset = row.preset(name.to_owned());
    match row
        .number_problem()
        .or(preset.problem().map(Problem::Preset))
    {
        Some(problem) => Err(advice(problem)),
        None => Ok(preset),
    }
}

/// The long side, quality and maximum MB of `preset`, as the fields show them. The maximum is empty
/// for no limit.
pub(crate) fn typed_numbers(preset: &Preset) -> [String; 3] {
    let max_mb = match preset.max_mb {
        0 => String::new(),
        mb => mb.to_string(),
    };
    [
        preset.long_side.to_string(),
        preset.quality.to_string(),
        max_mb,
    ]
}

/// What to do about `problem` with a preset that Settings has.
pub(crate) fn preset_advice(problem: PresetProblem) -> &'static str {
    advice(Problem::Preset(problem))
}

/// The field in the row with `key` that holds `what`: its name or one of its numbers.
fn field_id(key: u64, what: &str) -> egui::Id {
    egui::Id::unique("preset").with((key, what))
}

/// A change to the list, from a row's buttons.
enum Change {
    Up(usize),
    Down(usize),
    Remove(usize),
}

impl Open {
    /// Rows for `presets`, in place of those the dialog has.
    pub(super) fn show_presets(&mut self, presets: &[Preset]) {
        self.rows = presets.iter().map(|p| self.new_row(p)).collect();
    }

    fn new_row(&mut self, preset: &Preset) -> Row {
        self.next_row += 1;
        Row::new(self.next_row, preset)
    }

    /// The presets as the rows have them. A name typed is saved without the spaces around it.
    pub(super) fn presets(&self) -> Vec<Preset> {
        let preset = |row: &Row| {
            let mut name = row.name.clone();
            self.trim_if_typed(field_id(row.key, "name"), &mut name);
            row.preset(name)
        };
        self.rows.iter().map(preset).collect()
    }

    /// Whether a row has a number that can't be read.
    pub(super) fn has_number_problem(&self) -> bool {
        self.rows.iter().any(|row| row.number_problem().is_some())
    }

    /// The list of presets, with a button to add one. `presets` are the presets the rows hold. On
    /// a wide window each preset is one line under a line of titles. On a narrow one its numbers go
    /// on a line of their own, each with its title.
    pub(super) fn preset_rows(&mut self, ui: &mut egui::Ui, presets: &[Preset]) {
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width();
        let body = egui::TextStyle::Body;
        let numbers =
            NUMBERS.map(|(title, _, least)| least.max(look::text_width(ui, title, body.clone())));
        let buttons: f32 = BUTTONS
            .map(|text| look::button_width(ui, text) + gap)
            .iter()
            .sum();
        let name_width = width - numbers.iter().map(|w| w + gap).sum::<f32>() - buttons;
        let one_line = name_width >= LEAST_NAME;
        if one_line && !self.rows.is_empty() {
            let titles = NUMBERS.iter().map(|(title, ..)| *title).zip(numbers);
            super::title_row(ui, std::iter::once(("Name", name_width)).chain(titles));
        }

        let mut change = None;
        let count = self.rows.len();
        for (i, row) in self.rows.iter_mut().enumerate() {
            let n = i + 1;
            // The row's buttons keep their ids, and so the keyboard focus, when the row moves.
            let scope =
                egui::UiBuilder::new().scope_id(egui::Id::unique("preset row").with(row.key));
            ui.scope_builder(scope, |ui| {
                let typed = &mut self.typed;
                let mut field =
                    |ui: &mut egui::Ui, what: &str, text: &mut String, hint: &str, width| {
                        let id = field_id(row.key, what);
                        let name = format!("Preset {n} {what}");
                        super::list_field(ui, typed, id, text, hint, width, name);
                    };
                let mut buttons = |ui: &mut egui::Ui| {
                    let changes = [
                        (i > 0, format!("Move preset {n} up"), Change::Up(i)),
                        (n < count, format!("Move preset {n} down"), Change::Down(i)),
                        (true, format!("Remove preset {n}"), Change::Remove(i)),
                    ];
                    for (text, (on, name, what)) in BUTTONS.into_iter().zip(changes) {
                        let button = ui.add_enabled(on, egui::Button::new(text));
                        look::name_for_readers(&button, name);
                        if button.clicked() {
                            change = Some((what, button.has_focus()));
                        }
                    }
                };
                let number_fields = [
                    ("long side", &mut row.long_side, "0"),
                    ("quality", &mut row.quality, "50–100"),
                    ("maximum MB", &mut row.max_mb, "none"),
                ];
                if one_line {
                    ui.horizontal(|ui| {
                        field(ui, "name", &mut row.name, "Name", name_width);
                        for ((what, text, hint), width) in number_fields.into_iter().zip(numbers) {
                            field(ui, what, text, hint, width);
                        }
                        buttons(ui);
                    });
                } else {
                    if i > 0 {
                        ui.add_space(ui.spacing().item_spacing.y);
                    }
                    field(ui, "name", &mut row.name, "Name", width);
                    ui.horizontal_wrapped(|ui| {
                        for ((what, text, hint), (_, title, least)) in
                            number_fields.into_iter().zip(NUMBERS)
                        {
                            // A title moves to the next line with its field.
                            let needs = look::text_width(ui, title, body.clone()) + gap + least;
                            let size = egui::vec2(needs, ui.spacing().interact_size.y);
                            let left = egui::Layout::left_to_right(egui::Align::Center);
                            ui.allocate_ui_with_layout(size, left, |ui| {
                                ui.weak(title);
                                field(ui, what, text, hint, least);
                            });
                        }
                    });
                    ui.horizontal(buttons);
                }
                // The problems go in the order of the fields.
                let problem = match presets[i].problem() {
                    Some(name @ (PresetProblem::NoName | PresetProblem::Character(_))) => {
                        Some(Problem::Preset(name))
                    }
                    other => row.number_problem().or(other.map(Problem::Preset)),
                };
                if let Some(problem) = problem {
                    look::Warning::new(ui, advice(problem), ui.available_width()).show(ui);
                }
            });
        }
        match change {
            Some((Change::Up(i), _)) => self.rows.swap(i - 1, i),
            Some((Change::Down(i), _)) => self.rows.swap(i, i + 1),
            Some((Change::Remove(i), had_focus)) => {
                self.rows.remove(i);
                let next = super::row_after_removed(&self.rows, i).filter(|_| had_focus);
                if let Some(row) = next {
                    ui.memory_mut(|memory| memory.request_focus(field_id(row.key, "name")));
                }
            }
            None => {}
        }

        if ui.button("Add a preset").clicked() {
            let row = self.new_row(&Preset::default());
            let row = Row {
                quality: String::new(),
                ..row
            };
            ui.memory_mut(|memory| memory.request_focus(field_id(row.key, "name")));
            self.rows.push(row);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use cerno_core::Settings;
    use egui_kittest::kittest::Queryable;

    use super::super::Section;
    use super::super::tests::{click, click_save, is_off, open_at, type_in, value};
    use super::*;

    fn saved(file: &Path) -> Vec<Preset> {
        Settings::load(file).unwrap().presets
    }

    fn names(presets: &[Preset]) -> Vec<&str> {
        presets.iter().map(|p| p.name.as_str()).collect()
    }

    const TWO: &str = "[[export.presets]]\nname = \"Big\"\nlong_side = 6000\nquality = 90\n\n\
                       [[export.presets]]\nname = \"Small\"\nlong_side = 1000\nquality = 80\n\
                       max_mb = 2\n";

    #[test]
    fn a_preset_added_is_saved_with_what_was_typed() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        click(&mut harness, "Add a preset");
        // The new row's name has the keyboard focus.
        harness.get_by_label("Preset 3 name").type_text(" Web ");
        harness.run();
        type_in(&mut harness, "Preset 3 long side", "1600");
        type_in(&mut harness, "Preset 3 quality", " 75 ");
        click_save(&mut harness);
        let presets = saved(&file);
        assert_eq!(presets.len(), 3);
        assert_eq!(presets[2], Preset::new("Web", 1600, 75, 0));
        assert_eq!(presets[1], Preset::new("Small", 1000, 80, 2));
    }

    #[test]
    fn presets_moved_and_removed_are_saved_in_their_new_order() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        assert!(is_off(&harness, "Move preset 1 up"));
        assert!(is_off(&harness, "Move preset 6 down"));
        click(&mut harness, "Move preset 1 down");
        click(&mut harness, "Move preset 6 up");
        click(&mut harness, "Remove preset 3");
        click_save(&mut harness);
        let presets = saved(&file);
        assert_eq!(
            names(&presets),
            ["Full size", "24 MP", "4K", "Instagram", "Share"]
        );
    }

    #[test]
    fn a_preset_moved_by_keyboard_keeps_the_focus() {
        let (_tmp, file, mut harness) = open_at(Section::Export, "");
        harness.get_by_label("Move preset 3 up").focus();
        harness.run();
        for _ in 0..2 {
            harness.key_press(egui::Key::Enter);
            harness.run();
        }
        click_save(&mut harness);
        let presets = saved(&file);
        assert_eq!(&names(&presets)[..3], ["Under 10 MB", "24 MP", "Full size"]);
    }

    #[test]
    fn a_preset_removed_by_keyboard_gives_the_focus_to_the_one_after_it() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, "");
        for (removed, focused) in [(3, "Preset 3 name"), (5, "Preset 4 name")] {
            let button = format!("Remove preset {removed}");
            harness.get_by_label(&button).focus();
            harness.run();
            harness.key_press(egui::Key::Enter);
            harness.run();
            assert!(harness.get_by_label(focused).is_focused(), "{button}");
        }
    }

    #[test]
    fn a_name_typed_is_trimmed_after_its_preset_moves() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        type_in(&mut harness, "Preset 1 name", " Web ");
        click(&mut harness, "Move preset 1 down");
        click_save(&mut harness);
        assert_eq!(names(&saved(&file)), ["Small", "Web"]);
    }

    #[test]
    fn a_new_preset_asks_for_its_name_first() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, TWO);
        click(&mut harness, "Add a preset");
        harness.get_by_label_contains("Give the preset a name.");
        assert!(harness.query_by_label_contains("Type a quality").is_none());
        harness.get_by_label("Preset 3 name").type_text("Web");
        harness.run();
        harness.get_by_label_contains("Type a quality from 50 to 100.");
    }

    #[test]
    fn every_preset_can_be_removed() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        click(&mut harness, "Remove preset 1");
        click(&mut harness, "Remove preset 1");
        click_save(&mut harness);
        assert_eq!(saved(&file), []);
        let text = fs::read_to_string(&file).unwrap();
        assert!(text.contains("presets = []"), "{text}");
    }

    #[test]
    fn a_preset_that_cant_be_used_says_why_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, TWO);
        for (label, text, problem) in [
            ("Preset 1 name", " ", "Give the preset a name."),
            ("Preset 1 name", "a/b", "can't hold /"),
            ("Preset 1 quality", "49", "Type a quality from 50 to 100."),
            ("Preset 1 quality", "101", "Type a quality from 50 to 100."),
            ("Preset 1 quality", "", "Type a quality from 50 to 100."),
            ("Preset 1 quality", "9x", "Type a quality from 50 to 100."),
            ("Preset 1 long side", "-1", "Type the long side"),
            ("Preset 1 long side", "1.5", "Type the long side"),
            ("Preset 1 maximum MB", "lots", "Type the most MB"),
            // More than the file can hold.
            (
                "Preset 1 maximum MB",
                "9223372036854775808",
                "Type the most MB",
            ),
            ("Preset 1 long side", "4294967296", "Type the long side"),
        ] {
            let before = value(&harness, label);
            type_in(&mut harness, label, text);
            harness.get_by_label_contains(problem);
            assert!(is_off(&harness, "Save"), "with {text:?}");
            type_in(&mut harness, label, &before);
            assert!(!is_off(&harness, "Save"), "after {text:?}");
        }

        // The other sections show where the problem is.
        type_in(&mut harness, "Preset 2 quality", "20");
        click(&mut harness, "Cache");
        click(&mut harness, "Export, to be corrected");
        harness.get_by_label_contains("Type a quality from 50 to 100.");
    }

    #[test]
    fn an_empty_maximum_is_no_limit() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        assert_eq!(value(&harness, "Preset 2 maximum MB"), "2");
        type_in(&mut harness, "Preset 2 maximum MB", "");
        click_save(&mut harness);
        assert_eq!(saved(&file)[1].max_mb, 0);
    }

    #[test]
    fn presets_changed_by_hand_while_the_dialog_is_open_stay() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        let by_hand = TWO.replace("Small", "Tiny");
        fs::write(&file, &by_hand).unwrap();
        type_in(&mut harness, "Output folder", "./out");
        click_save(&mut harness);
        assert_eq!(names(&saved(&file)), ["Big", "Tiny"]);

        // The rows now show what the file has.
        harness.state_mut().open();
        harness.run();
        type_in(&mut harness, "Preset 1 quality", "70");
        click_save(&mut harness);
        let presets = saved(&file);
        assert_eq!(names(&presets), ["Big", "Tiny"]);
        assert_eq!(presets[0].quality, 70);
    }

    #[test]
    fn a_preset_broken_by_hand_is_shown_after_the_save() {
        let (_tmp, file, mut harness) = open_at(Section::Export, TWO);
        fs::write(&file, TWO.replace("quality = 80", "quality = 30")).unwrap();
        type_in(&mut harness, "Output folder", "./out");
        click_save(&mut harness);
        harness.get_by_label_contains("but a size preset, the export folder");
        harness.get_by_label_contains("Type a quality from 50 to 100.");
        assert_eq!(saved(&file)[1].quality, 30);
    }

    #[test]
    fn in_a_small_window_every_control_can_be_reached() {
        let (_tmp, _file, mut harness) = open_at(Section::Export, TWO);
        for width in [900.0, 600.0, 400.0] {
            harness.set_size([width, 600.0].into());
            harness.run();
            for label in [
                "Preset 2 name",
                "Preset 2 long side",
                "Preset 2 quality",
                "Preset 2 maximum MB",
                "Move preset 2 up",
                "Remove preset 2",
                "Add a preset",
            ] {
                let rect = harness.get_by_label(label).rect();
                assert!(rect.right() < width - 16.0, "{label} at {width}: {rect:?}");
                assert!(rect.width() > 20.0, "{label} at {width}: {rect:?}");
            }
        }
    }
}
