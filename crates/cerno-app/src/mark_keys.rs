//! The keys for the marks in the status bar: X Delete, one for each move target, and 0 No mark
//! (D-112). The current photo's is lit, and a click on one does what the key does.
//!
//! How much of them shows depends on the window and the targets, and never on the current photo. So
//! they always take the same width, and the text beside them stays put while stepping (D-110). The
//! current photo's place in the view shows beside them where there's room.

use std::sync::Arc;

use cerno_core::{Mark, MoveTarget};
use eframe::egui;

use crate::marks::MarkKey;
use crate::{list, look};

/// With more move targets than this, only the lit key's name shows (D-112).
const MOST_NAMED: usize = 5;

/// The widest a name gets. A longer one is cut at its end.
const NAME_MAX: f32 = 120.0;

/// The height of a key, and of the cap in it.
pub const HEIGHT: f32 = 24.0;
const CAP_HEIGHT: f32 = 18.0;

/// The narrowest a cap gets, and the space at each side of its letter in a wider one.
const CAP_MIN: f32 = 18.0;
const CAP_PADDING: f32 = 4.0;

/// The space at each end of a key, between its cap and its name, and between two keys.
const PADDING: f32 = 7.0;
const NAME_GAP: f32 = 6.0;
const KEY_GAP: f32 = 2.0;

/// The key to light for a photo with `mark`, or with none. A move to a folder that no target has
/// lights none (D-121).
pub fn lit(mark: Option<&Mark>, targets: &[MoveTarget]) -> Option<MarkKey> {
    match mark {
        None => Some(MarkKey::Clear),
        Some(Mark::Delete) => Some(MarkKey::Delete),
        Some(Mark::Move(folder)) => {
            list::target_for(targets, folder).map(|(key, _)| MarkKey::Target(key - 1))
        }
    }
}

/// The width the keys may take, for each way they show.
pub struct Room {
    /// When every key has its name.
    pub named: f32,
    /// When only the lit one's name shows, after the last key.
    pub short: f32,
    /// When only the lit one shows. The photo's name gives way to it.
    pub lit_only: f32,
}

/// How much of the keys shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// Every key with its name.
    Named,
    /// Every key without its name, and the lit one's name after the last key. So each key stays in
    /// its place whichever is lit.
    Short,
    /// The lit key alone, with its name.
    LitOnly,
    /// The lit key alone, without it.
    LitCap,
}

/// One key, laid out.
struct Key {
    key: MarkKey,
    /// Its cap and its whole name, such as "1 Picks".
    label: String,
    cap: Arc<egui::Galley>,
    name: Arc<egui::Galley>,
    look: Look,
}

/// A key's colours.
struct Look {
    /// Its cap, while it isn't lit.
    cap: egui::Color32,
    /// The text on the cap, and on the whole key while it's lit.
    ink: egui::Color32,
    /// The whole key, while it's lit, and its outline then.
    lit: egui::Color32,
    edge: egui::Stroke,
}

impl Key {
    fn new(ui: &egui::Ui, key: MarkKey, cap: &str, name: &str, look: Look) -> Key {
        let lay_out = |text: egui::RichText, room, style| {
            let wrap = Some(egui::TextWrapMode::Truncate);
            // The colour is given when it's drawn, since it changes when the key is lit.
            egui::WidgetText::from(text).into_galley(ui, wrap, room, style)
        };
        Key {
            key,
            label: format!("{cap} {name}"),
            cap: lay_out(look::bold_text(cap), f32::INFINITY, egui::TextStyle::Small),
            name: lay_out(name.into(), NAME_MAX, egui::TextStyle::Body),
            look,
        }
    }

    fn cap_width(&self) -> f32 {
        (self.cap.size().x + 2.0 * CAP_PADDING).max(CAP_MIN)
    }

    /// What its name adds to its width.
    fn name_width(&self) -> f32 {
        NAME_GAP + self.name.size().x
    }

    fn width(&self, named: bool) -> f32 {
        let name = if named { self.name_width() } else { 0.0 };
        2.0 * PADDING + self.cap_width() + name
    }

    /// Draws its name after what ends at `after`, which is the middle of that thing's right side.
    /// Gives where the name is.
    fn paint_name(
        &self,
        painter: &egui::Painter,
        after: egui::Pos2,
        colour: egui::Color32,
    ) -> egui::Rect {
        let at = after + egui::vec2(NAME_GAP, -self.name.size().y / 2.0);
        painter.galley(at, self.name.clone(), colour);
        egui::Rect::from_min_size(at, self.name.size())
    }

