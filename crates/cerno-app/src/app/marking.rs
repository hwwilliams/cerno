//! Marks, turns and their undo.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use cerno_core::{Border, Kind, Mark, MoveTarget, Turn};

use super::{App, display_name};
use crate::browse::{self, Move};
use crate::list::{self, Row};
use crate::marks::{Finished, Given, MarkKey, Marks, ToUndo};
use crate::show::Filter;

/// How long a mark key or U may hold up the window, to read sidecars or to wait for them to be written.
pub(super) const MARKS_READ_FOR: Duration = Duration::from_millis(100);

impl App {
    /// Goes to the next unmarked photo in view, or the previous one when `back`. With none that way,
    /// the view stays, and a message says so (D-101). A mark that hasn't come in yet is read now, so
    /// no marked photo passes for an unmarked one, and the next key acts on the photo gone to. One
    /// that undo is still putting back is waited for. One that can't be read doesn't count as unmarked, as in the filter. A duplicate (D-86)
    /// and a view-only file (D-180) are passed over, since they can't be marked.
    pub(super) fn go_to_unmarked(&mut self, back: bool) {
        if self.rows.is_empty() {
            return;
        }
        (self.marks).wait_for_guessed(&self.rows, Instant::now() + self.marks_read_for);
        let other = self.other().map(|i| &self.rows[i].key);
        let has_other = other.is_some();
        let unmarked = |row: &Row| {
            row.can_be_marked()
                && other != Some(&row.key)
                && self.marks.read_now(row).is_none()
                && self.marks.is_known(&row.key)
        };
        if self.current.seek(&self.rows, back, unmarked) {
            self.reveal = true;
            return;
        }
        let way = if back { "before" } else { "after" };
        // The Unmarked filter shows a photo only once its mark has been read.
        let waiting = *self.show.filter() == Filter::Unmarked && self.show.is_reading();
        let restoring = self.rows.iter().any(|row| self.marks.is_guessed(&row.key));
        let no = if has_other { "No other" } else { "No" };
        let text = if waiting || restoring || self.is_scanning() {
            format!("{no} unmarked photo {way} this one yet. Cerno is still reading the folder.")
        } else {
            format!("{no} unmarked photo {way} this one.")
        };
        self.notice.say(text);
        self.held_u.ended = true;
    }

    /// Whether a mark goes to the selected photos, rather than to the current one (D-190). In full view, the
    /// selection can't be seen. In side by side, the active side's photo gets it.
    fn acts_on_selected(&self) -> bool {
        !self.selection.is_empty() && !self.full_view && self.compare.is_none()
    }

    /// Marks the photos that `key` acts on for what it stands for: the selected ones, or else the current one.
    pub(super) fn mark(&mut self, key: MarkKey) {
        let on_selected = self.acts_on_selected();
        // The selected photos stay in view, wherever the current one is.
        self.reveal |= !on_selected;
        if self.current_row().is_none() {
            return;
        }
        let settings = &self.settings.in_use;
        let mark = match key {
            MarkKey::Clear => None,
            MarkKey::Delete => Some(Mark::Delete),
            MarkKey::Target(i) if settings.targets[i].is_empty() => {
                let text = format!("Move target {} isn't set. Press , to open Settings.", i + 1);
                return self.notice.say(text);
            }
            // One typed into the settings file by hand.
            MarkKey::Target(i) if settings.target_problem(i, list::home()).is_some() => {
                let n = i + 1;
                let text = format!("Move target {n} can't be used. Press , to correct it.");
                return self.notice.warn(text);
            }
            MarkKey::Target(i) => Some(Mark::Move(settings.targets[i].folder.clone())),
        };
        if on_selected {
            self.mark_selected(mark);
        } else {
            self.mark_current(mark);
        }
    }

