//! Which of the folder's photos show, by their marks (D-37). Kept apart from drawing, so it can be
//! tested.
//!
//! Whether a photo shows is settled once, when its mark is first known. It then holds until another
//! filter or folder is picked, so a photo whose mark changes stays where it is.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use cerno_core::{Mark, MoveTarget};

use crate::list::{self, Row};
use crate::marks::{Marks, Unreadable};

/// The photos the filter lets through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unmarked,
    Delete,
    /// Marked for the move target with this folder. As a path with `~/` written out, so that two ways to write one folder give one filter.
    Target(PathBuf),
}

impl Filter {
    /// Whether a photo gets through, by what's known of its mark. None when that takes a mark that
    /// hasn't been read yet. One that can't be read gets through no filter by mark.
    fn takes(&self, known: Option<Result<Option<&Mark>, Unreadable>>) -> Option<bool> {
        if *self == Filter::All {
            return Some(true);
        }
        known.map(|mark| match (self, mark) {
            (Filter::Unmarked, Ok(None)) | (Filter::Delete, Ok(Some(Mark::Delete))) => true,
            (Filter::Target(folder), Ok(Some(Mark::Move(to)))) => list::is_folder(folder, to),
            _ => false,
        })
    }

    /// Whether the photo with `key` gets through, by its mark in `marks`. One whose mark hasn't been
    /// read yet doesn't.
    pub fn shows(&self, marks: &Marks, key: &Path) -> bool {
        self.takes(marks.known(key)) == Some(true)
    }

    /// Whether it can be picked with these `targets`.
    pub fn is_offered(&self, targets: &[MoveTarget]) -> bool {
        match self {
            Filter::Target(folder) => (targets.iter())
                .any(|target| !target.folder.is_empty() && list::is_folder(folder, &target.folder)),
            _ => true,
        }
    }
}

/// A filter that can be picked, and how many of the folder's photos it takes now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub filter: Filter,
    /// The number key of a move target.
    pub key: Option<usize>,
    /// What it's called, without its key, such as "Picks".
    pub name: String,
    pub count: usize,
}

impl Choice {
    /// Its key and name, such as "1 Picks".
    pub fn label(&self) -> String {
        match self.key {
            Some(key) => format!("{key} {}", self.name),
            None => self.name.clone(),
        }
    }
}

/// The filters for these `targets`, with nothing counted yet. Of two targets with the same folder,
/// only the first has one, since a mark can't tell them apart (D-41).
fn choices(targets: &[MoveTarget]) -> Vec<Choice> {
    let is_first = |(key, target): &(usize, &MoveTarget)| {
        list::target_for(targets, &target.folder).is_some_and(|(first, _)| first == *key)
    };
    let targets = (1..).zip(targets).filter(is_first);
    let choice = |filter, key, name| Choice {
        filter,
        key,
        name,
        count: 0,
    };
    let targets = targets.map(|(key, target)| {
        let filter = Filter::Target(list::full(&target.folder).into_owned());
        choice(filter, Some(key), list::target_name(key, target))
    });
    let marks = [
        choice(Filter::All, None, "All".to_owned()),
        choice(Filter::Unmarked, None, "Unmarked".to_owned()),
        choice(Filter::Delete, None, "Delete".to_owned()),
    ];
    marks.into_iter().chain(targets).collect()
}

/// The folder's photos, and the filter that says which of them show.
#[derive(Default)]
pub struct Show {
    filter: Filter,
    /// Every photo of the folder and its subfolders, in order.
    photos: Vec<Row>,
    /// Whether each photo gets through the filter, by its row's key. One that isn't here waits for
    /// its mark, and doesn't show yet. Without a filter every photo shows, and none is here.
    settled: HashMap<PathBuf, bool>,
    choices: Vec<Choice>,
    /// How many photos' marks haven't been read yet.
    unread: usize,
    /// What `choices` were counted with.
    targets: Vec<MoveTarget>,
    version: u64,
    /// The photos shown may have changed since `update`.
    stale: bool,
}

impl Show {
    /// Every photo of the folder, whether it shows or not.
    pub fn photos(&self) -> &[Row] {
        &self.photos
    }

    pub fn photos_mut(&mut self) -> &mut [Row] {
        &mut self.photos
    }

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// The filters that can be picked, in order, as of the last `update`.
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// The current filter's choice, unless that's All, which hides nothing.
    pub fn picked(&self) -> Option<&Choice> {
        let mut choices = self.choices.iter();
        choices.find(|choice| choice.filter == self.filter && choice.filter != Filter::All)
    }

