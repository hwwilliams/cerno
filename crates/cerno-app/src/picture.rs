//! Loads the current photo's picture in the background, at the size of the space it's shown in
//! (D-02, D-97).
//!
//! One worker loads one picture at a time. A request waits in a single slot, and a newer one
//! replaces it, so stepping quickly through photos loads only the one stopped on. A space that
//! grows loads the picture again, larger. Raws are developed by a worker of their own, since one
//! takes about a second. The photo's preview shows until its raw is ready (D-22).

use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use cerno_core::{Photo, develop_picture, load_picture};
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
    /// The photos whose raw wouldn't develop, so it isn't tried again each frame.
    undevelopable: HashSet<PathBuf>,
    /// Goes up each time the window starts over, so pictures asked for before are left out.
    generation: u64,
    workers: Vec<JoinHandle<()>>,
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
    load: Option<Job>,
    /// The raw to develop next.
    develop: Option<Job>,
    /// The pictures being made, or made and not yet taken in by `poll`.
    making: Vec<Asked>,
    stop: bool,
}

/// How a picture is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// From a JPEG: the camera's, or the RAF's preview.
    Load,
    /// From the raw of a photo with only a RAF.
    Develop,
}

/// A picture asked for: whose, how big, how it's made, and in which generation.
#[derive(Clone, PartialEq, Eq)]
struct Asked {
    key: PathBuf,
    long: u32,
    kind: Kind,
    generation: u64,
}

impl Asked {
    /// Whether this picture will do for `other` too: the same one, at least as big.
    fn covers(&self, other: &Asked) -> bool {
        self.key == other.key
            && self.kind == other.kind
            && self.generation == other.generation
            && self.long >= other.long
    }
}

struct Job {
    asked: Asked,
    photo: Photo,
}

struct Done {
    asked: Asked,
    /// None when it failed.
    image: Option<Image>,
}

/// A picture as a worker sends it.
struct Image {
    pixels: egui::ColorImage,
    /// The photo's width and height at 100%.
    full: [usize; 2],
    /// The long side of the RAF's preview, when more than that comes from the raw.
    preview: Option<u32>,
}

struct Loaded {
    key: PathBuf,
    /// The long side asked for. The picture is smaller when the photo is.
    long: u32,
    /// None when the picture failed.
    texture: Option<egui::TextureHandle>,
    /// The photo's width and height at 100%.
    full: [usize; 2],
    /// The long side of the RAF's preview, when more than that comes from the raw.
    preview: Option<u32>,
    /// A picture of another size failed, so this one serves any size until the window starts
    /// over, instead of the other being tried again each frame.
    settled: bool,
}

impl Loaded {
    /// Whether this is `key`'s picture and is as big as `long` px asks, or as big as it gets. A
    /// picture more than twice as big doesn't serve: the GPU draws one shrunk that far jagged,
    /// and a 100% picture left over from full view would hold on to a lot of its memory.
    fn serves(&self, key: &Path, long: u32) -> bool {
        let got = self.got();
        let big_enough = self.long >= long || got < self.long as usize;
        let failed = self.texture.is_none();
        self.key == key && (self.settled || failed || (big_enough && got <= 2 * long as usize))
    }

    /// The picture's long side, in pixels.
    fn got(&self) -> usize {
        let size = self.texture.as_ref().map(|t| t.resolution());
        size.into_iter().flatten().max().unwrap_or(0)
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
        let kinds: &[Kind] = if worker {
            &[Kind::Load, Kind::Develop]
        } else {
            &[]
        };
        let workers = kinds
            .iter()
            .map(|&kind| {
                let (shared, send, ctx) = (shared.clone(), send.clone(), ctx.clone());
                thread::Builder::new()
                    .name(format!("pictures, {kind:?}"))
                    .spawn(move || work(kind, &shared, &send, &ctx))
                    .expect("a thread for pictures")
            })
            .collect();
        Picture {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            wanted: None,
            wanted_long: 0,
            loaded: None,
            undevelopable: HashSet::new(),
            generation: 0,
            workers,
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
            let Asked {
                key, long, kind, ..
            } = asked;
            let Some(image) = image else {
                match &mut self.loaded {
                    // The preview stays, and is all there is.
                    _ if kind == Kind::Develop => {
                        self.undevelopable.insert(key);
                    }
                    // A picture of another size that failed leaves the one shown, now as good
                    // as it gets.
                    Some(l) if l.key == key && l.texture.is_some() => l.settled = true,
                    _ => {
                        self.loaded = Some(Loaded {
                            key,
                            long,
                            texture: None,
                            full: [0, 0],
                            preview: None,
                            settled: false,
                        })
                    }
                }
                continue;
            };
            // The one shown stays if it serves the size asked for since, as when the view went
            // back to its old size before the new picture came. It also stays if it's the bigger
            // of two that are both too small.
            let got = image.pixels.resolution().into_iter().max().unwrap_or(0);
            if self.loaded.as_ref().is_some_and(|l| {
                let bigger =
                    l.key == key && l.got() > got && l.got() <= 2 * self.wanted_long as usize;
                bigger || l.serves(&key, self.wanted_long)
            }) {
                continue;
            }
            // A preview counts as asked for at its own size at most, so the raw can follow it.
            let long = match (kind, image.preview) {
                (Kind::Load, Some(preview)) => long.min(preview),
                _ => long,
            };
            let texture = self.ctx.load_texture(
                format!("picture {}", key.display()),
                image.pixels,
                egui::TextureOptions::LINEAR,
            );
            self.loaded = Some(Loaded {
                key,
                long,
                texture: Some(texture),
                full: image.full,
                preview: image.preview,
                settled: false,
            });
        }
    }

