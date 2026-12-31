//! What applying the marks will do, as the user sees it before anything changes (D-21, D-28). Kept
//! apart from drawing and from the files, so it can be tested.

use std::cell::LazyCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use cerno_core::{Mark, MoveTarget};

use crate::list::{self, Row};
use crate::marks::{Marks, base, base_text};

/// The photos that applying the marks will move or trash, in groups.
#[derive(Default)]
pub struct Plan {
    groups: Vec<Group>,
    /// The photos left out this time, by their `base`, since a photo that gets its JPEG has another key.
    /// They keep their marks.
    left_out: HashSet<PathBuf>,
    /// The groups left out as a whole, each with the photos it has had since, by their `base`. A
    /// photo that joins one later, once its mark is read, is left out too. One that was taken in again by
    /// itself stays in, also when the group goes and comes back.
    groups_out: HashMap<(PathBuf, Place), HashSet<PathBuf>>,
    others: usize,
    /// Some photos in the plan are in another folder than the one in view.
    has_others: bool,
    /// How many marks the plan still waits for.
    unread: usize,
    others_unread: usize,
}

/// The photos of one folder that the same thing happens to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    /// The folder they're in now.
    pub folder: PathBuf,
    pub place: Place,
    pub action: Action,
    /// Whether it's in another folder than the one in view.
    pub is_other: bool,
    pub photos: Vec<Planned>,
}

/// A photo in the plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub row: Row,
    /// The mark the plan was made from. None while it's read again. The photo then keeps its place, so
    /// the dialog stays as big as it is, but there's no mark to apply.
    pub mark: Option<Mark>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Trash,
    Move {
        /// The folder as the target has it, or as the mark does when no target has it.
        folder: String,
        /// The target's key and what it's called. None for a folder that isn't a target any more.
        target: Option<(usize, String)>,
    },
}

/// How much of a group is in the plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Included {
    All,
    Some,
    None,
}

/// What puts photos in one group, in the order the groups come in.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    Trash,
    /// By the target's key.
    Target(usize),
    /// A folder that no target has, with `~/` written out, so that two ways to write one count as one.
    Folder(PathBuf),
}

/// The photos to choose from, and what's needed to tell what happens to them.
pub struct Source<'a> {
    /// The photos the list shows (D-38).
    pub shown: &'a [Row],
    /// Every photo in view, whether the filter lets it through or not.
    pub in_view: &'a [Row],
    /// Every photo in the open folder and all the folders in it.
    pub all: &'a [Row],
    pub marks: &'a Marks,
    pub targets: &'a [MoveTarget],
    /// Whether the photos in other folders join the plan (D-21).
    pub with_others: bool,
}

impl Source<'_> {
    /// What this mark does, and where its group goes.
    fn action(&self, mark: &Mark) -> (Place, Action) {
        let Mark::Move(folder) = mark else {
            return (Place::Trash, Action::Trash);
        };
        match list::target_for(self.targets, folder) {
            Some((key, target)) => (
                Place::Target(key),
                Action::Move {
                    folder: target.folder.clone(),
                    target: Some((key, list::target_name(key, target))),
                },
            ),
            None => (
                Place::Folder(list::full(folder).into_owned()),
                Action::Move {
                    folder: folder.clone(),
                    target: None,
                },
            ),
        }
    }
}

impl Group {
    /// What tells it from the other groups, also when the plan is made again.
    fn id(&self) -> (PathBuf, Place) {
        (self.folder.clone(), self.place.clone())
    }

    /// Whether the mark of one of its photos is being read again.
    pub fn is_reading(&self) -> bool {
        self.photos.iter().any(|photo| photo.mark.is_none())
    }
}

