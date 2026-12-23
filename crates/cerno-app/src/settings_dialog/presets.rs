//! The size presets in the Export section of the Settings dialog: each with a name, a long side, a
//! JPEG quality and a maximum file size (D-48, D-49).

use cerno_core::{Preset, PresetProblem};
use eframe::egui;

use super::Open;
use crate::look;

/// The titles of the number fields, with the least width of each: long side, quality and
/// maximum size.
const NUMBERS: [(&str, f32); 3] = [
    ("Long side (px, 0 = full)", 64.0),
    ("Quality", 56.0),
    ("Max MB", 64.0),
];

/// The narrowest name field that a preset's line can hold. A narrower window puts the numbers on a
/// line of their own.
const LEAST_NAME: f32 = 120.0;

/// A preset as the dialog shows it, with its numbers as typed.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Row {
    /// Stays with the row when it moves, so that its fields keep the keyboard focus.
    key: u64,
    name: String,
    long_side: String,
    quality: String,
    max_mb: String,
}

impl Row {
    fn new(key: u64, preset: &Preset) -> Row {
        Row {
            key,
            name: preset.name.clone(),
            long_side: preset.long_side.to_string(),
            quality: preset.quality.to_string(),
            // Empty for no limit.
            max_mb: match preset.max_mb {
                0 => String::new(),
                mb => mb.to_string(),
            },
        }
    }

