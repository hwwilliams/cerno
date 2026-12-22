//! The last photo viewed in each folder, which the cache keeps (D-104).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

use cerno_core::Cache;

/// A folder, and the photo last viewed in it.
type Viewed = (PathBuf, PathBuf);

/// The last photo viewed in each folder. The cache is read once, at the start, and written on a
/// thread of its own, since it can be busy for seconds while it empties. Dropping this waits for
/// the last write.
pub struct LastPhotos {
    photos: HashMap<PathBuf, PathBuf>,
    /// None without a cache. The photos are then kept until Cerno closes.
    writer: Option<(Sender<Viewed>, JoinHandle<()>)>,
}

impl LastPhotos {
    pub fn new(cache: Option<Arc<Cache>>) -> LastPhotos {
        // A cache that can't be read is like an empty one: each folder starts at its first photo.
        let photos = cache.as_ref().and_then(|cache| cache.last_photos().ok());
        let writer = cache.map(|cache| {
            let (send, viewed) = mpsc::channel();
            let writer = thread::Builder::new()
                .name("last photos".into())
                .spawn(move || write(&cache, &viewed))
                .expect("a thread for the last photos");
            (send, writer)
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
        let viewed = (folder.to_path_buf(), photo.to_path_buf());
        if let Some((send, _)) = &self.writer {
            let _ = send.send(viewed.clone());
        }
        self.photos.extend([viewed]);
    }

    /// Forgets every folder's photo, after the cache was emptied or moved.
    pub fn clear(&mut self) {
        self.photos.clear();
    }
}

impl Drop for LastPhotos {
    fn drop(&mut self) {
        if let Some((send, writer)) = self.writer.take() {
            // The writer ends once it has written what was sent.
            drop(send);
            let _ = writer.join();
        }
    }
}

/// Writes what comes to the cache. When several photos of one folder wait, only the last is
/// written. One that can't be written is lost, and the cache keeps the one before it.
fn write(cache: &Cache, viewed: &Receiver<Viewed>) {
    while let Ok(first) = viewed.recv() {
        let mut waiting = HashMap::from([first]);
        waiting.extend(viewed.try_iter());
        for (folder, photo) in waiting {
            let _ = cache.set_last_photo(&folder, &photo);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cache(folder: &Path) -> Option<Arc<Cache>> {
        Some(Arc::new(Cache::new(folder, cerno_core::DEFAULT_LIMIT)))
    }

    #[test]
    fn the_last_photo_set_is_in_the_cache_once_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, x) = (Path::new("/s"), Path::new("/s/x"));
        let mut last = LastPhotos::new(cache(tmp.path()));
        assert_eq!(last.get(s), None);
        last.set(x, Path::new("/s/x/b.jpg"));
        for i in 0..100 {
            last.set(s, &s.join(format!("{i}.jpg")));
        }
        assert_eq!(last.get(s), Some(Path::new("/s/99.jpg")));
        drop(last);
        let last = LastPhotos::new(cache(tmp.path()));
        assert_eq!(last.get(s), Some(Path::new("/s/99.jpg")));
        assert_eq!(last.get(x), Some(Path::new("/s/x/b.jpg")));
    }

    #[test]
    fn a_photo_set_again_after_a_clear_is_written_again() {
        let tmp = tempfile::tempdir().unwrap();
        let (s, photo) = (Path::new("/s"), Path::new("/s/a.jpg"));
        LastPhotos::new(cache(tmp.path())).set(s, photo);
        let emptied = cache(tmp.path());
        let mut last = LastPhotos::new(emptied.clone());
        emptied.unwrap().empty().unwrap();
        last.clear();
        assert_eq!(last.get(s), None);
        last.set(s, photo);
        drop(last);
        assert_eq!(LastPhotos::new(cache(tmp.path())).get(s), Some(photo));
    }

    #[test]
    fn without_a_cache_photos_are_kept_until_the_end() {
        let mut last = LastPhotos::new(None);
        last.set(Path::new("/s"), Path::new("/s/a.jpg"));
        assert_eq!(last.get(Path::new("/s")), Some(Path::new("/s/a.jpg")));
    }
}
