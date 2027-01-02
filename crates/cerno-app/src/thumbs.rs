//! Loads thumbnails for the photos on screen, on every core, through the cache (D-33, D-55).
//!
//! Each frame, the list says which photos it shows. Those not loaded yet go in the queue, top row
//! first, and the queue is replaced each time, so a photo scrolled away before its turn is never
//! made. The finished thumbnails become textures. When there are too many, the ones not shown for
//! longest are dropped, except those that were on screen in the last frame.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use cerno_core::{Cache, Photo, Rgb, THUMBNAIL_SIZE, linked_drives, make_thumbnail, raf_refused};
use eframe::egui;

use crate::away::Routes;
use crate::generations::Generations;

/// Set by a test to make the next thumbnail's worker panic, as a damaged file can (D-154).
#[cfg(test)]
pub(crate) static PANIC: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The most thumbnails kept, as textures or as failures, unless more than this are on screen. A
/// thumbnail is shrunk to the size it's drawn at, so 300 of them take a few tens of MB of video
/// memory.
const MOST_SLOTS: usize = 300;

/// The thumbnails for the window, made in the background.
pub struct Thumbs {
    ctx: egui::Context,
    shared: Arc<Shared>,
    /// Lets a test send what a worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    slots: HashMap<PathBuf, Slot>,
    /// The photos being made whose file may have become readable since. One that fails, or is made
    /// without its RAF, is tried again.
    retry: HashSet<PathBuf>,
    /// Counts calls to `poll`, so each slot knows when it was last shown.
    frame: u64,
    /// The list asked for photos since the last `poll`.
    asked: bool,
    /// The thumbnails' long side, in points, and the screen's pixels per point they were made
    /// for.
    long: f32,
    pixels_per_point: f32,
    /// The first workers. Those of linked drives aren't waited for, since a drive may never answer.
    workers: Vec<JoinHandle<()>>,
}

/// What the list shows for a photo's thumbnail.
pub enum Thumb<'a> {
    Loading,
    Ready(&'a egui::TextureHandle),
    /// The photo has no thumbnail Cerno can make.
    Failed,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
}

/// What a worker needs besides the queue. The workers of linked drives get a copy.
#[derive(Clone)]
struct Maker {
    shared: Arc<Shared>,
    cache: Option<Arc<Cache>>,
    send: mpsc::Sender<Done>,
    ctx: egui::Context,
    /// How many workers each set of drives gets.
    workers: usize,
}

#[derive(Default)]
struct Queue {
    /// The photos to make. The next one is last.
    wanted: Vec<Job>,
    /// Which workers make each photo's thumbnail.
    routes: Routes,
    /// The photos being made, and those made and not yet taken in by `poll`, by their keys.
    making: HashMap<PathBuf, Making>,
    /// Leaves out the thumbnails asked for before the window started over or their photo turned
    /// or changed.
    generations: Generations,
    stop: bool,
}

/// The last worker to take a photo.
struct Making {
    /// The generation the photo was asked for in.
    generation: u64,
    /// Whether it's a worker of a linked drive.
    linked: bool,
}

struct Job {
    key: PathBuf,
    photo: Photo,
    generation: u64,
    /// The thumbnail's long side, in pixels.
    long: u32,
}

struct Done {
    key: PathBuf,
    generation: u64,
    image: Option<egui::ColorImage>,
    /// The photo's RAF couldn't be read for lack of permission when it was made.
    without_raf: bool,
}

struct Slot {
    /// None when the thumbnail failed.
    texture: Option<egui::TextureHandle>,
    shown: u64,
    /// The generation it was asked for in. One from before its photo turned or changed shows until the
    /// new one comes.
    generation: u64,
    /// As in `Done`.
    without_raf: bool,
}

impl Thumbs {
    /// Starts a worker on each core. Thumbnails are shrunk to `long` points on the long side,
    /// the size they're drawn at. Without a cache, every thumbnail is made from its file.
    pub fn new(ctx: &egui::Context, cache: Option<Arc<Cache>>, long: f32) -> Thumbs {
        let workers = thread::available_parallelism().map_or(4, |n| n.get());
        Thumbs::with_workers(ctx, cache, long, workers)
    }

