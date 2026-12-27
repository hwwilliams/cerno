//! Moving through the photos of the browser view, in its strip and grid layouts (D-13, D-24).
//! Kept apart from drawing, so it can be tested.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use cerno_core::Kind;
use eframe::egui::Key;

use crate::list::Row;

/// How the browser view lays out its photos. G switches between them, keeping the current photo
/// (D-13).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// The current photo fit to its space, with a strip of thumbnails under it.
    #[default]
    Strip,
    /// Rows of thumbnails, with a preview of the current photo under the folder tree.
    Grid,
}

impl Layout {
    /// The other layout.
    pub fn toggled(self) -> Layout {
        match self {
            Layout::Strip => Layout::Grid,
            Layout::Grid => Layout::Strip,
        }
    }
}

/// How many cells at least `least` wide fit across `width`. Always at least one.
pub fn columns(width: f32, least: f32) -> usize {
    if width.is_finite() && least > 0.0 {
        ((width / least).floor() as usize).max(1)
    } else {
        1
    }
}

/// A move from the current photo to another.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Previous,
    Next,
    /// The photo above, in the grid.
    RowUp,
    /// The photo below, in the grid.
    RowDown,
    First,
    Last,
}

impl Move {
    /// The move `key` makes in `layout` (D-24). ↑ and ↓ move only in the grid, which has rows.
    pub fn for_key(key: Key, layout: Layout) -> Option<Move> {
        match key {
            Key::ArrowLeft | Key::A => Some(Move::Previous),
            Key::ArrowRight | Key::D => Some(Move::Next),
            Key::ArrowUp if layout == Layout::Grid => Some(Move::RowUp),
            Key::ArrowDown if layout == Layout::Grid => Some(Move::RowDown),
            Key::Home => Some(Move::First),
            Key::End => Some(Move::Last),
            _ => None,
        }
    }

    /// Where the move goes from photo `from` of `count`, laid out `columns` to a row. A move
    /// past either end stops there. ↓ from above a short last row goes to its last photo.
    pub fn target(self, from: Option<usize>, count: usize, columns: usize) -> Option<usize> {
        let last = count.checked_sub(1)?;
        let columns = columns.max(1);
        let Some(from) = from.map(|i| i.min(last)) else {
            return Some(if self == Move::Last { last } else { 0 });
        };
        Some(match self {
            Move::Previous => from.saturating_sub(1),
            Move::Next => (from + 1).min(last),
            Move::RowUp => from.checked_sub(columns).unwrap_or(from),
            Move::RowDown if from / columns < last / columns => {
                from.saturating_add(columns).min(last)
            }
            Move::RowDown => from,
            Move::First => 0,
            Move::Last => last,
        })
    }
}

/// The current photo: the one the picture shows. Held by its row's key, so it stays current as the
/// rows are rebuilt.
#[derive(Debug, Default)]
pub struct Current {
    key: Option<PathBuf>,
    index: Option<usize>,
    /// Picked by a click or a key. Until then the first photo is current, even as the rows fill
    /// in and another photo comes first.
    picked: bool,
    /// The photo last viewed in this folder, until it's found in the rows or another is picked
    /// (D-104).
    last: Option<PathBuf>,
    /// `last` was current before the rows changed, so it doesn't come from the cache.
    was_current: bool,
    /// A photo was picked since `take_viewed` last gave one.
    viewed: bool,
    /// The last step went towards the first photo.
    backwards: bool,
}

impl Current {
    /// Where the current photo sits in the rows.
    pub fn index(&self) -> Option<usize> {
        self.index
    }

    pub fn key(&self) -> Option<&Path> {
        self.key.as_deref()
    }

    /// Makes row `index` current.
    pub fn pick(&mut self, rows: &[Row], index: usize) {
        if let Some(row) = rows.get(index) {
            self.key = Some(row.key.clone());
            self.index = Some(index);
            self.picked = true;
            self.last = None;
            self.viewed = true;
        }
    }

    /// Keeps the photo that's current now, even as others come before it. For when the photos that show
    /// are all known, so a photo added later doesn't take the view.
    pub fn stay(&mut self) {
        self.picked |= self.key.is_some();
        self.forget_last();
    }

    /// Forgets the photo last viewed in this folder, if it hasn't been found yet. A photo kept by
    /// `start_over` stays.
    pub fn forget_last(&mut self) {
        if !self.was_current {
            self.last = None;
        }
    }

    /// The photo picked since the last call, to keep as the last one viewed in its folder.
    pub fn take_viewed(&mut self) -> Option<&Path> {
        let viewed = std::mem::take(&mut self.viewed);
        self.key().filter(|_| viewed)
    }

