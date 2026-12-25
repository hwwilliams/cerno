//! Each photo's place in its burst or bracket (D-99), kept up to date as the photos' numbers are read
//! and as photos join and leave the folder. Kept apart from drawing, so it can be tested.
//!
//! The filter doesn't count here: a burst holds every frame that's in its folder, whether it shows or
//! not.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;

use cerno_core::{Folder, Frame, bursts};

use crate::list::Row;

/// A frame's place in its burst.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    /// Tells the burst apart from every other one.
    burst: u64,
    /// The frame's place among those in the folder, from 1 on.
    frame: usize,
    frames: usize,
}

impl Place {
    /// Such as "Burst 2 of 5".
    pub fn label(&self) -> String {
        label(self.frame, self.frames)
    }
}

fn label(frame: usize, frames: usize) -> String {
    format!("Burst {frame} of {frames}")
}

/// The line under a frame, which its burst shares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    /// It goes on to the photo before, or to the one after.
    pub before: bool,
    pub after: bool,
}

/// The bursts in the folder shown and its subfolders.
#[derive(Default)]
pub struct Bursts {
    /// By the photo's key. A whole folder is looked up at once, and whole strings hash faster than paths.
    places: HashMap<OsString, Place>,
    /// The most frames that a burst with a place has.
    most_frames: usize,
    /// The last number given to a burst, or to photos that may be one. No two have the same.
    count: u64,
}

impl Bursts {
    /// Finds the bursts in `folder` and its subfolders. `frame_of` gives a photo's frame by its key,
    /// as `Details::frame` does. While some haven't been read, the photos they decide on keep
    /// the places they had `before`, so a burst shows whole or not at all. An edited copy has a place
    /// only with `copies` on (D-131).
    pub fn find(
        folder: &Folder,
        frame_of: &impl Fn(&Path) -> Option<Option<Frame>>,
        copies: bool,
        before: &Bursts,
    ) -> Bursts {
        let mut bursts = Bursts {
            places: HashMap::new(),
            most_frames: 0,
            count: before.count,
        };
        bursts.add(folder, frame_of, copies, before);
        bursts
    }

    fn add(
        &mut self,
        folder: &Folder,
        frame_of: &impl Fn(&Path) -> Option<Option<Frame>>,
        copies: bool,
        before: &Bursts,
    ) {
        for mut run in bursts(folder.photos(), |photo| frame_of(photo.key()?)) {
            self.count += 1;
            run.photos.retain(|member| copies || !member.is_copy);
            let frames = run.photos.len();
            for (member, frame) in run.photos.iter().zip(1..) {
                let Some(key) = member.photo.key() else {
                    continue;
                };
                let place = if run.is_burst {
                    Place {
                        burst: self.count,
                        frame,
                        frames,
                    }
                } else if let Some(place) = before.place(key) {
                    place
                } else {
                    continue;
                };
                self.most_frames = self.most_frames.max(place.frames);
                self.places.insert(key.into(), place);
            }
        }
        for folder in folder.children() {
            self.add(folder, frame_of, copies, before);
        }
    }

    /// The photo's place in its burst, by its row's key. None when it isn't in one, or that isn't known
    /// yet.
    pub fn place(&self, key: &Path) -> Option<Place> {
        self.places.get(key.as_os_str()).copied()
    }

    /// The label with the most digits that a frame here can have. None with no burst.
    pub fn longest_label(&self) -> Option<String> {
        let most = self.most_frames;
        (most > 0).then(|| label(most, most))
    }

