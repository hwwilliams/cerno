//! Tells work asked for now from work asked for before the window started over, or before one photo
//! changed, so results that come late can be left out.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::Path;

#[derive(Default)]
pub struct Generations {
    /// Goes up each time the window starts over or a photo changes.
    count: u64,
    /// The count when the window last started over.
    started: u64,
    /// The photos that changed since then. A copy into the folder adds thousands at once, and whole
    /// strings hash faster than paths, which go part by part.
    changed: HashMap<OsString, Changed>,
}

struct Changed {
    /// The count when it last did.
    at: u64,
    /// Nothing has been made from its file since. The cache can't tell when the file kept its size and
    /// time.
    unmade: bool,
}

impl Generations {
    /// The generation of `key`'s photo. Work asked for in another one is out of date.
    pub fn of(&self, key: &Path) -> u64 {
        self.changed
            .get(key.as_os_str())
            .map_or(self.started, |changed| changed.at)
    }

    /// Everything asked for so far is out of date.
    pub fn start_over(&mut self) {
        self.count += 1;
        self.started = self.count;
        // The cache may still have what was made before those changed.
        self.changed.retain(|_, changed| changed.unmade);
        for changed in self.changed.values_mut() {
            changed.at = self.count;
        }
    }

    /// What was asked for `key`'s photo so far is out of date.
    pub fn change(&mut self, key: &Path) {
        self.note(key, true);
    }

    /// As `change`, for work that's never cached. There's nothing to remember then once the window
    /// starts over.
    pub fn change_uncached(&mut self, key: &Path) {
        self.note(key, false);
    }

    fn note(&mut self, key: &Path, unmade: bool) {
        self.count += 1;
        let at = self.count;
        self.changed.insert(key.into(), Changed { at, unmade });
    }

    /// Whether `key`'s photo changed and nothing has been made from its file since, so the cache can't be
    /// trusted.
    pub fn is_unmade(&self, key: &Path) -> bool {
        let changed = self.changed.get(key.as_os_str());
        changed.is_some_and(|changed| changed.unmade)
    }

    /// Something was made from the file `key`'s photo has now, so the cache is right again.
    pub fn made(&mut self, key: &Path) {
        if let Some(changed) = self.changed.get_mut(key.as_os_str()) {
            changed.unmade = false;
        }
    }
}

#[cfg(test)]
impl Generations {
    /// How many photos it remembers one by one.
    pub fn remembered(&self) -> usize {
        self.changed.len()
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
        assert!(!generations.is_unmade(b));
        generations.start_over();
        for (key, old) in [(a, start[0]), (a, changed[0]), (b, start[1])] {
            assert_ne!(generations.of(key), old);
        }
        assert_eq!(generations.of(a), generations.of(b));
        assert!(generations.is_unmade(a), "the cache may have the old one");
        generations.made(a);
        assert!(!generations.is_unmade(a));
    }
}