    /// Whether some photos' marks aren't known yet, so more may come to show.
    pub fn is_reading(&self) -> bool {
        self.unread > 0
    }

    /// Why no photo shows, and how to see the photos that the filter hides. None when it hides none.
    pub fn why_empty(&self) -> Option<String> {
        let choice = self.picked().filter(|_| !self.photos.is_empty())?;
        if self.is_reading() {
            return Some("Reading marks…".to_owned());
        }
        let are = match choice.filter {
            Filter::Delete => list::mark_label(&Mark::Delete),
            Filter::Target(_) => format!("marked for {}", choice.label()),
            _ => "unmarked".to_owned(),
        };
        let text = format!("No photos here are {are}. Pick All under Show to see every photo.");
        Some(text)
    }

    /// Goes to another folder, with no photos yet. The filter stays.
    pub fn start_over(&mut self) {
        self.set_photos(Vec::new());
        self.settled.clear();
        self.unread = 0;
        for choice in &mut self.choices {
            choice.count = 0;
        }
    }

    /// Whether every photo that shows with this filter is known, as of the last `update`.
    pub fn is_settled(&self) -> bool {
        self.filter == Filter::All || !self.is_reading()
    }

    /// Takes in the folder's photos, as the scan has them now. Gives the keys of those that are gone.
    pub fn set_photos(&mut self, photos: Vec<Row>) -> HashSet<PathBuf> {
        // Whole strings hash faster than paths, which go part by part.
        let there: HashMap<&OsStr, &Row> = (photos.iter())
            .map(|row| (row.key.as_os_str(), row))
            .collect();
        if self.filter != Filter::All {
            carry_over(&mut self.settled, &self.photos, &there);
        }
        let gone = (self.photos.iter()).filter(|row| !there.contains_key(row.key.as_os_str()));
        let gone = gone.map(|row| row.key.clone()).collect();
        self.photos = photos;
        self.stale = true;
        gone
    }

    pub fn pick(&mut self, filter: Filter) {
        self.filter = filter;
        self.settled.clear();
        self.stale = true;
    }

    /// Lets this photo through until another filter or folder is picked, whatever its mark.
    pub fn keep(&mut self, key: &Path) {
        let before = self.settled.insert(key.to_path_buf(), true);
        self.stale |= before != Some(true);
    }

    /// Takes in the marks known now, and counts them. Gives the photos that show, in order, when they
    /// may have changed since the last call.
    pub fn update(&mut self, marks: &Marks, targets: &[MoveTarget]) -> Option<Vec<Row>> {
        let mut stale = std::mem::take(&mut self.stale);
        if !stale && self.version == marks.version() && self.targets == targets {
            return None;
        }
        self.version = marks.version();
        self.targets = targets.to_vec();
        self.choices = choices(targets);
        self.unread = 0;
        let all = self.filter == Filter::All;
        if !self.settled.values().any(|shows| *shows) {
            // No photo is in view that has to stay where it is. One that a failed write gave its old
            // mark back can show now.
            self.settled.clear();
        }
        for Row { key, .. } in &self.photos {
            let known = marks.known(key);
            self.unread += usize::from(known.is_none());
            for choice in &mut self.choices {
                choice.count += usize::from(choice.filter.takes(known) == Some(true));
            }
            if !all
                && !self.settled.contains_key(key)
                && let Some(shows) = self.filter.takes(known)
            {
                self.settled.insert(key.clone(), shows);
                stale |= shows;
            }
        }
        stale.then(|| {
            let shows = |row: &&Row| all || self.settled.get(&row.key) == Some(&true);
            self.photos.iter().filter(shows).cloned().collect()
        })
    }
}

