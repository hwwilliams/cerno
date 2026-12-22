//! The keys for the marks in the status bar: X Delete, one for each move target, and 0 No mark
//! (D-112). The current photo's is lit, and a click on one does what the key does.
//!
//! How much of them shows depends on the window and the targets, and never on the current photo. So
//! they always take the same width, and the text beside them stays put while stepping (D-110).

use std::sync::Arc;

use cerno_core::{Mark, MoveTarget};
use eframe::egui;

use crate::marks::MarkKey;
use crate::{list, look};

/// With more move targets than this, only the lit key keeps its name (D-112).
const MOST_NAMED: usize = 5;

/// The widest a name gets. A longer one is cut at its end.
const NAME_MAX: f32 = 120.0;

/// The height of a key, and of the cap in it.
const HEIGHT: f32 = 24.0;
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
    /// When only the lit one has.
    pub short: f32,
}

/// How much of the keys shows.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Form {
    /// Every key with its name.
    Named,
    /// Every key, and the lit one's name.
    Short,
    /// The lit key alone.
    LitOnly,
}

/// One key, laid out.
struct Key {
    key: MarkKey,
    /// Its cap and its whole name, such as "1 Picks".
    label: String,
    cap: Arc<egui::Galley>,
    name: Arc<egui::Galley>,
    /// Its colour, and that of the text on it.
    colours: (egui::Color32, egui::Color32),
}

impl Key {
    fn new(
        ui: &egui::Ui,
        key: MarkKey,
        cap: &str,
        name: &str,
        colours: (egui::Color32, egui::Color32),
    ) -> Key {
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
            colours,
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

    /// Adds it at `rect`, and gives whether it was clicked.
    fn show(&self, ui: &egui::Ui, rect: egui::Rect, lit: bool, named: bool) -> bool {
        let id = ui.scope_id().with(("mark key", self.label.as_str()));
        // Not `Sense::click()`, which takes keyboard focus too. The keyboard has the key itself.
        let response = ui.interact(rect, id, egui::Sense::CLICK);
        response.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), lit, &self.label)
        });

        let (colour, ink) = self.colours;
        let painter = ui.painter();
        let (cap_fill, cap_ink, name_ink) = if lit {
            let fill = if self.key == MarkKey::Clear {
                look::NO_MARK_LIT
            } else {
                colour
            };
            painter.rect_filled(rect, 4.0, fill);
            if self.key == MarkKey::Clear {
                let edge = egui::Stroke::new(1.0, look::EDGE);
                painter.rect_stroke(rect, 4.0, edge, egui::StrokeKind::Inside);
            }
            (look::LIT_CAP, ink, ink)
        } else {
            if response.hovered() {
                painter.rect_filled(rect, 4.0, look::ROW);
            }
            (colour, ink, ui.visuals().text_color())
        };
        let cap = egui::Rect::from_min_size(
            egui::pos2(rect.left() + PADDING, rect.center().y - CAP_HEIGHT / 2.0),
            egui::vec2(self.cap_width(), CAP_HEIGHT),
        );
        painter.rect_filled(cap, 3.0, cap_fill);
        painter.galley(
            cap.center() - self.cap.size() / 2.0,
            self.cap.clone(),
            cap_ink,
        );
        if named {
            let top = rect.center().y - self.name.size().y / 2.0;
            let at = egui::pos2(cap.right() + NAME_GAP, top);
            painter.galley(at, self.name.clone(), name_ink);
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
    let delete = (look::DELETE, look::ON_DELETE);
    let clear = (look::KEY_CAP, ui.visuals().text_color());
    let in_use = (targets.iter().enumerate()).filter(|(_, target)| !target.is_empty());
    let moves = in_use.map(|(i, target)| {
        let (cap, name) = ((i + 1).to_string(), list::target_name(i + 1, target));
        let colours = (look::MOVE, look::ON_MOVE);
        Key::new(ui, MarkKey::Target(i), &cap, &name, colours)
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
    (Form::LitOnly, widest(|key| key.width(true)))
}

/// Adds the keys to `ui`, with `lit` lit, and gives the one clicked. They don't take clicks when no
/// photo is there to mark.
pub fn show(
    ui: &mut egui::Ui,
    targets: &[MoveTarget],
    lit: Option<MarkKey>,
    has_photo: bool,
    room: &Room,
) -> Option<MarkKey> {
    let keys = keys(ui, targets);
    let (form, width) = form(&keys, room);
    let mut clicked = None;
    ui.add_enabled_ui(has_photo, |ui| {
        let size = egui::vec2(width, HEIGHT);
        let (space, _) = ui.allocate_exact_size(size, egui::Sense::empty());
        let mut left = space.left();
        for key in &keys {
            let is_lit = lit == Some(key.key);
            if form == Form::LitOnly && !is_lit {
                continue;
            }
            let named = is_lit || form == Form::Named;
            let size = egui::vec2(key.width(named), HEIGHT);
            let rect = egui::Rect::from_min_size(egui::pos2(left, space.top()), size);
            if key.show(ui, rect, is_lit, named) {
                clicked = Some(key.key);
            }
            left = rect.right() + KEY_GAP;
        }
    });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(name: &str, folder: &str) -> MoveTarget {
        MoveTarget {
            name: name.into(),
            folder: folder.into(),
        }
    }

    /// The keys for `targets`, laid out in Cerno's look.
    fn laid_out(targets: &[MoveTarget]) -> Vec<Key> {
        let ctx = egui::Context::default();
        look::apply(&ctx);
        let mut laid_out = Vec::new();
        let output = ctx.run_ui(Default::default(), |ui| laid_out = keys(ui, targets));
        // Nothing draws this frame, and egui wants to hear that its textures aren't needed.
        { output }.textures_delta.clear();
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
        assert_eq!(of(&six, f32::INFINITY).0, Form::Short);
    }

    #[test]
    fn a_long_name_is_cut() {
        let long = laid_out(&[target("Family pictures for the album at home", "./a")]);
        assert!(long[1].name.elided && long[1].name.size().x <= NAME_MAX);
    }
}
