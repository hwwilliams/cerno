//! The Metadata section of the Settings dialog: what export removes from its files (D-12), and the
//! artist name and copyright line it adds (D-52).

use cerno_core::Metadata;
use eframe::egui;

use super::{Open, typed_field};
use crate::look;

/// The field for the artist's name.
pub(super) const ARTIST: &str = "Artist";

/// The field for the copyright line.
pub(super) const COPYRIGHT: &str = "Copyright";

/// What the section calls `kind`.
fn name(kind: Metadata) -> &'static str {
    match kind {
        Metadata::Gps => "GPS location",
        Metadata::SerialNumbers => "Serial numbers of the camera and lens",
        Metadata::Camera => "Camera make and model",
        Metadata::Lens => "Lens",
        Metadata::Exposure => "Shutter, aperture and ISO",
        Metadata::CaptureTime => "Capture date and time",
        Metadata::MakerNotes => "Fujifilm maker notes, which hold the film simulation",
    }
}

/// What the export dialog's line of what's removed calls `kind`, as part of a sentence.
pub(crate) fn line_name(kind: Metadata) -> &'static str {
    match kind {
        Metadata::Gps => "GPS location",
        Metadata::SerialNumbers => "serial numbers",
        Metadata::Camera => "camera make and model",
        Metadata::Lens => "lens",
        Metadata::Exposure => "exposure",
        Metadata::CaptureTime => "capture time",
        Metadata::MakerNotes => "Fujifilm maker notes",
    }
}

/// The field that holds the artist's name or the copyright line, whichever `label` says.
pub(super) fn field_id(label: &str) -> egui::Id {
    egui::Id::unique("metadata").with(label)
}

impl Open {
    pub(super) fn metadata_section(&mut self, ui: &mut egui::Ui, can_save: bool) {
        if !can_save {
            ui.disable();
        }
        ui.label(look::bold_text("Remove from exported files"));
        ui.add_space(8.0);
        for kind in Metadata::ALL {
            let mut removed = self.draft.remove_metadata.contains(&kind);
            if look::checkbox(ui, &mut removed, name(kind)).changed() {
                if removed {
                    self.draft.remove_metadata.insert(kind);
                } else {
                    self.draft.remove_metadata.remove(&kind);
                }
            }
        }

        ui.add_space(16.0);
        ui.label(look::bold_text("Add to exported files"));
        ui.weak("They take the place of what the camera wrote. Leave one empty to add nothing.");
        ui.add_space(8.0);
        let width = ui.available_width();
        for (label, text, hint) in [
            (ARTIST, &mut self.draft.artist, "Your name"),
            (COPYRIGHT, &mut self.draft.copyright, "© 2026 Your name"),
        ] {
            let ids = (ui.label(label).id, field_id(label));
            typed_field(ui, &mut self.typed, ids, text, hint, width);
            ui.add_space(4.0);
        }
        ui.add_space(8.0);
        ui.weak(
            "The camera files and sidecars are never changed. These apply only to exported copies.",
        );
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;

    use cerno_core::Settings;
    use egui_kittest::Harness;

    use super::super::tests::{
        click, click_save, dialog, is_off, is_ticked, open_at, shown, type_in,
    };
    use super::super::{Section, SettingsDialog};
    use super::*;

    /// The kinds ticked.
    fn ticked(harness: &Harness<'_, SettingsDialog>) -> BTreeSet<Metadata> {
        let kinds = Metadata::ALL.into_iter();
        kinds
            .filter(|kind| is_ticked(harness, name(*kind)))
            .collect()
    }

    #[test]
    fn each_kind_can_be_removed_and_kept() {
        let (_tmp, file, mut harness) = open_at(Section::Metadata, "");
        let default = Settings::default().remove_metadata;
        let mut before = default.clone();
        assert_eq!(ticked(&harness), before);
        let all = BTreeSet::from(Metadata::ALL);
        for expected in [&all - &default, BTreeSet::new(), all, default] {
            for kind in before.symmetric_difference(&expected) {
                click(&mut harness, name(*kind));
            }
            click_save(&mut harness);
            assert_eq!(Settings::load(&file).unwrap().remove_metadata, expected);
            harness.state_mut().open();
            harness.run();
            assert_eq!(ticked(&harness), expected);
            before = expected;
        }
    }

    #[test]
    fn the_artist_and_copyright_are_saved_without_the_spaces_around_them() {
        let (_tmp, file, mut harness) = open_at(Section::Metadata, "");
        type_in(&mut harness, ARTIST, " Ana Lima ");
        type_in(&mut harness, COPYRIGHT, "© 2026 Ana Lima");
        click_save(&mut harness);
        let settings = Settings::load(&file).unwrap();
        assert_eq!(settings.artist, "Ana Lima");
        assert_eq!(settings.copyright, "© 2026 Ana Lima");

        // Emptied, they add nothing.
        harness.state_mut().open();
        harness.run();
        type_in(&mut harness, ARTIST, "");
        click_save(&mut harness);
        assert_eq!(Settings::load(&file).unwrap().artist, "");
    }

    #[test]
    fn spaces_written_by_hand_stay() {
        let text = "[metadata]\nartist = \" Ana \"\ncopyright = \"(c) \"\n";
        let (_tmp, file, mut harness) = open_at(Section::Metadata, text);
        click(&mut harness, name(Metadata::Lens));
        click_save(&mut harness);
        let settings = Settings::load(&file).unwrap();
        assert_eq!(settings.artist, " Ana ");
        assert_eq!(settings.copyright, "(c) ");
    }

    #[test]
    fn a_kind_changed_by_hand_while_the_dialog_is_open_stays() {
        let (_tmp, file, mut harness) = open_at(Section::Metadata, "");
        fs::write(&file, "[metadata.remove]\nlens = true\n").unwrap();
        click(&mut harness, name(Metadata::Gps));
        click_save(&mut harness);
        let removed = Settings::load(&file).unwrap().remove_metadata;
        let expected = BTreeSet::from([Metadata::SerialNumbers, Metadata::Lens]);
        assert_eq!(removed, expected);
    }

    #[test]
    fn with_no_home_folder_nothing_can_be_changed() {
        let mut dialog = dialog(None, None, "/none".into());
        dialog.section = Section::Metadata;
        let harness = shown(dialog);
        for kind in Metadata::ALL {
            assert!(is_off(&harness, name(kind)), "{kind:?}");
        }
        assert!(is_off(&harness, ARTIST));
        assert!(is_off(&harness, COPYRIGHT));
    }
}