    /// Asks for `photo`'s picture, `long` px on its long side. Loads it unless the one loaded
    /// already serves, or one that will is on its way. A photo with only a RAF, asked for bigger
    /// than its preview, gets the preview first and then its developed raw.
    pub fn want(&mut self, key: &Path, photo: &Photo, long: u32) {
        // No bigger than the GPU can hold in one texture.
        let most = self.ctx.input(|i| i.max_texture_side);
        let long = long.clamp(1, u32::try_from(most).unwrap_or(u32::MAX).max(1));
        self.wanted = Some(key.to_path_buf());
        self.wanted_long = long;
        // Locked throughout, so a worker can't take the waiting job after it's looked for in
        // `making`, and load it twice.
        let mut slot = lock(&self.shared);
        let slot = &mut *slot;
        (slot.load, slot.develop) = (None, None);
        let loaded = self.loaded.as_ref().filter(|l| l.key == key);
        if loaded.is_some_and(|l| l.serves(key, long)) {
            return;
        }
        // The preview's long side, when the raw is needed too.
        let raw_past = loaded.and_then(|l| l.preview).filter(|&p| long > p);
        let load = raw_past.unwrap_or(long);
        if !loaded.is_some_and(|l| l.serves(key, load)) {
            slot.load = self.job(slot, key, photo, load, Kind::Load);
        }
        if raw_past.is_some() && !self.undevelopable.contains(key) {
            slot.develop = self.job(slot, key, photo, long, Kind::Develop);
        }
        if slot.load.is_some() || slot.develop.is_some() {
            self.shared.wake.notify_all();
        }
    }