    /// Makes `step` from the current photo. In side by side, `other` is where the other side's photo sits,
    /// and the step goes past it. Whether the current photo changed.
    pub fn go(&mut self, rows: &[Row], step: Move, columns: usize, other: Option<usize>) -> bool {
        let to = step.target(self.index, rows.len(), columns);
        let to = to.and_then(|to| match other == Some(to) {
            true => {
                let row = matches!(step, Move::RowUp | Move::RowDown).then_some(columns.max(1));
                beside(self.index, to, rows.len(), row)
            }
            false => Some(to),
        });
        to.is_some_and(|to| self.go_to(rows, to))
    }

    /// Goes to the nearest photo that `wanted` takes: the next one, or the previous one when `back`.
    /// With none that way, nothing changes. Whether there was one.
    pub fn seek(&mut self, rows: &[Row], back: bool, mut wanted: impl FnMut(&Row) -> bool) -> bool {
        let Some(from) = self.index.filter(|&i| i < rows.len()) else {
            return false;
        };
        let mut wanted = |&i: &usize| wanted(&rows[i]);
        let found = if back {
            (0..from).rev().find(&mut wanted)
        } else {
            (from + 1..rows.len()).find(&mut wanted)
        };
        if let Some(to) = found {
            self.go_to(rows, to);
        }
        found.is_some()
    }

    /// Makes row `to` current. Whether the current photo changed.
    fn go_to(&mut self, rows: &[Row], to: usize) -> bool {
        let moved = self.index != Some(to);
        if moved && let Some(from) = self.index {
            self.backwards = to < from;
        }
        self.pick(rows, to);
        moved
    }

    /// The current photo and its neighbours in rows `count` long, by how soon each is needed: the next in
    /// the direction last stepped, the one behind, then two more ahead (D-107). At either end, the only way
    /// left to step is ahead. Gives where each one sits, and how many steps away it is. Steps go past
    /// `other`, as in `go`.
    pub fn near(&self, count: usize, other: Option<usize>) -> impl Iterator<Item = (usize, usize)> {
        let current = self.index.filter(|&i| i < count);
        let other = other.filter(|&i| i < count && current != Some(i));
        // Count steps in the rows with the other photo left out.
        let count = count - usize::from(other.is_some());
        let current = current.map(|i| i - usize::from(other.is_some_and(|other| other < i)));
        let backwards = match current {
            Some(0) => false,
            Some(i) if i + 1 == count => true,
            _ => self.backwards,
        };
        [0, 1, -1, 2, 3]
            .into_iter()
            .filter_map(move |ahead: isize| {
                let step = if backwards { -ahead } else { ahead };
                let i = current?.checked_add_signed(step).filter(|&i| i < count)?;
                let i = i + usize::from(other.is_some_and(|other| other <= i));
                Some((i, ahead.unsigned_abs()))
            })
    }

    /// Finds the current photo again in `rows`, which were rebuilt from `before`. One that got or lost
    /// a JPEG is still the same photo. One no longer in them gives way to the next that is, or else to
    /// the last before it. Rows left empty start over.
    ///
    /// The photo last viewed in the folder becomes current once it's in the rows. Until then, and
    /// when it's gone, the first photo is.
    ///
    /// Whether the current photo is the one it was.
    pub fn rebuilt(&mut self, before: &[Row], rows: &[Row]) -> bool {
        if rows.is_empty() {
            let (last, was_current) = (self.last.take(), self.was_current);
            self.start_at(last);
            self.was_current = was_current;
            return false;
        }
        if let Some(i) = self.last.as_deref().and_then(|last| row_of(rows, last)) {
            let same = self.key.as_ref() == Some(&rows[i].key);
            self.pick(rows, i);
            return same;
        }
        let old = self.index.unwrap_or(0);
        let still = self.key.as_deref().and_then(|key| {
            match before.get(old).filter(|row| row.key == key) {
                Some(was) => find_again(rows, was),
                None => with_file(rows, key),
            }
        });
        let index = match still {
            _ if !self.picked => 0,
            Some(still) => still,
            None => {
                // It's the one viewed now.
                self.viewed = true;
                nearest(before, rows, old).unwrap_or(old.min(rows.len() - 1))
            }
        };
        self.index = Some(index);
        self.key = Some(rows[index].key.clone());
        still == Some(index)
    }

    /// As `rebuilt`, when the rows before don't matter.
    #[cfg(test)]
    pub(crate) fn find(&mut self, rows: &[Row]) {
        self.rebuilt(&[], rows);
    }

    /// Starts over in the same folder, for rows with other photos in them. The current photo stays
    /// current once it's in them. Until then, and when it isn't, the first photo is. After rows with
    /// no photos, the one current before them is. The photo last viewed in the folder still goes
    /// first when the scan hasn't found it yet (D-104).
    pub fn start_over(&mut self) {
        let was_current = self.last.is_none() || self.was_current;
        let (key, last) = (self.key.take(), self.last.take());
        self.start_at(if was_current { key.or(last) } else { last });
        self.was_current = was_current;
    }