    /// Adds it at `rect`, and gives whether it was clicked.
    fn show(&self, ui: &egui::Ui, rect: egui::Rect, lit: bool, named: bool) -> bool {
        let id = ui.scope_id().with(("mark key", self.label.as_str()));
        // Not `Sense::click()`, which takes keyboard focus too. The keyboard has the key itself.
        let response = ui.interact(rect, id, egui::Sense::CLICK);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), lit, &self.label)
        });

        let look = &self.look;
        let painter = ui.painter();
        let (cap_fill, name_ink) = if lit {
            let inside = egui::StrokeKind::Inside;
            painter.rect(rect, 4.0, look.lit, look.edge, inside);
            (look::LIT_CAP, look.ink)
        } else {
            if response.hovered() {
                painter.rect_filled(rect, 4.0, look::ROW);
            }
            (look.cap, ui.visuals().text_color())
        };
        let cap = egui::Rect::from_min_size(
            egui::pos2(rect.left() + PADDING, rect.center().y - CAP_HEIGHT / 2.0),
            egui::vec2(self.cap_width(), CAP_HEIGHT),
        );
        painter.rect_filled(cap, 3.0, cap_fill);
        painter.galley(
            cap.center() - self.cap.size() / 2.0,
            self.cap.clone(),
            look.ink,
        );
        if named {
            self.paint_name(painter, cap.right_center(), name_ink);
        }
        let clicked = response.clicked();
        if !named || self.name.elided {
            response.on_hover_text(&self.label);
        }
        clicked
    }
}

/// The keys, from left to right: one for each target in use, between X and 0. One whose target can't
/// be used is there too, and says why when it's clicked.
fn keys(ui: &egui::Ui, targets: &[MoveTarget]) -> Vec<Key> {
    // In the mark's own colour, lit or not.
    let marked = |colour, ink| Look {
        cap: colour,
        ink,
        lit: colour,
        edge: egui::Stroke::NONE,
    };
    let delete = marked(look::DELETE, look::ON_DELETE);
    let clear = Look {
        cap: look::KEY_CAP,
        ink: ui.visuals().text_color(),
        lit: look::NO_MARK_LIT,
        edge: egui::Stroke::new(1.0, look::NO_MARK_EDGE),
    };
    let in_use = (targets.iter().enumerate()).filter(|(_, target)| !target.is_empty());
    let moves = in_use.map(|(i, target)| {
        let (cap, name) = ((i + 1).to_string(), list::target_name(i + 1, target));
        let look = marked(look::MOVE, look::ON_MOVE);
        Key::new(ui, MarkKey::Target(i), &cap, &name, look)
    });
    std::iter::once(Key::new(ui, MarkKey::Delete, "X", "Delete", delete))
        .chain(moves)
        .chain([Key::new(ui, MarkKey::Clear, "0", "No mark", clear)])
        .collect()
}

/// The form that fits in `room`, and the width the keys take in it, whichever is lit.
fn form(keys: &[Key], room: &Room) -> (Form, f32) {
    let all = |named: bool| {
        let widths: f32 = keys.iter().map(|key| key.width(named)).sum();
        widths + KEY_GAP * (keys.len() - 1) as f32
    };
    let widest = |width: fn(&Key) -> f32| keys.iter().map(width).fold(0.0, f32::max);
    // All but X and 0.
    let targets = keys.len() - 2;
    let named = all(true);
    if targets <= MOST_NAMED && named <= room.named {
        return (Form::Named, named);
    }
    let short = all(false) + widest(Key::name_width);
    if short <= room.short {
        return (Form::Short, short);
    }
    let lit_only = widest(|key| key.width(true));
    if lit_only <= room.lit_only {
        return (Form::LitOnly, lit_only);
    }
    (Form::LitCap, widest(|key| key.width(false)))
}

/// The keys, laid out for the room they have.
pub struct MarkKeys {
    keys: Vec<Key>,
    form: Form,
    width: f32,
    /// Whether the photo's place shows beside them.
    pub has_place: bool,
}

impl MarkKeys {
    /// Lays out a key for each of `targets` in use, and X and 0, for `room`. The photo's place, `place`
    /// wide, takes its room from the photo's shot details. It's left out where it would take room from
    /// the photo's name, so the keys are the same with it and without it.
    pub fn new(ui: &egui::Ui, targets: &[MoveTarget], room: &Room, place: f32) -> MarkKeys {
        let keys = keys(ui, targets);
        let (form, width) = form(&keys, room);
        MarkKeys {
            keys,
            form,
            width,
            has_place: width + place <= room.short,
        }
    }
}

