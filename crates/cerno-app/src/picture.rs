//! Loads the current photo's picture in the background, at the size of the space it's shown in
//! (D-02, D-97).
//!
//! One worker loads one picture at a time. A request waits in a single slot, and a newer one
//! replaces it, so stepping quickly through photos loads only the one stopped on. A space that
//! grows loads the picture again, larger. A raw that has to be developed shows its preview until
//! it's ready (D-22).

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
    /// The photo last asked for.
    wanted: Option<PathBuf>,
    /// The long side last asked for.
    wanted_long: u32,
    loaded: Option<Loaded>,
    /// Goes up each time the window starts over, so pictures asked for before are left out.
    generation: u64,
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
    /// The picture to load next.
    job: Option<Job>,
    /// The pictures being loaded, or loaded and not yet taken in by `poll`.
    making: Vec<Asked>,
    stop: bool,
}

/// A picture asked for: whose, how big, and in which generation.
#[derive(Clone, PartialEq, Eq)]
struct Asked {
    key: PathBuf,
    long: u32,
    generation: u64,
}

impl Asked {
    /// Whether this is `key`'s picture, at least `long` px, asked for in `generation`.
    fn covers(&self, key: &Path, long: u32, generation: u64) -> bool {
        self.key == key && self.long >= long && self.generation == generation
    }
}

struct Job {
    asked: Asked,
    photo: Photo,
}

struct Done {
    asked: Asked,
    /// The picture, and the photo's width and height at 100%. None when it failed.
    image: Option<(egui::ColorImage, [usize; 2])>,
}

struct Loaded {
    key: PathBuf,
    /// The long side asked for. The picture is smaller when the photo is.
    long: u32,
    /// None when the picture failed.
    texture: Option<egui::TextureHandle>,
    /// The photo's width and height at 100%.
    full: [usize; 2],
    /// A picture of another size failed, so this one serves any size until the window starts
    /// over, instead of the other being tried again each frame.
    settled: bool,
}

impl Loaded {
    /// Whether this is `key`'s picture and is as big as `long` px asks, or as big as it gets. A
    /// picture more than twice as big doesn't serve: the GPU draws one shrunk that far jagged,
    /// and a 100% picture left over from full view would hold on to a lot of its memory.
    fn serves(&self, key: &Path, long: u32) -> bool {
        self.key == key
            && (self.settled
                || match &self.texture {
                    None => true,
                    Some(t) => {
                        let got = t.resolution().into_iter().max().unwrap_or(0);
                        let big_enough = self.long >= long || got < self.long as usize;
                        big_enough && got <= 2 * long as usize
                    }
                })
    }
}

impl Picture {
    pub fn new(ctx: &egui::Context) -> Picture {
        Picture::with_worker(ctx, true)
    }

