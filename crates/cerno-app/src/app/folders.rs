//! Opening a folder, and the list of its photos as the scan goes on.

use std::collections::HashMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cerno_core::{Change, ExportFolder, Folder, Scan};

use super::{App, Changing, LAST_FOLDER, REBUILD_EVERY, TREE_AT, rename};
use crate::bursts::Bursts;
use crate::list::{self, Row};
use crate::show::Filter;

impl App {
    /// Opens `folder`, at `photo` when that's given, which is the photo's key (D-161).
    pub(super) fn open_at(&mut self, folder: PathBuf, photo: Option<PathBuf>) {
        match &photo {
            Some(photo) => log::info!("Opening {} at {}", folder.display(), photo.display()),
            None => log::info!("Opening {}", folder.display()),
        }
        self.open(folder);
        if let Some(photo) = photo {
            // Shown whatever its mark, until another filter is picked.
            self.show.keep(&photo);
            self.current.start_at(Some(photo));
        }
    }

    /// Makes `folder` the top of the tree and starts scanning it. What other apps change in it later
    /// shows too (D-103). A scan already running stops.
    pub fn open(&mut self, folder: PathBuf) {
        let wake = self.ctx.clone();
        self.scan = Some(Scan::watch(folder.clone(), move || wake.request_repaint()));
        self.show_folder(folder.clone());
        (self.tree_at, self.tree_room) = (0.0, 0.0);
        let last = self.last_tree.take().filter(|(last, _)| *last == folder);
        self.tree_left_at = last.map(|(_, at)| at);
        self.root = Some(folder);
        self.opened_last = false;
        self.all_marks = false;
        self.stale = false;
        // The cache may still have what was made before these changed.
        for key in self.changed.drain() {
            self.thumbs.renew(&key);
            self.details.renew(&key);
        }
        self.built_at = None;
        self.opens += 1;
        self.thumbs.clear();
        self.picture.clear();
        self.marks.clear();
        self.details.clear();
    }

    /// Takes in what the scan has sent, and rebuilds the list when something changed. Rebuilds wait
    /// their turn after the last one.
    pub(super) fn refresh(&mut self) {
        self.update_export_folder();
        let Some(scan) = &mut self.scan else {
            return;
        };
        let was_done = scan.scanned().is_done();
        if scan.poll() {
            self.stale = true;
        }
        if self.opened_last
            && let Some(e) = scan.scanned().error()
        {
            // It's gone, or can't be read. The user didn't ask for it, so there's no error (D-77).
            log::info!("Can't open the last folder: {e}");
            (self.scan, self.root, self.selected) = (None, None, None);
            return;
        }
        // By the photo's key, the newest of each. Whole strings hash faster than paths.
        let mut changes: HashMap<OsString, Change> = HashMap::new();
        for mut change in scan.take_changes() {
            let Some(key) = change.photo.key().map(OsString::from) else {
                continue;
            };
            change.files |= changes.get(&key).is_some_and(|before| before.files);
            changes.insert(key, change);
        }
        if !changes.is_empty() {
            let files = changes.iter().filter(|(_, change)| change.files);
            self.changed
                .extend(files.map(|(key, _)| PathBuf::from(key)));
            // A sidecar may be a link to another drive now.
            for key in changes.keys() {
                self.thumbs.reroute(Path::new(key));
                self.picture.reroute(Path::new(key));
            }
            // The rows aren't built again for a sidecar, and one may have another now.
            for row in self.show.photos_mut().iter_mut().chain(&mut self.rows) {
                if let Some(change) = changes.get(row.key.as_os_str())
                    && !change.files
                {
                    row.photo = change.photo.clone();
                }
            }
            // One whose files changed may be another photo with the same name, which has a mark of its
            // own. In view, it keeps the old one until that's read. Out of view, the old one would only
            // mislead the filter.
            for row in self.show.photos() {
                if let Some(change) = changes.remove(row.key.as_os_str()) {
                    self.marks.renew(row.key.clone(), change.photo);
                }
            }
            let mut others = Vec::new();
            for (key, change) in changes {
                if change.files {
                    others.push(PathBuf::from(key));
                } else {
                    self.marks.renew(key.into(), change.photo);
                }
            }
            self.marks.forget(&others);
        }
        let mut details_failed = false;
        for (key, photo) in scan.take_maybe_readable() {
            self.thumbs.retry(&key);
            self.picture.retry(&key);
            details_failed |= self.details.retry(&key);
            self.export.retry(&key);
            self.marks.retry(key, photo);
        }
        if details_failed {
            let photos = self.show.photos().iter();
            (self.details).want_all(photos.map(|row| (row.key.as_path(), &row.photo)));
        }
        if let Some(why) = scan.take_unwatched() {
            // The last one may say otherwise about trying again.
            let text = list::unwatched(&why);
            self.notice.warn_again(&mut self.unwatched, text);
        }
        let hidden = scan.take_left_hidden();
        if let Some(first) = hidden.first() {
            self.notice.warn(list::left_hidden(hidden.len(), first));
        }
        if !self.stale && !self.picked_folder {
            return;
        }
        let wait = (self.built_at).map_or(Duration::ZERO, |built| {
            self.rebuild_after.saturating_sub(built.elapsed())
        });
        let just_done = !was_done && scan.scanned().is_done();
        // A picked folder shows at once, and so does a scan that has just finished.
        if !self.picked_folder && !just_done && !wait.is_zero() {
            self.ctx.request_repaint_after(wait);
            return;
        }
        let began = Instant::now();
        if let Some(selected) = &self.selected {
            let export = &self.export_folder.1;
            let gone =
                self.show
                    .set_photos(list::rows_leaving_out(scan.scanned(), selected, export));
            self.marks.forget(&gone);
            self.note_widths = None;
        }
        for key in self.changed.drain() {
            self.thumbs.renew(&key);
            self.picture.renew(&key);
            self.details.renew(&key);
            self.export.renew(&key);
        }
        self.marks.want(self.show.photos());
        if self.all_marks
            && let Some(root) = &self.root
        {
            self.marks.want(&list::rows(scan.scanned(), root));
        }
        self.want_all_details();
        self.bursts_found = None;
        self.stale = false;
        self.picked_folder = false;
        self.update_rows();
        self.built_at = Some(Instant::now());
        self.rebuild_after = REBUILD_EVERY.max(4 * began.elapsed());
    }

