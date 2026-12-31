//! What the status bar says about the current photo: its subfolder, its place in its burst or a warning
//! about its name, and then a mark that no key is lit for. Its name and exposure are in the shot details
//! (D-179).
//!
//! Each note starts at the same place for every photo in the folder, so stepping moves none that
//! shows for both photos (D-110).

use cerno_core::Mark;
use eframe::egui;

use crate::bursts::{Bursts, Place};
use crate::list::{self, Row};
use crate::{look, mark_keys, slots};

/// What stands between two parts of the status bar's text.
pub const DOT: &str = " · ";

/// The most room that the mark keys leave for the notes while they have their names.
const MOST_ROOM: f32 = 320.0;

/// The room that a long subfolder leaves for the note at the end of the line, and that the mark keys
/// leave for a duplicate's warning.
const LAST: f32 = 72.0;

/// The least room for a note that's cut short. It's left out where it has less.
const LEAST: f32 = 26.0;

/// The width that each note needs for any photo in the folder, or 0 when no photo has that note.
#[derive(Clone, Copy)]
pub struct Widths {
    subfolder: f32,
    duplicate: f32,
    burst: f32,
    /// Whether any photo has a mark that no key is lit for.
    has_unlit: bool,
    /// The width of the dot between two notes.
    dot: f32,
}

impl Widths {
    /// The widths for these photos, before their bursts and marks are known.
    pub fn new(ui: &egui::Ui, photos: &[Row]) -> Widths {
        let width = |text: String| look::text_width(ui, text, egui::TextStyle::Body).ceil();
        let mut subfolders: Vec<_> = (photos.iter())
            .filter_map(|row| row.subfolder.as_deref())
            .collect();
        // A subfolder's photos are next to each other.
        subfolders.dedup_by_key(|subfolder| subfolder.as_os_str());
        let subfolders = subfolders.into_iter().map(list::subfolder_note);
        let duplicate = if photos.iter().any(|row| row.photo.is_duplicate()) {
            let warning = look::Warning::one_line(ui, list::DUPLICATE, f32::INFINITY);
            warning.size().x.ceil()
        } else {
            0.0
        };
        Widths {
            subfolder: subfolders.map(width).fold(0.0, f32::max),
            duplicate,
            burst: 0.0,
            has_unlit: false,
            dot: slots::fit(ui, DOT, &egui::TextStyle::Body.resolve(ui.style())),
        }
    }

    /// The widths with these `bursts` and marks, which change as the photos are read.
    pub fn with(self, ui: &egui::Ui, bursts: &Bursts, has_unlit: bool) -> Widths {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let longest = bursts.longest_label();
        Widths {
            burst: longest.map_or(0.0, |label| slots::fit(ui, &label, &font)),
            has_unlit,
            ..self
        }
    }

    /// The room for a note `width` wide and the dot before it, or 0 for one that no photo has.
    fn after_dot(&self, width: f32) -> f32 {
        if width > 0.0 { width + self.dot } else { 0.0 }
    }

    /// The room for the mark keys to leave while they have their names. A mark that no key is lit for
    /// takes what's left of the line, since the thumbnail shows it too.
    pub fn room(&self) -> f32 {
        let next = self.after_dot(self.burst.max(self.duplicate));
        (self.subfolder + next).min(MOST_ROOM)
    }

    /// The room for the keys to leave when they have no names, which still shows each note cut short.
    pub fn least(&self) -> f32 {
        let next = self.after_dot(self.burst.max(self.duplicate.min(LAST)));
        self.subfolder.min(LEAST) + next
    }

    /// The subfolder's slot in a line this wide. It's the same for every photo, so the notes after it
    /// stay put.
    fn subfolder_slot(&self, line: f32) -> f32 {
        let burst = self.after_dot(self.burst);
        let last = |width: f32| {
            let has_last = self.duplicate > 0.0 || self.has_unlit;
            if has_last { self.after_dot(width) } else { 0.0 }
        };
        let kept = [burst + last(LAST), burst.max(last(LEAST))];
        let mut left = kept.into_iter().map(|kept| line - kept);
        let left = left.find(|left| *left >= self.subfolder.min(LEAST));
        self.subfolder.min(left.unwrap_or(line))
    }
}

/// What a note says.
enum Note {
    Text(String, egui::Color32),
    Duplicate,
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
    let in_subfolder = (row.subfolder.as_deref())
        .map(|subfolder| Note::Text(list::subfolder_note(subfolder), weak));
    let mut notes = vec![(in_subfolder, widths.subfolder_slot(ui.available_width()))];
    if row.photo.is_duplicate() {
        // It's in no burst and can't be marked (D-86), so it has the rest of the line.
        notes.push((Some(Note::Duplicate), f32::INFINITY));
    } else {
        let burst = burst.map(|place| Note::Text(place.label(), weak));
        let unlit = unlit.map(|mark| Note::Text(list::mark_label(mark), text));
        notes.push((burst, widths.burst));
        notes.push((unlit, f32::INFINITY));
    }
    let slot = |ui: &mut egui::Ui, width: f32| {
        let size = egui::vec2(width.min(ui.available_width()), mark_keys::HEIGHT);
        ui.allocate_exact_size(size, egui::Sense::empty()).0
    };
    // Whether a note shows to the left.
    let mut shown = false;
    let notes = notes.into_iter().filter(|(_, width)| *width > 0.0);
    for (i, (note, width)) in notes.enumerate() {
        let before = if i > 0 { widths.dot } else { 0.0 };
        // An unlit mark is still on the photo's thumbnail when it's left out here.
        let note = note.filter(|_| ui.available_width() - before >= width.min(LEAST));
        if i > 0 {
            let at = slot(ui, before);
            if shown && note.is_some() {
                let left = egui::Align2::LEFT_CENTER;
                (ui.painter_at(at)).text(at.left_center(), left, DOT, font.clone(), weak);
            }
        }
        let at = slot(ui, width);
        let Some(note) = note else {
            continue;
        };
        shown = true;
        let left = egui::Layout::left_to_right(egui::Align::Center);
        let ui = &mut ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(at).layout(left));
        match note {
            Note::Text(text, colour) => {
                ui.add(egui::Label::new(egui::RichText::new(text).color(colour)).truncate());
            }
            Note::Duplicate => {
                look::Warning::one_line(ui, list::DUPLICATE, at.width()).show(ui);
            }
        }
    }
}
