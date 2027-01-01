//! The Metadata section of the Settings dialog: what export removes from its files (D-12), and the
//! artist name and copyright line it adds (D-52).

use cerno_core::Metadata;
use eframe::egui;

use super::{Open, checkboxes, typed_field};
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
        checkboxes(ui, &Metadata::ALL, name, &mut self.draft.remove_metadata);

        ui.add_space(16.0);
        ui.label(look::bold_text("Add to exported files"));
        ui.weak("They take the place of what the camera wrote. Leave one empty to add nothing.");
        ui.add_space(8.0);
        let width = ui.available_width();
        for (label, text, hint) in [
            (ARTIST, &mut self.draft.artist, "Your name"),
            (COPYRIGHT, &mut self.draft.copyright, "© Your name"),
        ] {
            let ids = (ui.label(label).id, field_id(label));
            typed_field(ui, &mut self.typed, ids, text, hint, width);
            ui.add_space(4.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use cerno_core::Settings;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::super::Section;
    use super::super::tests::{
        checkboxes_are_kept, click, click_save, dialog, is_off, open_at, shown, type_in,
    };
    use super::*;

    #[test]
    fn each_kind_can_be_removed_and_kept() {
        checkboxes_are_kept(Section::Metadata, &Metadata::ALL, name, |settings| {
            settings.remove_metadata
        });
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
    fn the_copyright_example_has_no_year() {
        let (_tmp, _file, harness) = open_at(Section::Metadata, "");
        let field = harness.get_by_label(COPYRIGHT);
        let node = field.accesskit_node();
        assert_eq!(node.placeholder(), Some("© Your name"));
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
    fn with_no_home_folder_nothing_can_be_changed() {
        let mut dialog = dialog(None, None);
        dialog.section = Section::Metadata;
        let harness = shown(dialog);
        for kind in Metadata::ALL {
            assert!(is_off(&harness, name(kind)), "{kind:?}");
        }
        assert!(is_off(&harness, ARTIST));
        assert!(is_off(&harness, COPYRIGHT));
    }
}
