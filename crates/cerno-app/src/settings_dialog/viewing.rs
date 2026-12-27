//! The Viewing section of the Settings dialog: how dark the outside of a crop shows (D-40), which shot
//! details the overlay shows (D-117), how shutter speeds are written (D-178), whether the focus point
//! shows at the start (D-98), whether developed raws are sharpened (D-108), whether edited copies show
//! as part of a burst (D-131), and whether Cerno starts on the last folder (D-77).

use cerno_core::{Detail, ShutterUnit};
use eframe::egui;

use super::Open;
use crate::look;

/// The switch for the square on the focus point.
const FOCUS: &str = "Show the focus point";

/// The switch for sharpening.
const SHARPEN: &str = "Sharpen developed raws";

/// The switch for edited copies.
const COPIES: &str = "Show edited copies as part of a burst";

/// The switch for starting on the last folder.
const LAST: &str = "Open the last folder when Cerno starts";

/// What the section calls `detail`.
fn name(detail: Detail) -> &'static str {
    match detail {
        Detail::FileName => "File name",
        Detail::FileKind => "File kind (RAF+JPG, JPG, RAF)",
        Detail::Exposure => "Shutter, aperture and ISO",
        Detail::FocalLength => "Focal length",
        Detail::Lens => "Lens",
        Detail::RecipeName => "Recipe name, when it matches a saved recipe",
        Detail::FilmSimulation => "Film simulation",
        Detail::CaptureTime => "Capture date and time",
    }
}

/// What the section calls `unit`: a fast shutter speed and a slow one with it.
fn unit_name(unit: ShutterUnit) -> String {
    format!("{} and {}", unit.write(1.0 / 250.0), unit.write(2.5))
}

impl Open {
    pub(super) fn viewing_section(&mut self, ui: &mut egui::Ui, can_save: bool) {
        if !can_save {
            ui.disable();
        }
        ui.label(look::bold_text("Crop"));
        let title = format!("Darkness outside the crop: {}%", self.draft.crop_darkness);
        let title = ui.label(title);
        let slider = egui::Slider::new(&mut self.draft.crop_darkness, 0..=100)
            .step_by(5.0)
            // Otherwise a value from the file that's between two steps would change by itself.
            .clamping(egui::SliderClamping::Edits)
            .show_value(false);
        look::slider(ui, slider).labelled_by(title.id);
        ui.weak("0% shows the whole photo. 100% shows only the crop.");

        ui.add_space(16.0);
        ui.label(look::bold_text("Shot details"));
        ui.weak("What the overlay shows. I turns the overlay on and off.");
        ui.add_space(8.0);
        for detail in Detail::ALL {
            let mut shown = self.draft.overlay.contains(&detail);
            if look::checkbox(ui, &mut shown, name(detail)).changed() {
                if shown {
                    self.draft.overlay.insert(detail);
                } else {
                    self.draft.overlay.remove(&detail);
                }
            }
        }

        ui.add_space(16.0);
        ui.label(look::bold_text("Shutter speeds are written as"));
        for unit in ShutterUnit::ALL {
            look::radio(ui, &mut self.draft.shutter_unit, unit, &unit_name(unit));
        }

        ui.add_space(16.0);
        ui.label(look::bold_text("Focus point"));
        ui.weak("A square marks where the camera focused. F shows or hides it. This is for when Cerno starts.");
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.show_focus_point, FOCUS);

