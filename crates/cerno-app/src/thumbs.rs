//! Loads thumbnails for the photos on screen, on every core, through the cache (D-33, D-55).
//!
//! Each frame, the list says which photos it shows. Those not loaded yet go in the queue, top row
//! first, and the queue is replaced each time, so a photo scrolled away before its turn is never
//! made. The finished thumbnails become textures, and the ones not shown for longest are dropped
//! when there are too many.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread;

use cerno_core::{Cache, Photo, make_thumbnail};
use eframe::egui;

/// The most thumbnails kept as textures. A 512 px thumbnail takes up to 1 MB of video memory,
/// and its smaller copies a third more.
const MOST_TEXTURES: usize = 300;

/// The thumbnails for the window, made in the background.
pub struct Thumbs {
    ctx: egui::Context,
    shared: Arc<Shared>,
    done: mpsc::Receiver<Done>,
    slots: HashMap<PathBuf, Slot>,
    /// Counts calls to `poll`, so each texture knows when it was last shown.
    frame: u64,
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
    /// The photos to make, by their key. The next one is last.
    wanted: Vec<(PathBuf, Photo)>,
    /// The keys being made now.
    making: HashSet<PathBuf>,
    stop: bool,
}

struct Done {
    key: PathBuf,
    image: Option<egui::ColorImage>,
}

enum Slot {
    Ready {
        texture: egui::TextureHandle,
        shown: u64,
    },
    Failed,
}

impl Thumbs {
    /// Starts a worker on each core. Without a cache, every thumbnail is made from its file.
    pub fn new(ctx: &egui::Context, cache: Option<Cache>) -> Thumbs {
        let workers = thread::available_parallelism().map_or(4, |n| n.get());
        Thumbs::with_workers(ctx, cache, workers)
    }

    fn with_workers(ctx: &egui::Context, cache: Option<Cache>, workers: usize) -> Thumbs {
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue::default()),
            wake: Condvar::new(),
        });
        let cache = Arc::new(cache);
        let (send, done) = mpsc::channel();
        for i in 0..workers {
            let (shared, cache, send, ctx) =
                (shared.clone(), cache.clone(), send.clone(), ctx.clone());
            thread::Builder::new()
                .name(format!("thumbnails {i}"))
                .spawn(move || work(&shared, cache.as_ref().as_ref(), &send, &ctx))
                .expect("a thread for thumbnails");
        }
        Thumbs {
            ctx: ctx.clone(),
            shared,
            done,
            slots: HashMap::new(),
            frame: 0,
        }
    }

    /// Takes in the thumbnails made since the last frame, and drops textures not shown for
    /// longest when there are too many. Call it once a frame, before the list asks for any.
    pub fn poll(&mut self) {
        self.frame += 1;
        for Done { key, image } in self.done.try_iter() {
            let slot = match image {
                Some(image) => Slot::Ready {
                    texture: self.ctx.load_texture(
                        format!("thumbnail {}", key.display()),
                        image,
                        // Smaller copies, so a 512 px thumbnail drawn small isn't jagged.
                        egui::TextureOptions::LINEAR
                            .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                    ),
                    shown: self.frame,
                },
                None => Slot::Failed,
            };
            self.slots.insert(key, slot);
        }
        let mut ready: Vec<(u64, &PathBuf)> = self
            .slots
            .iter()
            .filter_map(|(key, slot)| match slot {
                Slot::Ready { shown, .. } => Some((*shown, key)),
                Slot::Failed => None,
            })
            .collect();
        if ready.len() > MOST_TEXTURES {
            ready.sort_unstable();
            let old: Vec<PathBuf> = ready[..ready.len() - MOST_TEXTURES]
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
    pub fn want<'a>(&self, photos: impl Iterator<Item = (&'a Path, &'a Photo)>) {
        let mut queue = self.lock();
        let wanted: Vec<(PathBuf, Photo)> = photos
            .filter(|(key, _)| !self.slots.contains_key(*key) && !queue.making.contains(*key))
            .map(|(key, photo)| (key.to_path_buf(), photo.clone()))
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
            Some(Slot::Failed) => Thumb::Failed,
            Some(Slot::Ready { texture, shown }) => {
                *shown = self.frame;
                Thumb::Ready(texture)
            }
        }
    }

    /// Forgets the photos whose thumbnails failed, so they're tried again. A file being copied in
    /// may fail once and be whole later.
    pub fn retry_failed(&mut self) {
        self.slots
            .retain(|_, slot| matches!(slot, Slot::Ready { .. }));
    }

    fn lock(&self) -> MutexGuard<'_, Queue> {
        lock(&self.shared)
    }
}