    fn with_workers(
        ctx: &egui::Context,
        cache: Option<Arc<Cache>>,
        long: f32,
        workers: usize,
    ) -> Thumbs {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
        });
        let (send, done) = mpsc::channel();
        let maker = Maker {
            shared: shared.clone(),
            cache,
            send: send.clone(),
            ctx: ctx.clone(),
            workers,
        };
        let workers = maker.start(&[]);
        Thumbs {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            slots: HashMap::new(),
            retry: HashSet::new(),
            frame: 0,
            asked: false,
            long,
            pixels_per_point: ctx.pixels_per_point(),
            workers,
        }
    }

    /// Takes in the thumbnails made since the last frame, and drops the ones not shown for
    /// longest when there are too many. Call it once a frame, before the list asks for any.
    pub fn poll(&mut self) {
        self.frame += 1;
        // Moved to a screen of another density: the thumbnails are made again for it, so they
        // are sharp there and not bigger than they need be.
        let pixels_per_point = self.ctx.pixels_per_point();
        if pixels_per_point != self.pixels_per_point {
            self.pixels_per_point = pixels_per_point;
            self.clear();
        }
        let done: Vec<Done> = self.done.try_iter().collect();
        let mut queue = lock(&self.shared);
        // The list didn't ask last frame, so it shows no photos: an empty folder, an error, or a
        // scan still listing.
        if !self.asked {
            queue.wanted.clear();
        }
        self.asked = false;
        for Done {
            key,
            generation,
            image,
            without_raf,
        } in done
        {
            // One left behind on a linked drive says nothing about the worker that came after it.
            let making = queue.making.get(&key);
            if making.is_some_and(|making| making.generation != generation) {
                continue;
            }
            // Taken out of `making` as its slot goes in, so `want` always sees one or the other.
            queue.making.remove(&key);
            let retry = self.retry.remove(&key) && (image.is_none() || without_raf);
            if retry || generation != queue.generations.of(&key) {
                continue;
            }
            // One that failed leaves the cache as it was, maybe with the old one.
            if image.is_some() {
                queue.generations.made(&key);
            }
            let texture = image.map(|image| {
                self.ctx.load_texture(
                    format!("thumbnail {}", key.display()),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            let slot = Slot {
                texture,
                shown: self.frame,
                generation,
                without_raf,
            };
            self.slots.insert(key, slot);
        }
        drop(queue);
        if self.slots.len() > MOST_SLOTS {
            // One shown in the last frame is on screen. Dropped, it would be made again at once.
            let last = self.frame - 1;
            let mut off: Vec<(u64, &PathBuf)> = self
                .slots
                .iter()
                .filter(|(_, slot)| slot.shown < last)
                .map(|(key, slot)| (slot.shown, key))
                .collect();
            off.sort_unstable();
            off.truncate(self.slots.len() - MOST_SLOTS);
            let old: Vec<PathBuf> = off.iter().map(|(_, key)| (*key).clone()).collect();
            for key in old {
                self.slots.remove(&key);
            }
        }
    }

    /// Asks for the thumbnails of the photos on screen, top first. Photos asked for before and
    /// not now are dropped from the queue.
    pub fn want<'a>(&mut self, photos: impl Iterator<Item = (&'a Path, &'a Photo)>) {
        self.asked = true;
        let mut queue = lock(&self.shared);
        // Pixels, not points, so a thumbnail is sharp on a high-density screen.
        let long = (self.long * self.pixels_per_point)
            .ceil()
            .clamp(1.0, THUMBNAIL_SIZE as f32) as u32;
        let wanted: Vec<Job> = photos
            .filter(|(key, _)| {
                let slot = self.slots.get(*key);
                slot.is_none_or(|slot| slot.generation != queue.generations.of(key))
            })
            // A photo is made once at a time. A linked drive may never answer, though, so its
            // worker doesn't hold up a photo that has changed since.
            .filter(|(key, _)| {
                queue.making.get(*key).is_none_or(|making| {
                    making.linked && making.generation != queue.generations.of(key)
                })
            })
            .map(|(key, photo)| Job {
                key: key.to_path_buf(),
                photo: photo.clone(),
                generation: queue.generations.of(key),
                long,
            })
            .collect();
        queue.wanted = wanted.into_iter().rev().collect();
        if !queue.wanted.is_empty() {
            self.shared.wake.notify_all();
        }
    }

    /// The photo's thumbnail, by its key. Counts as shown in this frame. One that failed before the
    /// photo changed is tried again.
    pub fn get(&mut self, key: &Path) -> Thumb<'_> {
        let Some(slot) = self.slots.get_mut(key) else {
            return Thumb::Loading;
        };
        slot.shown = self.frame;
        match &slot.texture {
            Some(texture) => Thumb::Ready(texture),
            None if slot.generation == lock(&self.shared).generations.of(key) => Thumb::Failed,
            None => Thumb::Loading,
        }
    }

    /// Starts over, for a folder opened again: every thumbnail is loaded afresh, through the
    /// cache, so a photo changed since shows as it is now, and one that failed is tried again.
    /// Thumbnails asked for before are left out when they come.
    pub fn clear(&mut self) {
        self.slots.clear();
        let mut queue = lock(&self.shared);
        queue.wanted.clear();
        queue.routes.clear();
        queue.generations.start_over();
    }

    /// Has the thumbnail of a photo that turned or changed made again when it's next asked for. The
    /// one from before shows until the new one comes.
    pub fn renew(&mut self, key: &Path) {
        let mut queue = lock(&self.shared);
        // One that waits is of the photo as it was. The list asks again next.
        queue.wanted.retain(|job| job.key != key);
        queue.routes.forget(key);
        queue.generations.change(key);
    }

    /// Where the photos' links lead, for a test.
    #[cfg(test)]
    pub(crate) fn with_routes<T>(&self, see: impl FnOnce(&mut Routes) -> T) -> T {
        see(&mut lock(&self.shared).routes)
    }

    /// Has a worker look again where the photo's links lead, since its sidecar may be another now.
    pub fn reroute(&mut self, key: &Path) {
        lock(&self.shared).routes.forget(key);
    }

    /// Has a thumbnail that failed, or was made without its RAF, made again when it's next asked
    /// for, since the photo's file may be readable now. Any other that shows stays.
    pub fn retry(&mut self, key: &Path) {
        let mut queue = lock(&self.shared);
        match self.slots.get(key) {
            Some(slot) if slot.texture.is_none() => {
                self.slots.remove(key);
            }
            // It shows until the new one comes. One from an older generation is made again anyway.
            Some(slot) if slot.without_raf && slot.generation == queue.generations.of(key) => {
                queue.generations.change_uncached(key);
            }
            _ => {}
        }
        // It may have been refused just before.
        if queue.making.contains_key(key) {
            self.retry.insert(key.to_path_buf());
        }
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        {
            let mut queue = lock(&self.shared);
            queue.stop = true;
            queue.wanted.clear();
        }
        self.shared.wake.notify_all();
        // A worker making a thumbnail finishes it first, so the cache is left whole.
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Maker {
    /// Starts workers for the photos with links to `drives`, or for the others when there are none.
    fn start(&self, drives: &[PathBuf]) -> Vec<JoinHandle<()>> {
        let start = |i| {
            let (maker, drives) = (self.clone(), drives.to_vec());
            thread::Builder::new()
                .name(format!("thumbnails {i}"))
                .spawn(move || maker.work(&drives))
        };
        let spawned = (0..self.workers).map(start);
        spawned
            .filter_map(|worker| {
                worker
                    .inspect_err(|error| log::warn!("No thread for thumbnails: {error}"))
                    .ok()
            })
            .collect()
    }

    /// A worker: makes the next wanted thumbnail of the photos of `drives` until the window stops.
    fn work(&self, drives: &[PathBuf]) {
        let shared = &self.shared;
        loop {
            let (job, changed) = {
                let mut queue = lock(shared);
                loop {
                    if queue.stop {
                        return;
                    }
                    // The next one is last.
                    let mine = |job: &Job| queue.routes.takes(drives, &job.key);
                    let Some(next) = queue.wanted.iter().rposition(mine) else {
                        queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
                        continue;
                    };
                    let job = &queue.wanted[next];
                    if drives.is_empty() && !queue.routes.knows(&job.key) {
                        let (key, photo) = (job.key.clone(), job.photo.clone());
                        let claim = queue.routes.claim(key.clone());
                        // Off the lock, since the photo's own folder may be slow.
                        drop(queue);
                        let linked = linked_drives(&photo);
                        queue = lock(shared);
                        if queue.routes.learn(&key, claim, &linked) {
                            self.start(&linked);
                        }
                        if !linked.is_empty() {
                            shared.wake.notify_all();
                        }
                        continue;
                    }
                    let job = queue.wanted.remove(next);
                    let making = Making {
                        generation: job.generation,
                        linked: !drives.is_empty(),
                    };
                    queue.making.insert(job.key.clone(), making);
                    let changed = queue.generations.is_unmade(&job.key);
                    break (job, changed);
                }
            };
            // A panic fails this photo, and the worker goes on to the next.
            let make = || {
                #[cfg(test)]
                if PANIC.swap(false, std::sync::atomic::Ordering::Relaxed) {
                    panic!("set off on purpose in a thumbnail by a test");
                }
                // Looked at before and after, in case its permissions change while it's made.
                let refused = raf_refused(&job.photo);
                let image = image(self.cache.as_deref(), &job.photo, job.long, changed);
                (image, refused || raf_refused(&job.photo))
            };
            let (image, without_raf) =
                catch_unwind(AssertUnwindSafe(make)).unwrap_or((None, false));
            // A worker of a linked drive can end after the one that came after it. What it has
            // just kept in the cache may be the photo as it was, so that goes.
            let outdated =
                !drives.is_empty() && lock(shared).generations.of(&job.key) != job.generation;
            if outdated && let Some(cache) = &self.cache {
                let _ = cache.forget(&job.photo);
            }
            let done = Done {
                key: job.key,
                generation: job.generation,
                image,
                without_raf,
            };
            if self.send.send(done).is_err() {
                return;
            }
            self.ctx.request_repaint();
        }
    }
}

/// The photo's thumbnail. It's made from its file again when the photo `changed`.
fn image(
    cache: Option<&Cache>,
    photo: &Photo,
    long: u32,
    changed: bool,
) -> Option<egui::ColorImage> {
    let Rgb {
        width,
        height,
        pixels,
    } = match cache {
        Some(cache) if changed => cache.rgb_afresh(photo, long),
        Some(cache) => cache.rgb(photo, long),
        None => make_thumbnail(photo).and_then(|t| t.rgb(long)),
    }
    .ok()?;
    Some(egui::ColorImage::from_rgb(
        [width as usize, height as usize],
        &pixels,
    ))
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    // The queue is whole between any two lines that change it, so a panic leaves it usable.
    shared.queue.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {

    use super::*;
    use cerno_core::test_drives::Drive;

    /// A photo whose JPEG is `jpeg`, alone in its own folder under `root`.
    pub(crate) fn photo(root: &Path, name: &str, jpeg: &[u8]) -> Photo {
        let dir = root.join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a.jpg");
        std::fs::write(&path, jpeg).unwrap();
        cerno_core::pair([path]).remove(0)
    }

    /// A red JPEG.
    pub(crate) fn jpeg(width: usize, height: usize) -> Vec<u8> {
        let rgb: Vec<u8> = [200, 0, 0].repeat(width * height);
        turbojpeg::compress(
            turbojpeg::Image {
                pixels: rgb.as_slice(),
                width,
                pitch: width * 3,
                height,
                format: turbojpeg::PixelFormat::RGB,
            },
            90,
            turbojpeg::Subsamp::Sub2x2,
        )
        .unwrap()
        .to_vec()
    }

    fn key(photo: &Photo) -> &Path {
        photo.jpg().unwrap()
    }

    fn thumbs(workers: usize) -> Thumbs {
        Thumbs::with_workers(&egui::Context::default(), None, 72.0, workers)
    }

    /// The keys in the queue, next first.
    fn queued(thumbs: &Thumbs) -> Vec<PathBuf> {
        let queue = lock(&thumbs.shared);
        queue.wanted.iter().rev().map(|j| j.key.clone()).collect()
    }

    /// A thumbnail made for `key`, as a worker sends it.
    fn done(thumbs: &Thumbs, key: &Path, generation: u64) {
        made(thumbs, key, generation, false);
    }

    /// As `done`, and says whether the photo's RAF couldn't be read while it was made.
    fn made(thumbs: &Thumbs, key: &Path, generation: u64, without_raf: bool) {
        let image = egui::ColorImage::filled([2, 2], egui::Color32::RED);
        thumbs
            .send
            .send(Done {
                key: key.to_path_buf(),
                generation,
                image: Some(image),
                without_raf,
            })
            .unwrap();
    }

    /// Notes that a worker has taken the photo, as one does. Says the generation it was taken in.
    fn taken(thumbs: &Thumbs, key: &Path) -> u64 {
        let mut queue = lock(&thumbs.shared);
        let generation = queue.generations.of(key);
        let making = Making {
            generation,
            linked: false,
        };
        queue.making.insert(key.to_path_buf(), making);
        generation
    }

    /// Says that no thumbnail could be made for `key`, as a worker does.
    fn failed(thumbs: &Thumbs, key: &Path) {
        let done = Done {
            key: key.to_path_buf(),
            generation: 0,
            image: None,
            without_raf: false,
        };
        thumbs.send.send(done).unwrap();
    }

    /// Asks for `photos` and polls until none is loading.
    fn load(thumbs: &mut Thumbs, photos: &[&Photo]) {
        crate::waits::until_true("the thumbnails", || {
            thumbs.poll();
            thumbs.want(photos.iter().map(|p| (key(p), *p)));
            photos
                .iter()
                .all(|p| !matches!(thumbs.get(key(p)), Thumb::Loading))
        });
    }

    #[test]
    fn the_photos_asked_for_get_their_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let good = photo(tmp.path(), "good", &jpeg(30, 20));
        let big = photo(tmp.path(), "big", &jpeg(300, 200));
        let bad = photo(tmp.path(), "bad", b"not a jpeg");
        let mut thumbs = thumbs(2);
        load(&mut thumbs, &[&good, &big, &bad]);
        // Shrunk to the 72 points it's drawn at, or left at its own size when smaller.
        match thumbs.get(key(&good)) {
            Thumb::Ready(texture) => assert_eq!(texture.resolution(), [30, 20]),
            _ => panic!("no thumbnail"),
        }
        match thumbs.get(key(&big)) {
            Thumb::Ready(texture) => assert_eq!(texture.resolution(), [72, 48]),
            _ => panic!("no thumbnail"),
        }
        assert!(matches!(thumbs.get(key(&bad)), Thumb::Failed));

        // Starting over loads them all again, and tries the failed one again.
        thumbs.clear();
        assert!(matches!(thumbs.get(key(&good)), Thumb::Loading));
        assert!(matches!(thumbs.get(key(&bad)), Thumb::Loading));
        load(&mut thumbs, &[&good, &bad]);
        assert!(matches!(thumbs.get(key(&good)), Thumb::Ready(_)));
    }

    #[test]
    fn a_screen_of_another_density_gets_its_own_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let big = photo(tmp.path(), "big", &jpeg(300, 200));
        let ctx = egui::Context::default();
        let mut thumbs = Thumbs::with_workers(&ctx, None, 72.0, 1);
        load(&mut thumbs, &[&big]);
        let size = |thumbs: &mut Thumbs| match thumbs.get(key(&big)) {
            Thumb::Ready(texture) => texture.resolution(),
            _ => panic!("no thumbnail"),
        };
        assert_eq!(size(&mut thumbs), [72, 48]);
        // The window moves to a screen with two pixels a point.
        ctx.set_pixels_per_point(2.0);
        // A frame, so the new density takes effect. Its textures go nowhere.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        load(&mut thumbs, &[&big]);
        assert_eq!(size(&mut thumbs), [144, 96]);
    }

    #[test]
    fn photos_scrolled_away_leave_the_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let photos: Vec<Photo> = (0..4)
            .map(|i| photo(tmp.path(), &i.to_string(), &jpeg(30, 20)))
            .collect();
        // No workers, so the queue stays as `want` left it.
        let mut thumbs = thumbs(0);
        thumbs.want(photos.iter().map(|p| (key(p), p)));
        thumbs.want(photos[2..].iter().map(|p| (key(p), p)));
        assert_eq!(queued(&thumbs), [key(&photos[2]), key(&photos[3])]);
    }

    #[test]
    fn the_queue_empties_when_the_list_stops_asking() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        thumbs.poll();
        thumbs.want([(key(&p), &p)].into_iter());
        thumbs.poll();
        assert_eq!(queued(&thumbs).len(), 1);
        // A frame with no list, as for an empty folder.
        thumbs.poll();
        assert!(queued(&thumbs).is_empty());
    }

    #[test]
    fn a_thumbnail_made_but_not_taken_in_is_not_asked_for_again() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        // A worker has made it and sent it, and the frame's poll has already run.
        taken(&thumbs, key(&p));
        done(&thumbs, key(&p), 0);
        thumbs.want([(key(&p), &p)].into_iter());
        assert!(queued(&thumbs).is_empty());
        thumbs.poll();
        assert!(matches!(thumbs.get(key(&p)), Thumb::Ready(_)));
        assert!(lock(&thumbs.shared).making.is_empty());
    }

    #[test]
    fn only_a_thumbnail_that_failed_is_tried_again() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let ask = |thumbs: &mut Thumbs| {
            thumbs.want([(key(&p), &p)].into_iter());
            queued(thumbs).len()
        };
        let mut thumbs = thumbs(0);
        failed(&thumbs, key(&p));
        thumbs.poll();
        assert_eq!(ask(&mut thumbs), 0);
        thumbs.retry(key(&p));
        assert_eq!(ask(&mut thumbs), 1);
        // One refused just before the file could be read. The next one that fails counts.
        taken(&thumbs, key(&p));
        thumbs.retry(key(&p));
        failed(&thumbs, key(&p));
        thumbs.poll();
        assert_eq!(ask(&mut thumbs), 1);
        taken(&thumbs, key(&p));
        failed(&thumbs, key(&p));
        thumbs.poll();
        assert_eq!(ask(&mut thumbs), 0);
        // One that comes after all stays.
        taken(&thumbs, key(&p));
        thumbs.retry(key(&p));
        done(&thumbs, key(&p), 0);
        thumbs.poll();
        thumbs.retry(key(&p));
        assert_eq!(ask(&mut thumbs), 0);
        assert!(matches!(thumbs.get(key(&p)), Thumb::Ready(_)));
    }

    #[test]
    fn a_worker_left_behind_takes_no_retry_from_the_one_after_it() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        let before = taken(&thumbs, key(&p));
        thumbs.renew(key(&p));
        let after = taken(&thumbs, key(&p));
        thumbs.retry(key(&p));
        done(&thumbs, key(&p), before);
        // Made just before the RAF could be read, so it's made again.
        made(&thumbs, key(&p), after, true);
        thumbs.poll();
        thumbs.want([(key(&p), &p)].into_iter());
        assert_eq!(queued(&thumbs), [key(&p)]);
    }

    #[test]
    fn a_thumbnail_made_without_its_raf_is_made_again_when_its_asked_to_retry() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let ask = |thumbs: &mut Thumbs| {
            thumbs.want([(key(&p), &p)].into_iter());
            queued(thumbs).len()
        };
        let without_raf = |thumbs: &Thumbs| {
            let generation = lock(&thumbs.shared).generations.of(key(&p));
            made(thumbs, key(&p), generation, true);
        };
        let mut thumbs = thumbs(0);
        without_raf(&thumbs);
        thumbs.poll();
        assert_eq!(ask(&mut thumbs), 0);
        // It shows until the new one comes.
        thumbs.retry(key(&p));
        assert_eq!(ask(&mut thumbs), 1);
        assert!(matches!(thumbs.get(key(&p)), Thumb::Ready(_)));
        // One made just before the RAF could be read is left out.
        taken(&thumbs, key(&p));
        thumbs.retry(key(&p));
        without_raf(&thumbs);
        thumbs.poll();
        assert_eq!(ask(&mut thumbs), 1);
        // A changed photo's old one leaves the cache distrusted until the new one is made.
        thumbs.renew(key(&p));
        thumbs.retry(key(&p));
        assert!(lock(&thumbs.shared).generations.is_unmade(key(&p)));
    }

    #[test]
    fn a_thumbnail_from_before_starting_over_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        taken(&thumbs, key(&p));
        done(&thumbs, key(&p), 0);
        thumbs.clear();
        thumbs.poll();
        assert!(matches!(thumbs.get(key(&p)), Thumb::Loading));
        // It's asked for again, for the new start.
        thumbs.want([(key(&p), &p)].into_iter());
        assert_eq!(queued(&thumbs), [key(&p)]);
    }

    #[test]
    fn a_turned_photo_keeps_its_thumbnail_until_the_new_one_comes() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        done(&thumbs, key(&p), 0);
        thumbs.poll();
        // One from before the turn is on its way.
        taken(&thumbs, key(&p));
        thumbs.renew(key(&p));
        thumbs.want([(key(&p), &p)].into_iter());
        assert!(queued(&thumbs).is_empty());
        done(&thumbs, key(&p), 0);
        thumbs.poll();
        thumbs.want([(key(&p), &p)].into_iter());
        assert_eq!(queued(&thumbs), [key(&p)], "that one is left out");
        assert!(matches!(thumbs.get(key(&p)), Thumb::Ready(_)));
        let turned = lock(&thumbs.shared).generations.of(key(&p));
        done(&thumbs, key(&p), turned);
        thumbs.poll();
        thumbs.want([(key(&p), &p)].into_iter());
        assert!(queued(&thumbs).is_empty());
    }

    #[test]
    fn the_thumbnails_not_shown_for_longest_are_dropped() {
        let mut thumbs = thumbs(0);
        for i in 0..MOST_SLOTS + 2 {
            thumbs.poll();
            done(&thumbs, Path::new(&i.to_string()), 0);
            // Taken in with no others, so nothing is dropped yet.
            if i < MOST_SLOTS + 1 {
                thumbs.poll();
            }
            // Showing the first again keeps it.
            let _ = thumbs.get(Path::new("0"));
        }
        thumbs.poll();
        assert_eq!(thumbs.slots.len(), MOST_SLOTS);
        assert!(matches!(thumbs.get(Path::new("0")), Thumb::Ready(_)));
        assert!(matches!(thumbs.get(Path::new("1")), Thumb::Loading));
        assert!(matches!(thumbs.get(Path::new("2")), Thumb::Loading));
        assert!(matches!(thumbs.get(Path::new("3")), Thumb::Ready(_)));
    }

    #[test]
    fn more_thumbnails_on_screen_than_are_kept_load_once_and_stay() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let keys: Vec<PathBuf> = (0..350).map(|i| PathBuf::from(i.to_string())).collect();
        let mut thumbs = thumbs(0);
        let mut made = 0;
        // A grid with all of them on screen, whose thumbnails come a hundred a frame.
        for _ in 0..8 {
            thumbs.poll();
            thumbs.want(keys.iter().map(|key| (key.as_path(), &p)));
            for key in &keys {
                let _ = thumbs.get(key);
            }
            for key in queued(&thumbs).iter().take(100) {
                done(&thumbs, key, 0);
                made += 1;
            }
        }
        assert_eq!(made, keys.len(), "each was made once");
        let ready = |key| matches!(thumbs.get(key), Thumb::Ready(_));
        assert!(keys.iter().map(PathBuf::as_path).all(ready));
        // Once they're off screen, the count comes back down, with no other thumbnail to come.
        thumbs.poll();
        thumbs.poll();
        assert_eq!(thumbs.slots.len(), MOST_SLOTS);
    }

    #[test]
    fn the_cache_keeps_what_the_workers_make() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let cache = Cache::new(tmp.path(), cerno_core::DEFAULT_LIMIT);
        let mut thumbs =
            Thumbs::with_workers(&egui::Context::default(), Some(Arc::new(cache)), 72.0, 1);
        load(&mut thumbs, &[&p]);
        drop(thumbs);
        let cache = Cache::new(tmp.path(), cerno_core::DEFAULT_LIMIT);
        assert!(cache.get(&p).unwrap().is_some());
    }

    #[test]
    fn a_changed_photo_is_made_again_though_the_cache_cant_tell() {
        let tmp = tempfile::tempdir().unwrap();
        let [mut wide, mut tall] = [jpeg(30, 20), jpeg(20, 30)];
        let len = wide.len().max(tall.len());
        wide.resize(len, 0);
        tall.resize(len, 0);
        let p = photo(tmp.path(), "a", &wide);
        let cache = Arc::new(Cache::new(tmp.path(), cerno_core::DEFAULT_LIMIT));
        let ctx = egui::Context::default();
        let mut thumbs = Thumbs::with_workers(&ctx, Some(cache), 72.0, 1);
        load(&mut thumbs, &[&p]);
        let saved = std::fs::metadata(key(&p)).unwrap().modified().unwrap();
        std::fs::write(key(&p), tall).unwrap();
        let file = std::fs::File::options().write(true).open(key(&p)).unwrap();
        file.set_modified(saved).unwrap();
        thumbs.renew(key(&p));
        // It's asked for until the new one has come. After that, it comes from the cache.
        for _ in 0..2 {
            crate::waits::until_true("the new thumbnail", || {
                load(&mut thumbs, &[&p]);
                matches!(thumbs.get(key(&p)), Thumb::Ready(t) if t.resolution() == [20, 30])
            });
            thumbs.clear();
        }
    }

    #[test]
    fn a_changed_photo_that_failed_once_still_goes_past_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let [mut wide, mut tall] = [jpeg(30, 20), jpeg(20, 30)];
        let len = wide.len().max(tall.len());
        wide.resize(len, 0);
        tall.resize(len, 0);
        let p = photo(tmp.path(), "a", &wide);
        let cache = Arc::new(Cache::new(tmp.path(), cerno_core::DEFAULT_LIMIT));
        let mut thumbs = Thumbs::with_workers(&egui::Context::default(), Some(cache), 72.0, 1);
        load(&mut thumbs, &[&p]);
        let saved = std::fs::metadata(key(&p)).unwrap().modified().unwrap();
        // Another app replaces the file, which is gone for a moment.
        std::fs::remove_file(key(&p)).unwrap();
        thumbs.renew(key(&p));
        crate::waits::until_true("the failed thumbnail", || {
            if matches!(thumbs.get(key(&p)), Thumb::Failed) {
                return true;
            }
            load(&mut thumbs, &[&p]);
            false
        });
        let unmade = lock(&thumbs.shared).generations.is_unmade(key(&p));
        assert!(unmade, "nothing was made from the new file");
        std::fs::write(key(&p), tall).unwrap();
        let file = std::fs::File::options().write(true).open(key(&p)).unwrap();
        file.set_modified(saved).unwrap();
        thumbs.clear();
        load(&mut thumbs, &[&p]);
        let Thumb::Ready(texture) = thumbs.get(key(&p)) else {
            panic!("it has no thumbnail");
        };
        assert_eq!(
            texture.resolution(),
            [20, 30],
            "the old one came from the cache"
        );
    }

    #[test]
    fn a_thumbnail_asked_for_before_its_photo_changed_isnt_made() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| photo(tmp.path(), name, &jpeg(30, 20)));
        let mut thumbs = thumbs(0);
        thumbs.want([(key(&a), &a), (key(&b), &b)].into_iter());
        thumbs.renew(key(&a));
        let (send, done) = mpsc::channel();
        let (shared, ctx) = (thumbs.shared.clone(), thumbs.ctx.clone());
        let maker = Maker {
            shared,
            cache: None,
            send,
            ctx,
            workers: 1,
        };
        let worker = thread::spawn(move || maker.work(&[]));
        let made = done.recv_timeout(crate::waits::PATIENCE).unwrap();
        assert_eq!(made.key, key(&b));
        let mut queue = lock(&thumbs.shared);
        assert!(
            queue.generations.is_unmade(key(&a)),
            "the cache still has the old one"
        );
        queue.stop = true;
        drop(queue);
        thumbs.shared.wake.notify_all();
        worker.join().unwrap();
    }

    /// Photos whose JPEGs are links into a drive of their own, and one with its JPEG in its folder.
    fn linked() -> (Drive, tempfile::TempDir, Vec<Photo>, Photo) {
        let tmp = tempfile::tempdir().unwrap();
        let away = tmp.path().join("away");
        std::fs::create_dir(&away).unwrap();
        let linked = ["first", "second"].map(|name| {
            let photo = photo(tmp.path(), name, &jpeg(30, 20));
            let (link, target) = (key(&photo), away.join(name).with_extension("jpg"));
            crate::away::tests::link_away(link, &target);
            cerno_core::pair([link.to_path_buf()]).remove(0)
        });
        let local = photo(tmp.path(), "local", &jpeg(30, 20));
        (Drive::at(&away), tmp, linked.into(), local)
    }

    #[test]
    fn a_linked_drive_that_doesnt_answer_holds_up_no_other_thumbnail() {
        let mut thumbs = thumbs(1);
        let (nas, _tmp, linked, local) = linked();
        nas.stop();
        let all: Vec<&Photo> = linked.iter().chain([&local]).collect();
        crate::waits::until_true("the thumbnail of the local photo", || {
            thumbs.poll();
            thumbs.want(all.iter().map(|p| (key(p), *p)));
            matches!(thumbs.get(key(&local)), Thumb::Ready(_))
        });
        assert!(matches!(thumbs.get(key(&linked[0])), Thumb::Loading));
        nas.start();
        load(&mut thumbs, &all);
        assert!(matches!(thumbs.get(key(&linked[0])), Thumb::Ready(_)));
    }

    #[test]
    fn dropping_waits_for_no_worker_of_a_linked_drive_that_doesnt_answer() {
        let mut thumbs = thumbs(1);
        let (nas, _tmp, linked, _) = linked();
        nas.stop();
        crate::waits::until_true("the thumbnail of a linked photo", || {
            thumbs.poll();
            thumbs.want(linked.iter().map(|p| (key(p), p)));
            nas.waiting() > 0
        });
        crate::waits::until_dropped(thumbs, "it waits for the drive");
    }

    #[test]
    fn a_file_that_replaces_a_link_to_a_drive_that_stopped_gets_its_thumbnail() {
        let mut thumbs = thumbs(1);
        let (nas, _tmp, linked, _) = linked();
        let p = &linked[0];
        nas.stop();
        crate::waits::until_true("the read of the linked photo", || {
            thumbs.poll();
            thumbs.want([(key(p), p)].into_iter());
            nas.waiting() > 0 && lock(&thumbs.shared).making.contains_key(key(p))
        });
        thumbs.want([(key(p), p)].into_iter());
        assert!(queued(&thumbs).is_empty(), "asked for twice");
        std::fs::remove_file(key(p)).unwrap();
        std::fs::write(key(p), jpeg(30, 20)).unwrap();
        thumbs.renew(key(p));
        load(&mut thumbs, &[p]);
        assert!(matches!(thumbs.get(key(p)), Thumb::Ready(_)));
    }

    #[test]
    fn a_worker_left_behind_keeps_nothing_in_the_cache() {
        let (nas, tmp, linked, _) = linked();
        let p = &linked[0];
        let cache = Arc::new(Cache::new(tmp.path(), cerno_core::DEFAULT_LIMIT));
        let ctx = egui::Context::default();
        let mut thumbs = Thumbs::with_workers(&ctx, Some(cache.clone()), 72.0, 1);
        nas.stop();
        crate::waits::until_true("the read of the linked photo", || {
            thumbs.poll();
            thumbs.want([(key(p), p)].into_iter());
            nas.waiting() > 0 && lock(&thumbs.shared).making.contains_key(key(p))
        });
        thumbs.renew(key(p));
        nas.start();
        crate::waits::until_true("the late thumbnail", || {
            thumbs.poll();
            lock(&thumbs.shared).making.is_empty()
        });
        assert!(cache.get(p).unwrap().is_none());
    }

    #[test]
    fn a_photo_in_its_own_folder_is_made_once_at_a_time_though_it_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(1);
        let nas = Drive::at(&tmp.path().join("a"));
        nas.stop();
        crate::waits::until_true("the read of the photo", || {
            thumbs.poll();
            thumbs.want([(key(&p), &p)].into_iter());
            nas.waiting() > 0 && lock(&thumbs.shared).making.contains_key(key(&p))
        });
        thumbs.renew(key(&p));
        thumbs.want([(key(&p), &p)].into_iter());
        assert!(queued(&thumbs).is_empty());
    }

    #[test]
    fn a_changed_photo_has_its_links_looked_at_again() {
        let mut thumbs = thumbs(1);
        let (_nas, _tmp, linked, _) = linked();
        load(&mut thumbs, &[&linked[0], &linked[1]]);
        let known = |thumbs: &Thumbs| {
            let queue = lock(&thumbs.shared);
            [0, 1].map(|i| queue.routes.knows(key(&linked[i])))
        };
        assert_eq!(known(&thumbs), [true, true]);
        thumbs.renew(key(&linked[0]));
        assert_eq!(known(&thumbs), [false, true]);
        thumbs.clear();
        assert_eq!(known(&thumbs), [false, false]);
    }

    #[test]
    fn dropping_waits_for_the_workers() {
        let tmp = tempfile::tempdir().unwrap();
        let photos: Vec<Photo> = (0..32)
            .map(|i| photo(tmp.path(), &i.to_string(), &jpeg(300, 200)))
            .collect();
        let mut thumbs = thumbs(4);
        thumbs.want(photos.iter().map(|p| (key(p), p)));
        let shared = Arc::downgrade(&thumbs.shared);
        drop(thumbs);
        // Each worker held the queue until it stopped.
        assert!(shared.upgrade().is_none());
    }
}