impl Plan {
    /// Makes the groups again from the photos and marks as they are now. What was left out stays out. A
    /// photo whose mark is being read again stays in its group until that's done.
    pub fn update(&mut self, source: &Source) {
        let in_view: HashSet<&Path> = (source.in_view.iter()).map(|row| &*row.key).collect();
        let others = (source.all.iter()).filter(|row| !in_view.contains(&*row.key));
        let groups_before = std::mem::take(&mut self.groups);
        // The group each photo was in, for those whose mark isn't known.
        let before = LazyCell::new(|| {
            let photos = groups_before.iter().flat_map(|group| {
                let photos = group.photos.iter();
                photos.map(move |photo| (base_text(&photo.row.key), group))
            });
            photos.collect::<HashMap<_, _>>()
        });
        let mut groups = BTreeMap::new();
        // The filter holds a photo back until its mark is read, so those in view count too.
        let unread = |row: &&Row| source.marks.known(&row.key).is_none();
        self.unread = source.in_view.iter().filter(unread).count();
        (self.others, self.others_unread, self.has_others) = (0, 0, false);
        let rows = (source.shown.iter().map(|row| (row, false))).chain(others.map(|r| (r, true)));
        for (row, other) in rows {
            let mark = match source.marks.known(&row.key) {
                None => None,
                // One whose sidecar can't be read has no mark to apply.
                Some(Ok(None) | Err(_)) => continue,
                Some(Ok(Some(mark))) => Some(mark),
            };
            if other {
                match mark {
                    Some(_) => self.others += 1,
                    None => self.others_unread += 1,
                }
                if !source.with_others {
                    continue;
                }
            }
            let (place, action) = match mark {
                Some(mark) => source.action(mark),
                // It has the marked photo's name, but never a mark (D-86, D-180).
                None if !row.can_be_marked() => continue,
                None => match before.get(base_text(&row.key)) {
                    Some(group) => (group.place.clone(), group.action.clone()),
                    None => continue,
                },
            };
            self.has_others |= other;
            let folder = row.key.parent().unwrap_or(Path::new("")).to_path_buf();
            let group = groups
                .entry((folder.clone(), place.clone()))
                .or_insert_with(|| Group {
                    folder,
                    place,
                    action,
                    is_other: other,
                    photos: Vec::new(),
                });
            group.photos.push(Planned {
                row: row.clone(),
                mark: mark.cloned(),
            });
        }
        self.groups = groups.into_values().collect();
        for group in &self.groups {
            let Some(had) = self.groups_out.get_mut(&group.id()) else {
                continue;
            };
            for photo in &group.photos {
                if had.insert(base(&photo.row.key)) {
                    self.left_out.insert(base(&photo.row.key));
                }
            }
        }
        if source.with_others {
            self.unread += self.others_unread;
        }
    }

    /// The groups, by folder. In each, the trash comes first and then the targets in order.
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    /// Whether each group has to name its folder: when there's more than one, or one that isn't in view.
    pub fn names_folders(&self) -> bool {
        let mut pairs = self.groups.windows(2);
        self.has_others || pairs.any(|two| two[0].folder != two[1].folder)
    }

    /// How many photos in other folders have a mark.
    pub fn others(&self) -> usize {
        self.others
    }

    /// Whether marks are still being read that the plan may need.
    pub fn is_reading(&self) -> bool {
        self.unread > 0
    }

    /// Whether marks in other folders are still being read, so `others` may go up.
    pub fn is_reading_others(&self) -> bool {
        self.others_unread > 0
    }

    pub fn has(&self, photo: &Planned) -> bool {
        !self.left_out.contains(&base(&photo.row.key))
    }

    /// The photos that weren't left out. One whose mark is being read again has none to apply yet.
    pub fn included(&self) -> impl Iterator<Item = &Planned> {
        let photos = self.groups.iter().flat_map(|group| &group.photos);
        photos.filter(|photo| self.has(photo))
    }

    /// How many of the group's photos are in the plan, and how many files they have. Their sidecars
    /// aren't counted.
    pub fn count(&self, group: &Group) -> (usize, usize) {
        let photos = group.photos.iter().filter(|photo| self.has(photo));
        photos.fold((0, 0), |(photos, files), photo| {
            (photos + 1, files + photo.row.photo.images().count())
        })
    }