    /// The preset the row holds, with `name` for its name. A number that can't be read is 0, and
    /// `problem` says so.
    fn preset(&self, name: String) -> Preset {
        fn read<T: std::str::FromStr + Default>(text: &str) -> T {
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
/// and None when it isn't a whole number.
fn whole<T: std::str::FromStr>(text: &str) -> Option<Option<T>> {
    let text = text.trim();
    if text.is_empty() {
        return Some(None);
    }
    text.parse().ok().map(Some)
}

/// Why a preset's row can't be saved.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Problem {
    LongSide,
    MaxMb,
    Preset(PresetProblem),
}

/// What to do about `problem`.
fn advice(problem: Problem) -> String {
    match problem {
        Problem::LongSide => {
            "Type the long side as a whole number of pixels, or 0 for full size.".to_owned()
        }
        Problem::MaxMb => {
            "Type the most MB as a whole number, or leave it empty for no limit.".to_owned()
        }
        Problem::Preset(PresetProblem::NoName) => "Give the preset a name.".to_owned(),
        Problem::Preset(PresetProblem::Character('/')) => {
            "File names hold the preset's name, so it can't hold /.".to_owned()
        }
        Problem::Preset(PresetProblem::Character(_)) => {
            "The name has a character a file name can't hold.".to_owned()
        }
        Problem::Preset(PresetProblem::Quality) => "Type a quality from 50 to 100.".to_owned(),
    }
}

/// The field in the row with `key` that holds `what`: its name or one of its numbers.
fn field_id(key: u64, what: &str) -> egui::Id {
    egui::Id::unique("preset").with((key, what))
}

/// How wide `text` is on one line, as a button's or as a label's.
fn text_width(ui: &egui::Ui, text: &str, button: bool) -> f32 {
    let style = if button {
        egui::TextStyle::Button
    } else {
        egui::TextStyle::Body
    };
    let font = style.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, egui::Color32::WHITE);
    let padding = if button {
        2.0 * ui.spacing().button_padding.x
    } else {
        0.0
    };
    galley.size().x + padding
}

/// A number's title without the note in parentheses, for beside its field.
fn short_title(title: &str) -> &str {
    title.split(" (").next().unwrap_or(title)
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

    /// The list of presets, with a button to add one. On a wide window each preset is one line
    /// under a line of titles. On a narrow one its numbers go on a line of their own, each with its
    /// title.
    pub(super) fn preset_rows(&mut self, ui: &mut egui::Ui) {
        let presets = self.presets();
        let gap = ui.spacing().item_spacing.x;
        let width = ui.available_width();
        let numbers = NUMBERS.map(|(title, least)| least.max(text_width(ui, title, false)));
        let buttons: f32 = ["Up", "Down", "Remove"]
            .map(|text| text_width(ui, text, true) + gap)
            .iter()
            .sum();
        let name_width = width - numbers.iter().map(|w| w + gap).sum::<f32>() - buttons;
        let one_line = name_width >= LEAST_NAME;
        if one_line && !self.rows.is_empty() {
            ui.horizontal(|ui| {
                let titles = std::iter::once(("Name", name_width))
                    .chain(NUMBERS.iter().map(|(title, _)| *title).zip(numbers));
                for (title, width) in titles {
                    let size = egui::vec2(width, ui.text_style_height(&egui::TextStyle::Body));
                    let left = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(size, left, |ui| {
                        ui.set_min_width(width);
                        ui.weak(title);
                    });
                }
            });
        }

        let mut change = None;
        let count = self.rows.len();
        for (i, row) in self.rows.iter_mut().enumerate() {
            let n = i + 1;
            let mut field =
                |ui: &mut egui::Ui, what: &str, text: &mut String, hint: &str, width| {
                    let id = field_id(row.key, what);
                    let field = egui::TextEdit::singleline(text)
                        .id(id)
                        .hint_text(hint)
                        .desired_width(width);
                    let field = look::text_box(ui, field);
                    look::name_for_readers(&field, format!("Preset {n} {what}"));
                    if field.changed() {
                        self.typed.insert(id);
                    }
                };
            let mut buttons = |ui: &mut egui::Ui| {
                let all = [
                    ("Up", i > 0, format!("Move preset {n} up"), Change::Up(i)),
                    (
                        "Down",
                        n < count,
                        format!("Move preset {n} down"),
                        Change::Down(i),
                    ),
                    (
                        "Remove",
                        true,
                        format!("Remove preset {n}"),
                        Change::Remove(i),
                    ),
                ];
                for (text, on, name, what) in all {
                    let button = ui.add_enabled(on, egui::Button::new(text));
                    look::name_for_readers(&button, name);
                    if button.clicked() {
                        change = Some(what);
                    }
                }
            };
            let [long_side, quality, max_mb] =
                [&mut row.long_side, &mut row.quality, &mut row.max_mb];
            let number_fields = [
                ("long side", long_side, "0"),
                ("quality", quality, "50–100"),
                ("maximum MB", max_mb, "none"),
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
                    for (k, ((what, text, hint), (title, least))) in
                        number_fields.into_iter().zip(NUMBERS).enumerate()
                    {
                        // A title stays on the line of its field.
                        let title = short_title(title);
                        let needs = text_width(ui, title, false) + gap + least;
                        if k > 0 && ui.max_rect().right() - ui.cursor().left() < needs {
                            ui.end_row();
                        }
                        ui.weak(title);
                        field(ui, what, text, hint, least);
                    }
                });
                ui.horizontal(buttons);
            }
            let problem = row
                .number_problem()
                .or(presets[i].problem().map(Problem::Preset));
            if let Some(problem) = problem {
                look::Warning::new(ui, &advice(problem), ui.available_width()).show(ui);
            }
        }
        match change {
            Some(Change::Up(i)) => self.rows.swap(i - 1, i),
            Some(Change::Down(i)) => self.rows.swap(i, i + 1),
            Some(Change::Remove(i)) => {
                self.rows.remove(i);
            }
            None => {}
        }

        if ui.button("Add a preset").clicked() {
            let row = self.new_row(&Preset::default());
            let row = Row {
                long_side: "0".to_owned(),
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
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{click, click_save, is_off, open_at, type_in};
    use super::super::{Section, SettingsDialog};
    use super::*;

    fn saved(file: &Path) -> Vec<Preset> {
        Settings::load(file).unwrap().presets
    }

    /// What the field called `label` holds.
    fn value(harness: &Harness<'_, SettingsDialog>, label: &str) -> String {
        let field = harness.get_by_label(label);
        field.accesskit_node().value().unwrap_or_default()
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
        harness.get_by_label_contains("changed by hand");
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