    /// Takes in the export folder set in Settings. When it's another, the photos are taken in from the
    /// scan again, since another folder's photos are left out now (D-31).
    fn update_export_folder(&mut self) {
        let folder = &self.settings.in_use.export_folder;
        if self.export_folder.0 == *folder {
            return;
        }
        self.export_folder = (folder.clone(), ExportFolder::new(folder, list::home()));
        self.picked_folder = true;
    }

    /// Asks for the shot details of every photo in the folder.
    pub(super) fn want_all_details(&mut self) {
        let photos = self.show.photos().iter();
        (self.details).want_all(photos.map(|row| (row.key.as_path(), &row.photo)));
    }

    /// Finds the folder's bursts again when its photos, their numbers or the setting for edited copies
    /// changed (D-99, D-131). The ones from before stay until every photo has been read, so a burst
    /// doesn't grow on screen.
    pub(super) fn update_bursts(&mut self) {
        let copies = self.settings.in_use.copies_in_bursts;
        let version = Some((self.details.version(), copies));
        if self.bursts_found == version || !self.has_all_details() {
            return;
        }
        if let Some(folder) = self.selected_folder() {
            let frame = |key: &Path| self.details.get(key)?.frame;
            self.bursts = Bursts::find(folder, &frame, copies);
            self.bursts_found = version;
        }
    }

    /// Brings the photos shown up to date with the folder's photos, their marks and the filter.
    pub(super) fn update_rows(&mut self) {
        let targets = &self.settings.in_use.targets;
        if let Some(rows) = self.show.update(&self.marks, targets) {
            let before = self.current.index();
            let old = self.current.key().map(Path::to_path_buf);
            let same = self.current.rebuilt(&self.rows, &rows);
            self.selection.rebuilt(&self.rows, &rows);
            let old_other = self.other().map(|i| self.rows[i].key.clone());
            let compare = self.compare.as_mut();
            let has_other = compare.map(|compare| compare.rebuilt(&self.rows, &rows));
            self.rows = rows;
            if has_other == Some(true)
                && let Some(old) = old_other
                && let Some(row) = self.other().and_then(|i| self.rows.get(i))
            {
                rename(&mut self.seen_shapes, &old, &row.key);
            }
            // A photo that got or lost its JPEG has another key. It's still zoomed as it was, and is
            // still the one last viewed.
            if let (Some(old), Some(key)) = (old, self.current.key())
                && same
                && old != key
            {
                rename(&mut self.seen_shapes, &old, key);
                if let Some(folder) = &self.selected
                    && self.last_photos.get(folder) == Some(&old)
                {
                    self.last_photos.set(folder, key);
                }
            }
            // When one side's photo has gone, the other one shows alone.
            if let Some(has_other) = has_other {
                if let Some(other) = self.other().filter(|_| has_other && !same) {
                    self.current.pick(&self.rows, other);
                }
                if !has_other || !same || self.other() == self.current.index() {
                    self.stop_comparing();
                }
            }
            // The photo may have come into the rows only now, or moved as the scan sorts them. The
            // view stays with it, unless it was scrolled away.
            self.jump |= self.in_view && self.current.index() != before;
            if self.rows.is_empty() {
                // Nothing shows a picture, so nothing else lets go of the last one's.
                self.picture.want(&[], 0);
            }
        }
        if !self.is_scanning() && !self.stale && self.show.is_settled() {
            self.current.stay();
        }
    }