    pub fn included_of(&self, group: &Group) -> Included {
        match self.count(group).0 {
            0 => Included::None,
            n if n == group.photos.len() => Included::All,
            _ => Included::Some,
        }
    }

    /// Whether a photo was left out, so a click outside the dialog doesn't close it (D-39).
    pub fn is_changed(&self) -> bool {
        (self.groups.iter()).any(|group| self.included_of(group) != Included::All)
    }

    /// Leaves the photo with this row's key out, or takes it in again.
    pub fn toggle(&mut self, key: &Path) {
        let photo = base(key);
        if !self.left_out.remove(&photo) {
            self.left_out.insert(photo);
        }
    }

    /// Leaves the whole group out when all of it is in the plan, and takes all of it in otherwise.
    pub fn toggle_group(&mut self, group: usize) {
        let Some(group) = self.groups.get(group) else {
            return;
        };
        let out = self.included_of(group) == Included::All;
        if out {
            let has = group.photos.iter().map(|photo| base(&photo.row.key));
            self.groups_out.insert(group.id(), has.collect());
        } else {
            self.groups_out.remove(&group.id());
        }
        for photo in &group.photos {
            if out {
                self.left_out.insert(base(&photo.row.key));
            } else {
                self.left_out.remove(&base(&photo.row.key));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::marks::tests::{move_to, rows};

    struct Shoot {
        _tmp: tempfile::TempDir,
        rows: Vec<Row>,
        marks: Marks,
        targets: Vec<MoveTarget>,
        plan: Plan,
        with_others: bool,
    }

    /// Photos in the folders `day1` and `day2`, with these marks. `a` is in the first one, `b` in the
    /// second, and so on in turn. All the marks have been read.
    fn shoot(marks: &[Option<Mark>], targets: &[(&str, &str)]) -> Shoot {
        let tmp = tempfile::tempdir().unwrap();
        let mut all = Vec::new();
        for (i, (mark, name)) in marks.iter().zip(["a", "b", "c", "d", "e", "f"]).enumerate() {
            let folder = tmp.path().join(["day1", "day2"][i % 2]);
            std::fs::create_dir_all(&folder).unwrap();
            let row = rows(&folder, &[name]).remove(0);
            if mark.is_some() {
                cerno_core::write_mark(&row.photo, mark.as_ref()).unwrap();
            }
            all.push(row);
        }
        let mut marks = Marks::new(&eframe::egui::Context::default());
        for row in &all {
            marks.read_now(row);
        }
        let targets = targets.iter().map(|(name, folder)| MoveTarget {
            name: (*name).into(),
            folder: (*folder).into(),
        });
        Shoot {
            _tmp: tmp,
            rows: all,
            marks,
            targets: targets.collect(),
            plan: Plan::default(),
            with_others: false,
        }
    }

    impl Shoot {
        /// Makes the plan with the photos `shown` and `in_view`, by their names.
        fn update(&mut self, shown: &str, in_view: &str) {
            let pick = |names: &str| -> Vec<Row> {
                let rows = self.rows.iter().filter(|row| names.contains(&row.name));
                rows.cloned().collect()
            };
            self.plan.update(&Source {
                shown: &pick(shown),
                in_view: &pick(in_view),
                all: &self.rows,
                marks: &self.marks,
                targets: &self.targets,
                with_others: self.with_others,
            });
        }

        /// Each group's folder, what happens to it, and its photos. Those left out are in brackets.
        fn groups(&self) -> Vec<String> {
            let group = |group: &Group| {
                let folder = group.folder.file_name().unwrap().to_str().unwrap();
                let action = match &group.action {
                    Action::Trash => "trash".to_owned(),
                    Action::Move { folder, target } => match target {
                        Some((key, name)) => format!("{key} {name}"),
                        None => folder.clone(),
                    },
                };
                let photos = group.photos.iter().map(|photo| match self.plan.has(photo) {
                    true => photo.row.name.clone(),
                    false => format!("({})", photo.row.name),
                });
                format!("{folder}: {action}: {}", photos.collect::<String>())
            };
            self.plan.groups().iter().map(group).collect()
        }

        fn key(&self, name: &str) -> PathBuf {
            let row = self.rows.iter().find(|row| row.name == name);
            row.unwrap().key.clone()
        }
    }

    #[test]
    fn a_photo_keeps_its_place_while_its_mark_is_read_again_and_then_goes_by_what_was_read() {
        // Each one's sidecar changes, and then its mark is read again: what it holds now, and the plan.
        let delete = Some(Mark::Delete);
        for (now, after) in [
            (
                delete.clone(),
                &["day1: trash: (a)c", "day2: ./picks: b"][..],
            ),
            (
                move_to("./picks"),
                &["day1: trash: c", "day1: ./picks: (a)", "day2: ./picks: b"],
            ),
            (None, &["day1: trash: c", "day2: ./picks: b"]),
        ] {
            let marks = [delete.clone(), move_to("./picks"), delete.clone()];
            let mut shoot = shoot(&marks, &[]);
            shoot.update("abc", "abc");
            shoot.plan.toggle(&shoot.key("a"));
            let before = shoot.groups();
            let mark = |shoot: &Shoot| shoot.plan.groups()[0].photos[0].mark.clone();
            assert_eq!(mark(&shoot), delete);
            assert!(!shoot.plan.groups()[0].is_reading());

            cerno_core::write_mark(&shoot.rows[0].photo, now.as_ref()).unwrap();
            if now.is_none() {
                assert!(!shoot.key("a").with_extension("xmp").exists());
            }
            shoot.marks.forget(&[shoot.key("a")]);
            // The plan can be made again more than once until then.
            for _ in 0..2 {
                shoot.update("abc", "abc");
                assert_eq!(shoot.groups(), before);
                assert_eq!(mark(&shoot), None, "the old mark is no longer in the plan");
                assert!(shoot.plan.is_reading() && shoot.plan.groups()[0].is_reading());
                assert!(!shoot.plan.groups()[1].is_reading());
                assert!(shoot.plan.is_changed());
            }
            shoot.marks.read_now(&shoot.rows[0]);
            shoot.update("abc", "abc");
            assert_eq!(shoot.groups(), after);
            assert!(!shoot.plan.is_reading());
            assert!(shoot.plan.included().all(|photo| photo.mark.is_some()));
        }
    }

    #[test]
    fn a_duplicate_takes_no_place_while_the_marks_are_read_again() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete, None], &[]);
        // As a.raf would be beside a.RAF. It has no sidecar, so it's never marked (D-86).
        let [first, key] = ["RAF", "raf"].map(|kind| shoot.key("a").with_extension(kind));
        let mut duplicate = shoot.rows[0].clone();
        duplicate.photo = cerno_core::pair([first, key.clone()]).remove(1);
        duplicate.key = key;
        shoot.rows.push(duplicate);
        shoot.update("ab", "ab");
        assert_eq!(shoot.groups(), ["day1: trash: a"]);
        shoot.marks.forget(&[shoot.key("a")]);
        shoot.update("ab", "ab");
        assert_eq!(shoot.groups(), ["day1: trash: a"]);
        assert!(shoot.plan.is_reading());
    }