/// Adds the keys to `ui`, with `lit` lit, and gives the one clicked. They don't take clicks when no
/// photo is there to mark.
pub fn show(
    ui: &mut egui::Ui,
    keys: &MarkKeys,
    lit: Option<MarkKey>,
    has_photo: bool,
) -> Option<MarkKey> {
    let &MarkKeys {
        ref keys,
        form,
        width,
        ..
    } = keys;
    let mut clicked = None;
    ui.add_enabled_ui(has_photo, |ui| {
        let size = egui::vec2(width, HEIGHT);
        let (space, _) = ui.allocate_exact_size(size, egui::Sense::empty());
        let lit_key = keys.iter().find(|key| lit == Some(key.key));
        let mut show = |key: &Key, left: f32, named: bool| {
            let size = egui::vec2(key.width(named), HEIGHT);
            let rect = egui::Rect::from_min_size(egui::pos2(left, space.top()), size);
            if key.show(ui, rect, lit == Some(key.key), named) {
                clicked = Some(key.key);
            }
            rect.right()
        };
        match form {
            Form::Named | Form::Short => {
                let mut right = space.left() - KEY_GAP;
                for key in keys {
                    right = show(key, right + KEY_GAP, form == Form::Named);
                }
                if form == Form::Short
                    && let Some(key) = lit_key
                {
                    let after = egui::pos2(right, space.center().y);
                    let name = key.paint_name(ui.painter(), after, ui.visuals().text_color());
                    if key.name.elided {
                        let id = ui.scope_id().with("lit name");
                        ui.interact(name, id, egui::Sense::hover())
                            .on_hover_text(&key.label);
                    }
                }
            }
            Form::LitOnly | Form::LitCap => {
                if let Some(key) = lit_key {
                    let named = form == Form::LitOnly;
                    show(key, space.right() - key.width(named), named);
                }
            }
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::tests::in_a_window;

    fn target(name: &str, folder: &str) -> MoveTarget {
        MoveTarget {
            name: name.into(),
            folder: folder.into(),
        }
    }

    /// The keys for `targets`, laid out in Cerno's look.
    fn laid_out(targets: &[MoveTarget]) -> Vec<Key> {
        let mut laid_out = Vec::new();
        in_a_window(|ui| laid_out = keys(ui, targets));
        laid_out
    }

    #[test]
    fn the_lit_key_is_the_one_for_the_photos_mark() {
        let targets = [
            target("Picks", "./picks"),
            target("", ""),
            target("Family", "/mnt/family"),
            target("Again", "/mnt/family"),
        ];
        let moved = |folder: &str| lit(Some(&Mark::Move(folder.into())), &targets);
        assert_eq!(lit(None, &targets), Some(MarkKey::Clear));
        assert_eq!(lit(Some(&Mark::Delete), &targets), Some(MarkKey::Delete));
        assert_eq!(moved("./picks/"), Some(MarkKey::Target(0)));
        assert_eq!(moved("/mnt/family"), Some(MarkKey::Target(2)));
        assert_eq!(moved("./gone"), None);
    }

    #[test]
    fn there_is_a_key_for_each_target_in_use() {
        let mut targets: [MoveTarget; 9] = Default::default();
        targets[0] = target("Picks", "./picks");
        targets[2] = target(" ", "./raw");
        // It can't be used, and says so when it's pressed.
        targets[8] = target("Prints", "");
        let labels: Vec<_> = laid_out(&targets)
            .into_iter()
            .map(|key| key.label)
            .collect();
        let expected = ["X Delete", "1 Picks", "3 Target 3", "9 Prints", "0 No mark"];
        assert_eq!(labels, expected);
    }

    #[test]
    fn a_narrower_room_shows_less_and_so_do_more_than_five_targets() {
        let targets: Vec<_> = (1..=6)
            .map(|i| target(&format!("Name {i}"), &format!("./{i}")))
            .collect();
        let (five, six) = (laid_out(&targets[..5]), laid_out(&targets));
        let of = |keys: &[Key], width: f32| {
            let room = Room {
                named: width,
                short: width,
                lit_only: width,
            };
            form(keys, &room)
        };
        let (all, named) = of(&five, f32::INFINITY);
        assert_eq!(all, Form::Named);
        assert_eq!(of(&five, named), (Form::Named, named));
        let (some, short) = of(&five, named - 1.0);
        assert_eq!(some, Form::Short);
        assert!(short < named);
        let (one, alone) = of(&five, short - 1.0);
        assert_eq!(one, Form::LitOnly);
        assert!(alone < short);
        let (cap, narrowest) = of(&five, alone - 1.0);
        assert_eq!(cap, Form::LitCap);
        assert!(narrowest < alone);
        assert_eq!(of(&six, f32::INFINITY).0, Form::Short);
    }

    #[test]
    fn the_keys_are_the_same_with_the_photos_place_and_it_leaves_the_name_its_room() {
        let targets: Vec<_> = (1..=5)
            .map(|i| target(&format!("Name {i}"), &format!("./{i}")))
            .collect();
        const PLACE: f32 = 60.0;
        let mut seen = Vec::new();
        in_a_window(|ui| {
            for width in (50..1200).rev().step_by(5).map(|width| width as f32) {
                // The photo's name takes 80, and its details 200.
                let room = Room {
                    named: width - 280.0,
                    short: width - 80.0,
                    lit_only: width,
                };
                let [without, with] =
                    [0.0, PLACE].map(|place| MarkKeys::new(ui, &targets, &room, place));
                assert_eq!((with.form, with.width), (without.form, without.width));
                assert_eq!(with.has_place, with.width + PLACE + 80.0 <= width);
                seen.push((with.form, with.has_place));
            }
        });
        seen.dedup();
        let expected = [
            (Form::Named, true),
            (Form::Short, true),
            (Form::Short, false),
            (Form::LitOnly, true),
            (Form::LitOnly, false),
            (Form::LitCap, false),
        ];
        assert_eq!(seen, expected);
    }

    #[test]
    fn a_long_name_is_cut() {
        let long = laid_out(&[target("Family pictures for the album at home", "./a")]);
        assert!(long[1].name.elided && long[1].name.size().x <= NAME_MAX);
    }
}