    /// Gives the current photo `mark`, or none, and goes on to the next photo when Settings say so (D-18).
    /// When the photo has the mark already, it's cleared, and the photo stays current (D-28). The picture
    /// shows the mark for a moment.
    fn mark_current(&mut self, mark: Option<Mark>) {
        let Some(index) = self.current.index() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if !row.can_be_marked() && mark.is_some() {
            return self.refuse(index, "marked");
        }
        (self.marks).wait_for_guessed([row], Instant::now() + self.marks_read_for);
        let now = self.marks.read_now(row);
        let mark = mark.filter(|mark| !list::is_mark(now.as_ref(), Some(mark)));
        // What undo is still putting back is only a guess, so a cleared mark is written all the same.
        // Nothing is known of one whose linked drive doesn't answer, so it's written too.
        if mark == now && !self.marks.is_guessed(&row.key) && self.marks.is_read(&row.key) {
            // There's no mark to clear, or there's one that can't be read.
            if let Err(error) = self.marks.check(row) {
                let name = row.photo.base().to_string_lossy();
                let text = format!("Can't read the mark of {name}: {error}");
                self.notice.warn(text);
            }
            return;
        }
        let settings = &self.settings.in_use;
        let time = self.ctx.input(|i| i.time);
        self.flash.set(mark.as_ref(), &settings.targets, time);
        let marked = mark.is_some();
        self.marks.set(row, mark);
        if marked && settings.go_to_next {
            self.current.go(&self.rows, Move::Next, 1, self.other());
        } else {
            // It stays current, even as a scan brings in photos before it.
            self.current.pick(&self.rows, index);
        }
    }

    /// Gives the selected photos `mark`, or none (D-190). When each of them has the mark already, it's cleared
    /// from all of them. `poll_marks` says how many changed, so the picture, which may be of another photo,
    /// shows no mark. A mark goes on to the photo after the last of them when Settings say so (D-191).
    pub(super) fn mark_selected(&mut self, mark: Option<Mark>) {
        let is_in = |(_, row): &(usize, &Row)| self.selection.contains(&row.key);
        let selected: Vec<_> = self.rows.iter().enumerate().filter(is_in).collect();
        let Some(&(last, _)) = selected.last() else {
            return;
        };
        let rows = selected.iter().map(|&(_, row)| row);
        let rows: Vec<&Row> = rows.filter(|row| row.can_be_marked()).collect();
        let left_out = selected.len() - rows.len();
        if rows.is_empty() {
            return match left_out {
                1 => self.refuse(last, "marked"),
                _ => self
                    .notice
                    .warn("None of the selected files can be marked."),
            };
        }
        // None for one that hasn't been read yet.
        let has = |marks: &Marks, row: &Row, mark: Option<&Mark>| {
            let now = marks.known(&row.key)?;
            Some(now.is_ok_and(|now| list::is_mark(now, mark)))
        };
        // Mostly they've all been read by now. The ones that haven't are read here, when each of the others has
        // the mark. So is what undo is still putting back on one that wasn't. When that takes too long, they all
        // get the mark, which changes none that has it.
        let until = Instant::now() + self.marks_read_for;
        let mut all_have = |mark: &Mark| {
            let mark = Some(mark);
            (rows.iter()).all(|row| has(&self.marks, row, mark) != Some(false)) && {
                self.marks.wait_for_guessed(rows.iter().copied(), until);
                (rows.iter()).all(|row| {
                    has(&self.marks, row, mark) == Some(true)
                        || Instant::now() < until
                            && list::is_mark(self.marks.read_now(row).as_ref(), mark)
                })
            }
        };
        let mark = mark.filter(|mark| !all_have(mark));
        // One that hasn't been read is written too, and the worker finds out what it had.
        let change = |row: &&Row| has(&self.marks, row, mark.as_ref()) != Some(true);
        let change: Vec<&Row> = rows.into_iter().filter(change).collect();
        if change.is_empty() {
            let text = marks_changed(None, 0, &[]) + &Given::Mark(None).left_out(left_out);
            return self.notice.say(text);
        }
        let marked = mark.is_some();
        self.flash.clear();
        self.marks.set_selected(change, mark, left_out);
        if marked && self.settings.in_use.go_to_next {
            self.go_on_after(last);
        } else if let Some(index) = self.current.index() {
            // It stays current, even as a scan brings in photos before it.
            self.current.pick(&self.rows, index);
        }
    }

