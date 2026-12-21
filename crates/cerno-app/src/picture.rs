//! Loads the current photo's picture in the background, at the size of the space it's shown in
//! (D-02, D-97).
//!
//! One worker loads one picture at a time. A request waits in a single slot, and a newer one
//! replaces it, so stepping quickly through photos loads only the one stopped on. A space that
//! grows loads the picture again, larger.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use cerno_core::{Photo, Rgb, load_picture};
use eframe::egui;

/// The current photo's picture, loaded in the background.
pub struct Picture {
    ctx: egui::Context,
    shared: Arc<Shared>,
    /// Lets a test send what the worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    /// The photo last asked for, and the long side asked for, in pixels.
    wanted: Option<(PathBuf, u32)>,
    loaded: Option<Loaded>,
    worker: Option<JoinHandle<()>>,
}

/// What the view shows for the current photo's picture.
pub enum Shown<'a> {
    Loading,
    Ready(&'a egui::TextureHandle),
    /// The photo has no picture Cerno can load.
    Failed,
}

struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
}

#[derive(Default)]
struct Slot {
    job: Option<Job>,
    stop: bool,
}

struct Job {
    key: PathBuf,
    photo: Photo,
    long: u32,
}

struct Done {
    key: PathBuf,
    long: u32,
    image: Option<egui::ColorImage>,
}

struct Loaded {
    key: PathBuf,
    /// The long side asked for. The picture is smaller when the photo is.
    long: u32,
    /// None when the picture failed.
    texture: Option<egui::TextureHandle>,
}

impl Loaded {
    /// Whether this is `key`'s picture and is as big as `long` px asks, or as big as it gets.
    fn serves(&self, key: &Path, long: u32) -> bool {
        self.key == key
            && match &self.texture {
                None => true,
                Some(t) => {
                    self.long >= long || t.resolution().into_iter().max() < Some(self.long as usize)
                }
            }
    }
}

