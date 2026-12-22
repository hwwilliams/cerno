//! Tells work asked for now from work asked for before the window started over, or before one photo
//! changed, so results that come late can be left out.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Default)]
pub struct Generations {
    /// Goes up each time the window starts over or a photo changes.
    count: u64,
    /// The count when the window last started over.
    started: u64,
    /// The count when each photo last changed since then.
    changed: HashMap<PathBuf, u64>,
}

impl Generations {
    /// The generation of `key`'s photo. Work asked for in another one is out of date.
    pub fn of(&self, key: &Path) -> u64 {
        self.changed.get(key).copied().unwrap_or(self.started)
    }

    /// Everything asked for so far is out of date.
    pub fn start_over(&mut self) {
        self.count += 1;
        self.started = self.count;
        self.changed.clear();
    }

    /// What was asked for `key`'s photo so far is out of date.
    pub fn change(&mut self, key: &Path) {
        self.count += 1;
        self.changed.insert(key.to_path_buf(), self.count);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_change_dates_only_its_own_photo_and_starting_over_dates_all() {
        let (a, b) = (Path::new("a"), Path::new("b"));
        let mut generations = Generations::default();
        let start = [generations.of(a), generations.of(b)];
        generations.change(a);
        let changed = [generations.of(a), generations.of(b)];
        assert_ne!(changed[0], start[0]);
        assert_eq!(changed[1], start[1]);
        generations.start_over();
        for (key, old) in [(a, start[0]), (a, changed[0]), (b, start[1])] {
            assert_ne!(generations.of(key), old);
        }
    }
}