    /// Starts over in another folder, at `last`, the photo last viewed in it.
    pub fn start_at(&mut self, last: Option<PathBuf>) {
        *self = Current {
            last,
            ..Current::default()
        };
    }
}

/// The photo one past `to`, coming from `from`. At an end, the one before it. A step up or down a grid
/// `columns` wide stays in the row of `to` when that has another photo.
fn beside(from: Option<usize>, to: usize, count: usize, columns: Option<usize>) -> Option<usize> {
    let before = to.checked_sub(1);
    let after = (to + 1 < count).then_some(to + 1);
    let nearest = match from.is_some_and(|i| i > to) {
        true => [before, after],
        false => [after, before],
    };
    let mut nearest = nearest.into_iter().flatten();
    let in_row = |i: &usize| columns.is_some_and(|columns| i / columns == to / columns);
    nearest.clone().find(in_row).or_else(|| nearest.next())
}

/// Where the first photo of `before` after `index` that's still in `rows` sits there, or else the last
/// one before `index`. One that got or lost a JPEG is still the same photo.
fn nearest(before: &[Row], rows: &[Row], index: usize) -> Option<usize> {
    let there: HashMap<&Path, usize> = (rows.iter().zip(0..))
        .flat_map(|(row, i)| files(row).map(move |file| (file, i)))
        .collect();
    let (earlier, later) = before.split_at_checked(index)?;
    let mut near = later.iter().chain(earlier.iter().rev());
    near.find_map(|row| files(row).find_map(|file| there.get(file).copied()))
}

/// The photo's RAF and JPEG, as far as it has them, or its view-only file. The RAF comes
/// first, since a photo that gets another JPEG is still the same one.
fn files(row: &Row) -> impl Iterator<Item = &Path> {
    row.photo.images()
}

/// The kind of a photo that has the other file of a pair than one of this `kind`. A pair has none, and
/// neither has a view-only file, which never pairs (D-180).
fn other_half(kind: Kind) -> Option<Kind> {
    match kind {
        Kind::Raf => Some(Kind::Jpg),
        Kind::Jpg => Some(Kind::Raf),
        Kind::RafJpg | Kind::ViewOnly(_) => None,
    }
}

/// The row of the photo that was `was`. It goes by its files, since another photo can have its name.
pub fn find_again(rows: &[Row], was: &Row) -> Option<usize> {
    files(was).find_map(|file| with_file(rows, file))
}

fn with_file(rows: &[Row], path: &Path) -> Option<usize> {
    rows.iter()
        .position(|row| files(row).any(|file| file == path))
}

/// The row of the photo that `path` is a file of. A photo that lost that file since is found by its
/// other one, a RAF for a JPEG or a JPEG for a RAF, with the same base name (D-01). A second file of
/// the same kind is another photo (D-72), and so is a view-only file (D-180).
pub fn row_of(rows: &[Row], path: &Path) -> Option<usize> {
    let kind = cerno_core::pair([path.to_path_buf()]).first()?.kind();
    let wanted = (path.parent(), path.file_stem());
    let other = |row: &Row| {
        !row.duplicate
            && other_half(kind) == Some(row.kind)
            && (row.key.parent(), row.key.file_stem()) == wanted
    };
    with_file(rows, path).or_else(|| rows.iter().position(other))
}

/// Finds the rows of many photos again at once, as `find_again` and then `row_of` would one by one. A
/// clearing that undo takes back can be thousands of photos.
pub struct FindAgain<'a> {
    by_file: HashMap<&'a Path, &'a Row>,
    /// Photos with one kind of file, by folder and base name, for one that has lost its other file.
    by_name: HashMap<(Option<&'a Path>, Option<&'a OsStr>), &'a Row>,
}

impl<'a> FindAgain<'a> {
    pub fn new(rows: &'a [Row]) -> FindAgain<'a> {
        let by_file = rows
            .iter()
            .flat_map(|row| files(row).map(move |file| (file, row)));
        let by_name = rows
            .iter()
            .filter(|row| !row.duplicate && other_half(row.kind).is_some());
        FindAgain {
            by_file: by_file.collect(),
            by_name: by_name.map(|row| (name_of(&row.key), row)).collect(),
        }
    }

    /// The row the photo that was `was` has now.
    pub fn row(&self, was: &Row) -> Option<&'a Row> {
        let by_file = files(was).find_map(|file| self.by_file.get(file).copied());
        // A second file of the same kind as its key's is another photo (D-72).
        let by_name = || {
            let kind = cerno_core::pair([was.key.clone()]).first()?.kind();
            let row = self.by_name.get(&name_of(&was.key))?;
            (other_half(kind) == Some(row.kind)).then_some(*row)
        };
        by_file.or_else(by_name)
    }
}