/// Brings `settled` up to date with the photos that are `there` now, by their keys, after those from
/// `before`. A photo is the same one as long as it has its RAF, whatever its key is now, and goes on as
/// it was. Without that RAF, it's the one with its JPEG. Where two become one, it shows when either did.
/// One kept before the scan found it isn't in either, and stays.
fn carry_over(settled: &mut HashMap<PathBuf, bool>, before: &[Row], there: &HashMap<&OsStr, &Row>) {
    // Gone, or now without the RAF it had. Another photo may have its key then.
    let has_moved = |row: &&Row| {
        let now = there.get(row.key.as_os_str());
        now.is_none_or(|now| row.photo.raf().is_some() && now.photo.raf() != row.photo.raf())
    };
    let moved: Vec<_> = (before.iter().filter(has_moved))
        .filter_map(|row| Some((row, settled.remove(&row.key)?)))
        .collect();
    if moved.is_empty() {
        return;
    }
    let by_raf = (there.values()).filter_map(|row| Some((row.photo.raf()?, *row)));
    let by_raf: HashMap<&Path, &Row> = by_raf.collect();
    for (row, shows) in moved {
        let with_raf = row.photo.raf().and_then(|raf| by_raf.get(raf));
        if let Some(now) = with_raf.or_else(|| there.get(row.key.as_os_str())) {
            *settled.entry(now.key.clone()).or_insert(false) |= shows;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::tests::{move_to, rows};

    /// A folder's photos, named by letters from a on.
    struct Folder {
        _tmp: tempfile::TempDir,
        rows: Vec<Row>,
        marks: Marks,
        targets: Vec<MoveTarget>,
        show: Show,
    }

    /// A folder of photos with these marks, and targets with these folders. None of the marks has
    /// been read.
    fn folder(marks: &[Option<Mark>], targets: &[&str]) -> Folder {
        let tmp = tempfile::tempdir().unwrap();
        let names = ["a", "b", "c", "d", "e", "f", "g", "h"];
        let rows = rows(tmp.path(), &names[..marks.len()]);
        for (row, mark) in rows.iter().zip(marks).filter(|(_, mark)| mark.is_some()) {
            cerno_core::write_mark(&row.photo, mark.as_ref()).unwrap();
        }
        let targets = targets.iter().map(|folder| MoveTarget {
            name: String::new(),
            folder: (*folder).to_owned(),
        });
        let mut show = Show::default();
        show.set_photos(rows.clone());
        Folder {
            _tmp: tmp,
            rows,
            marks: Marks::new(&eframe::egui::Context::default()),
            targets: targets.collect(),
            show,
        }
    }

    impl Folder {
        fn read_all(&mut self) {
            for row in &self.rows {
                self.marks.read_now(row);
            }
        }

        /// The names of the photos that show, when they may have changed.
        fn update(&mut self) -> Option<String> {
            let rows = self.show.update(&self.marks, &self.targets)?;
            Some(rows.into_iter().map(|row| row.name).collect())
        }

        fn pick(&mut self, filter: Filter) -> String {
            self.show.pick(filter);
            self.update().unwrap()
        }

        fn counts(&self) -> Vec<usize> {
            self.show.choices().iter().map(|c| c.count).collect()
        }
    }

    #[test]
    fn each_filter_shows_the_photos_with_its_mark_and_counts_them() {
        let marks = [
            None,
            Some(Mark::Delete),
            move_to("./picks/"),
            move_to("./gone"),
            None,
            move_to("~/family"),
            Some(Mark::Delete),
            move_to("./picks"),
        ];
        // The third has the same folder as the first, and the second has none.
        let mut folder = folder(&marks, &["./picks", "", "./picks/", "~/family"]);
        folder.read_all();
        assert_eq!(folder.update().unwrap(), "abcdefgh");
        let filters: Vec<_> = (folder.show.choices().iter())
            .map(|choice| choice.filter.clone())
            .collect();
        let target = |folder: &str| Filter::Target(list::full(folder).into_owned());
        assert_eq!(
            filters,
            [
                Filter::All,
                Filter::Unmarked,
                Filter::Delete,
                target("./picks"),
                target("~/family"),
            ]
        );
        let shown: Vec<_> = (filters.into_iter())
            .map(|filter| folder.pick(filter))
            .collect();
        assert_eq!(shown, ["abcdefgh", "ae", "bg", "ch", "f"]);
        assert_eq!(folder.counts(), [8, 2, 2, 2, 1]);
        // The last target's key is still 4, and it has no name.
        assert_eq!(folder.show.picked().unwrap().label(), "4 Target 4");
        folder.targets[3].name = " Family ".into();
        folder.update();
        assert_eq!(folder.show.picked().unwrap().label(), "4 Family");
        folder.pick(Filter::All);
        assert_eq!(folder.show.picked(), None);
    }

    #[test]
    fn an_empty_view_says_what_the_filter_found_none_of() {
        let mut folder = folder(&[None], &["./picks"]);
        let all = |are: &str| {
            let text = format!("No photos here are {are}. Pick All under Show to see every photo.");
            Some(text)
        };
        folder.pick(Filter::Delete);
        assert_eq!(folder.show.why_empty().unwrap(), "Reading marks…");
        folder.read_all();
        folder.update();
        assert_eq!(folder.show.why_empty(), all("marked for delete"));
        folder.pick(Filter::Target("./picks".into()));
        assert_eq!(folder.show.why_empty(), all("marked for 1 Target 1"));
        folder.marks.set(&folder.rows[0], Some(Mark::Delete));
        folder.pick(Filter::Unmarked);
        assert_eq!(folder.show.why_empty(), all("unmarked"));
        folder.show.start_over();
        assert_eq!(folder.show.why_empty(), None);
    }

    #[test]
    fn a_photo_whose_mark_changes_neither_leaves_nor_joins_until_the_filter_or_folder_changes() {
        let mut folder = folder(&[None, None, Some(Mark::Delete)], &["./picks"]);
        folder.read_all();
        assert_eq!(folder.pick(Filter::Unmarked), "ab");
        folder.marks.set(&folder.rows[0], Some(Mark::Delete));
        folder.marks.set(&folder.rows[2], None);
        assert_eq!(folder.update(), None);
        // The counts follow the marks.
        assert_eq!(folder.counts(), [3, 2, 1, 0]);
        // Nor as the scan sends the folder's photos again, in another order.
        let photos = folder.rows.iter().rev().cloned().collect();
        folder.show.set_photos(photos);
        assert_eq!(folder.update().unwrap(), "ba");
        assert_eq!(folder.pick(Filter::Delete), "a");
        assert_eq!(folder.pick(Filter::Unmarked), "cb");
        // Back from another folder, with the filter still on.
        folder.marks.set(&folder.rows[1], Some(Mark::Delete));
        folder.show.start_over();
        assert_eq!(folder.counts(), [0, 0, 0, 0]);
        assert_eq!(folder.update().unwrap(), "");
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.update().unwrap(), "c");
    }

    #[test]
    fn a_photo_that_takes_the_name_of_one_that_went_shows_by_its_own_mark() {
        let mut folder = folder(&[None, None], &[]);
        folder.read_all();
        assert_eq!(folder.pick(Filter::Unmarked), "ab");
        folder.marks.set(&folder.rows[0], Some(Mark::Delete));
        folder.show.set_photos(folder.rows[1..].to_vec());
        assert_eq!(folder.update().unwrap(), "b");
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.update().unwrap(), "b", "it's marked for delete");
    }

    #[test]
    fn a_photo_that_gets_or_loses_a_file_stays_in_view_whatever_its_mark() {
        let mut folder = folder(&[None, None], &[]);
        let jpg = folder.rows[0].key.clone();
        let raf = jpg.with_extension("raf");
        let row = |files: &[&PathBuf]| Row {
            key: files[0].clone(),
            photo: cerno_core::pair(files.iter().copied().cloned()).remove(0),
            ..folder.rows[0].clone()
        };
        let (alone, pair, no_raf) = (row(&[&raf]), row(&[&jpg, &raf]), row(&[&jpg]));
        let b = folder.rows[1].clone();
        folder.rows = vec![alone.clone(), b.clone()];
        folder.read_all();
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.pick(Filter::Unmarked), "ab");
        folder.marks.set(&alone, Some(Mark::Delete));
        for a in [pair.clone(), alone, pair, no_raf] {
            folder.show.set_photos(vec![a, b.clone()]);
            assert_eq!(folder.update().unwrap(), "ab");
        }
        assert_eq!(folder.pick(Filter::Unmarked), "b");
    }

    #[test]
    fn a_photo_whose_files_pair_up_another_way_stays_in_view() {
        let mut folder = folder(&[None, None], &[]);
        let b = folder.rows[1].clone();
        let jpg = folder.rows[0].key.clone();
        let [jpeg, raf] = ["jpeg", "raf"].map(|extension| jpg.with_extension(extension));
        let row = |files: &[&PathBuf], duplicate| Row {
            key: files[0].clone(),
            name: files[0].file_name().unwrap().to_string_lossy().into_owned(),
            photo: cerno_core::pair(files.iter().copied().cloned()).remove(0),
            duplicate,
            ..b.clone()
        };
        // Another JPEG takes the RAF of a photo in view, which stays with its RAF.
        let pair = row(&[&jpg, &raf], false);
        folder.rows = vec![pair.clone(), b.clone()];
        folder.read_all();
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.pick(Filter::Unmarked), "a.jpgb");
        folder.marks.set(&pair, Some(Mark::Delete));
        let now = [row(&[&jpg], true), row(&[&jpeg, &raf], false), b.clone()];
        folder.marks.set(&now[1], Some(Mark::Delete));
        folder.show.set_photos(now.to_vec());
        assert_eq!(folder.update().unwrap(), "a.jpegb");
        // A JPEG in view gets the RAF of a photo that's hidden.
        folder.marks.set(&now[0], None);
        assert_eq!(folder.pick(Filter::Unmarked), "a.jpgb");
        folder.show.set_photos(vec![pair, b.clone()]);
        assert_eq!(folder.update().unwrap(), "a.jpgb");
    }

    #[test]
    fn a_photo_kept_before_the_scan_finds_it_shows_once_it_does() {
        let mut folder = folder(&[None, Some(Mark::Delete)], &[]);
        folder.read_all();
        folder.pick(Filter::Unmarked);
        folder.show.start_over();
        folder.show.keep(&folder.rows[1].key);
        folder.show.set_photos(folder.rows[..1].to_vec());
        assert_eq!(folder.update().unwrap(), "a");
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.update().unwrap(), "ab");
    }

    #[test]
    fn a_photo_shows_once_its_mark_is_known_and_counts_from_then_on() {
        let mut folder = folder(&[None, Some(Mark::Delete), None], &[]);
        assert_eq!(folder.update().unwrap(), "abc");
        assert_eq!(folder.counts(), [3, 0, 0]);
        assert_eq!(folder.pick(Filter::Unmarked), "");
        assert!(folder.show.is_reading());
        folder.marks.read_now(&folder.rows[1]);
        assert_eq!(folder.update(), None, "it doesn't match");
        folder.marks.read_now(&folder.rows[2]);
        assert_eq!(folder.update().unwrap(), "c");
        assert_eq!(folder.counts(), [3, 1, 1]);
        assert!(folder.show.is_reading());
        folder.marks.read_now(&folder.rows[0]);
        assert_eq!(folder.update().unwrap(), "ac");
        assert!(!folder.show.is_reading());
        assert_eq!(folder.update(), None, "nothing changed");
    }

    #[test]
    fn a_photo_whose_sidecar_cant_be_read_shows_only_under_all() {
        let mut folder = folder(&[None, None], &[]);
        std::fs::write(folder.rows[0].key.with_extension("xmp"), b"\xff").unwrap();
        folder.read_all();
        assert_eq!(folder.update().unwrap(), "ab");
        assert_eq!(folder.counts(), [2, 1, 0]);
        assert!(!folder.show.is_reading());
        assert_eq!(folder.pick(Filter::Unmarked), "b");
        assert_eq!(folder.pick(Filter::Delete), "");
    }

    #[test]
    fn a_photo_kept_shows_whatever_its_mark_until_another_filter_is_picked() {
        let mut folder = folder(&[None, Some(Mark::Delete)], &[]);
        folder.read_all();
        assert_eq!(folder.pick(Filter::Delete), "b");
        folder.show.keep(&folder.rows[0].key);
        assert_eq!(folder.update().unwrap(), "ab");
        assert_eq!(folder.counts(), [2, 1, 1]);
        folder.pick(Filter::All);
        assert_eq!(folder.pick(Filter::Delete), "b");
    }

    #[test]
    fn a_target_in_the_home_folder_takes_its_marks_however_theyre_written() {
        let best = format!("{}/best", list::home().unwrap().display());
        let marks = [move_to("~/best"), move_to(&best), move_to("./best")];
        for target in ["~/best", &best] {
            let mut folder = folder(&marks, &[target]);
            folder.read_all();
            assert_eq!(folder.pick(Filter::Target(best.clone().into())), "ab");
            assert_eq!(folder.counts(), [3, 0, 0, 2]);
        }
    }

    #[test]
    fn the_choices_follow_the_targets() {
        let mut folder = folder(&[move_to("./picks")], &["./picks"]);
        folder.read_all();
        folder.update();
        assert_eq!(folder.counts(), [1, 0, 0, 1]);
        // Typed another way, it's the same choice.
        let picks = Filter::Target("./picks/".into());
        assert_eq!(folder.show.choices()[3].filter, picks);
        assert!(picks.is_offered(&folder.targets));
        folder.targets[0].folder = "./other".into();
        assert_eq!(folder.update(), None);
        assert_eq!(folder.counts(), [1, 0, 0, 0]);
        assert!(!picks.is_offered(&folder.targets));
        assert!(Filter::Delete.is_offered(&[]));
    }
}
