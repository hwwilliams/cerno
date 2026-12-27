//! Side by side: two photos next to each other, to compare them (D-26, D-29). One side is active, and
//! its photo is the current one, which the keys act on. The other side's photo stays put.

use eframe::egui::{self, Rangef, Rect, Vec2, pos2};

use crate::browse::Current;
use crate::list::Row;
use crate::selection::Selection;

/// The width of the active side's outline. The other side keeps the room for it, so its picture is as
/// big.
pub const OUTLINE: f32 = 3.0;

/// The space between the outline and what's in it.
const OUTLINE_GAP: f32 = 1.0;

/// The space between the two sides.
const BETWEEN: f32 = 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
}

impl Side {
    pub const BOTH: [Side; 2] = [Side::Left, Side::Right];

    pub fn across(self) -> Side {
        match self {
            Side::Left => Side::Right,
            Side::Right => Side::Left,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Side::Left => "Left side",
            Side::Right => "Right side",
        }
    }
}

/// Side by side, while it's on.
#[derive(Debug)]
pub struct Compare {
    /// The side with the current photo.
    active: Side,
    /// The other side's photo.
    other: Current,
    /// The size of the frame that both photos zoom in, once one of them has loaded.
    pub frame: Option<Vec2>,
    /// Where the captions are in the window's height, for a message to show over them. None until they're
    /// drawn.
    pub bar_at: Option<Rangef>,
}

impl Compare {
    /// Shows the two photos selected, in their order. Otherwise shows the `current` photo and the next one.
    /// The current photo stays current when it's one of the two, or else the left one becomes it. None when
    /// there's no next photo.
    pub fn start(rows: &[Row], current: &mut Current, selection: &Selection) -> Option<Compare> {
        let selected = || {
            let is_in = |i: &usize| selection.contains(&rows[*i].key);
            let mut selected = (0..rows.len()).filter(is_in);
            Some((selected.next()?, selected.next()?))
        };
        let two = (selection.len() == 2).then(selected).flatten();
        let (left, right) = match two {
            Some(two) => two,
            None => {
                let current = current.index()?;
                (current, current + 1)
            }
        };
        rows.get(right)?;
        let is_right = current.index() == Some(right);
        let (active, now, then) = match is_right {
            true => (Side::Right, right, left),
            false => (Side::Left, left, right),
        };
        let mut other = Current::default();
        other.pick(rows, then);
        current.pick(rows, now);
        Some(Compare {
            active,
            other,
            frame: None,
            bar_at: None,
        })
    }

    pub fn active(&self) -> Side {
        self.active
    }

    /// Where the other side's photo sits in the rows.
    pub fn other(&self) -> Option<usize> {
        self.other.index()
    }

    /// Makes the other side active. Its photo becomes the `current` one.
    pub fn switch(&mut self, rows: &[Row], current: &mut Current) {
        let Some(other) = self.other.index() else {
            return;
        };
        std::mem::swap(current, &mut self.other);
        // It's the one viewed now.
        current.pick(rows, other);
        self.active = self.active.across();
    }

    /// Finds the other side's photo again in `rows`, which were rebuilt from `before`. Whether it's still
    /// there.
    pub fn rebuilt(&mut self, before: &[Row], rows: &[Row]) -> bool {
        self.other.rebuilt(before, rows)
    }
}

/// Where one side draws.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pane {
    /// The whole side, with its outline along the edge.
    pub whole: Rect,
    /// The space for the picture.
    pub space: Rect,
    /// The caption under it.
    pub caption: Rect,
}