    pub(super) fn changing(&self) -> Changing<'_> {
        Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        }
    }

    /// Shows only the photos that `filter` lets through. The current photo stays when it's one of
    /// them. Otherwise the first of them is current. No photo stays selected.
    pub(super) fn pick_filter(&mut self, filter: Filter) {
        if *self.show.filter() == filter {
            return;
        }
        // Ended at once, so a key pressed in this frame doesn't mark the photo that takes a side.
        self.stop_comparing();
        self.show.pick(filter);
        self.selection.clear();
        self.current.start_over();
        self.in_view = true;
        self.picks += 1;
        self.update_rows();
    }

    pub(super) fn select_folder(&mut self, folder: PathBuf) {
        if self.selected.as_ref() != Some(&folder) {
            self.show_folder(folder);
        }
    }

    /// Shows `folder` from the photo last viewed in it (D-104), once its rows are built. No photo
    /// stays selected.
    fn show_folder(&mut self, folder: PathBuf) {
        self.stop_comparing();
        // Gone at once, so a key pressed in this frame doesn't pick one of the last folder's photos.
        self.rows.clear();
        self.selection.clear();
        self.bursts = Bursts::default();
        self.show.start_over();
        let last = self.last_photos.get(&folder).map(Path::to_path_buf);
        self.current.start_at(last);
        self.selected = Some(folder);
        self.in_view = true;
        self.drawn = None;
        self.picked_folder = true;
        self.picks += 1;
        self.reveal_folder = false;
    }

    /// Keeps the photo picked in this frame as the last one viewed in its folder (D-104).
    pub(super) fn keep_viewed(&mut self) {
        if let (Some(photo), Some(folder)) = (self.current.take_viewed(), &self.selected) {
            self.last_photos.set(folder, photo);
        }
    }

    /// The top folder, once its scan has read it. Only a folder that opened is saved.
    fn opened_root(&self) -> Option<&Path> {
        self.scan.as_ref()?.scanned().tree()?;
        self.root.as_deref()
    }

    /// What storage should have as the last folder: the open one, or `Some(None)` for none while the
    /// switch is off (D-77). None when what it has stays, since no folder is open or the switch is
    /// unknown.
    fn folder_to_save(&self) -> Option<Option<&str>> {
        if !self.settings.in_use.open_last_folder {
            return (!self.settings_unread).then_some(None);
        }
        // Storage holds text, so a name that isn't UTF-8 can't be kept. The older folder is removed
        // then, rather than opened in its place.
        self.opened_root().map(Path::to_str)
    }

    /// Writes the last folder to the disk when `storage` has another one than it should. A crash then
    /// doesn't lose a newly opened folder, or keep one after the switch went off.
    pub(super) fn update_last_folder(&self, storage: &mut dyn eframe::Storage) {
        let is_stale = (self.folder_to_save())
            .is_some_and(|last| last != storage.get_string(LAST_FOLDER).as_deref());
        if is_stale {
            self.save_last_folder(storage);
            storage.flush();
        }
    }

    /// Saves the open folder and how far down its tree is, or removes what was saved.
    pub(super) fn save_last_folder(&self, storage: &mut dyn eframe::Storage) {
        match self.folder_to_save() {
            Some(Some(folder)) => {
                storage.set_string(LAST_FOLDER, folder.to_owned());
                let at = self.tree_left_at.unwrap_or(self.tree_at);
                storage.set_string(TREE_AT, at.to_string());
            }
            Some(None) => {
                for key in [LAST_FOLDER, TREE_AT] {
                    // Only when it's there, since eframe writes the file again after each removal.
                    if storage.get_string(key).is_some() {
                        storage.remove_string(key);
                    }
                }
            }
            None => {}
        }
    }

    pub(super) fn selected_folder(&self) -> Option<&Folder> {
        let tree = self.scan.as_ref()?.scanned().tree()?;
        tree.find(self.selected.as_deref()?)
    }

    /// Whether the folder shown was there and isn't any more.
    pub(super) fn is_folder_gone(&self) -> bool {
        let is_listed = (self.scan.as_ref()).is_some_and(|scan| scan.scanned().is_listed());
        is_listed && (self.selected.as_deref()).is_none_or(|folder| self.is_gone(folder))
    }

    /// Whether the tree has no folder at `path`, or has one that isn't there any more. The top folder
    /// stays in the tree then, and says why it can't be read. Ask about a folder that the scan has
    /// read, or once it has listed every folder, since one it hasn't got to is missing too.
    pub(super) fn is_gone(&self, path: &Path) -> bool {
        let tree = self.scan.as_ref().and_then(|scan| scan.scanned().tree());
        tree.and_then(|tree| tree.find(path)).is_none_or(|folder| {
            // A file has taken the place of a folder when it's the second.
            let gone = [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory];
            (folder.error()).is_some_and(|e| gone.contains(&e.kind()))
        })
    }

    pub(super) fn current_row(&self) -> Option<&Row> {
        self.rows.get(self.current.index()?)
    }
}