    /// Goes to the photo after the one at `last`, the last of the selected photos, and selects none (D-191).
    fn go_on_after(&mut self, last: usize) {
        self.current.pick(&self.rows, last);
        self.current.go(&self.rows, Move::Next, 1, None);
        self.selection.clear();
        self.reveal = true;
    }

    /// Turns the current photo 90°, and stays on it (D-105). It shows once the sidecar has it.
    pub(super) fn turn(&mut self, turn: Turn) {
        let Some(index) = self.current.index() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if !row.can_be_marked() {
            return self.refuse(index, "turned");
        }
        self.marks.turn(row, turn);
        // It stays current, even as a scan brings in photos before it.
        self.current.pick(&self.rows, index);
    }

    /// Says why the photo of the row at `index`, a duplicate or a view-only file, can't be `done`.
    pub(super) fn refuse(&mut self, index: usize, done: &str) {
        let row = &self.rows[index];
        let name = display_name(&row.key);
        let text = match row.kind {
            Kind::ViewOnly(format) => format!(
                "Cerno only shows {} files, and can't mark, turn, crop or export them.",
                format.name()
            ),
            _ => "Another file here has the same name, and they would share a sidecar.".to_owned(),
        };
        self.notice.warn(format!("{name} can't be {done}. {text}"));
    }

    /// Takes back the last mark, and goes back to its photo. One that isn't in view has its own folder
    /// picked in the tree. One that the filter hides shows until another filter or folder is picked.
    pub(super) fn undo(&mut self) {
        match self.marks.to_undo() {
            None => self.notice.say("Nothing to undo."),
            Some(ToUndo::Mark(row)) => {
                let row = row.clone();
                let now = self.go_back_to(&row, &[]);
                self.marks
                    .undo(|_| now.clone().unwrap_or_else(|| row.clone()));
                self.flash.clear();
                self.notice.say("Mark undone.");
            }
            Some(ToUndo::Selected(rows)) => {
                let rows: Vec<Row> = rows.into_iter().cloned().collect();
                self.go_back_to_one_of(&rows);
                self.undo_all();
                self.notice.say("Marks undone.");
            }
            // Its photos may be in several folders, so the view stays where it is (D-132).
            Some(ToUndo::Clearing) => {
                self.undo_all();
                // Not counted, as some may still come back from the clearing unchanged.
                self.notice.say("Cleared marks restored.");
            }
        }
    }

    /// Takes back the last step, which was made on more than one photo.
    fn undo_all(&mut self) {
        let all = self.every_row();
        // Each one may have got, lost or changed its JPEG since, and then its row has another key.
        let find = browse::FindAgain::new(&all);
        self.marks.undo(|was| find.row(was).unwrap_or(was).clone());
        self.flash.clear();
    }

    /// The rows of every photo found so far, in all the folders.
    fn every_row(&self) -> Vec<Row> {
        match (&self.scan, &self.root) {
            (Some(scan), Some(root)) => list::rows(scan.scanned(), root),
            _ => Vec::new(),
        }
    }

    /// Goes back to one of the photos whose rows these were, and shows those that the filter hides. The
    /// current photo stays when it's one of them. Otherwise it goes to the last one still in the folder, or to the
    /// last one still in any folder.
    fn go_back_to_one_of(&mut self, rows: &[Row]) {
        let Some(last) = rows.last() else {
            return;
        };
        let find = browse::FindAgain::new(self.show.photos());
        let here: Vec<&Row> = rows.iter().filter_map(|row| find.row(row)).collect();
        let current = here
            .iter()
            .find(|row| Some(row.key.as_path()) == self.current.key());
        let to = match current.or(here.last()) {
            Some(row) => (*row).clone(),
            None => {
                let all = self.every_row();
                let find = browse::FindAgain::new(&all);
                let left = rows.iter().rev().find_map(|row| find.row(row));
                left.unwrap_or(last).clone()
            }
        };
        self.go_back_to(&to, rows);
    }