/// Splits `space` into the left side and the right one, which are as big. `caption` gives the height of a
/// caption by its width.
pub fn split(ui: &egui::Ui, space: Rect, caption: impl Fn(f32) -> f32) -> [Pane; 2] {
    let width = ((space.width() - BETWEEN) / 2.0).max(0.0);
    let ppp = ui.pixels_per_point();
    let width = (width * ppp).floor() / ppp;
    let inset = (OUTLINE + OUTLINE_GAP).min(width / 2.0);
    let inset = inset.min(space.height().max(0.0) / 2.0);
    [space.left(), space.right() - width].map(|left| {
        let whole = Rect::from_min_max(
            pos2(left, space.top()),
            pos2(left + width, space.bottom().max(space.top())),
        );
        let inside = whole.shrink(inset);
        let height = caption(inside.width()).min(inside.height());
        let (space, caption) = inside.split_top_bottom_at_y(inside.bottom() - height);
        Pane {
            whole,
            space,
            caption,
        }
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use eframe::egui::vec2;

    use super::*;
    use crate::slots::tests::in_a_window;

    fn rows(names: &str) -> Vec<Row> {
        let row = |name: char| {
            let key = PathBuf::from(format!("/s/{name}.jpg"));
            Row {
                photo: cerno_core::pair([key.clone()]).remove(0),
                key,
                name: name.to_string(),
                kind: cerno_core::Kind::Jpg,
                subfolder: None,
                duplicate: false,
            }
        };
        names.chars().map(row).collect()
    }

    /// Starts on photo `current` of a to e with these selected.
    fn start(current: usize, selected: &str) -> (Vec<Row>, Current, Option<Compare>) {
        let rows = rows("abcde");
        let mut now = Current::default();
        now.pick(&rows, current);
        let mut selection = Selection::default();
        for name in selected.chars() {
            selection.toggle(&PathBuf::from(format!("/s/{name}.jpg")));
        }
        let compare = Compare::start(&rows, &mut now, &selection);
        (rows, now, compare)
    }

    /// The left photo and the right one, with the current one's in capitals.
    fn sides(rows: &[Row], current: &Current, compare: &Compare) -> String {
        let name = |i: Option<usize>| rows[i.unwrap()].name.clone();
        let (now, other) = (name(current.index()).to_uppercase(), name(compare.other()));
        match compare.active() {
            Side::Left => now + &other,
            Side::Right => other + &now,
        }
    }

    #[test]
    fn it_starts_with_two_selected_photos_or_the_current_one_and_the_next() {
        for (current, selected, expected) in [
            (0, "", Some("Ab")),
            (3, "", Some("De")),
            // There's no next one.
            (4, "", None),
            // The selected ones show in their order, wherever the current one is.
            (0, "db", Some("Bd")),
            (4, "db", Some("Bd")),
            (1, "db", Some("Bd")),
            (3, "db", Some("bD")),
            // Any other number of them is no pair.
            (1, "d", Some("Bc")),
            (1, "abd", Some("Bc")),
        ] {
            let (rows, now, compare) = start(current, selected);
            let shown = compare.map(|compare| sides(&rows, &now, &compare));
            assert_eq!(shown.as_deref(), expected, "{current} with {selected:?}");
        }
        let mut none = Current::default();
        assert!(Compare::start(&[], &mut none, &Selection::default()).is_none());
    }

    #[test]
    fn switching_makes_the_other_sides_photo_current_and_moves_neither() {
        let (rows, mut now, compare) = start(1, "");
        let mut compare = compare.unwrap();
        now.take_viewed();
        for expected in ["bC", "Bc", "bC"] {
            compare.switch(&rows, &mut now);
            assert_eq!(sides(&rows, &now, &compare), expected);
            let viewed = rows[now.index().unwrap()].key.as_path();
            assert_eq!(now.take_viewed(), Some(viewed));
        }
    }

    #[test]
    fn the_other_photo_is_found_again_until_it_goes() {
        let (before, mut now, compare) = start(1, "");
        let mut compare = compare.unwrap();
        let more = rows("0abcde");
        assert!(compare.rebuilt(&before, &more) && now.rebuilt(&before, &more));
        assert_eq!(sides(&more, &now, &compare), "Bc");
        assert!(!compare.rebuilt(&more, &rows("0abde")));
        assert!(!compare.rebuilt(&rows("0abde"), &[]));
    }

    #[test]
    fn both_sides_are_as_big_and_the_caption_is_under_the_picture() {
        in_a_window(|ui| {
            for size in [
                vec2(1000.0, 700.0),
                vec2(233.3, 167.1),
                vec2(5.0, 9.0),
                Vec2::ZERO,
            ] {
                let space = Rect::from_min_size(pos2(10.0, 20.0), size);
                let [left, right] = split(ui, space, |_| 40.0);
                assert_eq!(left.space.size(), right.space.size(), "{size:?}");
                assert!(left.whole.right() <= right.whole.left() || size.x < BETWEEN);
                for pane in [left, right] {
                    assert!(space.contains_rect(pane.whole), "{pane:?} in {space:?}");
                    assert!(pane.whole.contains_rect(pane.space));
                    assert!(pane.whole.contains_rect(pane.caption));
                    assert!(pane.space.bottom() <= pane.caption.top());
                    assert!(!pane.space.is_negative() && !pane.caption.is_negative());
                }
            }
        });
    }
}