impl Picture {
    pub fn new(ctx: &egui::Context) -> Picture {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
        });
        let (send, done) = mpsc::channel();
        let worker = {
            let (shared, send, ctx) = (shared.clone(), send.clone(), ctx.clone());
            thread::Builder::new()
                .name("picture".into())
                .spawn(move || work(&shared, &send, &ctx))
                .expect("a thread for pictures")
        };
        Picture {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            wanted: None,
            loaded: None,
            worker: Some(worker),
        }
    }

    /// Takes in a picture loaded since the last frame. Call it once a frame.
    pub fn poll(&mut self) {
        for Done { key, long, image } in self.done.try_iter().collect::<Vec<_>>() {
            let Some((wanted, _)) = &self.wanted else {
                continue;
            };
            // A picture for a photo stepped away from is dropped. One asked for at a smaller
            // size shows until the bigger one comes.
            if *wanted != key || self.loaded.as_ref().is_some_and(|l| l.serves(&key, long)) {
                continue;
            }
            let texture = image.map(|image| {
                self.ctx.load_texture(
                    format!("picture {}", key.display()),
                    image,
                    egui::TextureOptions::LINEAR,
                )
            });
            self.loaded = Some(Loaded { key, long, texture });
        }
    }

    /// Asks for `photo`'s picture, `long` px on its long side. Loads it unless the one loaded
    /// already serves, or the same is on its way.
    pub fn want(&mut self, key: &Path, photo: &Photo, long: u32) {
        let long = long.max(1);
        let asked = self
            .wanted
            .as_ref()
            .is_some_and(|(k, l)| k == key && *l >= long);
        let serves = self.loaded.as_ref().is_some_and(|l| l.serves(key, long));
        if serves {
            // Nothing is on its way, so a size asked for once and loaded is asked for again.
            self.wanted = Some((key.to_path_buf(), long));
            lock(&self.shared).job = None;
            return;
        }
        if asked {
            return;
        }
        self.wanted = Some((key.to_path_buf(), long));
        lock(&self.shared).job = Some(Job {
            key: key.to_path_buf(),
            photo: photo.clone(),
            long,
        });
        self.shared.wake.notify_one();
    }

    /// The photo's picture, by its key.
    pub fn get(&self, key: &Path) -> Shown<'_> {
        match &self.loaded {
            Some(l) if l.key == key => l.texture.as_ref().map_or(Shown::Failed, Shown::Ready),
            _ => Shown::Loading,
        }
    }

    /// Starts over, for a folder opened again, so a photo changed since shows as it is now.
    pub fn clear(&mut self) {
        self.wanted = None;
        self.loaded = None;
        lock(&self.shared).job = None;
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        {
            let mut slot = lock(&self.shared);
            slot.stop = true;
            slot.job = None;
        }
        self.shared.wake.notify_all();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

/// The worker: loads the waiting picture until the window stops.
fn work(shared: &Shared, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    loop {
        let job = {
            let mut slot = lock(shared);
            loop {
                if slot.stop {
                    return;
                }
                if let Some(job) = slot.job.take() {
                    break job;
                }
                slot = shared.wake.wait(slot).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A panic fails this picture, and the worker goes on to the next.
        let image = catch_unwind(AssertUnwindSafe(|| image(&job.photo, job.long)))
            .ok()
            .flatten();
        let done = Done {
            key: job.key,
            long: job.long,
            image,
        };
        if send.send(done).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

fn image(photo: &Photo, long: u32) -> Option<egui::ColorImage> {
    let Rgb {
        width,
        height,
        pixels,
    } = load_picture(photo, long).ok()?;
    Some(egui::ColorImage::from_rgb(
        [width as usize, height as usize],
        &pixels,
    ))
}

fn lock(shared: &Shared) -> MutexGuard<'_, Slot> {
    // The slot is whole between any two lines that change it, so a panic leaves it usable.
    shared.slot.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;

    /// A photo whose JPEG is a `width` × `height` red picture, alone in its own folder.
    fn photo(root: &Path, name: &str, width: usize, height: usize) -> (PathBuf, Photo) {
        let dir = root.join(name);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("a.jpg");
        let rgb: Vec<u8> = [200, 0, 0].repeat(width * height);
        let jpeg = turbojpeg::compress(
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
        .unwrap();
        std::fs::write(&path, &*jpeg).unwrap();
        (path.clone(), cerno_core::pair([path]).remove(0))
    }

    /// Polls until `key`'s picture has loaded or failed, and gives its size, or None if it
    /// failed.
    fn wait(picture: &mut Picture, key: &Path) -> Option<[usize; 2]> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            picture.poll();
            match picture.get(key) {
                Shown::Ready(t) => return Some(t.resolution()),
                Shown::Failed => return None,
                Shown::Loading => {}
            }
            assert!(Instant::now() < deadline, "the picture never came");
            thread::sleep(Duration::from_millis(1));
        }
    }

    /// Whether a load is waiting for the worker.
    fn waiting(picture: &Picture) -> bool {
        lock(&picture.shared).job.is_some()
    }

    #[test]
    fn loads_the_picture_at_the_size_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let (key, p) = photo(tmp.path(), "a", 400, 200);
        let mut picture = Picture::new(&egui::Context::default());
        assert!(matches!(picture.get(&key), Shown::Loading));
        picture.want(&key, &p, 100);
        assert_eq!(wait(&mut picture, &key), Some([100, 50]));
    }

    #[test]
    fn a_bigger_space_loads_it_again_and_a_smaller_one_doesnt() {
        let tmp = tempfile::tempdir().unwrap();
        let (key, p) = photo(tmp.path(), "a", 400, 200);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&key, &p, 100);
        wait(&mut picture, &key);
        picture.want(&key, &p, 80);
        assert!(!waiting(&picture));
        picture.want(&key, &p, 200);
        // The smaller picture shows until the bigger one comes.
        assert!(matches!(picture.get(&key), Shown::Ready(_)));
        let deadline = Instant::now() + Duration::from_secs(10);
        while wait(&mut picture, &key) != Some([200, 100]) {
            assert!(Instant::now() < deadline, "the bigger picture never came");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_picture_loaded_whole_isnt_loaded_again_for_more_space() {
        let tmp = tempfile::tempdir().unwrap();
        let (key, p) = photo(tmp.path(), "a", 40, 20);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&key, &p, 100);
        assert_eq!(wait(&mut picture, &key), Some([40, 20]));
        picture.want(&key, &p, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn the_latest_photo_asked_for_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, pa) = photo(tmp.path(), "a", 40, 20);
        let (b, pb) = photo(tmp.path(), "b", 20, 40);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&a, &pa, 100);
        picture.want(&b, &pb, 100);
        assert_eq!(wait(&mut picture, &b), Some([20, 40]));
        // A's picture, had it loaded first, was dropped when it came.
        picture.poll();
        assert!(matches!(picture.get(&a), Shown::Loading));
    }

    #[test]
    fn a_picture_for_a_photo_stepped_away_from_is_dropped() {
        let tmp = tempfile::tempdir().unwrap();
        let (a, pa) = photo(tmp.path(), "a", 40, 20);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&a, &pa, 100);
        wait(&mut picture, &a);
        let old = Path::new("/gone.jpg").to_path_buf();
        let image = egui::ColorImage::filled([4, 4], egui::Color32::RED);
        picture
            .send
            .send(Done {
                key: old.clone(),
                long: 100,
                image: Some(image),
            })
            .unwrap();
        picture.poll();
        assert!(matches!(picture.get(&old), Shown::Loading));
        assert!(matches!(picture.get(&a), Shown::Ready(_)));
    }

    #[test]
    fn a_picture_that_wont_load_fails_once() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("junk.jpg");
        std::fs::write(&path, b"not a jpeg").unwrap();
        let p = cerno_core::pair([path.clone()]).remove(0);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&path, &p, 100);
        assert_eq!(wait(&mut picture, &path), None);
        picture.want(&path, &p, 2000);
        assert!(!waiting(&picture), "it isn't tried again");
    }

    #[test]
    fn clear_loads_it_afresh() {
        let tmp = tempfile::tempdir().unwrap();
        let (key, p) = photo(tmp.path(), "a", 40, 20);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&key, &p, 100);
        wait(&mut picture, &key);
        picture.clear();
        assert!(matches!(picture.get(&key), Shown::Loading));
        picture.want(&key, &p, 100);
        assert_eq!(wait(&mut picture, &key), Some([40, 20]));
    }
}
