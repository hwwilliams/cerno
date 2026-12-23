//! Loads the shot details of the current photo and those near it, in the background and through the
//! cache (D-55), so they're there when the photo is stepped to.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{Cache, Photo, ShotDetails, shot_details};
use eframe::egui;

use crate::generations::Generations;
use crate::task::Task;

/// The shot details of the photos looked at since the top folder was opened.
pub struct Details {
    ctx: egui::Context,
    cache: Option<Arc<Cache>>,
    /// By the photo's key, with the generation they were asked for in. Those from before their photo
    /// changed show until the new ones come.
    loaded: HashMap<PathBuf, (u64, ShotDetails)>,
    /// The keys of the photos whose file couldn't be read. Each is tried again when its photo becomes
    /// the current one, or is asked for again after a while.
    failed: HashSet<PathBuf>,
    /// The key of the photo needed soonest, as last asked for.
    current: Option<PathBuf>,
    loading: Option<Loading>,
    /// Leaves out the details asked for before the window started over or their photo changed.
    generations: Generations,
}

/// The one photo being read. The next one starts once it's done, so the photo that's current by then
/// comes first.
struct Loading {
    key: PathBuf,
    /// Gives None for a photo whose file can't be read.
    task: Task<Option<ShotDetails>>,
    generation: u64,
}

impl Details {
    /// Without a cache, the details are read from the file each time a folder is opened.
    pub fn new(ctx: &egui::Context, cache: Option<Arc<Cache>>) -> Details {
        Details {
            ctx: ctx.clone(),
            cache,
            loaded: HashMap::new(),
            failed: HashSet::new(),
            current: None,
            loading: None,
            generations: Generations::default(),
        }
    }

    /// Takes in the details read since the last frame. Call it once a frame, before `want`.
    pub fn poll(&mut self) {
        let Some(result) = self.loading.as_mut().and_then(|l| l.task.poll()) else {
            return;
        };
        if let Some(Loading {
            key, generation, ..
        }) = self.loading.take()
            && generation == self.generations.of(&key)
        {
            // A panic fails this photo alone.
            match result.ok().flatten() {
                Some(details) => _ = self.loaded.insert(key, (generation, details)),
                None => {
                    self.loaded.remove(&key);
                    self.failed.insert(key);
                }
            }
        }
    }

    /// Asks for the details of these few photos, the one needed soonest first. Call it once a frame.
    pub fn want<'a>(&mut self, photos: impl IntoIterator<Item = (&'a Path, &'a Photo)>) {
        let photos: Vec<_> = photos.into_iter().collect();
        (self.failed).retain(|failed| photos.iter().any(|(key, _)| key == failed));
        let current = photos.first().map(|(key, _)| *key);
        if self.current.as_deref() != current {
            self.current = current.map(Path::to_path_buf);
            if let Some(current) = current {
                self.failed.remove(current);
            }
        }
        if self.loading.is_some() {
            return;
        }
        let Some((key, photo)) = photos.into_iter().find(|(key, _)| !self.is_done(key)) else {
            return;
        };
        let (cache, photo) = (self.cache.clone(), photo.clone());
        let changed = self.generations.make(key);
        let task = Task::start(&self.ctx, "shot details", move || {
            let details = match cache {
                Some(cache) if changed => cache.details_afresh(&photo),
                Some(cache) => cache.details(&photo),
                None => shot_details(&photo),
            };
            details.ok()
        });
        self.loading = Some(Loading {
            key: key.to_path_buf(),
            task,
            generation: self.generations.of(key),
        });
    }

    /// The photo's details, by its key. None until they've loaded, and when its file can't be read.
    pub fn get(&self, key: &Path) -> Option<&ShotDetails> {
        self.loaded.get(key).map(|(_, details)| details)
    }

    /// Has the details of a photo that changed read again when they're next asked for. Those from
    /// before show until the new ones come.
    pub fn renew(&mut self, key: &Path) {
        self.generations.change(key);
        self.failed.remove(key);
    }

    /// Whether the photo's details, by its key, have loaded since it last changed or can't be read, so
    /// `get` has all there is.
    pub fn is_done(&self, key: &Path) -> bool {
        let loaded = self.loaded.get(key);
        loaded.is_some_and(|loaded| loaded.0 == self.generations.of(key))
            || self.failed.contains(key)
    }

    /// Puts a loaded photo's focus point here.
    #[cfg(test)]
    pub(crate) fn set_focus(&mut self, key: &Path, focus: [f64; 2]) {
        self.loaded.get_mut(key).expect("loaded details").1.focus = Some(focus);
    }

    /// Starts over, for a folder opened again: details are loaded afresh, so those of a file changed
    /// since are as it is now.
    pub fn clear(&mut self) {
        self.loaded.clear();
        self.failed.clear();
        self.generations.start_over();
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A photo in `dir` with no EXIF, so it has no details.
    fn plain(dir: &Path, name: &str) -> Photo {
        let path = dir.join(format!("{name}.jpg"));
        std::fs::write(&path, b"").unwrap();
        cerno_core::pair([path]).remove(0)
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
        let tmp = tempfile::tempdir().unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|name| plain(tmp.path(), name));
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
        let tmp = tempfile::tempdir().unwrap();
        let a = plain(tmp.path(), "a");
        let mut details = Details::new(&egui::Context::default(), None);
        details.want([(key(&a), &a)]);
        details.clear();
        finish(&mut details);
        assert_eq!(details.get(key(&a)), None);
        details.want([(key(&a), &a)]);
        finish(&mut details);
        assert!(details.get(key(&a)).is_some());
    }

    #[test]
    fn a_photo_that_changed_is_read_again() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| plain(tmp.path(), name));
        let mut details = Details::new(&egui::Context::default(), None);
        let want_a = |details: &mut Details| {
            details.want([(key(&a), &a)]);
            details.loading.is_some()
        };
        assert!(want_a(&mut details));
        // What was being read is left out.
        details.renew(key(&a));
        finish(&mut details);
        assert_eq!(details.get(key(&a)), None);
        assert!(want_a(&mut details));
        details.renew(key(&b));
        finish(&mut details);
        assert!(details.get(key(&a)).is_some());
        // The old ones show until the new ones come.
        details.renew(key(&a));
        assert!(want_a(&mut details));
        assert!(details.get(key(&a)).is_some());
        finish(&mut details);
        assert!(!want_a(&mut details), "it would be read without end");
        // They go when the file can't be read any more.
        std::fs::remove_file(key(&a)).unwrap();
        details.renew(key(&a));
        assert!(want_a(&mut details));
        finish(&mut details);
        assert_eq!(details.get(key(&a)), None);
    }

    #[test]
    fn a_file_that_couldnt_be_read_is_tried_again_on_coming_back_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| plain(tmp.path(), name));
        std::fs::remove_file(key(&a)).unwrap();
        let mut details = Details::new(&egui::Context::default(), None);
        // As in a folder of two photos, where both are always near.
        let [at_a, at_b] = [[&a, &b], [&b, &a]].map(|near| near.map(|p| (key(p), p)));
        for _ in 0..2 {
            details.want(at_a);
            finish(&mut details);
        }
        plain(tmp.path(), "a");
        for near in [at_a, at_b] {
            details.want(near);
            assert!(details.loading.is_none(), "it was tried again too soon");
        }
        details.want(at_a);
        finish(&mut details);
        assert!(details.get(key(&a)).is_some());
    }
}