    /// The job for a picture, unless one that will do is on its way.
    fn job(&self, slot: &Slot, key: &Path, photo: &Photo, long: u32, kind: Kind) -> Option<Job> {
        let asked = Asked {
            key: key.to_path_buf(),
            long,
            kind,
            generation: self.generation,
        };
        let making = slot.making.iter().any(|a| a.covers(&asked));
        (!making).then(|| Job {
            asked,
            photo: photo.clone(),
        })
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
        self.undevelopable.clear();
        self.generation += 1;
        let mut slot = lock(&self.shared);
        slot.load = None;
        slot.develop = None;
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        {
            let mut slot = lock(&self.shared);
            slot.stop = true;
            slot.load = None;
            slot.develop = None;
        }
        self.shared.wake.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

/// A worker: makes the waiting picture of its `kind`, until the window stops.
fn work(kind: Kind, shared: &Shared, send: &mpsc::Sender<Done>, ctx: &egui::Context) {
    loop {
        let job = {
            let mut slot = lock(shared);
            loop {
                if slot.stop {
                    return;
                }
                let job = match kind {
                    Kind::Load => slot.load.take(),
                    Kind::Develop => slot.develop.take(),
                };
                if let Some(job) = job {
                    slot.making.push(job.asked.clone());
                    break job;
                }
                slot = shared.wake.wait(slot).unwrap_or_else(|e| e.into_inner());
            }
        };
        // A panic fails this picture, and the worker goes on to the next.
        let image = catch_unwind(AssertUnwindSafe(|| image(&job)))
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

fn image(job: &Job) -> Option<Image> {
    let long = job.asked.long;
    let picture = match job.asked.kind {
        Kind::Load => load_picture(&job.photo, long),
        Kind::Develop => develop_picture(job.photo.raf()?, long),
    }
    .ok()?;
    let size = [picture.rgb.width as usize, picture.rgb.height as usize];
    let (width, height) = picture.full;
    Some(Image {
        pixels: egui::ColorImage::from_rgb(size, &picture.rgb.pixels),
        full: [width as usize, height as usize],
        preview: picture.preview,
    })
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

    /// Whether a picture is waiting for a worker.
    fn waiting(picture: &Picture) -> bool {
        let slot = lock(&picture.shared);
        slot.load.is_some() || slot.develop.is_some()
    }

    /// Does what a worker does when it takes the waiting job, and gives what it asks for.
    fn take(picture: &Picture) -> Asked {
        let mut slot = lock(&picture.shared);
        let job = slot.load.take().or_else(|| slot.develop.take());
        let job = job.expect("a job waiting");
        slot.making.push(job.asked.clone());
        job.asked
    }

    /// Sends what the worker sends when it has loaded `asked`: a picture `size`, or a failure.
    /// The photo's size at 100% is always 4000 × 3000 here.
    fn finish(picture: &mut Picture, asked: Asked, size: Option<[usize; 2]>) {
        finish_raf(picture, asked, size, None);
    }

    /// The same, for a photo whose preview has this long side, with a bigger raw.
    fn finish_raf(
        picture: &mut Picture,
        asked: Asked,
        size: Option<[usize; 2]>,
        preview: Option<u32>,
    ) {
        let image = size.map(|s| Image {
            pixels: egui::ColorImage::filled(s, egui::Color32::RED),
            full: [4000, 3000],
            preview,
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
    fn a_raw_bigger_than_its_preview_is_developed_after_it() {
        let tmp = tempfile::tempdir().unwrap();
        let (jpg, _) = photo(tmp.path(), "a", 300, 200);
        let preview = std::fs::read(jpg).unwrap();
        // A RAF whose header says its raw develops to 900 × 600.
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
        assert_eq!(wait(&mut picture, &key), Some([300, 200]));
        assert_eq!(picture.full(&key), Some([900, 600]));
        // Known to have a raw now, it's developed, by the other worker.
        picture.want(&key, &p, 900);
        let done = picture.done.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!((done.asked.kind, done.asked.long), (Kind::Develop, 900));
        assert!(done.image.is_none(), "it has no raw data");
    }

    #[test]
    fn a_preview_shows_until_its_developed_raw_comes() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let preview = take(&picture);
        assert_eq!(preview.kind, Kind::Load);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        picture.want(&a, &pa, 1000);
        let raw = take(&picture);
        assert_eq!((raw.kind, raw.long), (Kind::Develop, 1000));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture), "the raw is on its way");
        assert_eq!(size(&picture, &a), Some([400, 300]));
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
        assert!(lock(&picture.shared).making.is_empty());
    }

    #[test]
    fn zooming_a_raf_loads_its_whole_preview_while_the_raw_develops() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 100);
        let fit = take(&picture);
        finish_raf(&mut picture, fit, Some([100, 75]), Some(400));
        picture.want(&a, &pa, 1000);
        let (preview, raw) = (take(&picture), take(&picture));
        assert_eq!((preview.kind, preview.long), (Kind::Load, 400));
        assert_eq!((raw.kind, raw.long), (Kind::Develop, 1000));
        // The raw comes first, and the preview doesn't take its place.
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
    }

    #[test]
    fn a_raw_that_comes_after_zooming_out_is_dropped() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        picture.want(&a, &pa, 1000);
        let raw = take(&picture);
        // The raw on its way is far too big for this, so it doesn't count.
        picture.want(&a, &pa, 100);
        let fit = take(&picture);
        assert_eq!((fit.kind, fit.long), (Kind::Load, 100));
        finish_raf(&mut picture, fit, Some([100, 75]), Some(400));
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([100, 75]));
    }

    #[test]
    fn a_raw_that_wont_develop_leaves_the_preview_and_isnt_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        picture.want(&a, &pa, 1000);
        let raw = take(&picture);
        finish(&mut picture, raw, None);
        assert_eq!(size(&picture, &a), Some([400, 300]));
        picture.want(&a, &pa, 1000);
        assert!(!waiting(&picture));
        // Opened again, it's tried again.
        picture.clear();
        picture.want(&a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        picture.want(&a, &pa, 1000);
        assert_eq!(take(&picture).kind, Kind::Develop);
    }

    #[test]
    fn a_smaller_picture_that_comes_late_doesnt_replace_a_bigger_one() {
        let (a, pa) = fake("a");
        let mut picture = Picture::with_worker(&egui::Context::default(), false);
        picture.want(&a, &pa, 500);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([500, 375]));
        picture.want(&a, &pa, 200);
        let smaller = take(&picture);
        // Both are too small for this, so the bigger one stays until the right one comes.
        picture.want(&a, &pa, 1000);
        finish(&mut picture, smaller, Some([200, 150]));
        assert_eq!(size(&picture, &a), Some([500, 375]));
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
