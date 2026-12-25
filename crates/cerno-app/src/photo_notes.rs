//! What the status bar says about the current photo: its subfolder, its place in its burst or a warning
//! about its name, and then a mark that no key is lit for. Its name and exposure are in the shot details
//! (D-179).
//!
//! Each note starts at the same place for every photo in the folder, so stepping moves none that
//! shows for both photos (D-110).

use std::collections::BTreeSet;

use cerno_core::Mark;
use eframe::egui;

use crate::bursts::Place;
use crate::list::{self, Row};
use crate::{look, mark_keys, slots};

/// What stands between two parts of the status bar's text.
pub const DOT: &str = " · ";

/// The most room that the mark keys leave for the notes while they have their names.
const MOST_ROOM: f32 = 320.0;

/// The room that a long subfolder leaves for the note at the end of the line.
const LAST: f32 = 72.0;

/// The least room for the note at the end of the line. It's left out where it has less.
const LEAST: f32 = 40.0;

/// The width that each note needs for any photo in the folder, or 0 when no photo has that note.
#[derive(Clone, Copy, Default)]
pub struct Widths {
    subfolder: f32,
    duplicate: f32,
    pub burst: f32,
}

impl Widths {
    /// The widths for these photos, apart from `burst`.
    pub fn new(ui: &egui::Ui, photos: &[Row]) -> Widths {
        let width = |text: String| look::text_width(ui, text, egui::TextStyle::Body).ceil();
        let subfolders: BTreeSet<_> = (photos.iter())
            .filter_map(|row| row.subfolder.as_deref())
            .collect();
        let subfolders = subfolders.into_iter().map(list::subfolder_note);
        let has_duplicate = photos.iter().any(|row| row.duplicate);
        Widths {
            subfolder: subfolders.map(width).fold(0.0, f32::max),
            duplicate: if has_duplicate {
                width(list::DUPLICATE.to_owned())
            } else {
                0.0
            },
            burst: 0.0,
        }
    }

    /// The room for the mark keys to leave while they have their names. A mark that no key is lit for
    /// takes what's left of the line, since the thumbnail shows it too.
    pub fn room(&self) -> f32 {
        (self.subfolder + self.burst.max(self.duplicate)).min(MOST_ROOM)
    }
}

/// Adds the notes on `row` to `ui`, from its left end. `burst` is its place in its burst, and `unlit` is
/// its mark when no mark key is lit for that. Most photos have none of them. In a narrow window, the
/// last note is cut short first and the subfolder next.
pub fn show(
    ui: &mut egui::Ui,
    row: &Row,
    burst: Option<Place>,
    unlit: Option<&Mark>,
    widths: Widths,
) {
    ui.spacing_mut().item_spacing.x = 0.0;
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let dot = slots::fit(ui, DOT, &font);
    let burst_room = match widths.burst {
        0.0 => 0.0,
        width => width + dot,
    };
    let line = ui.available_width();
    let with_last = burst_room + LAST + dot;
    let kept = if line - with_last >= LAST {
        with_last
    } else {
        burst_room.max(LEAST + dot)
    };
    let subfolder = widths.subfolder.min(line - kept);
    let in_subfolder = row.subfolder.as_deref().map(list::subfolder_note);
    let mut notes = vec![(in_subfolder, weak, subfolder)];
    if row.duplicate {
        // It's in no burst and can't be marked (D-86), so it has the rest of the line.
        notes.push((Some(list::DUPLICATE.to_owned()), weak, f32::INFINITY));
    } else {
        notes.push((burst.map(|place| place.label()), weak, widths.burst));
        notes.push((unlit.map(list::mark_label), text, f32::INFINITY));
    }
    let slot = |ui: &mut egui::Ui, width: f32| {
        let size = egui::vec2(width.min(ui.available_width()), mark_keys::HEIGHT);
        ui.allocate_exact_size(size, egui::Sense::empty()).0
    };
    // Whether a slot is to the left, and whether a note shows in one.
    let (mut is_after, mut shown) = (false, false);
    for (i, (note, colour, width)) in notes.into_iter().enumerate() {
        if width <= 0.0 {
            continue;
        }
        // An unlit mark is still on the photo's thumbnail when it's left out here.
        let fits = ui.available_width() >= LEAST + if is_after { dot } else { 0.0 };
        let note = note.filter(|_| fits);
        if std::mem::replace(&mut is_after, true) {
            let at = slot(ui, dot);
            if shown && note.is_some() {
                let left = egui::Align2::LEFT_CENTER;
                (ui.painter_at(at)).text(at.left_center(), left, DOT, font.clone(), weak);
            }
        }
        let at = slot(ui, width);
        if let Some(note) = note {
            let left = egui::Layout::left_to_right(egui::Align::Center);
            let at = egui::UiBuilder::new().id_salt(i).max_rect(at).layout(left);
            let note = egui::RichText::new(note).color(colour);
            ui.new_child(at).add(egui::Label::new(note).truncate());
            shown = true;
        }
    }
}