    fn with_worker(ctx: &egui::Context, worker: bool) -> Picture {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
        });
        let (send, done) = mpsc::channel();
        let worker = worker.then(|| {
            let (shared, send, ctx) = (shared.clone(), send.clone(), ctx.clone());
            thread::Builder::new()
                .name("picture".into())
                .spawn(move || work(&shared, &send, &ctx))
                .expect("a thread for pictures")
        });
        Picture {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            wanted: None,
            wanted_long: 0,
            loaded: None,
            generation: 0,
            worker,
        }
    }

    /// Takes in a picture loaded since the last frame. Call it once a frame.
    pub fn poll(&mut self) {
        let done: Vec<Done> = self.done.try_iter().collect();
        if done.is_empty() {
            return;
        }
        let mut slot = lock(&self.shared);
        for Done { asked, image } in done {
            // Taken out of `making` as it's taken in, so `want` always sees one or the other.
            if let Some(i) = slot.making.iter().position(|a| a == &asked) {
                slot.making.swap_remove(i);
            }
            // A picture for a photo stepped away from, or asked for before the window started
            // over, is dropped.
            if asked.generation != self.generation || self.wanted.as_ref() != Some(&asked.key) {
                continue;
            }
            let Asked { key, long, .. } = asked;
            let Some((image, full)) = image else {
                match &mut self.loaded {
                    // A picture of another size that failed leaves the one shown, now as good
                    // as it gets.
                    Some(l) if l.key == key && l.texture.is_some() => l.settled = true,
                    _ => {
                        self.loaded = Some(Loaded {
                            key,
                            long,
                            texture: None,
                            full: [0, 0],
                            settled: false,
                        })
                    }
                }
                continue;
            };
            // The one shown stays if it serves the size asked for since, as when the view went
            // back to its old size before the new picture came.
            if self
                .loaded
                .as_ref()
                .is_some_and(|l| l.serves(&key, self.wanted_long))
            {
                continue;
            }
            let texture = self.ctx.load_texture(
                format!("picture {}", key.display()),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.loaded = Some(Loaded {
                key,
                long,
                texture: Some(texture),
                full,
                settled: false,
            });
        }
    }

    /// Asks for `photo`'s picture, `long` px on its long side. Loads it unless the one loaded
    /// already serves, or one that will is on its way.
    pub fn want(&mut self, key: &Path, photo: &Photo, long: u32) {
        // No bigger than the GPU can hold in one texture.
        let most = self.ctx.input(|i| i.max_texture_side);
        let long = long.clamp(1, u32::try_from(most).unwrap_or(u32::MAX).max(1));
        self.wanted = Some(key.to_path_buf());
        self.wanted_long = long;
        let mut slot = lock(&self.shared);
        let serves = self.loaded.as_ref().is_some_and(|l| l.serves(key, long));
        let making = slot
            .making
            .iter()
            .any(|a| a.covers(key, long, self.generation));
        if serves || making {
            slot.job = None;
            return;
        }
        let waiting = slot
            .job
            .as_ref()
            .is_some_and(|j| j.asked.covers(key, long, self.generation));
        if waiting {
            return;
        }
        slot.job = Some(Job {
            asked: Asked {
                key: key.to_path_buf(),
                long,
                generation: self.generation,
            },
            photo: photo.clone(),
        });
        drop(slot);
        self.shared.wake.notify_one();
    }

    /// The photo's width and height at 100%, by its key, once a picture of it has loaded.
    pub fn full(&self, key: &Path) -> Option<[usize; 2]> {
        self.loaded
            .as_ref()
            .filter(|l| l.key == key && l.texture.is_some())
            .map(|l| l.full)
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
        self.generation += 1;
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
                    slot.making.push(job.asked.clone());
                    break job;
                }
                slot = shared.wake.wait(slot).unwrap_or_else(|e| e.into_inner());
            }
        };
        // The preview shown while a raw is developed. It's sent as asked for at its own size, so
        // it doesn't count as the picture on its way.
        let first = |preview: cerno_core::Picture| {
            let asked = Asked {
                long: preview.rgb.width.max(preview.rgb.height),
                ..job.asked.clone()
            };
            let image = Some(image(preview));
            // It fails only once the window is gone, which the send below finds too.
            let _ = send.send(Done { asked, image });
            ctx.request_repaint();
        };
        // A panic fails this picture, and the worker goes on to the next.
        let image = catch_unwind(AssertUnwindSafe(|| {
            load_picture(&job.photo, job.asked.long, first)
                .ok()
                .map(image)
        }))
        .ok()
        .flatten();
        let done = Done {
            asked: job.asked,
            image,
        };
        if send.send(done).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// A loaded picture as egui takes it, with the photo's width and height at 100%.