/// A photo's folder and base name, by its row's key.
fn name_of(key: &Path) -> (Option<&Path>, Option<&OsStr>) {
    (key.parent(), key.file_stem())
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// The rows of JPEGs with these names, which are never read.
    pub fn rows(names: &[&str]) -> Vec<Row> {
        names
            .iter()
            .map(|n| {
                let key = PathBuf::from(format!("/s/{n}.jpg"));
                Row {
                    photo: cerno_core::pair([key.clone()]).remove(0),
                    key,
                    name: n.to_string(),
                    kind: cerno_core::Kind::Jpg,
                    subfolder: None,
                    duplicate: false,
                }
            })
            .collect()
    }

    /// The row of a photo with these files.
    fn photo_row(files: &[&str]) -> Row {
        let photo = cerno_core::pair(files.iter().map(PathBuf::from)).remove(0);
        Row {
            key: photo.key().unwrap().to_path_buf(),
            name: photo.base().to_string_lossy().into_owned(),
            kind: photo.kind(),
            subfolder: None,
            duplicate: false,
            photo,
        }
    }

    #[test]
    fn a_gif_and_a_photo_with_its_name_dont_stand_in_for_each_other() {
        let (gif, jpg) = (photo_row(&["/s/a.gif"]), photo_row(&["/s/a.jpg"]));
        for (was, there) in [(&gif, &jpg), (&jpg, &gif)] {
            let rows = [there.clone()];
            assert_eq!(row_of(&rows, &was.key), None);
            assert_eq!(FindAgain::new(&rows).row(was), None);
            assert_eq!(row_of(&rows, &there.key), Some(0));
        }
    }

    #[test]
    fn many_photos_are_found_again_as_one_would_be() {
        let now = [
            photo_row(&["/s/a.raf", "/s/a.jpg"]),
            photo_row(&["/s/b.raf"]),
            photo_row(&["/s/c.jpg"]),
            photo_row(&["/s/e.JPG"]),
        ];
        let was = [
            photo_row(&["/s/a.jpg"]),
            photo_row(&["/s/b.jpg"]),
            photo_row(&["/s/c.JPG"]),
            photo_row(&["/s/d.jpg"]),
            photo_row(&["/s/e.raf", "/s/e.jpg"]),
        ];
        let find = FindAgain::new(&now);
        for was in &was {
            let one = find_again(&now, was).or_else(|| row_of(&now, &was.key));
            assert_eq!(find.row(was).map(|row| &row.key), one.map(|i| &now[i].key));
        }
        let found: Vec<_> = was
            .iter()
            .map(|was| find.row(was).map(|r| &r.name))
            .collect();
        assert_eq!(
            found,
            [Some(&"a".into()), Some(&"b".into()), None, None, None]
        );
    }

    fn name<'a>(current: &Current, rows: &'a [Row]) -> Option<&'a str> {
        Some(rows[current.index()?].name.as_str())
    }

    #[test]
    fn keys_move_as_the_key_map_says() {
        use Layout::{Grid, Strip};
        for layout in [Strip, Grid] {
            for key in [Key::ArrowLeft, Key::A] {
                assert_eq!(Move::for_key(key, layout), Some(Move::Previous));
            }
            for key in [Key::ArrowRight, Key::D] {
                assert_eq!(Move::for_key(key, layout), Some(Move::Next));
            }
            assert_eq!(Move::for_key(Key::Home, layout), Some(Move::First));
            assert_eq!(Move::for_key(Key::End, layout), Some(Move::Last));
            assert_eq!(Move::for_key(Key::Enter, layout), None);
        }
        assert_eq!(Move::for_key(Key::ArrowUp, Grid), Some(Move::RowUp));
        assert_eq!(Move::for_key(Key::ArrowDown, Grid), Some(Move::RowDown));
        assert_eq!(Move::for_key(Key::ArrowUp, Strip), None);
        assert_eq!(Move::for_key(Key::ArrowDown, Strip), None);
    }

    #[test]
    fn moves_step_and_stop_at_the_ends() {
        let t = |m: Move, from| m.target(Some(from), 5, 1);
        assert_eq!(t(Move::Next, 2), Some(3));
        assert_eq!(t(Move::Next, 4), Some(4));
        assert_eq!(t(Move::Previous, 2), Some(1));
        assert_eq!(t(Move::Previous, 0), Some(0));
        assert_eq!(t(Move::First, 3), Some(0));
        assert_eq!(t(Move::Last, 1), Some(4));
    }

    #[test]
    fn row_moves_go_a_row_at_a_time() {
        // Seven photos, three to a row:
        //   0 1 2
        //   3 4 5
        //   6
        let t = |m: Move, from| m.target(Some(from), 7, 3);
        assert_eq!(t(Move::RowDown, 1), Some(4));
        assert_eq!(
            t(Move::RowDown, 4),
            Some(6),
            "to the short row's last photo"
        );
        assert_eq!(t(Move::RowDown, 6), Some(6), "the last row stays");
        let eight = Move::RowDown.target(Some(6), 8, 3);
        assert_eq!(eight, Some(6), "even when the row has more photos");
        assert_eq!(t(Move::RowUp, 5), Some(2));
        assert_eq!(t(Move::RowUp, 2), Some(2), "the first row stays");
    }

    #[test]
    fn a_move_with_no_photo_or_no_current_photo() {
        assert_eq!(Move::Next.target(None, 0, 3), None);
        assert_eq!(Move::Next.target(Some(2), 0, 3), None);
        assert_eq!(Move::Next.target(None, 4, 3), Some(0));
        assert_eq!(Move::Last.target(None, 4, 3), Some(3));
        // A current photo past the end, as when rows were dropped, moves from the last.
        assert_eq!(Move::Previous.target(Some(9), 4, 3), Some(2));
        // No columns yet counts as one.
        assert_eq!(Move::RowDown.target(Some(0), 4, 0), Some(1));
    }

    #[test]
    fn columns_fit_the_width() {
        assert_eq!(columns(600.0, 150.0), 4);
        assert_eq!(columns(749.0, 150.0), 4);
        assert_eq!(columns(750.0, 150.0), 5);
        // Too narrow for one still gives one, as does a width not known yet.
        assert_eq!(columns(100.0, 150.0), 1);
        assert_eq!(columns(0.0, 150.0), 1);
        assert_eq!(columns(f32::INFINITY, 150.0), 1);
        assert_eq!(columns(f32::NAN, 150.0), 1);
    }

    #[test]
    fn the_first_photo_is_current_until_one_is_picked() {
        let mut current = Current::default();
        current.find(&[]);
        assert_eq!(current.index(), None);
        let a = rows(&["b", "c"]);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("b"));
        // The scan finds an earlier photo, which comes first.
        let b = rows(&["a", "b", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("a"));
        assert_eq!(current.key(), Some(Path::new("/s/a.jpg")));
    }

    #[test]
    fn a_picked_photo_stays_current_as_rows_move() {
        let mut current = Current::default();
        let a = rows(&["a", "b", "c"]);
        current.pick(&a, 1);
        let b = rows(&["x", "a", "c", "b"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("b"));
    }

    #[test]
    fn a_photo_that_leaves_gives_its_place_to_the_next() {
        let mut current = Current::default();
        let a = rows(&["a", "b", "c"]);
        current.pick(&a, 1);
        let b = rows(&["a", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("c"));
        let c = rows(&["a"]);
        current.find(&c);
        assert_eq!(name(&current, &c), Some("a"), "or to the last");
        current.find(&[]);
        assert_eq!(current.index(), None);
        // Once the rows empty, the first photo is current again as they fill.
        let d = rows(&["b"]);
        current.find(&d);
        let e = rows(&["a", "b"]);
        current.find(&e);
        assert_eq!(name(&current, &e), Some("a"));
    }

    #[test]
    fn a_photo_that_leaves_with_others_gives_way_to_the_next_one_left() {
        let a = rows(&["a", "b", "c", "d", "e"]);
        let after = |names: &[&str]| {
            let mut current = Current::default();
            current.pick(&a, 2);
            current.take_viewed();
            let b = rows(names);
            current.rebuilt(&a, &b);
            let viewed = current.take_viewed().is_some();
            (name(&current, &b).unwrap().to_owned(), viewed)
        };
        assert_eq!(after(&["x", "y", "z", "b", "e"]), ("e".to_owned(), true));
        assert_eq!(after(&["a", "b", "z"]), ("b".to_owned(), true));
        assert_eq!(after(&["a", "c"]), ("c".to_owned(), false), "it's there");
        assert_eq!(after(&["x"]), ("x".to_owned(), true));
    }

    #[test]
    fn a_photo_that_gets_or_loses_its_jpeg_stays_current() {
        let mut raw = rows(&["a", "b"]);
        raw[1].key = "/s/b.raf".into();
        raw[1].kind = Kind::Raf;
        raw[1].photo = cerno_core::pair(["/s/b.raf".into()]).remove(0);
        let mut pair = rows(&["x", "a", "b"]);
        pair[2].kind = Kind::RafJpg;
        pair[2].photo = cerno_core::pair(["/s/b.raf".into(), "/s/b.jpg".into()]).remove(0);
        let mut current = Current::default();
        current.pick(&raw, 1);
        for (before, rows) in [(&raw, &pair), (&pair, &raw)] {
            current.rebuilt(before, rows);
            assert_eq!(name(&current, rows), Some("b"));
        }
        // One takes the place of a photo that goes in the same rebuild too.
        for (before, mut rows) in [(raw.clone(), pair.clone()), (pair, raw)] {
            let at = before.len() - 2;
            current.pick(&before, at);
            rows.remove(rows.len() - 2);
            current.rebuilt(&before, &rows);
            assert_eq!(name(&current, &rows), Some("b"));
        }
    }

    #[test]
    fn a_photo_that_goes_doesnt_give_way_to_another_by_its_name() {
        let row = |files: &[&str]| {
            let photo = cerno_core::pair(files.iter().map(PathBuf::from)).remove(0);
            Row {
                key: photo.key().unwrap().to_path_buf(),
                name: files[0].to_owned(),
                kind: photo.kind(),
                photo,
                subfolder: None,
                duplicate: false,
            }
        };
        // Both JPEGs called a go at once, and the RAF of the other photo stays.
        let before = [
            row(&["/s/a.jpeg", "/s/a.raf"]),
            row(&["/s/a.jpg"]),
            row(&["/s/b.jpg"]),
        ];
        let after = [row(&["/s/a.raf"]), row(&["/s/b.jpg"])];
        let mut current = Current::default();
        current.pick(&before, 1);
        assert!(!current.rebuilt(&before, &after));
        assert_eq!(name(&current, &after), Some("/s/b.jpg"));
        current.pick(&before, 0);
        assert!(current.rebuilt(&before, &after));
        assert_eq!(name(&current, &after), Some("/s/a.raf"));
        // Its RAF gets another JPEG, and its own one comes first as a photo by itself.
        let before = [row(&["/s/a.jpg", "/s/a.raf"]), row(&["/s/b.jpg"])];
        let after = [
            row(&["/s/a.jpg"]),
            row(&["/s/a.jpeg", "/s/a.raf"]),
            row(&["/s/b.jpg"]),
        ];
        current.pick(&before, 0);
        assert!(current.rebuilt(&before, &after));
        assert_eq!(name(&current, &after), Some("/s/a.jpeg"));
    }

    #[test]
    fn once_all_photos_are_known_an_earlier_one_doesnt_take_the_view() {
        let mut current = last("gone.jpg");
        current.find(&rows(&["b"]));
        current.stay();
        let a = rows(&["a", "b", "gone"]);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("b"));
        assert_eq!(current.take_viewed(), None);
        // A folder that was empty starts at its first photo.
        let mut current = Current::default();
        current.find(&[]);
        current.stay();
        current.find(&a);
        assert_eq!(name(&current, &a), Some("a"));
    }

    #[test]
    fn near_leans_the_way_the_last_step_went() {
        let rows = rows(&["a", "b", "c", "d", "e", "f", "g", "h"]);
        let mut current = Current::default();
        let near = |current: &Current| -> Vec<usize> {
            let near = current.near(rows.len(), None);
            near.map(|(i, _)| i).collect()
        };
        assert!(near(&current).is_empty(), "no current photo");
        current.find(&rows);
        assert_eq!(near(&current), [0, 1, 2, 3]);
        current.pick(&rows, 3);
        current.go(&rows, Move::Next, 1, None);
        assert_eq!(near(&current), [4, 5, 3, 6, 7]);
        current.go(&rows, Move::Previous, 1, None);
        assert_eq!(near(&current), [3, 2, 4, 1, 0]);
        let steps: Vec<_> = current
            .near(rows.len(), None)
            .map(|(_, steps)| steps)
            .collect();
        assert_eq!(steps, [0, 1, 1, 2, 3]);
        // At either end, all three lie the only way left to go.
        current.go(&rows, Move::First, 1, None);
        current.go(&rows, Move::Previous, 1, None);
        assert_eq!(near(&current), [0, 1, 2, 3]);
        current.go(&rows, Move::Last, 1, None);
        assert_eq!(near(&current), [7, 6, 5, 4]);
        assert_eq!(current.near(5, None).count(), 0, "the rows were cut short");
    }

    #[test]
    fn go_moves_and_says_whether_it_did() {
        let mut current = Current::default();
        let a = rows(&["a", "b", "c"]);
        current.find(&a);
        assert!(current.go(&a, Move::Next, 1, None));
        assert_eq!(name(&current, &a), Some("b"));
        assert!(current.go(&a, Move::Last, 1, None));
        assert!(!current.go(&a, Move::Next, 1, None));
        assert!(!current.go(&[], Move::Next, 1, None));
        // A moved photo is picked, so it stays current as rows move.
        let b = rows(&["x", "a", "b", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("c"));
    }

    #[test]
    fn go_steps_past_the_other_sides_photo_or_stops_short() {
        use Move::{First, Last, Next, Previous, RowDown, RowUp};

        let photos = rows(&["a", "b", "c", "d", "e", "f", "g"]);
        for (count, columns, from, other, step, to) in [
            (4, 1, 1, 2, Next, 3),
            (4, 1, 2, 3, Next, 2),
            (4, 1, 2, 1, Previous, 0),
            (4, 1, 3, 0, First, 1),
            (4, 1, 1, 0, First, 1),
            (4, 1, 1, 0, Previous, 1),
            (4, 1, 1, 3, Last, 2),
            (4, 1, 2, 3, Last, 2),
            (7, 3, 1, 4, RowDown, 5),
            (7, 3, 5, 2, RowUp, 1),
            (7, 3, 4, 6, RowDown, 5),
            (7, 3, 3, 0, RowUp, 1),
            // These stay in the row they step to.
            (7, 3, 6, 3, RowUp, 4),
            (7, 3, 2, 5, RowDown, 4),
        ] {
            let rows = &photos[..count];
            let mut current = Current::default();
            current.pick(rows, from);
            assert_eq!(current.go(rows, step, columns, Some(other)), from != to);
            assert_eq!(
                current.index(),
                Some(to),
                "{step:?} from {from} past {other}"
            );
        }
    }

    #[test]
    fn go_with_no_current_photo_picks_one_beside_the_other_sides_photo() {
        let rows = rows(&["a", "b", "c", "d"]);
        let mut current = Current::default();
        assert!(!current.go(&rows[..1], Move::Next, 1, Some(0)));
        assert_eq!(current.index(), None);
        assert!(current.go(&rows, Move::Next, 1, Some(0)));
        assert_eq!(name(&current, &rows), Some("b"));

        let mut current = Current::default();
        assert!(current.go(&rows, Move::Last, 1, Some(3)));
        assert_eq!(name(&current, &rows), Some("c"));
    }

    #[test]
    fn near_counts_steps_past_the_other_sides_photo() {
        let rows = rows(&["a", "b", "c", "d", "e", "f", "g"]);
        let mut current = Current::default();
        current.pick(&rows, 3);
        assert!(
            current
                .near(7, Some(4))
                .eq([(3, 0), (5, 1), (2, 1), (6, 2)])
        );
        assert!(current.near(7, Some(7)).eq(current.near(7, None)));
    }

    #[test]
    fn go_and_near_with_every_pair_in_small_grids() {
        use Move::{First, Last, Next, Previous, RowDown, RowUp};

        let photos = rows(&["a", "b", "c", "d", "e", "f", "g"]);
        for count in 2..=photos.len() {
            let rows = &photos[..count];
            for from in 0..count {
                for other in 0..count {
                    let kept: Vec<_> = (0..count).filter(|&i| i != other || i == from).collect();
                    for backwards in [false, true] {
                        let current = Current {
                            index: Some(from),
                            backwards,
                            ..Current::default()
                        };
                        let reduced = Current {
                            index: kept.iter().position(|&i| i == from),
                            backwards,
                            ..Current::default()
                        };
                        let expected = reduced
                            .near(kept.len(), None)
                            .map(|(i, steps)| (kept[i], steps));
                        assert!(
                            current.near(count, Some(other)).eq(expected),
                            "{count} photos, current {from}, other {other}, backwards {backwards}"
                        );
                    }
                    for columns in 1..=4 {
                        for step in [Previous, Next, RowUp, RowDown, First, Last] {
                            let mut current = Current::default();
                            current.pick(rows, from);
                            let expected = step.target(Some(from), count, columns);
                            assert_eq!(
                                current.go(rows, step, columns, None),
                                expected != Some(from)
                            );
                            assert_eq!(current.index(), expected);

                            current.pick(rows, from);
                            current.go(rows, step, columns, Some(other));
                            assert_ne!(
                                current.index(),
                                Some(other),
                                "{count} photos, {columns} columns, {step:?} from {from} past {other}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn seek_goes_to_the_nearest_photo_wanted_and_stays_when_there_is_none() {
        let rows = rows(&["a", "b", "c", "d", "e", "f"]);
        let mut current = Current::default();
        let wanted = |row: &Row| ["a", "d", "e"].contains(&row.name.as_str());
        assert!(!current.seek(&rows, false, wanted), "no current photo");
        current.find(&rows);
        assert!(current.seek(&rows, false, wanted));
        assert_eq!(name(&current, &rows), Some("d"));
        assert!(current.seek(&rows, false, wanted));
        assert!(!current.seek(&rows, false, wanted));
        assert_eq!(name(&current, &rows), Some("e"));
        assert!(current.seek(&rows, true, wanted));
        // The pictures behind load first now.
        assert_eq!(current.near(rows.len(), None).nth(1), Some((2, 1)));
        assert!(current.seek(&rows, true, wanted));
        assert!(!current.seek(&rows, true, wanted));
        assert_eq!(name(&current, &rows), Some("a"));
        // The rows were cut short.
        current.pick(&rows, 5);
        assert!(!current.seek(&rows[..2], true, wanted));
        assert_eq!(current.index(), Some(5));
    }

    #[test]
    fn a_seek_that_finds_none_leaves_the_last_photo_to_be_found() {
        let mut current = last("c.jpg");
        let a = rows(&["a", "b"]);
        current.find(&a);
        assert!(!current.seek(&a, false, |_| false));
        assert_eq!(current.take_viewed(), None);
        let b = rows(&["a", "b", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("c"));
    }

    #[test]
    fn another_folder_starts_over() {
        let mut current = Current::default();
        let a = rows(&["a", "b"]);
        current.pick(&a, 1);
        current.start_at(None);
        assert_eq!(current.index(), None);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("a"));
    }

    #[test]
    fn rows_with_other_photos_keep_the_current_one_or_start_at_the_first() {
        let mut current = Current::default();
        let all = rows(&["a", "b", "c"]);
        current.pick(&all, 2);
        // None of the photos has come in yet, and then only one that comes before it.
        current.start_over();
        current.find(&[]);
        current.find(&rows(&["b"]));
        assert_eq!(current.index(), Some(0));
        let some = rows(&["b", "c"]);
        current.find(&some);
        assert_eq!(name(&current, &some), Some("c"));
        // It's back after no rows. Emptying the cache doesn't touch it.
        current.start_over();
        current.find(&[]);
        assert_eq!(current.index(), None);
        current.forget_last();
        current.start_over();
        current.find(&all);
        assert_eq!(name(&current, &all), Some("c"));
        // After rows without it, the one that was current there is.
        current.start_over();
        let others = rows(&["b", "d"]);
        current.find(&others);
        assert_eq!(name(&current, &others), Some("b"));
        current.start_over();
        current.find(&all);
        assert_eq!(name(&current, &all), Some("b"));
    }

    #[test]
    fn the_last_photo_viewed_is_still_waited_for_after_starting_over() {
        let mut current = last("c.jpg");
        let some = rows(&["a", "b"]);
        current.find(&some);
        current.start_over();
        current.find(&some);
        assert_eq!(name(&current, &some), Some("a"));
        let all = rows(&["a", "b", "c"]);
        current.find(&all);
        assert_eq!(name(&current, &all), Some("c"));
    }

    /// A folder's photo that was last viewed.
    fn last(file: &str) -> Current {
        let mut current = Current::default();
        current.start_at(Some(Path::new("/s").join(file)));
        current
    }

    #[test]
    fn the_last_photo_viewed_is_current_once_the_scan_finds_it() {
        let mut current = last("c.jpg");
        // The scan has read nothing yet, and then only some of the photos.
        current.find(&[]);
        let a = rows(&["a", "b"]);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("a"));
        assert_eq!(current.take_viewed(), None);
        let b = rows(&["a", "b", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("c"));
        let c = rows(&["c", "a", "b"]);
        current.find(&c);
        assert_eq!(name(&current, &c), Some("c"), "it stays current");
    }

    #[test]
    fn a_step_before_the_last_photo_is_found_stays_where_it_went() {
        let mut current = last("c.jpg");
        let a = rows(&["a", "b"]);
        current.find(&a);
        current.go(&a, Move::Next, 1, None);
        let b = rows(&["a", "b", "c"]);
        current.find(&b);
        assert_eq!(name(&current, &b), Some("b"));
    }

    #[test]
    fn a_last_photo_forgotten_before_its_found_leaves_the_first() {
        let mut current = last("b.jpg");
        current.forget_last();
        let a = rows(&["a", "b"]);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("a"));
        assert_eq!(current.take_viewed(), None);
    }

    #[test]
    fn a_last_photo_is_found_by_its_other_file_but_first_by_its_own() {
        let mut current = last("b.raf");
        let a = rows(&["a", "b"]);
        current.find(&a);
        assert_eq!(name(&current, &a), Some("b"));
        // A second JPEG with its base name is another photo (D-72).
        let mut current = last("b.jpeg");
        current.find(&a);
        assert_eq!(name(&current, &a), Some("a"));
        // One got a JPEG since. The other has the same base name, and pairs with nothing (D-72).
        let mut b = rows(&["a", "b", "b"]);
        b[1].photo = cerno_core::pair(["/s/b.raf".into()]).remove(0);
        b[2].photo = cerno_core::pair(["/s/b.RAF".into(), "/s/b.jpg".into()]).remove(0);
        let mut current = last("b.RAF");
        current.find(&b);
        assert_eq!(current.index(), Some(2));
    }

    #[test]
    fn only_a_photo_picked_counts_as_viewed_and_only_once() {
        let mut current = Current::default();
        let a = rows(&["a", "b"]);
        current.find(&a);
        assert_eq!(current.take_viewed(), None);
        current.go(&a, Move::Next, 1, None);
        assert_eq!(current.take_viewed(), Some(Path::new("/s/b.jpg")));
        assert_eq!(current.take_viewed(), None);
    }
}
