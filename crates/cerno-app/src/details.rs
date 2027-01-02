//! Loads the shot details of the folder's photos, in the background and through the cache (D-55). Those
//! of the current photo and the ones near it go first, so they're there when the photo is stepped to.
//! The rest come in short batches, so the current photo never waits long. The groups under the
//! thumbnails need them all (D-99).

use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::time::{Duration, Instant};

use cerno_core::{Cache, Photo, ShotDetails, linked_drives, raf_refused, shot_details};
use eframe::egui;

use crate::away::Away;
use crate::generations::Generations;
use crate::task::Task;

/// How long a batch of the rest is read for. A photo stepped to meanwhile waits for it to end.
const BATCH: Duration = Duration::from_millis(20);

/// The most photos in a batch, so that few are copied for one that ends before their turn. The cache
/// gives more than this in that time.
const MOST_IN_BATCH: usize = 500;

/// How long the others wait for the details of a photo with a link to another drive.
const LINKED_FOR: Duration = Duration::from_secs(5);

/// The shot details of the photos read since the top folder was opened.
pub struct Details {
    ctx: egui::Context,
    cache: Option<Arc<Cache>>,
    /// By the photo's key. Those from before their photo changed show until the new ones come. A whole
    /// folder is looked up at once, and whole strings hash faster than paths.
    loaded: HashMap<OsString, Loaded>,
    /// The keys of the current photo and those near it, as last asked for.
    near: Vec<PathBuf>,
    /// The other photos, by their keys. Those read since stay in it until they're at its front.
    rest: VecDeque<(PathBuf, Photo)>,
    /// The photos being read. The next ones start once it's done, so the photo that's current by then
    /// comes first.
    loading: Option<Task<Vec<(PathBuf, Loaded)>>>,
    /// The photos whose file may have become readable since that began. One that fails, or is read
    /// without its RAF, is tried again.
    retry: HashSet<PathBuf>,
    /// Leaves out the details asked for before the window started over or their photo changed.
    generations: Generations,
    version: u64,
    /// Reads the photos with links to other drives.
    away: Arc<Mutex<Away>>,
    /// What those reads give, which may be long after they were asked for.
    late: (mpsc::Sender<Read>, mpsc::Receiver<Read>),
    /// Those of them that haven't ended, by key and generation, so none is asked for twice.
    asked: Arc<Mutex<HashSet<(PathBuf, u64)>>>,
    /// How long such a read is waited for, `LINKED_FOR` but in tests.
    patience: Duration,
}

/// A photo's key, and what reading it gave.
type Read = (PathBuf, Loaded);

/// What reading a photo gave.
struct Loaded {
    /// None when its file couldn't be read. It's tried again when the photo becomes the current one or
    /// comes near it, and when its file may be readable (`Details::retry`).
    details: Option<ShotDetails>,
    /// The generation it was asked for in.
    generation: u64,
    /// The photo's RAF couldn't be read for lack of permission, so they may lack its focus point.
    without_raf: bool,
}

impl Details {
    /// Without a cache, the details are read from the file each time a folder is opened.
    pub fn new(ctx: &egui::Context, cache: Option<Arc<Cache>>) -> Details {
        Details {
            ctx: ctx.clone(),
            cache,
            loaded: HashMap::new(),
            near: Vec::new(),
            rest: VecDeque::new(),
            loading: None,
            retry: HashSet::new(),
            generations: Generations::default(),
            version: 0,
            away: Arc::default(),
            late: mpsc::channel(),
            asked: Arc::default(),
            patience: LINKED_FOR,
        }
    }

    /// Has `work` run where the photos are read, for a test of what waits for it.
    #[cfg(test)]
    pub(crate) fn keep_busy(&mut self, work: impl FnOnce() + Send + 'static) {
        self.loading = Some(Task::start(&self.ctx, "shot details", move || {
            work();
            Vec::new()
        }));
    }

    /// Takes in the details read since the last frame. Call it once a frame, before `want`.
    pub fn poll(&mut self) {
        let batch = self.loading.as_mut().and_then(Task::poll);
        let late: Vec<Read> = self.late.1.try_iter().collect();
        if batch.is_none() && late.is_empty() {
            return;
        }
        let retry = match batch {
            Some(_) => {
                self.loading = None;
                std::mem::take(&mut self.retry)
            }
            None => HashSet::new(),
        };
        let batch = batch.and_then(Result::ok).unwrap_or_default();
        for (key, loaded) in batch.into_iter().chain(late) {
            if (loaded.details.is_none() || loaded.without_raf) && retry.contains(&key) {
                continue;
            }
            // A linked read may end before its batch does, which has nothing for it.
            let has = self.loaded.get(key.as_os_str());
            let has = has.is_some_and(|l| l.details.is_some() && l.generation == loaded.generation);
            if loaded.details.is_none() && has {
                continue;
            }
            if loaded.generation == self.generations.of(&key) {
                // A read that failed leaves the cache as it was, maybe with the old ones.
                if loaded.details.is_some() {
                    self.generations.made(&key);
                }
                self.loaded.insert(key.into(), loaded);
            }
        }
        self.version += 1;
    }