    #[test]
    fn only_a_photo_that_was_in_the_plan_keeps_a_place_while_its_mark_is_read() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete.clone(), delete.clone(), delete, None], &[]);
        let all = [shoot.key("a"), shoot.key("b"), shoot.key("d")];
        // c's mark is read for the first time.
        shoot.marks.forget(&[shoot.key("c")]);
        shoot.update("acd", "acd");
        assert_eq!(shoot.groups(), ["day1: trash: a"]);
        // b is in another folder, which isn't in the plan, and d had no mark.
        shoot.marks.forget(&all);
        shoot.update("acd", "acd");
        assert_eq!(shoot.groups(), ["day1: trash: a"]);
        assert_eq!(shoot.plan.others(), 0);
        assert!(shoot.plan.is_reading_others());
        // The filter or the disk took it away meanwhile.
        shoot.update("cd", "cd");
        assert!(shoot.groups().is_empty());
    }

    #[test]
    fn photos_are_grouped_by_folder_and_then_by_what_happens() {
        let marks = [
            move_to("~/family"),
            move_to("./gone"),
            move_to("./picks/"),
            Some(Mark::Delete),
            Some(Mark::Delete),
            None,
        ];
        let family = format!("{}/family/", list::home().unwrap().display());
        let targets = [("", "./picks"), ("", ""), ("Family", &*family)];
        let mut shoot = shoot(&marks, &targets);
        shoot.update("abcdef", "abcdef");
        assert_eq!(
            shoot.groups(),
            [
                "day1: trash: e",
                "day1: 1 Target 1: c",
                "day1: 3 Family: a",
                "day2: trash: d",
                "day2: ./gone: b",
            ]
        );
        assert!(shoot.plan.names_folders());
        // Each photo keeps the mark as it was written, which is what its sidecar has to hold.
        let included: Vec<_> = (shoot.plan.included())
            .map(|photo| photo.mark.clone())
            .collect();
        assert_eq!(included[1..3], [2, 0].map(|i| marks[i].clone()));
    }

    #[test]
    fn one_folder_written_two_ways_is_one_group() {
        let best = format!("{}/best/", list::home().unwrap().display());
        let marks = [move_to("~/best"), None, move_to(&best)];
        let mut shoot = shoot(&marks, &[]);
        shoot.update("abc", "abc");
        assert_eq!(shoot.groups(), ["day1: ~/best: ac"]);
        assert!(!shoot.plan.names_folders());
    }

    #[test]
    fn marks_in_other_folders_join_only_when_asked_for() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete.clone(), delete.clone(), delete], &[]);
        // The filter hides c, which is in view all the same, so it isn't in another folder.
        shoot.update("a", "ac");
        assert_eq!(shoot.groups(), ["day1: trash: a"]);
        assert_eq!(shoot.plan.others(), 1);
        assert!(!shoot.plan.names_folders());
        shoot.with_others = true;
        shoot.update("a", "ac");
        assert_eq!(shoot.groups(), ["day1: trash: a", "day2: trash: b"]);
        // Alone, the other folder would pass for the one in view.
        shoot.update("", "ac");
        assert_eq!(shoot.groups(), ["day2: trash: b"]);
        assert!(shoot.plan.names_folders());
    }

    #[test]
    fn photos_and_groups_can_be_left_out_and_taken_in_again() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete.clone(), move_to("./picks"), delete], &[]);
        shoot.update("abc", "abc");
        assert!(!shoot.plan.is_changed());
        shoot.plan.toggle(&shoot.key("a"));
        assert_eq!(shoot.groups(), ["day1: trash: (a)c", "day2: ./picks: b"]);
        let group = shoot.plan.groups()[0].clone();
        assert_eq!(shoot.plan.included_of(&group), Included::Some);
        assert_eq!(shoot.plan.count(&group), (1, 1));
        assert!(shoot.plan.is_changed());
        // It stays out as the plan is made again.
        shoot.update("abc", "abc");
        assert_eq!(shoot.plan.included().count(), 2);
        // Part of a group first becomes all of it.
        for (included, count) in [(Included::All, 3), (Included::None, 1), (Included::All, 3)] {
            shoot.plan.toggle_group(0);
            assert_eq!(shoot.plan.included_of(&group), included);
            assert_eq!(shoot.plan.included().count(), count);
        }
        assert!(!shoot.plan.is_changed());
    }

    #[test]
    fn a_photo_that_joins_a_group_left_out_is_left_out_too() {
        let delete = Some(Mark::Delete);
        let marks = [
            delete.clone(),
            move_to("./picks"),
            delete.clone(),
            None,
            delete,
        ];
        let mut shoot = shoot(&marks, &[]);
        // The marks of c and e are still being read.
        shoot.update("ab", "ab");
        shoot.plan.toggle_group(0);
        shoot.update("abc", "abc");
        assert_eq!(shoot.groups(), ["day1: trash: (a)(c)", "day2: ./picks: b"]);
        // One taken in by itself stays in, and the group is still out for the next one.
        shoot.plan.toggle(&shoot.key("c"));
        shoot.update("abce", "abce");
        assert_eq!(shoot.groups()[0], "day1: trash: (a)c(e)");
        // Once the group is taken in, those that join it are in.
        shoot.plan.toggle_group(0);
        shoot.update("abc", "abc");
        shoot.update("abce", "abce");
        assert_eq!(shoot.groups()[0], "day1: trash: ace");
    }

    #[test]
    fn a_photo_taken_in_again_stays_in_when_its_group_goes_and_comes_back() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[None, delete.clone(), None, delete], &[]);
        shoot.with_others = true;
        shoot.update("ac", "ac");
        shoot.plan.toggle_group(0);
        shoot.plan.toggle(&shoot.key("d"));
        assert_eq!(shoot.groups(), ["day2: trash: (b)d"]);
        shoot.with_others = false;
        shoot.update("ac", "ac");
        assert!(shoot.groups().is_empty());
        shoot.with_others = true;
        shoot.update("ac", "ac");
        assert_eq!(shoot.groups(), ["day2: trash: (b)d"]);
    }

    #[test]
    fn a_photo_that_gets_its_jpeg_stays_out_or_in() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete.clone(), None, delete.clone(), None, delete], &[]);
        let jpgs = shoot.rows.clone();
        for row in &mut shoot.rows {
            let raf = row.key.with_extension("raf");
            std::fs::rename(&row.key, &raf).unwrap();
            row.photo = cerno_core::pair([raf.clone()]).remove(0);
            row.key = raf;
            shoot.marks.read_now(row);
        }
        shoot.update("ace", "ace");
        shoot.plan.toggle(&shoot.key("a"));
        assert_eq!(shoot.groups(), ["day1: trash: (a)ce"]);
        // The group goes, and c is taken in again by itself.
        shoot.plan.toggle_group(0);
        shoot.plan.toggle_group(0);
        shoot.plan.toggle(&shoot.key("c"));
        let before = shoot.groups();
        assert_eq!(before, ["day1: trash: (a)c(e)"]);
        for (row, jpg) in shoot.rows.iter_mut().zip(jpgs) {
            std::fs::write(&jpg.key, "").unwrap();
            row.photo = cerno_core::pair([row.key.clone(), jpg.key.clone()]).remove(0);
            row.key = jpg.key;
            shoot.marks.read_now(row);
        }
        shoot.update("ace", "ace");
        assert_eq!(shoot.groups(), before);
    }

    #[test]
    fn the_plan_waits_for_the_marks_it_needs() {
        let delete = Some(Mark::Delete);
        let mut shoot = shoot(&[delete.clone(), delete.clone(), delete], &[]);
        shoot.marks.let_go(&HashSet::from([shoot.key("b")]));
        shoot.update("ac", "ac");
        assert!(!shoot.plan.is_reading());
        assert!(shoot.plan.is_reading_others());
        shoot.with_others = true;
        shoot.update("ac", "ac");
        assert!(shoot.plan.is_reading());
        shoot.with_others = false;
        // The filter shows b only once its mark is known.
        shoot.update("ac", "abc");
        assert!(shoot.plan.is_reading());
        // A sidecar that can't be read is no reason to wait.
        std::fs::write(shoot.key("b").with_extension("xmp"), b"\xff").unwrap();
        shoot.marks.read_now(&shoot.rows[1]);
        shoot.update("abc", "abc");
        assert!(!shoot.plan.is_reading());
        assert_eq!(shoot.groups(), ["day1: trash: ac"]);
    }
}
