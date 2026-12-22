//! The last photo viewed in each folder, which the cache keeps (D-104).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};

use cerno_core::Cache;
use eframe::egui;

use crate::task::Task;

/// What the writer is sent.
enum Change {
    /// A folder, and the photo now last viewed in it.
    Viewed(PathBuf, PathBuf),
    /// Every folder's photo is forgotten.
    Clear,
}

/// The last photo viewed in each folder. The cache is read once, at the start, and written on a
/// thread of its own, since it can be busy for seconds while it empties. Dropping this waits for
/// the last write.
pub struct LastPhotos {
    photos: HashMap<PathBuf, PathBuf>,
    /// None without a cache. The photos are then kept until Cerno closes.
    ///
    /// The sender drops first, which ends the writer once it has written what was sent.
    writer: Option<(Sender<Change>, Task<()>)>,
}

impl LastPhotos {
    pub fn new(ctx: &egui::Context, cache: Option<Arc<Cache>>) -> LastPhotos {
        // A cache that can't be read is like an empty one: each folder starts at its first photo.
        let photos = cache.as_ref().and_then(|cache| cache.last_photos().ok());
        let writer = cache.map(|cache| {
            let (send, changes) = mpsc::channel();
            (
                send,
                Task::start(ctx, "last photos", move || write(&cache, &changes)),
            )
        });
        LastPhotos {
            photos: photos.unwrap_or_default(),
            writer,
        }
    }

    /// The last photo viewed in `folder`.
    pub fn get(&self, folder: &Path) -> Option<&Path> {
        self.photos.get(folder).map(PathBuf::as_path)
    }

    /// Keeps `photo` as the last one viewed in `folder`.
    pub fn set(&mut self, folder: &Path, photo: &Path) {
        if self.get(folder) == Some(photo) {
            return;
        }
        let (folder, photo) = (folder.to_path_buf(), photo.to_path_buf());
        self.send(Change::Viewed(folder.clone(), photo.clone()));
        self.photos.insert(folder, photo);
    }

    /// Forgets every folder's photo, after the cache was emptied or moved. The cache forgets them
    /// again too, since a photo viewed meanwhile may have been written to it afterwards.
    pub fn clear(&mut self) {
        self.photos.clear();
        self.send(Change::Clear);
    }

    fn send(&self, change: Change) {
        if let Some((send, _)) = &self.writer {
            let _ = send.send(change);
        }
    }
}

/// Writes what comes to the cache. When several photos of one folder wait, only the last is
/// written. One that can't be written is lost, and the cache keeps the one before it.
fn write(cache: &Cache, changes: &Receiver<Change>) {
    while let Ok(first) = changes.recv() {
        let mut clear = false;
        let mut waiting = HashMap::new();
        for change in std::iter::once(first).chain(changes.try_iter()) {
            match change {
                Change::Viewed(folder, photo) => {
                    waiting.insert(folder, photo);
                }
                Change::Clear => {
                    clear = true;
                    waiting.clear();
                }
            }
        }
        if clear {
            let _ = cache.forget_last_photos();
        }
        for (folder, photo) in waiting {
            let _ = cache.set_last_photo(&folder, &photo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open(cache: Option<Arc<Cache>>) -> LastPhotos {
        LastPhotos::new(&egui::Context::default(), cache)
    }

    fn cache(folder: &Path) -> Option<Arc<Cache>> {
        Some(Arc::new(Cache::new(folder, cerno_core::DEFAULT_LIMIT)))
    }

    #[test]
    fn the_last_photo_set_is_in_the_cache_once_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, x) = (Path::new("/s"), Path::new("/s/x"));
        let mut last = open(cache(tmp.path()));
        assert_eq!(last.get(s), None);
        last.set(x, Path::new("/s/x/b.jpg"));
        for i in 0..100 {
            last.set(s, &s.join(format!("{i}.jpg")));
        }
        assert_eq!(last.get(s), Some(Path::new("/s/99.jpg")));
        drop(last);
        let last = open(cache(tmp.path()));
        assert_eq!(last.get(s), Some(Path::new("/s/99.jpg")));
        assert_eq!(last.get(x), Some(Path::new("/s/x/b.jpg")));
    }

    #[test]
    fn a_photo_set_again_after_a_clear_is_written_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, photo) = (Path::new("/s"), Path::new("/s/a.jpg"));
        open(cache(tmp.path())).set(s, photo);
        let emptied = cache(tmp.path());
        let mut last = open(emptied.clone());
        emptied.unwrap().empty().unwrap();
        last.clear();
        assert_eq!(last.get(s), None);
        last.set(s, photo);
        drop(last);
        assert_eq!(open(cache(tmp.path())).get(s), Some(photo));
    }

    #[test]
    fn a_photo_written_after_the_cache_was_emptied_is_forgotten_too() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, x) = (Path::new("/s"), Path::new("/s/x"));
        let cache_in_use = cache(tmp.path());
        let mut last = open(cache_in_use.clone());
        let cache_in_use = cache_in_use.unwrap();
        cache_in_use.empty().unwrap();
        // Viewed before the window hears that the cache is empty.
        cache_in_use.set_last_photo(s, &s.join("a.jpg")).unwrap();
        last.set(s, &s.join("a.jpg"));
        last.clear();
        last.set(x, &x.join("b.jpg"));
        drop(last);
        let last = open(cache(tmp.path()));
        assert_eq!(last.get(s), None);
        assert_eq!(last.get(x), Some(Path::new("/s/x/b.jpg")));
    }

    #[test]
    fn without_a_cache_photos_are_kept_until_the_end() {
        let mut last = open(None);
        last.set(Path::new("/s"), Path::new("/s/a.jpg"));
        assert_eq!(last.get(Path::new("/s")), Some(Path::new("/s/a.jpg")));
    }
}