    /// Asks for the details of the current photo and the few near it, the one needed soonest first, and
    /// then for the rest. Call it once a frame.
    pub fn want<'a>(&mut self, near: impl IntoIterator<Item = (&'a Path, &'a Photo)>) {
        let near: Vec<_> = near.into_iter().collect();
        for (i, (key, photo)) in near.iter().enumerate() {
            let was = self.near.iter().position(|near| near == key);
            let comes_near = was.is_none() || i == 0 && was != Some(0);
            if comes_near && (self.loaded.get(key.as_os_str())).is_some_and(|l| l.details.is_none())
            {
                self.loaded.remove(key.as_os_str());
                self.version += 1;
                // It may be left again before its turn comes.
                if self.rest.iter().all(|(rest, _)| rest != key) {
                    self.rest.push_back((key.to_path_buf(), (*photo).clone()));
                }
            }
        }
        if !near.iter().map(|(key, _)| *key).eq(&self.near) {
            self.near = near.iter().map(|(key, _)| key.to_path_buf()).collect();
        }
        if self.loading.is_some() {
            return;
        }
        let next = near.into_iter().find(|(key, _)| !self.is_done(key));
        let batch: Vec<_> = match next {
            Some((key, photo)) => vec![(key.to_path_buf(), photo.clone())],
            None => self.next_of_the_rest(),
        };
        if batch.is_empty() {
            return;
        }
        let with_generation = |(key, photo): (PathBuf, Photo)| {
            let generation = self.generations.of(&key);
            let changed = self.generations.is_unmade(&key);
            (key, photo, generation, changed)
        };
        let batch: Vec<_> = batch.into_iter().map(with_generation).collect();
        let cache = self.cache.clone();
        let (away, patience) = (self.away.clone(), self.patience);
        let (late, asked) = (self.late.0.clone(), self.asked.clone());
        let ctx = self.ctx.clone();
        // Closing doesn't wait for it, since a read has nothing to lose and its drive may not answer.
        self.loading = Some(Task::start_detached(&self.ctx, "shot details", move || {
            let start = Instant::now();
            let mut done = Vec::new();
            for (key, photo, generation, changed) in batch {
                let drives = linked_drives(&photo);
                let loaded = if drives.is_empty() {
                    read(cache.as_deref(), &photo, generation, changed)
                } else {
                    let ask = (key.clone(), generation);
                    if lock(&asked).insert(ask.clone()) {
                        let (cache, late) = (cache.clone(), late.clone());
                        let (asked, ctx) = (asked.clone(), ctx.clone());
                        let job = move || {
                            let loaded = read(cache.as_deref(), &photo, generation, changed);
                            lock(&asked).remove(&ask);
                            _ = late.send((ask.0, loaded));
                            ctx.request_repaint();
                        };
                        lock(&away).hand(drives, patience, job);
                    }
                    // It counts as failed until the read ends, so that the rest goes on.
                    Loaded {
                        details: None,
                        generation,
                        without_raf: false,
                    }
                };
                done.push((key, loaded));
                // What there's no time for is still in the rest.
                if start.elapsed() >= BATCH {
                    break;
                }
            }
            done
        }));
    }

    /// Asks for the details of all these photos, once those `want` was given have loaded. The ones asked
    /// for before are left out from now on.
    pub fn want_all<'a>(&mut self, photos: impl IntoIterator<Item = (&'a Path, &'a Photo)>) {
        let photos = photos.into_iter().filter(|(key, _)| !self.is_done(key));
        self.rest = photos
            .map(|(key, photo)| (key.to_path_buf(), photo.clone()))
            .collect();
    }

    fn next_of_the_rest(&mut self) -> Vec<(PathBuf, Photo)> {
        while let Some((key, _)) = self.rest.front()
            && self.is_done(key)
        {
            self.rest.pop_front();
        }
        let left = self.rest.iter().filter(|(key, _)| !self.is_done(key));
        left.take(MOST_IN_BATCH).cloned().collect()
    }

    /// The photo's details, by its key. None until they've loaded, and when its file can't be read.
    pub fn get(&self, key: &Path) -> Option<&ShotDetails> {
        self.loaded.get(key.as_os_str())?.details.as_ref()
    }

    /// Has the details of a photo that changed read again when they're next asked for. Those from
    /// before show until the new ones come.
    pub fn renew(&mut self, key: &Path) {
        self.generations.change(key);
    }

    /// Has the details of a photo that failed, or was read without its RAF, read again when they're
    /// next asked for, since its file may be readable now. Any others stay. Returns whether they're to
    /// be read again. `want_all` then has to ask for them, unless the photo is near the current one.
    pub fn retry(&mut self, key: &Path) -> bool {
        // It may be refused just now.
        if self.loading.is_some() && !self.is_done(key) {
            self.retry.insert(key.to_path_buf());
        }
        // A linked drive may be reading it still, and have been refused already.
        if lock(&self.asked).contains(&(key.to_path_buf(), self.generations.of(key))) {
            self.generations.change_uncached(key);
        }
        let done = self.is_done(key);
        match self.loaded.get(key.as_os_str()) {
            Some(loaded) if loaded.details.is_none() => {
                self.loaded.remove(key.as_os_str());
                self.version += 1;
                true
            }
            // They show until the new ones come.
            Some(loaded) if loaded.without_raf && done => {
                self.generations.change_uncached(key);
                true
            }
            _ => false,
        }
    }

    /// Whether the photo's details, by its key, have loaded since it last changed or can't be read, so
    /// `get` has all there is.
    pub fn is_done(&self, key: &Path) -> bool {
        let loaded = self.loaded.get(key.as_os_str());
        loaded.is_some_and(|loaded| loaded.generation == self.generations.of(key))
    }

    /// A number that goes up when what `get` gives may have changed.
    pub fn version(&self) -> u64 {
        self.version
    }

    /// A loaded photo's details, for a test to change.
    #[cfg(test)]
    pub(crate) fn loaded_mut(&mut self, key: &Path) -> &mut ShotDetails {
        let loaded = self.loaded.get_mut(key.as_os_str());
        loaded
            .and_then(|l| l.details.as_mut())
            .expect("loaded details")
    }

    /// Starts over, for a folder opened again: details are loaded afresh, so those of a file changed
    /// since are as it is now.
    pub fn clear(&mut self) {
        self.loaded.clear();
        self.rest.clear();
        self.generations.start_over();
        self.version += 1;
    }
}

