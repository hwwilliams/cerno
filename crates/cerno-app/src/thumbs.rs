//! Loads thumbnails for the photos on screen, on every core, through the cache (D-33, D-55).
//!
//! Each frame, the list says which photos it shows. Those not loaded yet go in the queue, top row
//! first, and the queue is replaced each time, so a photo scrolled away before its turn is never
//! made. The finished thumbnails become textures, and the ones not shown for longest are dropped
//! when there are too many.

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use cerno_core::{Cache, Photo, Rgb, THUMBNAIL_SIZE, make_thumbnail};
use eframe::egui;

/// The most thumbnails kept, as textures or as failures. A thumbnail is shrunk to the size it's
/// drawn at, so 300 of them take a few tens of MB of video memory.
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
    /// Counts calls to `poll`, so each slot knows when it was last shown.
    frame: u64,
    /// The list asked for photos since the last `poll`.
    asked: bool,
    /// The thumbnails' long side, in points, and the screen's pixels per point they were made
    /// for.
    long: f32,
    pixels_per_point: f32,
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

#[derive(Default)]
struct Queue {
    /// The photos to make. The next one is last.
    wanted: Vec<Job>,
    /// The keys of the photos being made, and of those made and not yet taken in by `poll`.
    making: HashSet<PathBuf>,
    /// Goes up each time the window starts over or a photo changes, so thumbnails asked for before
    /// are left out.
    generation: u64,
    /// The generation each photo that changed since the window started over is in.
    changed: HashMap<PathBuf, u64>,
    /// The generation of the other photos.
    started: u64,
    stop: bool,
}

impl Queue {
    fn generation(&self, key: &Path) -> u64 {
        self.changed.get(key).copied().unwrap_or(self.started)
    }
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
}