fn image(picture: cerno_core::Picture) -> (egui::ColorImage, [usize; 2]) {
    let Rgb {
        width,
        height,
        pixels,
    } = picture.rgb;
    let image = egui::ColorImage::from_rgb([width as usize, height as usize], &pixels);
    let (full_width, full_height) = picture.full;
    (image, [full_width as usize, full_height as usize])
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

    /// Does what the worker does when it takes the waiting job, and gives what it asks for.
    fn take(picture: &Picture) -> Asked {
        let mut slot = lock(&picture.shared);
        let job = slot.job.take().expect("a job waiting");
        slot.making.push(job.asked.clone());
        job.asked
    }

    /// Sends what the worker sends when it has loaded `asked`: a picture `size`, or a failure.
    /// The photo's size at 100% is always 4000 × 3000 here.
    fn finish(picture: &mut Picture, asked: Asked, size: Option<[usize; 2]>) {
        let image = size.map(|s| {
            (
                egui::ColorImage::filled(s, egui::Color32::RED),
                [4000, 3000],
            )
        });
        picture.send.send(Done { asked, image }).unwrap();
        picture.poll();
    }

    fn size(picture: &Picture, key: &Path) -> Option<[usize; 2]> {
        match picture.get(key) {
            Shown::Ready(t) => Some(t.resolution()),
            _ => None,
        }
    }

    /// A key and a photo that's never read, for a picture with no worker.
    fn fake(name: &str) -> (PathBuf, Photo) {
        let key = PathBuf::from(format!("/s/{name}.jpg"));
        (key.clone(), cerno_core::pair([key]).remove(0))
    }

    #[test]
    fn loads_the_picture_at_the_size_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let (key, p) = photo(tmp.path(), "a", 400, 200);
        let mut picture = Picture::new(&egui::Context::default());
        assert!(matches!(picture.get(&key), Shown::Loading));
        picture.want(&key, &p, 100);
        assert_eq!(wait(&mut picture, &key), Some([100, 50]));
        assert_eq!(picture.full(&key), Some([400, 200]), "its size at 100%");
    }

    #[test]
    fn the_full_size_is_known_only_for_a_loaded_picture() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        assert_eq!(picture.full(&a), None, "still loading");
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        assert_eq!(picture.full(&a), Some([4000, 3000]));
        assert_eq!(picture.full(&b), None, "another photo's");
        picture.want(&b, &pb, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert_eq!(picture.full(&b), None, "it failed");
    }

    #[test]
    fn a_picture_is_never_asked_for_bigger_than_a_texture_can_be() {
        let (a, pa) = fake("a");
        let ctx = egui::Context::default();
        let most = ctx.input(|i| i.max_texture_side) as u32;
        let mut picture = Picture::with_worker(&ctx, false);
        picture.want(&a, &pa, most * 4);
        assert_eq!(take(&picture).long, most);
    }

    #[test]
    fn a_picture_that_wont_load_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("junk.jpg");
        std::fs::write(&path, b"not a jpeg").unwrap();
        let p = cerno_core::pair([path.clone()]).remove(0);
        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&path, &p, 100);
        assert_eq!(wait(&mut picture, &path), None);
    }

    #[test]
    fn a_bigger_space_loads_it_again_and_a_smaller_one_doesnt() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 50]));
        picture.want(&a, &pa, 80);
        assert!(!waiting(&picture));
        picture.want(&a, &pa, 200);
        let bigger = take(&picture);
        assert_eq!(bigger.long, 200);
        // The smaller picture shows until the bigger one comes.
        assert_eq!(size(&picture, &a), Some([100, 50]));
        finish(&mut picture, bigger, Some([200, 100]));
        assert_eq!(size(&picture, &a), Some([200, 100]));
    }

    #[test]
    fn a_raw_to_develop_sends_its_preview_first() {
        let tmp = tempfile::tempdir().unwrap();
        let (jpg, _) = photo(tmp.path(), "a", 300, 200);
        let preview = std::fs::read(jpg).unwrap();
        // A RAF whose header says its raw develops to 900 × 600. It has no raw data, so the
        // preview is also what it ends with.
        let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        raf.resize(84, 0);
        let end = 100 + preview.len() as u32;
        for number in [100, preview.len() as u32, end, 12] {
            raf.extend(number.to_be_bytes());
        }
        raf.extend(&preview);
        raf.extend(1u32.to_be_bytes());
        raf.extend([0x01, 0x11, 0x00, 0x04]);
        raf.extend(600u16.to_be_bytes());
        raf.extend(900u16.to_be_bytes());
        let key = tmp.path().join("b.raf");
        std::fs::write(&key, raf).unwrap();
        let p = cerno_core::pair([key.clone()]).remove(0);

        let mut picture = Picture::new(&egui::Context::default());
        picture.want(&key, &p, 900);
        for long in [300, 900] {
            let done = picture.done.recv_timeout(Duration::from_secs(10)).unwrap();
            assert_eq!(done.asked.long, long);
            let (image, full) = done.image.unwrap();
            assert_eq!((image.resolution(), full), ([300, 200], [900, 600]));
        }
    }

    #[test]
    fn a_preview_shows_until_its_developed_raw_comes() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let raw = take(&picture);
        let preview = Asked {
            long: 400,
            ..raw.clone()
        };
        finish(&mut picture, preview, Some([400, 300]));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture), "the raw is still on its way");
        finish(&mut picture, raw, Some([1000, 750]));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
        assert!(lock(&picture.shared).making.is_empty());
    }

    #[test]
    fn a_picture_much_bigger_than_its_space_is_loaded_again_smaller() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([1000, 500]));
        // Up to twice the size asked for serves.
        picture.want(&a, &pa, 500);
        assert!(!waiting(&picture));
        picture.want(&a, &pa, 400);
        let smaller = take(&picture);
        assert_eq!(smaller.long, 400);
        // The bigger picture shows until the smaller one comes.
        assert_eq!(size(&picture, &a), Some([1000, 500]));
        finish(&mut picture, smaller, Some([400, 200]));
        assert_eq!(size(&picture, &a), Some([400, 200]));
    }

    #[test]
    fn a_smaller_picture_that_comes_after_the_space_grew_back_is_dropped() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([1000, 500]));
        picture.want(&a, &pa, 400);
        let smaller = take(&picture);
        // Back to the old size before the smaller picture comes.
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
        finish(&mut picture, smaller, Some([400, 200]));
        assert_eq!(size(&picture, &a), Some([1000, 500]));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_smaller_picture_that_fails_leaves_the_bigger_and_isnt_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([1000, 500]));
        picture.want(&a, &pa, 400);
        let smaller = take(&picture);
        finish(&mut picture, smaller, None);
        assert_eq!(size(&picture, &a), Some([1000, 500]));
        picture.want(&a, &pa, 400);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_picture_loaded_whole_isnt_loaded_again_for_more_space() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([40, 20]));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_failed_picture_isnt_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert!(matches!(picture.get(&a), Shown::Failed));
        picture.want(&a, &pa, 2000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_bigger_picture_that_fails_leaves_the_smaller() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 50]));
        picture.want(&a, &pa, 500);
        let bigger = take(&picture);
        finish(&mut picture, bigger, None);
        assert_eq!(size(&picture, &a), Some([100, 50]));
        // Nor is it tried again at that size, or bigger.
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn the_latest_photo_asked_for_replaces_one_waiting() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        picture.want(&b, &pb, 100);
        assert_eq!(take(&picture).key, b);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_picture_for_a_photo_stepped_away_from_is_dropped() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let for_a = take(&picture);
        picture.want(&b, &pb, 100);
        finish(&mut picture, for_a, Some([4, 4]));
        assert!(matches!(picture.get(&a), Shown::Loading));
        assert!(matches!(picture.get(&b), Shown::Loading));
    }

    #[test]
    fn a_picture_on_its_way_isnt_asked_for_twice() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let for_a = take(&picture);
        // Away to b and back to a while a loads.
        picture.want(&b, &pb, 100);
        picture.want(&a, &pa, 100);
        assert!(
            !waiting(&picture),
            "a is on its way, and b isn't wanted now"
        );
        finish(&mut picture, for_a, Some([100, 50]));
        assert_eq!(size(&picture, &a), Some([100, 50]));
        // Taken in, it's no longer on its way, so after b loads, a is loaded again.
        picture.want(&b, &pb, 100);
        let for_b = take(&picture);
        finish(&mut picture, for_b, Some([100, 50]));
        picture.want(&a, &pa, 100);
        assert!(waiting(&picture));
    }

    #[test]
    fn a_picture_loaded_and_not_taken_in_isnt_asked_for_again() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let for_a = take(&picture);
        // a has loaded, but no frame has taken it in yet when the worker starts on b.
        picture.want(&b, &pb, 100);
        let for_b = take(&picture);
        picture.want(&a, &pa, 100);
        assert!(!waiting(&picture), "a has loaded, so it isn't loaded again");
        finish(&mut picture, for_a, Some([100, 50]));
        assert_eq!(size(&picture, &a), Some([100, 50]));
        // b, taken in after, is dropped, but stays out of `making`.
        finish(&mut picture, for_b, Some([100, 50]));
        assert!(lock(&picture.shared).making.is_empty());
    }

    #[test]
    fn clear_drops_pictures_asked_for_before() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let before = take(&picture);
        picture.clear();
        assert!(matches!(picture.get(&a), Shown::Loading));
        // The same photo is asked for afresh, though one is on its way.
        picture.want(&a, &pa, 100);
        let after = take(&picture);
        // The one from before comes first, and is dropped.
        finish(&mut picture, before, None);
        assert!(matches!(picture.get(&a), Shown::Loading));
        finish(&mut picture, after, Some([100, 50]));
        assert_eq!(size(&picture, &a), Some([100, 50]));
    }
}