/// Reads one photo's details, from its file again when the photo `changed`. They're None when its file
/// can't be read. A panic fails this photo alone.
fn read(cache: Option<&Cache>, photo: &Photo, generation: u64, changed: bool) -> Loaded {
    let read = || match cache {
        Some(cache) if changed => cache.details_afresh(photo),
        Some(cache) => cache.details(photo),
        None => shot_details(photo),
    };
    // Looked at before and after, in case its permissions change while it's read.
    let refused = raf_refused(photo);
    let details = catch_unwind(AssertUnwindSafe(read))
        .ok()
        .and_then(Result::ok);
    Loaded {
        details,
        generation,
        without_raf: refused || raf_refused(photo),
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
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
        crate::waits::until_true("the details", || {
            if details.loading.is_some() {
                details.poll();
            }
            details.loading.is_none()
        });
    }

    #[test]
    fn a_late_result_that_beats_its_batch_stays() {
        let mut details = Details::new(&egui::Context::default(), None);
        let key = PathBuf::from("/shoot/a.jpg");
        let loaded = |found: Option<ShotDetails>| Loaded {
            details: found,
            generation: 0,
            without_raf: false,
        };
        let (end, ended) = mpsc::channel::<()>();
        let placeholder = (key.clone(), loaded(None));
        details.loading = Some(Task::start(&details.ctx, "shot details", move || {
            _ = ended.recv();
            vec![placeholder]
        }));
        let found = loaded(Some(ShotDetails::default()));
        details.late.0.send((key.clone(), found)).unwrap();
        details.poll();
        assert!(details.get(&key).is_some());
        end.send(()).unwrap();
        crate::waits::until_true("the end of the batch", || {
            details.poll();
            details.loading.is_none()
        });
        assert!(details.get(&key).is_some());
    }

    #[test]
    fn details_from_a_slow_linked_drive_come_in_once_it_answers() {
        let tmp = tempfile::tempdir().unwrap();
        let away = tmp.path().join("away");
        std::fs::create_dir(&away).unwrap();
        let linked = ["first", "second"].map(|name| {
            let photo = plain(tmp.path(), name);
            let link = key(&photo).to_path_buf();
            crate::away::tests::link_away(&link, &away.join(name).with_extension("jpg"));
            cerno_core::pair([link]).remove(0)
        });
        let nas = cerno_core::test_drives::Drive::at(&away);
        nas.stop();
        let mut details = Details::new(&egui::Context::default(), None);
        details.patience = Duration::from_millis(50);
        details.want_all(linked.iter().map(|p| (key(p), p)));
        crate::waits::until_true("the reads that give up", || {
            details.poll();
            details.want([]);
            linked.iter().all(|p| details.is_done(key(p)))
        });
        assert_eq!(details.get(key(&linked[0])), None);
        nas.start();
        crate::waits::until_true("the details from the linked drive", || {
            details.poll();
            details.want([]);
            linked.iter().all(|p| details.get(key(p)).is_some())
        });
    }

    #[test]
    fn a_linked_drive_that_doesnt_answer_holds_up_no_other_details_nor_closing() {
        let tmp = tempfile::tempdir().unwrap();
        let away = tmp.path().join("away");
        std::fs::create_dir(&away).unwrap();
        let linked = plain(tmp.path(), "linked");
        let (link, target) = (key(&linked).to_path_buf(), away.join("linked.jpg"));
        crate::away::tests::link_away(&link, &target);
        let linked = cerno_core::pair([link]).remove(0);
        let local = plain(tmp.path(), "local");
        let nas = cerno_core::test_drives::Drive::at(&away);
        nas.stop();
        let mut details = Details::new(&egui::Context::default(), None);
        details.patience = Duration::from_millis(200);
        let near = [&linked, &local].map(|p| (key(p), p));
        crate::waits::until_true("the details of the local photo", || {
            details.poll();
            details.want(near);
            details.get(key(&local)).is_some()
        });
        assert_eq!(details.get(key(&linked)), None);
        // A read that the drive still keeps is not waited for at all.
        details.patience = Duration::from_secs(3600);
        details.renew(key(&linked));
        details.want(near);
        crate::waits::until_dropped(details, "it waits for the drive");
        nas.start();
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
    fn the_rest_load_after_those_near_and_only_once() {
        let tmp = tempfile::tempdir().unwrap();
        let photos = ["a", "b", "c", "d"].map(|name| plain(tmp.path(), name));
        let [a, _, c, d] = &photos;
        std::fs::remove_file(key(d)).unwrap();
        let mut details = Details::new(&egui::Context::default(), None);
        let near = [(key(c), c)];
        details.want_all(photos.iter().map(|p| (key(p), p)));
        details.want(near);
        finish(&mut details);
        assert!(details.get(key(c)).is_some());
        assert_eq!(details.get(key(a)), None);
        crate::waits::until_true("the rest", || {
            details.want(near);
            finish(&mut details);
            photos.iter().all(|p| details.is_done(key(p)))
        });
        // One that can't be read isn't waited for.
        assert_eq!(details.get(key(d)), None);
        details.want(near);
        assert!(details.loading.is_none(), "a photo was read twice");
        // Another folder's photos take the place of these.
        let other = plain(tmp.path(), "e");
        details.want_all(photos.iter().chain([&other]).map(|p| (key(p), p)));
        assert_eq!(details.rest.len(), 1);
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
    fn only_details_that_failed_are_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        let a = plain(tmp.path(), "a");
        let mut details = Details::new(&egui::Context::default(), None);
        let load = |details: &mut Details| {
            details.want([(key(&a), &a)]);
            let loads = details.loading.is_some();
            finish(details);
            loads
        };
        std::fs::remove_file(key(&a)).unwrap();
        assert!(load(&mut details));
        assert!(!load(&mut details));
        assert!(details.retry(key(&a)));
        // It's refused just before its file is there.
        details.want([(key(&a), &a)]);
        assert!(!details.retry(key(&a)), "nothing is known of it");
        finish(&mut details);
        assert!(!details.is_done(key(&a)));
        plain(tmp.path(), "a");
        assert!(load(&mut details));
        assert!(details.get(key(&a)).is_some());
        assert!(!details.retry(key(&a)));
        assert!(!load(&mut details), "it's read already");
    }

    /// A turned or changed JPEG takes its focus point from the RAF, so one read while the RAF couldn't
    /// be is read again.
    #[cfg(unix)]
    #[test]
    fn details_read_without_their_raf_are_read_again_when_asked_to_retry() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let [jpg, raf] = ["a.jpg", "a.raf"].map(|name| tmp.path().join(name));
        std::fs::write(&jpg, cerno_test_files::camera_jpeg()).unwrap();
        std::fs::write(&raf, cerno_test_files::camera_raf()).unwrap();
        let a = cerno_core::pair([jpg, raf.clone()]).remove(0);
        let allow =
            |mode| std::fs::set_permissions(&raf, std::fs::Permissions::from_mode(mode)).unwrap();
        let mut details = Details::new(&egui::Context::default(), None);
        let load = |details: &mut Details| {
            details.want([(key(&a), &a)]);
            let loads = details.loading.is_some();
            finish(details);
            loads
        };
        allow(0o000);
        assert!(load(&mut details));
        assert!(details.get(key(&a)).is_some());
        assert!(!load(&mut details));
        allow(0o644);
        // Those without it show until the new ones come.
        assert!(details.retry(key(&a)));
        assert!(details.get(key(&a)).is_some());
        assert!(load(&mut details));
        assert!(!details.retry(key(&a)), "the RAF was read");
        // Asked to retry while the RAF is being read without it, which leaves what's read out.
        allow(0o000);
        details.renew(key(&a));
        details.want([(key(&a), &a)]);
        assert!(!details.retry(key(&a)));
        finish(&mut details);
        assert!(!details.is_done(key(&a)));
        allow(0o644);
        assert!(load(&mut details));
    }

    #[test]
    fn a_linked_drives_read_thats_going_on_is_left_out_when_asked_to_retry() {
        let mut details = Details::new(&egui::Context::default(), None);
        let key = PathBuf::from("/shoot/a.jpg");
        lock(&details.asked).insert((key.clone(), 0));
        details.retry(&key);
        // What it gives may be from before the file could be read.
        let loaded = Loaded {
            details: Some(ShotDetails::default()),
            generation: 0,
            without_raf: true,
        };
        details.late.0.send((key.clone(), loaded)).unwrap();
        details.poll();
        assert!(!details.is_done(&key));
    }

    #[test]
    fn a_changed_photo_its_batch_had_no_time_for_still_goes_past_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| plain(tmp.path(), name));
        let mut details = Details::new(&egui::Context::default(), None);
        for photo in [&a, &b] {
            details.renew(key(photo));
        }
        // As when reading a took all the time there was.
        let read = Loaded {
            details: Some(ShotDetails::default()),
            generation: details.generations.of(key(&a)),
            without_raf: false,
        };
        let done = vec![(key(&a).to_path_buf(), read)];
        details.loading = Some(Task::start(&details.ctx, "a batch", move || done));
        finish(&mut details);
        assert!(!details.generations.is_unmade(key(&a)));
        assert!(details.generations.is_unmade(key(&b)));
    }

    #[test]
    fn a_changed_photo_that_failed_once_still_goes_past_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let a = plain(tmp.path(), "a");
        let mut details = Details::new(&egui::Context::default(), None);
        std::fs::remove_file(key(&a)).unwrap();
        details.renew(key(&a));
        for file_is_back in [false, true] {
            if file_is_back {
                plain(tmp.path(), "a");
                details.clear();
            }
            details.want([(key(&a), &a)]);
            finish(&mut details);
            assert_eq!(details.get(key(&a)).is_some(), file_is_back);
            assert_eq!(details.generations.is_unmade(key(&a)), !file_is_back);
        }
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

    #[test]
    fn a_file_thats_tried_again_is_read_once_even_when_its_photo_is_left() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b, c] = ["a", "b", "c"].map(|name| plain(tmp.path(), name));
        std::fs::remove_file(key(&a)).unwrap();
        let mut details = Details::new(&egui::Context::default(), None);
        details.want_all([&b, &a].map(|p| (key(p), p)));
        details.want([(key(&a), &a)]);
        finish(&mut details);
        plain(tmp.path(), "a");
        // It comes near and is left while another photo is read.
        details.want([(key(&b), &b)]);
        details.want([(key(&b), &b), (key(&a), &a)]);
        assert!(!details.is_done(key(&a)));
        assert_eq!(details.rest.len(), 2, "it's among the rest twice");
        details.want([(key(&b), &b)]);
        finish(&mut details);
        details.want([(key(&b), &b)]);
        finish(&mut details);
        assert!(details.get(key(&a)).is_some());

        std::fs::remove_file(key(&c)).unwrap();
        details.want([(key(&c), &c)]);
        finish(&mut details);
        plain(tmp.path(), "c");
        details.want([(key(&b), &b)]);
        details.want([(key(&b), &b), (key(&c), &c)]);
        // It's stepped to while it's read again.
        details.want([(key(&c), &c), (key(&b), &b)]);
        finish(&mut details);
        assert!(details.get(key(&c)).is_some());
    }
}