    /// Goes back to the photo whose row this was, for undo, and shows it and the others of its `group` that
    /// the filter hides. Gives the row it has now, when it's still there.
    fn go_back_to(&mut self, row: &Row, group: &[Row]) -> Option<Row> {
        // It may have got, lost or changed its JPEG since, and then its row has another key.
        let row_now = |photos: &[Row]| {
            let found = browse::find_again(photos, row);
            Some(photos[found.or_else(|| browse::row_of(photos, &row.key))?].clone())
        };
        let mut now = row_now(self.show.photos());
        if now.is_none()
            && let Some(folder) = row.key.parent()
            // A folder that's gone isn't opened. With its folder open, a photo that's gone leaves
            // the view where it is. One that's still there is in an export folder, which the
            // folders above leave out (D-31).
            && !self.is_gone(folder)
            && (!self.selected.as_deref().is_some_and(|open| folder.starts_with(open))
                || (self.scan.as_ref())
                    .is_some_and(|scan| row_now(&list::rows(scan.scanned(), folder)).is_some()))
        {
            // One picked earlier in this frame is still the last viewed in the folder it leaves.
            self.keep_viewed();
            self.select_folder(folder.to_path_buf());
            self.show.keep(&row.key);
            self.current.start_at(Some(row.key.clone()));
            self.reveal_folder = true;
            // Takes in the folder's photos now, for the next key and for scrolling to this one.
            self.picked_folder = true;
            self.refresh();
            now = row_now(self.show.photos());
        }
        if let Some(now) = &now {
            self.show.keep(&now.key);
            let find = browse::FindAgain::new(self.show.photos());
            let others = group.iter().filter_map(|row| find.row(row));
            let others: Vec<PathBuf> = others.map(|row| row.key.clone()).collect();
            others.iter().for_each(|key| self.show.keep(key));
            self.update_rows();
            if let Some(i) = self.rows.iter().position(|r| r.key == now.key) {
                self.go_to(i);
            }
        }
        now
    }

    /// Takes in the marks read, has turned photos load again, and says what couldn't be written.
    pub(super) fn poll_marks(&mut self) {
        for failed in self.marks.poll() {
            self.notice.warn(failed.to_string());
        }
        if let Some(name) = self.marks.take_stalled(&self.ctx) {
            let name = name.to_string_lossy();
            self.notice.warn(format!(
                "The drive of {name} doesn't answer. Cerno saves your change when it does, so keep \
                 Cerno open until then."
            ));
        }
        for crop in self.marks.take_cropped() {
            self.notice.say(match crop {
                Some(_) => "Crop saved. Export applies it.",
                None => "Crop removed.",
            });
        }
        for finished in self.marks.take_finished() {
            let Finished {
                given,
                photos,
                left_out,
            } = finished;
            let left_out = given.left_out(left_out);
            let text = match given {
                Given::Border(border) => {
                    self.kept_border = border.or(self.kept_border);
                    border_saved(border, photos)
                }
                Given::Mark(mark) => {
                    let targets = &self.settings.in_use.targets;
                    marks_changed(mark.as_ref(), photos, targets)
                }
            };
            self.notice.say(text + &left_out);
        }
        for key in self.marks.take_turned() {
            self.picture.renew(&key);
            self.thumbs.renew(&key);
        }
    }
}

/// The message for a `border` that was saved to `photos` photos, or removed.
fn border_saved(border: Option<Border>, photos: usize) -> String {
    match (border, photos) {
        (None, _) => "Border removed.".to_owned(),
        (Some(_), 1) => "Border saved. Export adds it.".to_owned(),
        (Some(_), photos) => format!("Border saved to {photos} photos. Export adds it."),
    }
}

/// The message for a key that gave the selected photos `mark`, or cleared their marks. `photos` is how many
/// of them it changed.
fn marks_changed(mark: Option<&Mark>, photos: usize, targets: &[MoveTarget]) -> String {
    let count = list::photos(photos);
    let Some(mark) = mark else {
        return match photos {
            0 => "None of the selected photos has a mark.".to_owned(),
            1 => format!("Mark cleared from {count}."),
            _ => format!("Marks cleared from {count}."),
        };
    };
    if photos == 0 {
        return "The selected photos already have this mark.".to_owned();
    }
    match list::tag_texts(mark, targets).and_then(|mut texts| texts.next()) {
        Some(target) => format!("{count} marked for {target}."),
        None => format!("{count} {}.", list::mark_label(mark)),
    }
}
