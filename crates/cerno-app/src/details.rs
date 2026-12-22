//! Loads the shot details of the current photo and those near it, in the background and through the
//! cache (D-55), so they're there when the photo is stepped to.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{Cache, Photo, ShotDetails, shot_details};
use eframe::egui;

use crate::task::Task;

/// The shot details of the photos looked at since the top folder was opened.
pub struct Details {
    ctx: egui::Context,
    cache: Option<Arc<Cache>>,
    /// By the photo's key. A photo whose file can't be read has none of the details.
    loaded: HashMap<PathBuf, ShotDetails>,
    loading: Option<Loading>,
}

/// The one photo being read. The next one starts once it's done, so the photo that's current by then
/// comes first.
struct Loading {
    key: PathBuf,
    task: Task<ShotDetails>,
    /// Asked for before the window started over, so what it gives is left out.
    old: bool,
}

impl Details {
    /// Without a cache, the details are read from the file each time a folder is opened.
    pub fn new(ctx: &egui::Context, cache: Option<Arc<Cache>>) -> Details {
        Details {
            ctx: ctx.clone(),
            cache,
            loaded: HashMap::new(),
            loading: None,
        }
    }

    /// Takes in the details read since the last frame. Call it once a frame, before `want`.
    pub fn poll(&mut self) {
        let Some(result) = self.loading.as_mut().and_then(|l| l.task.poll()) else {
            return;
        };
        if let Some(Loading { key, old, .. }) = self.loading.take()
            && !old
        {
            // A panic fails this photo alone.
            self.loaded.insert(key, result.unwrap_or_default());
        }
    }

    /// Asks for the details of these photos, the one needed soonest first.
    pub fn want<'a>(&mut self, photos: impl IntoIterator<Item = (&'a Path, &'a Photo)>) {
        if self.loading.is_some() {
            return;
        }
        let mut photos = photos.into_iter();
        let Some((key, photo)) = photos.find(|(key, _)| !self.loaded.contains_key(*key)) else {
            return;
        };
        let (cache, photo) = (self.cache.clone(), photo.clone());
        let task = Task::start(&self.ctx, "shot details", move || {
            let details = match cache {
                Some(cache) => cache.details(&photo),
                None => shot_details(&photo),
            };
            details.unwrap_or_default()
        });
        self.loading = Some(Loading {
            key: key.to_path_buf(),
            task,
            old: false,
        });
    }

    /// The photo's details, by its key. None until they've loaded.
    pub fn get(&self, key: &Path) -> Option<&ShotDetails> {
        self.loaded.get(key)
    }

    /// Starts over, for a folder opened again: details are loaded afresh, so those of a file changed
    /// since are as it is now.
    pub fn clear(&mut self) {
        self.loaded.clear();
        if let Some(loading) = &mut self.loading {
            loading.old = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A photo whose file isn't there, so it has no details.
    fn missing(name: &str) -> Photo {
        cerno_core::pair([PathBuf::from(format!("/nowhere/{name}.jpg"))]).remove(0)
    }

    fn key(photo: &Photo) -> &Path {
        photo.jpg().unwrap()
    }

    /// Polls until the photo being read is done.
    fn finish(details: &mut Details) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while details.loading.is_some() {
            assert!(Instant::now() < deadline, "the details never came");
            details.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn photos_load_one_at_a_time_in_the_order_theyre_needed() {
        let [a, b, c] = ["a", "b", "c"].map(missing);
        let mut details = Details::new(&egui::Context::default(), None);
        details.want([&a, &b].map(|p| (key(p), p)));
        // The window moved on to c while a was read.
        details.want([&c, &b].map(|p| (key(p), p)));
        finish(&mut details);
        assert_eq!(details.get(key(&a)), Some(&ShotDetails::default()));
        for next in [&c, &b] {
            assert_eq!(details.get(key(next)), None);
            details.want([&c, &b].map(|p| (key(p), p)));
            finish(&mut details);
            assert_eq!(details.get(key(next)), Some(&ShotDetails::default()));
        }
        details.want([&c, &b].map(|p| (key(p), p)));
        assert!(details.loading.is_none(), "a photo was read twice");
    }

    #[test]
    fn details_from_before_starting_over_are_left_out() {
        let a = missing("a");
        let mut details = Details::new(&egui::Context::default(), None);
        details.want([(key(&a), &a)]);
        details.clear();
        finish(&mut details);
        assert_eq!(details.get(key(&a)), None);
        details.want([(key(&a), &a)]);
        finish(&mut details);
        assert!(details.get(key(&a)).is_some());
    }
}