        ui.add_space(16.0);
        ui.label(look::bold_text("Raws"));
        ui.weak("Sharpens the picture Cerno makes from a raw. Camera JPEGs stay as they are.");
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.sharpen_raws, SHARPEN);

        ui.add_space(16.0);
        ui.label(look::bold_text("Bursts"));
        ui.weak("An edited copy has its photo's name and more, such as DSCF0002-edit.");
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.copies_in_bursts, COPIES);

        ui.add_space(16.0);
        ui.label(look::bold_text("Last folder"));
        ui.weak("While this is off, Cerno starts with no folder open.");
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.open_last_folder, LAST);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use cerno_core::Settings;
    use egui_kittest::Harness;

    use super::super::tests::{
        click, click_save, dialog, is_off, is_ticked, open_at, shown, switch_is_kept,
    };
    use super::super::{Section, SettingsDialog};
    use super::*;

    /// The details ticked.
    fn ticked(harness: &Harness<'_, SettingsDialog>) -> BTreeSet<Detail> {
        let details = Detail::ALL.into_iter();
        details
            .filter(|detail| is_ticked(harness, name(*detail)))
            .collect()
    }

    #[test]
    fn each_detail_can_be_shown_and_hidden() {
        let (_tmp, file, mut harness) = open_at(Section::Viewing, "");
        let default = Settings::default().overlay;
        let mut before = default.clone();
        assert_eq!(ticked(&harness), before);
        let all = BTreeSet::from(Detail::ALL);
        for expected in [&all - &default, BTreeSet::new(), all, default] {
            for detail in before.symmetric_difference(&expected) {
                click(&mut harness, name(*detail));
            }
            click_save(&mut harness);
            assert_eq!(Settings::load(&file).unwrap().overlay, expected);
            harness.state_mut().open();
            harness.run();
            assert_eq!(ticked(&harness), expected);
            before = expected;
        }
    }

    #[test]
    fn how_shutter_speeds_are_written_can_be_picked() {
        let names = ShutterUnit::ALL.map(unit_name);
        let expected = [
            "1/250 s and 2.5 s",
            "1/250 sec and 2.5 sec",
            "1/250 and 2.5\"",
        ];
        assert_eq!(names, expected);
        let (_tmp, file, mut harness) = open_at(Section::Viewing, "");
        let on = |harness: &_| {
            let ticked = |unit: &ShutterUnit| is_ticked(harness, &unit_name(*unit));
            ShutterUnit::ALL.into_iter().filter(ticked).collect()
        };
        let mut picked: Vec<ShutterUnit> = on(&harness);
        assert_eq!(picked, [ShutterUnit::S], "it's the default");
        for unit in [ShutterUnit::Quote, ShutterUnit::Sec, ShutterUnit::S] {
            click(&mut harness, &unit_name(unit));
            click_save(&mut harness);
            assert_eq!(Settings::load(&file).unwrap().shutter_unit, unit);
            harness.state_mut().open();
            harness.run();
            picked = on(&harness);
            assert_eq!(picked, [unit]);
        }
    }

    #[test]
    fn the_focus_point_can_be_turned_off_and_on() {
        switch_is_kept(Section::Viewing, FOCUS, true, |settings| {
            settings.show_focus_point
        });
    }

    #[test]
    fn sharpening_can_be_turned_off_and_on() {
        switch_is_kept(Section::Viewing, SHARPEN, true, |settings| {
            settings.sharpen_raws
        });
    }

    #[test]
    fn edited_copies_can_be_shown_as_part_of_a_burst() {
        switch_is_kept(Section::Viewing, COPIES, false, |settings| {
            settings.copies_in_bursts
        });
    }

    #[test]
    fn starting_on_the_last_folder_can_be_turned_on_and_off() {
        switch_is_kept(Section::Viewing, LAST, false, |settings| {
            settings.open_last_folder
        });
    }

    #[test]
    fn a_detail_changed_by_hand_while_the_dialog_is_open_stays() {
        let (_tmp, file, mut harness) = open_at(Section::Viewing, "");
        fs::write(&file, "[viewing.overlay]\nlens = true\n").unwrap();
        click(&mut harness, name(Detail::Exposure));
        click_save(&mut harness);
        let overlay = Settings::load(&file).unwrap().overlay;
        assert_eq!(overlay, BTreeSet::from([Detail::FileName, Detail::Lens]));
    }

    #[test]
    fn with_no_home_folder_nothing_can_be_changed() {
        let mut dialog = dialog(None, None, "/none".into());
        dialog.section = Section::Viewing;
        let harness = shown(dialog);
        for detail in Detail::ALL {
            assert!(is_off(&harness, name(detail)), "{detail:?}");
        }
        assert!(is_off(&harness, &unit_name(ShutterUnit::Sec)));
        assert!(is_off(&harness, FOCUS));
        assert!(is_off(&harness, SHARPEN));
        assert!(is_off(&harness, COPIES));
    }
}