impl Drop for Thumbs {
    fn drop(&mut self) {
        // A worker making a thumbnail finishes it, then stops.
        self.lock().stop = true;
        self.shared.wake.notify_all();
    }
}

/// A worker: makes the next wanted thumbnail until the window stops.
fn work(shared: &Shared, cache: Option<&Cache>, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    loop {
        let (key, photo) = {
            let mut queue = lock(shared);
            loop {
                if queue.stop {
                    return;
                }
                if let Some(job) = queue.wanted.pop() {
                    queue.making.insert(job.0.clone());
                    break job;
                }
                queue = shared.wake.wait(queue).unwrap_or_else(|e| e.into_inner());
            }
        };
        let image = image(cache, &photo);
        // Sent before the key leaves `making`, so `want` never asks for it again in between.
        let sent = send.send(Done {
            key: key.clone(),
            image,
        });
        lock(shared).making.remove(&key);
        if sent.is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn image(cache: Option<&Cache>, photo: &Photo) -> Option<egui::ColorImage> {
    let thumbnail = match cache {
        Some(cache) => cache.thumbnail(photo),
        None => make_thumbnail(photo),
    }
    .ok()?;
    let rgb = thumbnail.rgb().ok()?;
    Some(egui::ColorImage::from_rgb(
        [thumbnail.width as usize, thumbnail.height as usize],
        &rgb,
    ))
}

fn lock(shared: &Shared) -> MutexGuard<'_, Queue> {
    // The queue is whole between any two lines that change it, so a panic leaves it usable.
    shared.queue.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A photo whose JPEG is `jpeg`, alone in its own folder under `root`.
    fn photo(root: &Path, name: &str, jpeg: &[u8]) -> Photo {
        let dir = root.join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a.jpg");
        std::fs::write(&path, jpeg).unwrap();
        cerno_core::pair([path]).remove(0)
    }

    /// A small red JPEG, 30 × 20.
    fn jpeg() -> Vec<u8> {
        let rgb: Vec<u8> = [200, 0, 0].repeat(30 * 20);
        turbojpeg::compress(
            turbojpeg::Image {
                pixels: rgb.as_slice(),
                width: 30,
                pitch: 90,
                height: 20,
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

    /// Polls until no thumbnail is loading.
    fn settle(thumbs: &mut Thumbs, keys: &[&Path]) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while keys.iter().any(|k| matches!(thumbs.get(k), Thumb::Loading)) {
            assert!(Instant::now() < deadline, "the thumbnails never came");
            std::thread::sleep(Duration::from_millis(1));
            thumbs.poll();
        }
    }

    #[test]
    fn the_photos_asked_for_get_their_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let good = photo(tmp.path(), "good", &jpeg());
        let bad = photo(tmp.path(), "bad", b"not a jpeg");
        let mut thumbs = Thumbs::with_workers(&egui::Context::default(), None, 2);
        thumbs.want([(key(&good), &good), (key(&bad), &bad)].into_iter());
        settle(&mut thumbs, &[key(&good), key(&bad)]);
        match thumbs.get(key(&good)) {
            Thumb::Ready(texture) => assert_eq!(texture.resolution(), [30, 20]),
            _ => panic!("no thumbnail"),
        }
        assert!(matches!(thumbs.get(key(&bad)), Thumb::Failed));

        // A failed one is tried again when asked.
        thumbs.retry_failed();
        assert!(matches!(thumbs.get(key(&bad)), Thumb::Loading));
        assert!(matches!(thumbs.get(key(&good)), Thumb::Ready(_)));
    }

    #[test]
    fn photos_scrolled_away_leave_the_queue() {
        let tmp = tempfile::tempdir().unwrap();
        let photos: Vec<Photo> = (0..4)
            .map(|i| photo(tmp.path(), &i.to_string(), &jpeg()))
            .collect();
        // No workers, so the queue stays as `want` left it.
        let thumbs = Thumbs::with_workers(&egui::Context::default(), None, 0);
        thumbs.want(photos.iter().map(|p| (key(p), p)));
        thumbs.want(photos[2..].iter().map(|p| (key(p), p)));
        let queue = thumbs.lock();
        let next: Vec<&Path> = queue
            .wanted
            .iter()
            .rev()
            .map(|(k, _)| k.as_path())
            .collect();
        assert_eq!(next, [key(&photos[2]), key(&photos[3])]);
    }

    #[test]
    fn photos_loaded_or_being_made_are_not_asked_for_again() {
        let tmp = tempfile::tempdir().unwrap();
        let photos: Vec<Photo> = (0..3)
            .map(|i| photo(tmp.path(), &i.to_string(), &jpeg()))
            .collect();
        let mut thumbs = Thumbs::with_workers(&egui::Context::default(), None, 1);
        thumbs.want(photos[..1].iter().map(|p| (key(p), p)));
        settle(&mut thumbs, &[key(&photos[0])]);
        thumbs.lock().making.insert(key(&photos[1]).to_path_buf());
        // Stop the worker, so the queue stays as `want` left it.
        thumbs.lock().stop = true;
        thumbs.want(photos.iter().map(|p| (key(p), p)));
        let queue = thumbs.lock();
        let next: Vec<&Path> = queue.wanted.iter().map(|(k, _)| k.as_path()).collect();
        assert_eq!(next, [key(&photos[2])]);
    }

    #[test]
    fn the_textures_not_shown_for_longest_are_dropped() {
        let ctx = egui::Context::default();
        let mut thumbs = Thumbs::with_workers(&ctx, None, 0);
        let image = || egui::ColorImage::filled([2, 2], egui::Color32::RED);
        for i in 0..MOST_TEXTURES + 2 {
            // One frame each, with no poll, so nothing is dropped yet.
            thumbs.frame += 1;
            let texture = ctx.load_texture(i.to_string(), image(), Default::default());
            thumbs.slots.insert(
                PathBuf::from(i.to_string()),
                Slot::Ready {
                    texture,
                    shown: thumbs.frame,
                },
            );
        }
        // Showing the first again keeps it.
        assert!(matches!(thumbs.get(Path::new("0")), Thumb::Ready(_)));
        thumbs.poll();
        assert_eq!(thumbs.slots.len(), MOST_TEXTURES);
        assert!(matches!(thumbs.get(Path::new("0")), Thumb::Ready(_)));
        assert!(matches!(thumbs.get(Path::new("1")), Thumb::Loading));
        assert!(matches!(thumbs.get(Path::new("2")), Thumb::Loading));
        assert!(matches!(thumbs.get(Path::new("3")), Thumb::Ready(_)));
    }

    #[test]
    fn the_cache_keeps_what_the_workers_make() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), "a", &jpeg());
        let path = tmp.path().join("thumbs.db");
        let cache = Cache::open(&path, cerno_core::DEFAULT_LIMIT).unwrap();
        let mut thumbs = Thumbs::with_workers(&egui::Context::default(), Some(cache), 1);
        thumbs.want([(key(&p), &p)].into_iter());
        settle(&mut thumbs, &[key(&p)]);
        drop(thumbs);
        let cache = Cache::open(&path, cerno_core::DEFAULT_LIMIT).unwrap();
        assert!(cache.get(&p).unwrap().is_some());
    }
}