struct Slot {
    /// None when the thumbnail failed.
    texture: Option<egui::TextureHandle>,
    shown: u64,
    /// The photo changed since, so this shows only until the new one comes.
    outdated: bool,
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
        let workers = (0..workers)
            .map(|i| {
                let (shared, cache, send, ctx) =
                    (shared.clone(), cache.clone(), send.clone(), ctx.clone());
                thread::Builder::new()
                    .name(format!("thumbnails {i}"))
                    .spawn(move || work(&shared, cache.as_deref(), &send, &ctx))
                    .expect("a thread for thumbnails")
            })
            .collect();
        Thumbs {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            slots: HashMap::new(),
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
        let added = !done.is_empty();
        for Done {
            key,
            generation: made_for,
            image,
        } in done
        {
            // Taken out of `making` as its slot goes in, so `want` always sees one or the other.
            queue.making.remove(&key);
            if made_for != queue.generation(&key) {
                continue;
            }
            let texture = image.map(|image| {
                self.ctx.load_texture(
                    format!("thumbnail {}", key.display()),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            let shown = self.frame;
            let slot = Slot {
                texture,
                shown,
                outdated: false,
            };
            self.slots.insert(key, slot);
        }
        drop(queue);
        if added && self.slots.len() > MOST_SLOTS {
            let mut shown: Vec<(u64, &PathBuf)> = self
                .slots
                .iter()
                .map(|(key, slot)| (slot.shown, key))
                .collect();
            shown.sort_unstable();
            let old: Vec<PathBuf> = shown[..shown.len() - MOST_SLOTS]
                .iter()
                .map(|(_, key)| (*key).clone())
                .collect();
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
        let has = |key: &Path| self.slots.get(key).is_some_and(|slot| !slot.outdated);
        let wanted: Vec<Job> = photos
            .filter(|(key, _)| !has(key) && !queue.making.contains(*key))
            .map(|(key, photo)| Job {
                key: key.to_path_buf(),
                photo: photo.clone(),
                generation: queue.generation(key),
                long,
            })
            .collect();
        queue.wanted = wanted.into_iter().rev().collect();
        if !queue.wanted.is_empty() {
            self.shared.wake.notify_all();
        }
    }

    /// The photo's thumbnail, by its key. Counts as shown in this frame.
    pub fn get(&mut self, key: &Path) -> Thumb<'_> {
        match self.slots.get_mut(key) {
            None => Thumb::Loading,
            Some(slot) => {
                slot.shown = self.frame;
                slot.texture.as_ref().map_or(Thumb::Failed, Thumb::Ready)
            }
        }
    }

    /// Has the photo's thumbnail made again, since its file changed. The one there is shows until then,
    /// and one that failed is tried again.
    pub fn refresh(&mut self, key: &Path) {
        if let Some(slot) = self.slots.get_mut(key) {
            slot.outdated = true;
            if slot.texture.is_none() {
                self.slots.remove(key);
            }
        }
        let mut queue = lock(&self.shared);
        queue.generation += 1;
        let generation = queue.generation;
        queue.changed.insert(key.to_path_buf(), generation);
    }

    /// Starts over, for a folder opened again: every thumbnail is loaded afresh, through the
    /// cache, so a photo changed since shows as it is now, and one that failed is tried again.
    /// Thumbnails asked for before are left out when they come.
    pub fn clear(&mut self) {
        self.slots.clear();
        let mut queue = lock(&self.shared);
        queue.wanted.clear();
        queue.generation += 1;
        queue.started = queue.generation;
        queue.changed.clear();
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

/// A worker: makes the next wanted thumbnail until the window stops.
fn work(shared: &Shared, cache: Option<&Cache>, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    loop {
        let job = {
            let mut queue = lock(shared);
            loop {
                if queue.stop {
                    return;
                }
                if let Some(job) = queue.wanted.pop() {
                    queue.making.insert(job.key.clone());
                    break job;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A panic fails this photo, and the worker goes on to the next.
        let image = catch_unwind(AssertUnwindSafe(|| image(cache, &job.photo, job.long)))
            .ok()
            .flatten();
        let done = Done {
            key: job.key,
            generation: job.generation,
            image,
        };
        if send.send(done).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn image(cache: Option<&Cache>, photo: &Photo, long: u32) -> Option<egui::ColorImage> {
    let Rgb {
        width,
        height,
        pixels,
    } = match cache {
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
    use std::time::{Duration, Instant};

    use super::*;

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
        let image = egui::ColorImage::filled([2, 2], egui::Color32::RED);
        thumbs
            .send
            .send(Done {
                key: key.to_path_buf(),
                generation,
                image: Some(image),
            })
            .unwrap();
    }

    /// Asks for `photos` and polls until none is loading.
    fn load(thumbs: &mut Thumbs, photos: &[&Photo]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            thumbs.poll();
            thumbs.want(photos.iter().map(|p| (key(p), *p)));
            if photos
                .iter()
                .all(|p| !matches!(thumbs.get(key(p)), Thumb::Loading))
            {
                return;
            }
            assert!(Instant::now() < deadline, "the thumbnails never came");
            std::thread::sleep(Duration::from_millis(1));
        }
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
    fn a_photo_that_changed_shows_its_old_thumbnail_until_the_new_one_comes() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| photo(tmp.path(), name, &jpeg(30, 20)));
        let bad = photo(tmp.path(), "bad", b"half");
        let mut thumbs = thumbs(1);
        load(&mut thumbs, &[&a, &b, &bad]);
        let size = |thumbs: &mut Thumbs| match thumbs.get(key(&a)) {
            Thumb::Ready(texture) => texture.resolution(),
            _ => panic!("no thumbnail"),
        };
        for photo in [&a, &bad] {
            std::fs::write(key(photo), jpeg(20, 40)).unwrap();
            thumbs.refresh(key(photo));
        }
        assert_eq!(size(&mut thumbs), [30, 20]);
        assert!(matches!(thumbs.get(key(&bad)), Thumb::Loading));
        let deadline = Instant::now() + Duration::from_secs(10);
        while size(&mut thumbs) != [20, 40] || !matches!(thumbs.get(key(&bad)), Thumb::Ready(_)) {
            assert!(Instant::now() < deadline, "the new ones never came");
            thumbs.want([&a, &b, &bad].map(|p| (key(p), p)).into_iter());
            std::thread::sleep(Duration::from_millis(1));
            thumbs.poll();
        }
        thumbs.want([&a, &b, &bad].map(|p| (key(p), p)).into_iter());
        assert!(queued(&thumbs).is_empty(), "it would load without end");
    }

    #[test]
    fn a_thumbnail_on_its_way_when_its_photo_changes_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let [a, b] = ["a", "b"].map(|name| photo(tmp.path(), name, &jpeg(30, 20)));
        let mut thumbs = thumbs(0);
        thumbs.refresh(key(&a));
        for photo in [&a, &b] {
            done(&thumbs, key(photo), 0);
        }
        thumbs.poll();
        assert!(matches!(thumbs.get(key(&a)), Thumb::Loading));
        assert!(matches!(thumbs.get(key(&b)), Thumb::Ready(_)));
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
        lock(&thumbs.shared).making.insert(key(&p).to_path_buf());
        done(&thumbs, key(&p), 0);
        thumbs.want([(key(&p), &p)].into_iter());
        assert!(queued(&thumbs).is_empty());
        thumbs.poll();
        assert!(matches!(thumbs.get(key(&p)), Thumb::Ready(_)));
        assert!(lock(&thumbs.shared).making.is_empty());
    }

    #[test]
    fn a_thumbnail_from_before_starting_over_is_left_out() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg(30, 20));
        let mut thumbs = thumbs(0);
        lock(&thumbs.shared).making.insert(key(&p).to_path_buf());
        done(&thumbs, key(&p), 0);
        thumbs.clear();
        thumbs.poll();
        assert!(matches!(thumbs.get(key(&p)), Thumb::Loading));
        // It's asked for again, for the new start.
        thumbs.want([(key(&p), &p)].into_iter());
        assert_eq!(queued(&thumbs), [key(&p)]);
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