    /// The place of the photo at `index` of the `rows` shown, and the line under it. The line joins
    /// those of its burst's frames beside it, even with some hidden in between.
    pub fn shown(&self, rows: &[Row], index: usize) -> Option<(Place, Line)> {
        let place = |i: usize| self.place(&rows.get(i)?.key);
        let own = place(index)?;
        let shares = |other: Option<Place>| other.is_some_and(|other| other.burst == own.burst);
        let line = Line {
            before: shares(index.checked_sub(1).and_then(place)),
            after: shares(place(index + 1)),
        };
        Some((own, line))
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use crate::marks::tests::rows;

    /// A folder and the numbers of its photos, by their file names. One with none hasn't been read.
    struct Shoot {
        tmp: tempfile::TempDir,
        numbers: HashMap<String, u32>,
        /// The setting for edited copies.
        copies: bool,
        bursts: Bursts,
    }

    impl Shoot {
        /// Photos with these paths under the folder and these numbers.
        fn new(photos: &[(&str, u32)]) -> Shoot {
            let mut shoot = Shoot {
                tmp: tempfile::tempdir().unwrap(),
                numbers: HashMap::new(),
                copies: false,
                bursts: Bursts::default(),
            };
            for (photo, number) in photos {
                shoot.add(photo);
                shoot.numbers.insert((*photo).to_owned(), *number);
            }
            shoot
        }

        fn add(&self, photo: &str) {
            let path = self.path(photo);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        }

        fn path(&self, photo: &str) -> PathBuf {
            self.tmp.path().join(format!("{photo}.jpg"))
        }

        /// The places after an update, of these photos.
        fn update<const N: usize>(&mut self, photos: [&str; N]) -> [String; N] {
            let folder = cerno_core::scan_tree(self.tmp.path()).unwrap();
            let frame = |key: &Path| {
                let photo = key.strip_prefix(self.tmp.path()).unwrap();
                let photo = photo.with_extension("");
                let number = *self.numbers.get(photo.to_str().unwrap())?;
                Some((number > 0).then_some(Frame {
                    number,
                    image_count: None,
                }))
            };
            self.bursts = Bursts::find(&folder, &frame, self.copies, &self.bursts);
            photos.map(|photo| {
                let place = self.bursts.place(&self.path(photo));
                place.map_or("-".to_owned(), |place| place.label().replace("Burst ", ""))
            })
        }
    }

    #[test]
    fn a_burst_stays_in_its_folder() {
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2), ("x/c", 3), ("x/d", 1), ("x/e", 2)]);
        assert_eq!(
            shoot.update(["a", "b", "x/c", "x/d", "x/e"]),
            ["1 of 2", "2 of 2", "-", "1 of 2", "2 of 2"]
        );
    }

    #[test]
    fn an_edited_copy_has_a_place_only_when_the_setting_is_on() {
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2), ("b-edit", 0), ("c", 3)]);
        let all = ["a", "b", "b-edit", "c"];
        assert_eq!(shoot.update(all), ["1 of 3", "2 of 3", "-", "3 of 3"]);
        shoot.copies = true;
        assert_eq!(shoot.update(all), ["1 of 4", "2 of 4", "3 of 4", "4 of 4"]);
        // While a number is unread, the others keep their places. The copy goes at once.
        shoot.copies = false;
        shoot.numbers.remove("c");
        assert_eq!(shoot.update(all), ["1 of 4", "2 of 4", "-", "4 of 4"]);
    }

    #[test]
    fn a_burst_shows_whole_once_its_numbers_are_read() {
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2), ("d", 0)]);
        shoot.add("c");
        let all = ["a", "b", "c", "d"];
        assert_eq!(shoot.update(all), ["-"; 4]);
        shoot.numbers.insert("c".into(), 3);
        assert_eq!(shoot.update(all), ["1 of 3", "2 of 3", "3 of 3", "-"]);
    }

    #[test]
    fn a_photo_that_joins_or_leaves_changes_its_burst_once_its_number_is_read() {
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2), ("d", 4)]);
        let all = ["a", "b", "c", "d"];
        assert_eq!(shoot.update(all), ["1 of 3", "2 of 3", "-", "3 of 3"]);
        shoot.add("c");
        assert_eq!(shoot.update(all), ["1 of 3", "2 of 3", "-", "3 of 3"]);
        shoot.numbers.insert("c".into(), 3);
        assert_eq!(shoot.update(all), ["1 of 4", "2 of 4", "3 of 4", "4 of 4"]);
        std::fs::remove_file(shoot.path("b")).unwrap();
        assert_eq!(shoot.update(all), ["1 of 3", "-", "2 of 3", "3 of 3"]);
        for photo in ["c", "d"] {
            std::fs::remove_file(shoot.path(photo)).unwrap();
        }
        assert_eq!(shoot.update(all), ["-"; 4], "one frame is left");
        // They all have to be read again, as when the cache was emptied.
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2)]);
        shoot.update([]);
        shoot.numbers.clear();
        assert_eq!(shoot.update(["a", "b"]), ["1 of 2", "2 of 2"]);
    }

    #[test]
    fn the_line_joins_the_frames_of_one_burst_that_are_side_by_side() {
        let names = ["a", "b", "c", "d", "e"];
        let mut shoot = Shoot::new(&[("a", 1), ("b", 2), ("c", 3), ("d", 1), ("e", 2), ("f", 0)]);
        shoot.update([]);
        let lines = |shoot: &Shoot, names: &[&str]| {
            let rows = rows(shoot.tmp.path(), names);
            let line = |i| match shoot.bursts.shown(&rows, i) {
                Some((_, line)) => (line.before, line.after),
                None => panic!("no line under {}", rows[i].name),
            };
            (0..rows.len()).map(line).collect::<Vec<_>>()
        };
        let (no, yes) = (false, true);
        assert_eq!(
            lines(&shoot, &names),
            [(no, yes), (yes, yes), (yes, no), (no, yes), (yes, no)]
        );
        // The filter hides b and d.
        assert_eq!(
            lines(&shoot, &["a", "c", "e"]),
            [(no, yes), (yes, no), (no, no)]
        );
        // A photo from another folder came between, by its time.
        let between = rows(shoot.tmp.path(), &["a", "f", "b"]);
        assert_eq!(shoot.bursts.shown(&between, 1), None);
        let alone = Line {
            before: false,
            after: false,
        };
        let line = shoot.bursts.shown(&between, 0).map(|(_, line)| line);
        assert_eq!(line, Some(alone));
    }
}
