//! The Viewing section of the Settings dialog: which shot details the overlay shows (D-117), and
//! whether developed raws are sharpened (D-108).

use cerno_core::Detail;
use eframe::egui;

use super::Open;
use crate::look;

/// The switch for sharpening.
const SHARPEN: &str = "Sharpen developed raws";

/// What the section calls `detail`.
fn name(detail: Detail) -> &'static str {
    match detail {
        Detail::FileName => "File name",
        Detail::FileKind => "File kind (RAF+JPG, JPG, RAF)",
        Detail::Exposure => "Shutter, aperture and ISO",
        Detail::FocalLength => "Focal length",
        Detail::Lens => "Lens",
        Detail::FilmSimulation => "Film simulation",
        Detail::CaptureTime => "Capture date and time",
    }
}

impl Open {
    pub(super) fn viewing_section(&mut self, ui: &mut egui::Ui, can_save: bool) {
        if !can_save {
            ui.disable();
        }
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
        ui.label(look::bold_text("Raws"));
        ui.weak("Sharpens the picture Cerno makes from a raw. Camera JPEGs stay as they are.");
        ui.add_space(8.0);
        look::checkbox(ui, &mut self.draft.sharpen_raws, SHARPEN);
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use cerno_core::Settings;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::tests::{click, click_save, dialog, is_off, open_at, shown};
    use super::super::{Section, SettingsDialog};
    use super::*;

    fn is_ticked(harness: &Harness<'_, SettingsDialog>, label: &str) -> bool {
        let checkbox = harness.get_by_label(label);
        checkbox.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    }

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
    fn sharpening_can_be_turned_off_and_on() {
        let (_tmp, file, mut harness) = open_at(Section::Viewing, "");
        assert!(is_ticked(&harness, SHARPEN), "it's on by default");
        for expected in [false, true] {
            click(&mut harness, SHARPEN);
            click_save(&mut harness);
            assert_eq!(Settings::load(&file).unwrap().sharpen_raws, expected);
            harness.state_mut().open();
            harness.run();
            assert_eq!(is_ticked(&harness, SHARPEN), expected);
        }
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
        assert!(is_off(&harness, SHARPEN));
    }
}
