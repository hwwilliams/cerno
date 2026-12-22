//! Which of the folder's photos show, by their marks (D-37). Kept apart from drawing, so it can be
//! tested.
//!
//! Whether a photo shows is settled once, when its mark is first known. It then holds until another
//! filter or folder is picked, so a photo whose mark changes stays where it is.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cerno_core::{Mark, MoveTarget};

use crate::list::{self, Row};
use crate::marks::Marks;

/// The photos the filter lets through.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Filter {
    #[default]
    All,
    Unmarked,
    Delete,
    /// Marked for the move target with this folder.
    Target(String),
}

impl Filter {
    /// Whether a photo with `mark`, or with none, gets through.
    fn takes(&self, mark: Option<&Mark>) -> bool {
        match (self, mark) {
            (Filter::All, _) | (Filter::Unmarked, None) => true,
            (Filter::Delete, Some(mark)) => *mark == Mark::Delete,
            (Filter::Target(folder), Some(Mark::Move(to))) => list::same_folder(folder, to),
            _ => false,
        }
    }

    /// Whether it can still be picked with these `targets`.
    pub fn is_offered(&self, targets: &[MoveTarget]) -> bool {
        match self {
            Filter::Target(folder) => list::target_for(targets, folder).is_some(),
            _ => true,
        }
    }
}

/// A filter that can be picked, and how many of the folder's photos it takes now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    pub filter: Filter,
    pub count: usize,
}

/// The filters for these `targets`, with nothing counted yet. Of two targets with the same folder,
/// only the first has one, since a mark can't tell them apart (D-41).
fn choices(targets: &[MoveTarget]) -> Vec<Choice> {
    let is_first = |(key, target): &(usize, &MoveTarget)| {
        list::target_for(targets, &target.folder).is_some_and(|(first, _)| first == *key)
    };
    let targets = (1..).zip(targets).filter(is_first);
    let targets = targets.map(|(_, target)| Filter::Target(target.folder.clone()));
    [Filter::All, Filter::Unmarked, Filter::Delete]
        .into_iter()
        .chain(targets)
        .map(|filter| Choice { filter, count: 0 })
        .collect()
}

/// The folder's photos, and the filter that says which of them show.
#[derive(Default)]
pub struct Show {
    filter: Filter,
    /// Every photo of the folder and its subfolders, in order.
    photos: Vec<Row>,
    /// Whether each photo gets through the filter, by its row's key. A photo whose mark isn't known
    /// yet isn't here, and doesn't show.
    settled: HashMap<PathBuf, bool>,
    choices: Vec<Choice>,
    /// How many photos' marks aren't known yet.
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

    pub fn filter(&self) -> &Filter {
        &self.filter
    }

    /// The filters that can be picked, in order, as of the last `update`.
    pub fn choices(&self) -> &[Choice] {
        &self.choices
    }

    /// Whether some photos' marks aren't known yet, so more may come to show.
    pub fn is_reading(&self) -> bool {
        self.unread > 0
    }

    /// Goes to another folder, with no photos yet. The filter stays.
    pub fn start_over(&mut self) {
        self.set_photos(Vec::new());
        self.settled.clear();
    }

    /// Takes in the folder's photos, as the scan has them now.
    pub fn set_photos(&mut self, photos: Vec<Row>) {
        self.photos = photos;
        self.stale = true;
    }

    pub fn pick(&mut self, filter: Filter) {
        self.filter = filter;
        self.settled.clear();
        self.stale = true;
    }

    /// Lets this photo through until another filter or folder is picked, whatever its mark.
    pub fn keep(&mut self, key: &Path) {
        self.settled.insert(key.to_path_buf(), true);
        self.stale = true;
    }

    /// Takes in the marks known now, and counts them. Gives the photos that show, in order, when they
    /// may have changed since the last call.
    pub fn update(&mut self, marks: &Marks, targets: &[MoveTarget]) -> Option<Vec<Row>> {
        let mut stale = std::mem::take(&mut self.stale);
        if !stale && self.version == marks.version() && self.targets == targets {
            return None;
        }
        self.version = marks.version();
        if self.targets != targets || self.choices.is_empty() {
            self.targets = targets.to_vec();
            self.choices = choices(targets);
        }
        for choice in &mut self.choices {
            choice.count = 0;
        }
        self.unread = 0;
        for Row { key, .. } in &self.photos {
            let Some(mark) = marks.known(key) else {
                self.unread += 1;
                continue;
            };
            // A mark for a folder that no target has is in none of them.
            let mut groups = self.choices.iter_mut().skip(1);
            if let Some(group) = groups.find(|group| group.filter.takes(mark)) {
                group.count += 1;
            }
            if self.filter != Filter::All && !self.settled.contains_key(key) {
                let shows = self.filter.takes(mark);
                self.settled.insert(key.clone(), shows);
                stale |= shows;
            }
        }
        self.choices[0].count = self.photos.len();
        stale.then(|| {
            let shows = |row: &&Row| {
                self.filter == Filter::All || self.settled.get(&row.key) == Some(&true)
            };
            self.photos.iter().filter(shows).cloned().collect()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A folder's photos, named by letters from a on.
    struct Folder {
        _tmp: tempfile::TempDir,
        rows: Vec<Row>,
        marks: Marks,
        targets: Vec<MoveTarget>,
        show: Show,
    }

    fn move_to(folder: &str) -> Option<Mark> {
        Some(Mark::Move(folder.into()))
    }

    /// A folder of photos with these marks, and targets with these folders. None of the marks has
    /// been read.
    fn folder(marks: &[Option<Mark>], targets: &[&str]) -> Folder {
        let tmp = tempfile::tempdir().unwrap();
        let rows: Vec<Row> = (b'a'..)
            .zip(marks)
            .map(|(letter, mark)| {
                let name = char::from(letter).to_string();
                let key = tmp.path().join(format!("{name}.jpg"));
                std::fs::write(&key, b"").unwrap();
                let photo = cerno_core::pair([key.clone()]).remove(0);
                if mark.is_some() {
                    cerno_core::write_mark(&photo, mark.as_ref()).unwrap();
                }
                Row {
                    key,
                    name,
                    kind: photo.kind(),
                    subfolder: None,
                    duplicate: false,
                    photo,
                }
            })
            .collect();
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
        let target = |folder: &str| Filter::Target(folder.into());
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
        assert_eq!(folder.update().unwrap(), "");
        assert_eq!(folder.counts(), [0, 0, 0, 0]);
        folder.show.set_photos(folder.rows.clone());
        assert_eq!(folder.update().unwrap(), "c");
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
    fn the_choices_follow_the_targets() {
        let mut folder = folder(&[move_to("./picks")], &["./picks"]);
        folder.read_all();
        folder.update();
        assert_eq!(folder.counts(), [1, 0, 0, 1]);
        let picks = Filter::Target("./picks/".into());
        assert!(picks.is_offered(&folder.targets));
        folder.targets[0].folder = "./other".into();
        assert_eq!(folder.update(), None);
        assert_eq!(folder.counts(), [1, 0, 0, 0]);
        assert!(!picks.is_offered(&folder.targets));
        assert!(Filter::Delete.is_offered(&[]));
    }
}
