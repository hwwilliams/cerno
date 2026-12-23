//! The photos selected with Ctrl/Cmd+click in the strip and the grid, to act on together. The export
//! dialog offers them (D-44), and side by side and borders use them too (D-26, D-57).

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::browse::FindAgain;
use crate::list::Row;

/// The photos selected, by their rows' keys. Only photos in view can be selected, and one that
/// leaves the view leaves the selection.
#[derive(Debug, Default)]
pub struct Selection {
    keys: HashSet<PathBuf>,
}

impl Selection {
    /// Selects the photo with this key, or takes it out of the selection when it's in it.
    pub fn toggle(&mut self, key: &Path) {
        if !self.keys.remove(key) {
            self.keys.insert(key.to_path_buf());
        }
    }

    /// Selects no photo. Gives whether any was selected.
    pub fn clear(&mut self) -> bool {
        let any = !self.keys.is_empty();
        self.keys.clear();
        any
    }

    pub fn contains(&self, key: &Path) -> bool {
        self.keys.contains(key)
    }

    /// How many photos are selected.
    pub fn len(&self) -> usize {
        self.keys.len()
    }

    pub fn is_empty(&self) -> bool {
        self.keys.is_empty()
    }

    /// Finds the selected photos again in `rows`, which were rebuilt from `before`. One that got or
    /// lost a JPEG, and so has another key, is still selected. One no longer in them leaves the
    /// selection.
    pub fn rebuilt(&mut self, before: &[Row], rows: &[Row]) {
        if self.keys.is_empty() {
            return;
        }
        // By its files, as undo finds a photo, so a duplicate's pair isn't taken for it (D-72).
        let find = FindAgain::new(rows);
        let was = before.iter().filter(|row| self.keys.contains(&row.key));
        let now = was
            .filter_map(|row| find.row(row))
            .map(|row| row.key.clone());
        self.keys = now.collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The row of a photo with these files.
    fn row(files: &[&str]) -> Row {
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

    fn selected(selection: &Selection, rows: &[Row]) -> Vec<String> {
        let rows = rows.iter().filter(|row| selection.contains(&row.key));
        rows.map(|row| row.key.display().to_string()).collect()
    }

    #[test]
    fn a_photo_is_selected_and_taken_out_again() {
        let mut selection = Selection::default();
        assert!(selection.is_empty());
        selection.toggle(Path::new("/s/a.jpg"));
        selection.toggle(Path::new("/s/b.jpg"));
        assert_eq!(selection.len(), 2);
        selection.toggle(Path::new("/s/a.jpg"));
        assert!(!selection.contains(Path::new("/s/a.jpg")));
        assert!(selection.contains(Path::new("/s/b.jpg")));
        assert!(selection.clear());
        assert!(selection.is_empty());
        assert!(!selection.clear());
    }

    #[test]
    fn a_photo_that_gets_or_loses_its_jpeg_stays_selected() {
        let raw = [row(&["/s/a.jpg"]), row(&["/s/b.raf"])];
        let pair = [row(&["/s/a.jpg"]), row(&["/s/b.raf", "/s/b.jpg"])];
        let mut selection = Selection::default();
        selection.toggle(&raw[1].key);
        for (before, rows) in [(&raw, &pair), (&pair, &raw)] {
            selection.rebuilt(before, rows);
            assert_eq!(selection.len(), 1);
            assert!(selection.contains(&rows[1].key));
        }
    }

    #[test]
    fn a_photo_that_leaves_the_view_leaves_the_selection() {
        let before = [row(&["/s/a.jpg"]), row(&["/s/b.jpg"]), row(&["/s/c.jpg"])];
        let mut selection = Selection::default();
        selection.toggle(&before[0].key);
        selection.toggle(&before[2].key);
        let rows = [before[1].clone(), before[2].clone()];
        selection.rebuilt(&before, &rows);
        assert_eq!(selected(&selection, &rows), ["/s/c.jpg"]);
        assert_eq!(selection.len(), 1);
        // It doesn't come back with the photo.
        selection.rebuilt(&rows, &before);
        assert_eq!(selected(&selection, &before), ["/s/c.jpg"]);
        selection.rebuilt(&before, &[]);
        assert!(selection.is_empty());
    }

    #[test]
    fn a_duplicate_and_its_pair_are_selected_apart() {
        let mut duplicate = row(&["/s/a.jpeg"]);
        duplicate.duplicate = true;
        let rows = [row(&["/s/a.raf", "/s/a.jpg"]), duplicate];
        for picked in [0, 1] {
            let mut selection = Selection::default();
            selection.toggle(&rows[picked].key);
            selection.rebuilt(&rows, &rows);
            let key = rows[picked].key.display().to_string();
            assert_eq!(selected(&selection, &rows), [key]);
        }
    }
}
