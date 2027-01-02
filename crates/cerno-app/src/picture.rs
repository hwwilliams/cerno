//! Loads the pictures on screen and their neighbours' in the background, at the size of the space
//! they're shown in (D-02, D-97, D-107). Side by side has two on screen, and the other views one.
//!
//! Each frame, the view says which photos it wants, those on screen first. The ones not loaded
//! yet go in a queue, which is replaced each time, so stepping quickly never builds up a backlog.
//! Pictures no longer wanted are dropped, and so are those past the memory limit. A space that
//! grows loads the picture again, larger. Raws are developed by a worker of their own, since one
//! takes about a second. The photo's preview shows until its raw is ready (D-22).

use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, mpsc};
use std::thread::{self, JoinHandle};

use cerno_core::{
    MOST_CAMERA_PIXELS, MOST_PIXELS, Photo, Size, develop_picture, linked_drives, load_picture,
};
use eframe::{egui, egui_wgpu};

use crate::away::Routes;
use crate::clipped::{self, SeeThrough};
use crate::generations::Generations;
use crate::zoom_level::Unsharp;

/// The most memory the pictures take, though those on screen are always kept (D-107). A photo
/// from the X100VI takes 159 MB at 100%, and one from a GFX100 407 MB.
const MOST_BYTES: usize = 800 << 20;

/// The longest side Cerno asks the graphics card to hold in one texture. The long side of a 100 MP
/// camera JPEG is 11,648 px.
const MOST_TEXTURE_SIDE: u32 = 16_384;

/// How many pictures load at a time. Each takes a core, and up to about 150 MB while it loads, or
/// 750 MB for a 100 MP JPEG. A progressive one of that size takes up to about 1.4 GB, and those
/// decode one at a time.
const LOADERS: usize = 4;

/// The pictures of the photos on screen and their neighbours, loaded in the background.
pub struct Picture {
    ctx: egui::Context,
    shared: Arc<Shared>,
    /// Lets a test send what the worker would.
    #[cfg(test)]
    send: mpsc::Sender<Done>,
    done: mpsc::Receiver<Done>,
    /// The photos last asked for, and the size of each. Those on screen are first.
    wanted: Vec<(PathBuf, Size)>,
    /// How many of them are on screen.
    on_screen: usize,
    loaded: HashMap<PathBuf, Loaded>,
    /// The photos whose raw wouldn't develop, so it isn't tried again each frame.
    undevelopable: HashSet<PathBuf>,
    /// The size at 100% of each photo seen that has more than `MOST_PIXELS`, and the long side of
    /// its RAF's preview when a bigger picture comes from the raw. The guess in `bytes` would be
    /// short for one, so it would load and be dropped again and again.
    huge: HashMap<PathBuf, ((u32, u32), Option<u32>)>,
    /// The pictures being made whose photo's file may have become readable since. One that fails is
    /// tried again.
    retry: Vec<Asked>,
    /// Whether a raw is sharpened as it's developed (D-108).
    sharpen: bool,
    /// Leaves out the pictures asked for before the window started over or their photo turned
    /// or changed.
    generations: Generations,
    /// The first workers. Those of linked drives aren't waited for, since a drive may never answer.
    workers: Vec<JoinHandle<()>>,
}

/// A photo whose picture the view wants, and how big.
#[derive(Clone, Copy)]
pub struct Wanted<'a> {
    pub key: &'a Path,
    pub photo: &'a Photo,
    pub size: Size,
}

/// A photo's width and height at 100%, and the orientation it shows in.
pub type Shape = ((u32, u32), u16);

/// What the view shows for a photo's picture.
pub enum Shown<'a> {
    Loading,
    Ready(SeeThrough<'a>),
    /// The photo has no picture Cerno can load.
    Failed,
}

impl Shown<'_> {
    /// What a screen reader says for the picture of the photo called `name`.
    pub fn label(&self, name: &str) -> String {
        match self {
            Shown::Ready(_) => format!("Picture of {name}"),
            Shown::Loading => format!("Loading the picture of {name}"),
            Shown::Failed => format!("Can't show {name}"),
        }
    }
}

/// Has `setup` ask the graphics card for textures as big as it holds, up to `MOST_TEXTURE_SIDE`.
/// egui asks for 8192 px a side by itself, which is less than a 100 MP JPEG at 100% (#519).
pub fn ask_for_big_textures(setup: &mut egui_wgpu::WgpuSetup) {
    let egui_wgpu::WgpuSetup::CreateNew(setup) = setup else {
        return;
    };
    let describe = setup.device_descriptor.clone();
    setup.device_descriptor = Arc::new(move |adapter| {
        let mut descriptor = describe(adapter);
        let side = &mut descriptor.required_limits.max_texture_dimension_2d;
        *side = texture_side(*side, adapter.limits().max_texture_dimension_2d);
        descriptor
    });
}

/// The longest texture side to ask for, of a graphics card that holds `holds`, when egui asks for
/// `asked` by itself.
fn texture_side(asked: u32, holds: u32) -> u32 {
    holds.min(MOST_TEXTURE_SIDE).max(asked)
}

fn pixel_total((width, height): (u32, u32)) -> usize {
    (width as usize).saturating_mul(height as usize)
}

struct Shared {
    slot: Mutex<Slot>,
    wake: Condvar,
}

/// What a worker needs besides the slot. The workers of linked drives get a copy.
#[derive(Clone)]
struct Maker {
    shared: Arc<Shared>,
    send: mpsc::Sender<Done>,
    ctx: egui::Context,
    /// The workers each set of drives gets, one for each of these.
    kinds: Vec<Kind>,
}

#[derive(Default)]
struct Slot {
    /// The pictures to load. The next one is last.
    load: Vec<Job>,
    /// The raws to develop next, one at most for each set of workers.
    develop: Vec<Job>,
    /// The pictures being made, or made and not yet taken in by `poll`.
    making: Vec<Asked>,
    /// Which workers make each photo's pictures.
    routes: Routes,
    stop: bool,
}

/// How a picture is made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// From a JPEG: the camera's, or the RAF's preview.
    Load,
    /// From the raw of a photo with only a RAF.
    Develop,
}

/// A picture asked for: whose, how big, how it's made, and in which generation.
#[derive(Clone, PartialEq)]
struct Asked {
    key: PathBuf,
    size: Size,
    kind: Kind,
    /// Whether it's made from a raw that is sharpened.
    sharpen: bool,
    generation: u64,
}

impl Asked {
    /// Whether this picture will do for `other` too: the same one, at least as big, and not so
    /// big that it wouldn't serve (`Loaded::serves`). `loaded` is the photo's picture so far. With
    /// one, the photo's shape is known, so the sizes compare by the pixels they come to. Without
    /// one, they must do for any shape.
    fn covers(&self, other: &Asked, loaded: Option<&Loaded>) -> bool {
        let near_enough = |a: u32, b: u32| a >= b && a <= b.saturating_mul(2);
        let (size, least) = (self.size, other.size);
        self.key == other.key
            && self.kind == other.kind
            && self.sharpen == other.sharpen
            && self.generation == other.generation
            && match loaded.filter(|l| l.texture.is_some()) {
                Some(loaded) => {
                    // A load gives no more than the RAF's preview.
                    let preview = loaded.preview.filter(|_| self.kind == Kind::Load);
                    let long = |size: Size| size.long(loaded.full).min(preview.unwrap_or(u32::MAX));
                    near_enough(long(size), long(least))
                }
                None => {
                    (size.within.into_iter().zip(least.within)).all(|(a, b)| near_enough(a, b))
                        && (least.scale..=2.0 * least.scale).contains(&size.scale)
                }
            }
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
    /// With the clipped ones see-through.
    pixels: egui::ColorImage,
    /// The photo's width and height at 100%.
    full: (u32, u32),
    /// The long side of the RAF's preview, when more than that comes from the raw.
    preview: Option<u32>,
    /// The EXIF orientation it was turned by.
    orientation: u16,
    /// One file of the pair stood in for the other, which may not be read.
    stood_in: bool,
    /// The long side of the RAF's preview, which shows because the pair's JPEG wouldn't load.
    jpeg_failed: Option<u32>,
}

struct Loaded {
    /// The long side asked for, given the photo's shape. The picture is smaller when a file it's
    /// made from wouldn't load.
    long: u32,
    /// None when the picture failed.
    texture: Option<egui::TextureHandle>,
    /// The photo's width and height at 100%.
    full: (u32, u32),
    /// The long side of the RAF's preview, when more than that comes from the raw.
    preview: Option<u32>,
    /// The EXIF orientation it was turned by.
    orientation: u16,
    /// A picture of another size failed, so this one serves any size until the window starts
    /// over or the photo's file may be readable (`Picture::retry`), instead of the other being tried
    /// again each frame. An outdated raw doesn't serve, but its preview isn't tried again.
    settled: bool,
    /// Whether the raw it's developed from was sharpened. None when it's made from a JPEG.
    sharpened: Option<bool>,
    /// `sharpened` isn't what's wanted now, so it shows only until another picture comes.
    outdated: bool,
    /// The generation it was asked for in. One from before its photo turned or changed shows until the
    /// new one comes.
    generation: u64,
    /// One file of the pair stood in for the other, which may not be read. It loads again when that
    /// may have changed (`Picture::retry`).
    stood_in: bool,
    /// The long side of the RAF's preview, which shows because the pair's JPEG wouldn't load.
    jpeg_failed: Option<u32>,
}

impl Loaded {
    /// Whether this picture is as big as `long` px asks, or as big as it gets. A picture more
    /// than twice as big doesn't serve: the GPU draws one shrunk that far jagged, and a 100%
    /// picture left over from full view would hold on to a lot of its memory.
    fn serves(&self, long: u32) -> bool {
        let got = self.got();
        let big_enough = self.long >= long || got < self.long as usize;
        let fits = self.settled || (big_enough && got <= 2 * long as usize);
        self.texture.is_none() || (fits && !self.outdated)
    }

    /// Whether this picture, too small for `long` px, stays rather than give way to one of `load`
    /// px: it's the bigger of the two, and not far too big. `want` must not ask for a picture that
    /// `poll` would drop by this rule, or it would load again and again.
    fn outranks(&self, load: usize, long: u32) -> bool {
        !self.outdated && self.got() > load && self.got() <= 2 * long as usize
    }

    /// The picture's long side, in pixels.
    fn got(&self) -> usize {
        let size = self.texture.as_ref().map(|t| t.resolution());
        size.into_iter().flatten().max().unwrap_or(0)
    }
}

impl Picture {
    pub fn new(ctx: &egui::Context) -> Picture {
        let loaders = thread::available_parallelism().map_or(LOADERS, |n| n.get().min(LOADERS));
        let mut kinds = vec![Kind::Load; loaders];
        kinds.push(Kind::Develop);
        Picture::with_workers(ctx, kinds)
    }

    /// With a worker for each of `kinds`.
    pub(crate) fn with_workers(ctx: &egui::Context, kinds: Vec<Kind>) -> Picture {
        let shared = Arc::new(Shared {
            slot: Mutex::new(Slot::default()),
            wake: Condvar::new(),
        });
        let (send, done) = mpsc::channel();
        let maker = Maker {
            shared: shared.clone(),
            send: send.clone(),
            ctx: ctx.clone(),
            kinds,
        };
        let workers = maker.start(&[]);
        Picture {
            ctx: ctx.clone(),
            shared,
            #[cfg(test)]
            send,
            done,
            wanted: Vec::new(),
            on_screen: 0,
            loaded: HashMap::new(),
            undevelopable: HashSet::new(),
            huge: HashMap::new(),
            retry: Vec::new(),
            sharpen: true,
            generations: Generations::default(),
            workers,
        }
    }

    /// Takes in the pictures loaded since the last frame. Call it once a frame.
    pub fn poll(&mut self) {
        let done: Vec<Done> = self.done.try_iter().collect();
        if done.is_empty() {
            return;
        }
        // Taken out of `making` in the same call that takes them in, so `want` always sees one or
        // the other.
        let mut slot = lock(&self.shared);
        for Done { asked, .. } in &done {
            if let Some(i) = slot.making.iter().position(|a| a == asked) {
                slot.making.swap_remove(i);
            }
        }
        drop(slot);
        for Done { asked, image } in done {
            let mut again = false;
            if let Some(i) = self.retry.iter().position(|a| *a == asked) {
                self.retry.swap_remove(i);
                let Some(image) = &image else {
                    continue;
                };
                // A file may have been refused just before. This one shows until the next comes.
                again = image.stood_in;
            }
            // Asked for before the window started over or the photo turned or changed.
            if asked.generation != self.generations.of(&asked.key) {
                continue;
            }
            let Asked {
                key,
                size,
                kind,
                sharpen,
                generation,
            } = asked;
            if let Some(image) = &image
                && pixel_total(image.full) > MOST_PIXELS
            {
                self.huge.insert(key.clone(), (image.full, image.preview));
            }
            if image.is_none() && kind == Kind::Develop {
                // The preview stays, and is all there is.
                self.undevelopable.insert(key);
                continue;
            }
            // Developed before the choice changed.
            if kind == Kind::Develop && sharpen != self.sharpen {
                continue;
            }
            // A photo stepped away from.
            let Some(wanted) = self.wanted.iter().find(|w| w.0 == key).map(|w| w.1) else {
                continue;
            };
            let shown = self.loaded.get_mut(&key);
            let shown = shown.filter(|l| l.texture.is_some() && l.generation == generation);
            let Some(image) = image else {
                match shown {
                    // A picture of another size that failed leaves the one shown, now as good
                    // as it gets.
                    Some(shown) => shown.settled = true,
                    None => {
                        let failed = Loaded {
                            long: 0,
                            texture: None,
                            full: (0, 0),
                            preview: None,
                            orientation: 1,
                            settled: false,
                            sharpened: None,
                            outdated: false,
                            generation,
                            stood_in: false,
                            jpeg_failed: None,
                        };
                        self.loaded.insert(key, failed);
                    }
                }
                continue;
            };
            // A photo of another size than before has changed on disk, so the new picture shows.
            let shown = shown.filter(|l| l.full == image.full);
            let wanted = wanted.long(image.full);
            // The one shown stays if it serves the size asked for since, as when the view went
            // back to its old size before the new picture came. It also stays if the new one
            // wouldn't serve, for being far too big or a raw where the preview is enough, or if
            // both are too small and it's the bigger. A raw also stays over a smaller preview when
            // `want` asks for the right raw next.
            let most = 2 * wanted as usize;
            let got = image.pixels.resolution().into_iter().max().unwrap_or(0);
            let raw_for_nothing =
                kind == Kind::Develop && image.preview.is_some_and(|p| wanted <= p);
            let raw_next = kind == Kind::Load
                && image.preview.is_some_and(|p| wanted > p)
                && (self.wanted.iter().take(self.on_screen)).any(|w| w.0 == key)
                && !self.undevelopable.contains(&key);
            if shown.is_some_and(|l| {
                l.serves(wanted)
                    || got > most
                    || raw_for_nothing
                    || l.outranks(got, wanted)
                    || (raw_next && l.got() > got)
            }) {
                continue;
            }
            // A preview counts as asked for at its own size at most, so the raw can follow it.
            let long = size.long(image.full);
            let long = match (kind, image.preview) {
                (Kind::Load, Some(preview)) => long.min(preview),
                _ => long,
            };
            let texture = self.ctx.load_texture(
                format!("picture {}", key.display()),
                image.pixels,
                egui::TextureOptions::LINEAR,
            );
            let loaded = Loaded {
                long,
                texture: Some(texture),
                full: image.full,
                preview: image.preview,
                orientation: image.orientation,
                settled: false,
                sharpened: (kind == Kind::Develop).then_some(sharpen),
                outdated: false,
                generation,
                stood_in: image.stood_in,
                jpeg_failed: image.jpeg_failed,
            };
            if again {
                self.generations.change_uncached(&key);
            }
            self.loaded.insert(key, loaded);
        }
    }

    /// Asks for the pictures of `photos`. The first ones, as many as are `on_screen`, start with the
    /// current photo. The others follow by how soon they're needed. Loads each one unless the one
    /// loaded already serves, or one that will is on its way. Drops the pictures of all other photos,
    /// and stops before the first photo off screen that would take the pictures past `MOST_BYTES`.
    /// Each photo comes once.
    ///
    /// When a photo on screen has only a RAF and is wanted bigger than its preview, it gets the
    /// preview first and then its developed raw. The others get no more than the preview.
    pub fn want(&mut self, photos: &[Wanted], on_screen: usize) {
        // No bigger than the GPU can hold in one texture.
        let most = self.ctx.input(|i| i.max_texture_side);
        let most = u32::try_from(most).unwrap_or(u32::MAX).max(1);
        self.wanted.clear();
        self.on_screen = on_screen;
        let mut bytes = 0_usize;
        for (i, &Wanted { key, size, .. }) in photos.iter().enumerate() {
            let within = size.within.map(|side| side.clamp(1, most));
            let size = Size { within, ..size };
            bytes = bytes.saturating_add(self.bytes(key, size, i < on_screen));
            if bytes > MOST_BYTES && i >= on_screen {
                break;
            }
            self.wanted.push((key.to_path_buf(), size));
        }
        let wanted = &self.wanted;
        self.loaded
            .retain(|key, _| wanted.iter().any(|w| w.0 == *key));

        // Locked throughout, so a worker can't take a waiting job after it's looked for in
        // `making`, and load it twice.
        let mut slot = lock(&self.shared);
        let slot = &mut *slot;
        slot.load.clear();
        slot.develop.clear();
        // The workers of the photos on screen with no picture yet. Such a photo's raw goes before
        // those of the photos after it that the same workers make.
        let mut waits: Vec<Vec<PathBuf>> = Vec::new();
        for (i, (&Wanted { key, photo, .. }, &(_, size))) in photos.iter().zip(wanted).enumerate() {
            let Some(loaded) = self.up_to_date(key) else {
                waits.push(slot.routes.of(key).to_vec());
                slot.load
                    .extend(self.job(slot, key, photo, size, Kind::Load));
                continue;
            };
            let long = size.long(loaded.full);
            if loaded.serves(long) {
                continue;
            }
            // The preview's long side, when more than that is wanted.
            let raw_past = loaded.preview.filter(|&p| long > p);
            let load = raw_past.unwrap_or(long);
            let develop = i < on_screen && raw_past.is_some() && !self.undevelopable.contains(key);
            // A raw already developed stays when it's better than the preview. A far bigger or
            // outdated one does too when the right one is coming, since the preview would only
            // take its place for a moment. An outdated one stays too when its preview won't load.
            let stays = loaded.serves(load)
                || loaded.settled
                || loaded.outranks(load as usize, long)
                || (develop && loaded.got() > load as usize);
            if !stays {
                let job = self.job(slot, key, photo, Size::long_side(load), Kind::Load);
                slot.load.extend(job);
            }
            // One at a time, the current photo's first. A frame after that has begun asks for the
            // other. A linked drive has a developer of its own, so its raw holds up no other.
            let route = slot.routes.of(key);
            let taken = waits.iter().any(|waits| waits == route)
                || (slot.develop.iter()).any(|job| slot.routes.of(&job.asked.key) == route);
            if develop && !taken {
                let job = self.job(slot, key, photo, Size::long_side(long), Kind::Develop);
                slot.develop.extend(job);
            }
        }
        slot.load.reverse();
        if !slot.load.is_empty() || !slot.develop.is_empty() {
            self.shared.wake.notify_all();
        }
    }

    /// The memory `key`'s picture takes at `size`. One that serves already counts as it is. Until
    /// its shape is known it counts as filling the space, up to `MOST_PIXELS`. One seen before with
    /// more than that counts by its own size.
    fn bytes(&self, key: &Path, size: Size, on_screen: bool) -> usize {
        let pixels = |[width, height]: [usize; 2]| width.saturating_mul(height);
        // The pixels of a picture `load` px on its long side, of a photo `full` in size.
        let at = |(width, height): (u32, u32), load: usize| {
            let (width, height) = (width as usize, height as usize);
            let full = width.max(height).max(1);
            pixels([width * load / full, height * load / full])
        };
        // Off screen no raw is developed, and one that wouldn't develop isn't tried again. Either
        // way, the photo gets no more than its preview.
        let by_preview = !on_screen || self.undevelopable.contains(key);
        let pixels = match self.loaded.get(key) {
            None => match self.huge.get(key) {
                Some(&(full, preview)) => {
                    let long = size.long(full);
                    let preview = preview.filter(|_| by_preview);
                    at(full, long.min(preview.unwrap_or(long)) as usize)
                }
                None => pixels(size.within.map(|side| side as usize)).min(MOST_PIXELS),
            },
            Some(loaded) => match &loaded.texture {
                None => 0,
                Some(texture) => {
                    let long = size.long(loaded.full);
                    // It may keep a raw it has already, which is bigger than the preview.
                    let preview = loaded.preview.filter(|_| by_preview);
                    let load = long.min(preview.unwrap_or(long)) as usize;
                    if loaded.serves(long) || (by_preview && loaded.outranks(load, long)) {
                        pixels(texture.resolution())
                    } else {
                        at(loaded.full, load)
                    }
                }
            },
        };
        pixels.saturating_mul(4)
    }

    /// The photo's picture, unless the photo turned or changed since. What's known of that one's shape
    /// is out of date too.
    fn up_to_date(&self, key: &Path) -> Option<&Loaded> {
        let generation = self.generations.of(key);
        (self.loaded.get(key)).filter(|loaded| loaded.generation == generation)
    }

    /// The job for a picture, unless one that will do is on its way.
    fn job(&self, slot: &Slot, key: &Path, photo: &Photo, size: Size, kind: Kind) -> Option<Job> {
        let asked = Asked {
            key: key.to_path_buf(),
            size,
            kind,
            sharpen: kind == Kind::Develop && self.sharpen,
            generation: self.generations.of(key),
        };
        let loaded = self.up_to_date(key);
        let making = slot.making.iter().any(|a| a.covers(&asked, loaded));
        (!making).then(|| Job {
            asked,
            photo: photo.clone(),
        })
    }

    /// The photo's width and height at 100%, by its key, once a picture of it has loaded.
    pub fn full(&self, key: &Path) -> Option<(u32, u32)> {
        let loaded = self.loaded.get(key)?;
        loaded.texture.is_some().then_some(loaded.full)
    }

    /// Why the photo's picture can't show sharp at `scale` of 100%, by its key. None when it can,
    /// and while a sharper one may still come. A JPEG that wouldn't load is the reason from the size
    /// of the preview that stands in for it, up.
    pub fn unsharp(&self, key: &Path, scale: f32) -> Option<Unsharp> {
        let loaded = self.loaded.get(key)?;
        let zoomed = Size {
            within: [u32::MAX; 2],
            scale,
        };
        let needed = zoomed.long(loaded.full);
        let most = self.ctx.input(|i| i.max_texture_side);
        let short = loaded.got() < needed as usize;
        // Past what Cerno decodes, a smaller picture comes, and then no other.
        let past_decoding =
            pixel_total(loaded.full) > MOST_CAMERA_PIXELS && loaded.serves(needed) && short;
        // A raw that wouldn't develop leaves its preview, or a smaller raw developed before.
        let raw_failed = self.undevelopable.contains(key)
            && loaded.preview.is_some_and(|preview| needed > preview)
            && short;
        if needed as usize > most || past_decoding {
            Some(Unsharp::TooBig)
        } else if loaded.jpeg_failed.is_some_and(|preview| needed >= preview) {
            Some(Unsharp::JpegFailed)
        } else {
            raw_failed.then_some(Unsharp::RawFailed)
        }
    }

    /// The long side of the preview in the photo's RAF, by its key, when a bigger picture comes from the raw.
    pub fn preview(&self, key: &Path) -> Option<u32> {
        self.loaded.get(key)?.preview
    }

    /// The photo's width and height at 100% and the orientation it shows in, by its key, once a picture
    /// of it has loaded. A place on the photo stays the same while these do.
    pub fn shape(&self, key: &Path) -> Option<Shape> {
        Some((self.full(key)?, self.orientation(key)?))
    }

    /// The EXIF orientation the photo's picture was turned by, by its key, once one has loaded.
    pub fn orientation(&self, key: &Path) -> Option<u16> {
        let loaded = self.loaded.get(key)?;
        loaded.texture.is_some().then_some(loaded.orientation)
    }

    /// Whether the picture shown is from before its photo turned or changed, so the new one is still to
    /// come.
    pub fn is_outdated(&self, key: &Path) -> bool {
        self.loaded.contains_key(key) && self.up_to_date(key).is_none()
    }

    /// The photo's picture, by its key. One that failed before the photo changed is tried again.
    pub fn get(&self, key: &Path) -> Shown<'_> {
        match self.loaded.get(key).map(|loaded| &loaded.texture) {
            Some(Some(texture)) => Shown::Ready(SeeThrough(texture)),
            Some(None) if self.up_to_date(key).is_some() => Shown::Failed,
            _ => Shown::Loading,
        }
    }

    /// Whether a raw is sharpened as it's developed.
    #[cfg(test)]
    pub(crate) fn sharpens_raws(&self) -> bool {
        self.sharpen
    }

    /// Whether no picture waits for a worker or is being made.
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        let slot = lock(&self.shared);
        slot.load.is_empty() && slot.develop.is_empty() && slot.making.is_empty()
    }

    /// Sets whether a raw is sharpened as it's developed. When that changes, a developed raw stays
    /// until that of a photo on screen is made again, or a neighbour's preview has loaded. The pictures
    /// made from JPEGs stay.
    pub fn sharpen_raws(&mut self, sharpen: bool) {
        if self.sharpen == sharpen {
            return;
        }
        self.sharpen = sharpen;
        for loaded in self.loaded.values_mut() {
            loaded.outdated = loaded.sharpened.is_some_and(|s| s != sharpen);
        }
        lock(&self.shared).develop.clear();
        // The next frame asks for them.
        self.ctx.request_repaint();
    }

    /// Starts over, for a folder opened again, so a photo changed since shows as it is now.
    pub fn clear(&mut self) {
        self.wanted.clear();
        self.loaded.clear();
        self.undevelopable.clear();
        self.huge.clear();
        self.generations.start_over();
        let mut slot = lock(&self.shared);
        slot.load.clear();
        slot.develop.clear();
        slot.routes.clear();
    }

    /// Has the picture of a photo that turned or changed load again when it's next asked for. The one
    /// from before shows until the new one comes.
    pub fn renew(&mut self, key: &Path) {
        self.undevelopable.remove(key);
        self.huge.remove(key);
        self.generations.change_uncached(key);
        let mut slot = lock(&self.shared);
        // One that waits is of the photo as it was. The next frame asks again.
        slot.load.retain(|job| job.asked.key != key);
        slot.develop.retain(|job| job.asked.key != key);
        slot.routes.forget(key);
    }

    /// Whether it's known which workers make the photo's pictures, for a test.
    #[cfg(test)]
    pub(crate) fn knows_route(&self, key: &Path) -> bool {
        lock(&self.shared).routes.knows(key)
    }

    /// Has a worker look again where the photo's links lead, since its sidecar may be another now.
    pub fn reroute(&mut self, key: &Path) {
        lock(&self.shared).routes.forget(key);
    }

    /// Has a picture that failed load again when it's next asked for, since the photo's file may be
    /// readable now. One that shows stays, and only what failed for it is tried again. One that a pair's
    /// other file stood in for shows until it's loaded again.
    pub fn retry(&mut self, key: &Path) {
        self.undevelopable.remove(key);
        if let Some(loaded) = self.loaded.get_mut(key) {
            loaded.settled = false;
            if loaded.stood_in {
                self.generations.change_uncached(key);
            }
            if loaded.texture.is_none() {
                self.loaded.remove(key);
            }
        }
        // They may have been refused just before.
        for asked in lock(&self.shared).making.iter().filter(|a| a.key == key) {
            if !self.retry.contains(asked) {
                self.retry.push(asked.clone());
            }
        }
    }
}

impl Drop for Picture {
    fn drop(&mut self) {
        {
            let mut slot = lock(&self.shared);
            slot.stop = true;
            slot.load.clear();
            slot.develop.clear();
        }
        self.shared.wake.notify_all();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

impl Maker {
    /// Starts workers for the photos with links to `drives`, or for the others when there are none.
    fn start(&self, drives: &[PathBuf]) -> Vec<JoinHandle<()>> {
        let start = |&kind: &Kind| {
            let (maker, drives) = (self.clone(), drives.to_vec());
            thread::Builder::new()
                .name(format!("pictures, {kind:?}"))
                .spawn(move || maker.work(kind, &drives))
        };
        let spawned = self.kinds.iter().map(start);
        spawned
            .filter_map(|worker| {
                worker
                    .inspect_err(|error| log::warn!("No thread for pictures: {error}"))
                    .ok()
            })
            .collect()
    }

    /// A worker: makes the next waiting picture of its `kind` for the photos of `drives`, until the
    /// window stops.
    fn work(&self, kind: Kind, drives: &[PathBuf]) {
        let shared = &self.shared;
        loop {
            let job = {
                let mut slot = lock(shared);
                loop {
                    if slot.stop {
                        return;
                    }
                    let mine = |job: &Job| slot.routes.takes(drives, &job.asked.key);
                    let found = match kind {
                        // The next one is last.
                        Kind::Load => slot.load.iter().enumerate().rfind(|(_, job)| mine(job)),
                        Kind::Develop => slot.develop.iter().enumerate().find(|(_, job)| mine(job)),
                    };
                    let Some((at, job)) = found else {
                        slot = shared.wake.wait(slot).unwrap_or_else(|e| e.into_inner());
                        continue;
                    };
                    if drives.is_empty() && !slot.routes.knows(&job.asked.key) {
                        let (key, photo) = (job.asked.key.clone(), job.photo.clone());
                        let claim = slot.routes.claim(key.clone());
                        // Off the lock, since the photo's own folder may be slow.
                        drop(slot);
                        let linked = linked_drives(&photo);
                        slot = lock(shared);
                        if slot.routes.learn(&key, claim, &linked) {
                            self.start(&linked);
                        }
                        if !linked.is_empty() {
                            shared.wake.notify_all();
                        }
                        continue;
                    }
                    let job = match kind {
                        Kind::Load => slot.load.remove(at),
                        Kind::Develop => slot.develop.remove(at),
                    };
                    slot.making.push(job.asked.clone());
                    break job;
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
            if self.send.send(done).is_err() {
                return;
            }
            self.ctx.request_repaint();
        }
    }
}

fn image(job: &Job) -> Option<Image> {
    let wanted = job.asked.size;
    let picture = match job.asked.kind {
        Kind::Load => load_picture(&job.photo, wanted),
        Kind::Develop => develop_picture(&job.photo, wanted, job.asked.sharpen),
    }
    .ok()?;
    let size = [picture.rgb.width as usize, picture.rgb.height as usize];
    Some(Image {
        pixels: clipped::see_through(size, &picture.rgb.pixels),
        full: picture.full,
        preview: picture.preview,
        orientation: picture.orientation,
        stood_in: picture.stood_in,
        jpeg_failed: picture.jpeg_failed,
    })
}

fn lock(shared: &Shared) -> MutexGuard<'_, Slot> {
    // The slot is whole between any two lines that change it, so a panic leaves it usable.
    shared.slot.lock().unwrap_or_else(|e| e.into_inner())
}

/// A context where a texture can be `side` px a side, as on a graphics card that holds that much.
#[cfg(test)]
pub(crate) fn context_with_textures(side: usize) -> egui::Context {
    let ctx = egui::Context::default();
    ctx.begin_pass(egui::RawInput {
        max_texture_side: Some(side),
        ..Default::default()
    });
    ctx.end_pass().textures_delta.clear();
    ctx
}

#[cfg(test)]
mod tests {

    use super::*;
    use cerno_core::test_drives::Drive;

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
        let mut size = None;
        crate::waits::until_true("the picture", || {
            picture.poll();
            size = match picture.get(key) {
                Shown::Ready(t) => Some(t.resolution()),
                Shown::Failed => None,
                Shown::Loading => return false,
            };
            true
        });
        size
    }

    /// A photo whose JPEG is a link into a drive of its own, and one with its JPEG in its folder.
    fn linked() -> (Drive, tempfile::TempDir, (PathBuf, Photo), (PathBuf, Photo)) {
        let tmp = tempfile::tempdir().unwrap();
        let away = tmp.path().join("away");
        std::fs::create_dir(&away).unwrap();
        let (link, _) = photo(tmp.path(), "linked", 30, 20);
        let target = away.join("a.jpg");
        crate::away::tests::link_away(&link, &target);
        let linked = (link.clone(), cerno_core::pair([link]).remove(0));
        let local = photo(tmp.path(), "local", 30, 20);
        (Drive::at(&away), tmp, linked, local)
    }

    #[test]
    fn a_linked_drive_that_doesnt_answer_holds_up_no_other_picture() {
        let mut picture = Picture::with_workers(&egui::Context::default(), vec![Kind::Load]);
        let (nas, _tmp, linked, local) = linked();
        nas.stop();
        let wanted = [(&linked.0, &linked.1), (&local.0, &local.1)].map(|(key, photo)| Wanted {
            key,
            photo,
            size: px(100),
        });
        crate::waits::until_true("the picture of the local photo", || {
            picture.poll();
            picture.want(&wanted, 1);
            matches!(picture.get(&local.0), Shown::Ready(_))
        });
        assert!(matches!(picture.get(&linked.0), Shown::Loading));
        // Nor does closing wait for the drive.
        crate::waits::until_dropped(picture, "it waits for the drive");
    }

    #[test]
    fn a_raw_on_a_linked_drive_that_doesnt_answer_holds_up_no_other_raw() {
        let picture = Picture::with_workers(&egui::Context::default(), vec![Kind::Develop]);
        let (nas, _tmp, linked, local) = linked();
        nas.stop();
        // As `want` asks. Neither has a raw, so each fails once it's tried.
        let ask = |(key, photo): &(PathBuf, Photo)| {
            let asked = Asked {
                key: key.clone(),
                size: px(100),
                kind: Kind::Develop,
                sharpen: false,
                generation: 0,
            };
            let photo = photo.clone();
            lock(&picture.shared).develop.push(Job { asked, photo });
            picture.shared.wake.notify_all();
        };
        ask(&linked);
        crate::waits::until_true("the development of the linked raw", || nas.waiting() > 0);
        ask(&local);
        let done = picture.done.recv_timeout(crate::waits::PATIENCE).unwrap();
        assert_eq!(done.asked.key, local.0);
        nas.start();
    }

    #[test]
    fn a_changed_photo_has_its_links_looked_at_again() {
        let mut picture = Picture::with_workers(&egui::Context::default(), vec![Kind::Load]);
        let (_nas, _tmp, linked, local) = linked();
        let keys = [&linked.0, &local.0];
        for (key, photo) in [&linked, &local] {
            want(&mut picture, key, photo, 100);
            wait(&mut picture, key);
        }
        let known = |picture: &Picture| keys.map(|key| lock(&picture.shared).routes.knows(key));
        assert_eq!(known(&picture), [true, true]);
        picture.renew(&linked.0);
        assert_eq!(known(&picture), [false, true]);
        picture.clear();
        assert_eq!(known(&picture), [false, false]);
    }

    #[test]
    fn a_picture_on_a_linked_drive_loads_once_it_answers() {
        let mut picture = Picture::with_workers(&egui::Context::default(), vec![Kind::Load]);
        let (nas, _tmp, linked, _) = linked();
        nas.stop();
        let wanted = [Wanted {
            key: &linked.0,
            photo: &linked.1,
            size: px(100),
        }];
        picture.want(&wanted, 1);
        crate::waits::until_true("the read of the linked picture", || nas.waiting() > 0);
        nas.start();
        assert_eq!(wait(&mut picture, &linked.0), Some([30, 20]));
    }

    /// Pictures with no workers, so a test does their work.
    fn idle() -> Picture {
        Picture::with_workers(&egui::Context::default(), Vec::new())
    }

    fn px(long: u32) -> Size {
        Size::long_side(long)
    }

    /// Asks for one photo alone.
    fn want(picture: &mut Picture, key: &Path, photo: &Photo, long: u32) {
        let size = px(long);
        picture.want(&[Wanted { key, photo, size }], 1);
    }

    /// Asks for all these photos, the first as the current one, at `long` px.
    fn want_all(picture: &mut Picture, photos: &[(PathBuf, Photo)], long: u32) {
        want_with(picture, photos, long, 1);
    }

    /// The same, with this many of them on screen.
    fn want_with(picture: &mut Picture, photos: &[(PathBuf, Photo)], long: u32, on_screen: usize) {
        let size = px(long);
        let wanted: Vec<_> = photos
            .iter()
            .map(|(key, photo)| Wanted { key, photo, size })
            .collect();
        picture.want(&wanted, on_screen);
    }

    /// Whether a picture is waiting for a worker.
    fn waiting(picture: &Picture) -> bool {
        let slot = lock(&picture.shared);
        !slot.load.is_empty() || !slot.develop.is_empty()
    }

    /// Does what a worker does when it takes the waiting job, and gives what it asks for.
    fn take(picture: &Picture) -> Asked {
        let mut slot = lock(&picture.shared);
        let job = slot.load.pop().or_else(|| slot.develop.pop());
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
        finish_of(picture, asked, size, (4000, 3000), preview);
    }

    /// The same, for a photo that's `full` in size at 100%.
    fn finish_of(
        picture: &mut Picture,
        asked: Asked,
        size: Option<[usize; 2]>,
        full: (u32, u32),
        preview: Option<u32>,
    ) {
        let image = size.map(|s| Image {
            pixels: egui::ColorImage::filled(s, egui::Color32::RED),
            full,
            preview,
            orientation: 1,
            stood_in: false,
            jpeg_failed: None,
        });
        picture.send.send(Done { asked, image }).unwrap();
        picture.poll();
    }

    /// The same, for a photo whose developed raw is past the memory limit by itself.
    fn finish_huge(picture: &mut Picture, asked: Asked) {
        finish_of(picture, asked, Some([4, 4]), (30_000, 30_000), Some(4));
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
        want(&mut picture, &key, &p, 100);
        assert_eq!(wait(&mut picture, &key), Some([100, 50]));
        assert_eq!(picture.full(&key), Some((400, 200)), "its size at 100%");
    }

    #[test]
    fn the_full_size_is_known_only_for_a_loaded_picture() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        assert_eq!(picture.full(&a), None, "still loading");
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        assert_eq!(picture.full(&a), Some((4000, 3000)));
        assert_eq!(picture.full(&b), None, "another photo's");
        want(&mut picture, &b, &pb, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert_eq!(picture.full(&b), None, "it failed");
    }

    #[test]
    fn textures_are_asked_for_as_big_as_the_graphics_card_holds() {
        assert_eq!(texture_side(8192, 32_768), 16_384);
        assert_eq!(texture_side(8192, 16_384), 16_384);
        assert_eq!(texture_side(8192, 11_000), 11_000);
        // Never less than egui asks for by itself, which a card below it refuses either way.
        assert_eq!(texture_side(8192, 4096), 8192);
    }

    #[test]
    fn a_photo_is_too_big_when_the_zoom_wants_more_than_can_be_held() {
        let (a, pa) = fake("a");
        // Textures here go up to 2048 px.
        let mut picture = idle();
        assert_eq!(picture.unsharp(&a, 1.0), None, "nothing loaded");
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        // 4000 × 3000 at 100%.
        assert_eq!(picture.unsharp(&a, 1.0), Some(Unsharp::TooBig));
        assert_eq!(picture.unsharp(&a, 8.0), Some(Unsharp::TooBig));
        assert_eq!(picture.unsharp(&a, 0.5), None);

        // 30,000 px square, which is more than Cerno decodes, and a card that holds 16,384 px.
        let mut picture = idle_with_textures(16_384);
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish_of(
            &mut picture,
            asked,
            Some([100, 100]),
            (30_000, 30_000),
            None,
        );
        assert_eq!(
            picture.unsharp(&a, 1.0),
            Some(Unsharp::TooBig),
            "past a texture"
        );
        assert_eq!(
            picture.unsharp(&a, 0.5),
            None,
            "the sharper one is still to come"
        );
        // It won't load, so the small one is all there is.
        want(&mut picture, &a, &pa, 15_000);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert_eq!(
            picture.unsharp(&a, 0.5),
            Some(Unsharp::TooBig),
            "past decoding"
        );
        assert_eq!(picture.unsharp(&a, 0.003), None, "sharp enough");
    }

    #[test]
    fn a_huge_photo_seen_before_counts_by_its_own_size() {
        let (a, pa) = fake("a");
        let mut picture = idle_with_textures(16_384);
        let zoomed = px(16_384);
        assert_eq!(picture.bytes(&a, zoomed, false), MOST_PIXELS * 4, "a guess");
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish_of(&mut picture, asked, Some([4, 4]), (30_000, 30_000), None);
        // Dropped, as past the memory limit.
        picture.want(&[], 0);
        assert_eq!(picture.bytes(&a, zoomed, false), 16_384 * 16_384 * 4);
        assert_eq!(picture.bytes(&a, px(100), false), 100 * 100 * 4);
        // A 100 MP photo is past the guess too, though Cerno can load it whole.
        let (b, pb) = fake("b");
        want(&mut picture, &b, &pb, 100);
        let asked = take(&picture);
        finish_of(&mut picture, asked, Some([4, 3]), (11_648, 8736), None);
        picture.want(&[], 0);
        assert_eq!(picture.bytes(&b, zoomed, false), 11_648 * 8736 * 4);
        // A 100 MP raw without a JPEG gets only its preview until it's on screen.
        let (c, pc) = fake("c");
        want(&mut picture, &c, &pc, 100);
        let asked = take(&picture);
        finish_of(
            &mut picture,
            asked,
            Some([4, 3]),
            (11_648, 8736),
            Some(4000),
        );
        picture.want(&[], 0);
        assert_eq!(picture.bytes(&c, zoomed, false), 4000 * 3000 * 4);
        assert_eq!(picture.bytes(&c, zoomed, true), 11_648 * 8736 * 4);
        // The file may hold another photo now.
        picture.renew(&a);
        assert_eq!(picture.bytes(&a, zoomed, false), MOST_PIXELS * 4);
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish_huge(&mut picture, asked);
        picture.clear();
        assert_eq!(picture.bytes(&a, zoomed, false), MOST_PIXELS * 4);
    }

    #[test]
    fn a_picture_is_never_asked_for_bigger_than_a_texture_can_be() {
        let (a, pa) = fake("a");
        let ctx = egui::Context::default();
        let most = ctx.input(|i| i.max_texture_side) as u32;
        let mut picture = Picture::with_workers(&ctx, Vec::new());
        want(&mut picture, &a, &pa, most * 4);
        assert_eq!(take(&picture).size, px(most));
    }

    #[test]
    fn a_picture_that_wont_load_fails() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("junk.jpg");
        std::fs::write(&path, b"not a jpeg").unwrap();
        let p = cerno_core::pair([path.clone()]).remove(0);
        let mut picture = Picture::new(&egui::Context::default());
        want(&mut picture, &path, &p, 100);
        assert_eq!(wait(&mut picture, &path), None);
    }

    #[test]
    fn a_bigger_space_loads_it_again_and_a_smaller_one_doesnt() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 50]));
        want(&mut picture, &a, &pa, 80);
        assert!(!waiting(&picture));
        want(&mut picture, &a, &pa, 200);
        let bigger = take(&picture);
        assert_eq!(bigger.size, px(200));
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
        want(&mut picture, &key, &p, 900);
        assert_eq!(wait(&mut picture, &key), Some([300, 200]));
        assert_eq!(picture.full(&key), Some((900, 600)));
        // Known to have a raw now, it's developed, by the other worker.
        want(&mut picture, &key, &p, 900);
        let done = picture.done.recv_timeout(crate::waits::PATIENCE).unwrap();
        assert_eq!((done.asked.kind, done.asked.size), (Kind::Develop, px(900)));
        assert!(done.image.is_none(), "it has no raw data");
    }

    #[test]
    fn a_preview_shows_until_its_developed_raw_comes() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let preview = take(&picture);
        assert_eq!(preview.kind, Kind::Load);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        want(&mut picture, &a, &pa, 1000);
        let raw = take(&picture);
        assert_eq!((raw.kind, raw.size), (Kind::Develop, px(1000)));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture), "the raw is on its way");
        assert_eq!(size(&picture, &a), Some([400, 300]));
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
        assert!(lock(&picture.shared).making.is_empty());
    }

    #[test]
    fn zooming_a_raf_loads_its_whole_preview_while_the_raw_develops() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let fit = take(&picture);
        finish_raf(&mut picture, fit, Some([100, 75]), Some(400));
        want(&mut picture, &a, &pa, 1000);
        let (preview, raw) = (take(&picture), take(&picture));
        assert_eq!((preview.kind, preview.size), (Kind::Load, px(400)));
        assert_eq!((raw.kind, raw.size), (Kind::Develop, px(1000)));
        // The raw comes first, and the preview doesn't take its place.
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
    }

    #[test]
    fn a_raw_that_comes_after_zooming_out_is_dropped() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        want(&mut picture, &a, &pa, 1000);
        let raw = take(&picture);
        // The raw on its way is far too big for this, so it doesn't count.
        want(&mut picture, &a, &pa, 100);
        let fit = take(&picture);
        assert_eq!((fit.kind, fit.size), (Kind::Load, px(100)));
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        finish_raf(&mut picture, fit, Some([100, 75]), Some(400));
        assert_eq!(size(&picture, &a), Some([100, 75]));
    }

    #[test]
    fn a_picture_that_comes_late_doesnt_replace_one_that_serves() {
        let (a, pa) = fake("a");
        // Zoomed in a little and back out: the one shown still fits exactly.
        let mut picture = idle();
        want(&mut picture, &a, &pa, 400);
        let fit = take(&picture);
        finish(&mut picture, fit, Some([400, 300]));
        want(&mut picture, &a, &pa, 700);
        let bigger = take(&picture);
        want(&mut picture, &a, &pa, 400);
        finish(&mut picture, bigger, Some([700, 525]));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        // The same with a smaller one, which comes after the space grew back.
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let fit = take(&picture);
        finish(&mut picture, fit, Some([1000, 750]));
        want(&mut picture, &a, &pa, 400);
        let smaller = take(&picture);
        want(&mut picture, &a, &pa, 1000);
        finish(&mut picture, smaller, Some([400, 300]));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
        // The same with a raw, where the preview is enough again, though it's a little small.
        let mut picture = idle();
        want(&mut picture, &a, &pa, 300);
        let fit = take(&picture);
        finish_raf(&mut picture, fit, Some([300, 225]), Some(400));
        want(&mut picture, &a, &pa, 700);
        let (_preview, raw) = (take(&picture), take(&picture));
        want(&mut picture, &a, &pa, 380);
        finish_raf(&mut picture, raw, Some([700, 525]), Some(400));
        assert_eq!(size(&picture, &a), Some([300, 225]));
    }

    #[test]
    fn a_small_photo_loaded_twice_at_once_isnt_loaded_a_third_time() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 400);
        let first = take(&picture);
        want(&mut picture, &a, &pa, 1000);
        let second = take(&picture);
        // They come the other way round, and the photo is no bigger than 400.
        finish(&mut picture, second, Some([400, 300]));
        finish(&mut picture, first, Some([400, 300]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn zooming_out_of_a_raw_keeps_it_until_the_smaller_one_comes() {
        let (a, pa) = fake("a");
        let mut picture = developed(&a, &pa, 2000);
        // More than the preview holds, and less than half the raw.
        want(&mut picture, &a, &pa, 700);
        let smaller = take(&picture);
        assert_eq!((smaller.kind, smaller.size), (Kind::Develop, px(700)));
        assert!(!waiting(&picture), "the preview would be a step down");
    }

    #[test]
    fn a_neighbour_keeps_a_raw_better_than_its_preview_and_counts_it() {
        let photos = ["a", "b"].map(fake);
        let [(a, pa), (b, pb)] = &photos;
        let mut picture = developed(a, pa, 1000);
        // On to b, zoomed in further. a's raw is too small for that, and its preview smaller.
        let near = |long| {
            let size = px(long);
            [
                Wanted {
                    key: b,
                    photo: pb,
                    size,
                },
                Wanted {
                    key: a,
                    photo: pa,
                    size,
                },
            ]
        };
        picture.want(&near(1500), 1);
        assert_eq!(&take(&picture).key, b);
        assert!(!waiting(&picture), "a's preview would be dropped");
        assert_eq!(picture.bytes(a, px(1500), false), 1000 * 750 * 4);
        // Zoomed out, the raw is far too big, and the preview takes its place.
        picture.want(&near(450), 1);
        let wanted: Vec<_> = [take(&picture), take(&picture)].into();
        assert_eq!((&wanted[1].key, wanted[1].size), (a, px(400)));
        assert_eq!(picture.bytes(a, px(450), false), 400 * 300 * 4);
        finish_raf(&mut picture, wanted[1].clone(), Some([400, 300]), Some(400));
        assert_eq!(size(&picture, a), Some([400, 300]));
    }

    #[test]
    fn zooming_in_past_a_raw_that_then_wont_develop_loads_nothing_more() {
        let (a, pa) = fake("a");
        let mut picture = developed(&a, &pa, 1000);
        want(&mut picture, &a, &pa, 1500);
        let bigger = take(&picture);
        assert_eq!(bigger.kind, Kind::Develop);
        finish(&mut picture, bigger, None);
        want(&mut picture, &a, &pa, 1500);
        assert!(!waiting(&picture));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
        // It counts as the raw that's held.
        assert_eq!(picture.bytes(&a, px(1500), true), 1000 * 750 * 4);
    }

    #[test]
    fn a_raw_that_wont_develop_says_why_past_its_preview() {
        let (a, pa) = fake("a");
        let mut picture = idle_with_textures(16_384);
        want(&mut picture, &a, &pa, 100);
        let fit = take(&picture);
        // 4000 × 3000 at 100%, with a preview of 400 × 300.
        finish_raf(&mut picture, fit, Some([100, 75]), Some(400));
        want(&mut picture, &a, &pa, 1000);
        let (preview, raw) = (take(&picture), take(&picture));
        assert_eq!(picture.unsharp(&a, 0.25), None, "the raw is still to come");
        finish(&mut picture, raw, None);
        let raw_failed = Some(Unsharp::RawFailed);
        assert_eq!(picture.unsharp(&a, 0.25), raw_failed);
        assert_eq!(picture.unsharp(&a, 0.1), None, "the preview is enough");
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(picture.unsharp(&a, 0.25), raw_failed);
        assert_eq!(picture.unsharp(&a, 0.1), None);
        // Its file may be readable now, so it's developed again.
        picture.retry(&a);
        assert_eq!(picture.unsharp(&a, 0.25), None);
        // A raw developed at a smaller size before is sharp up to that size.
        let mut picture = developed(&a, &pa, 1000);
        want(&mut picture, &a, &pa, 1500);
        let bigger = take(&picture);
        finish(&mut picture, bigger, None);
        assert_eq!(picture.unsharp(&a, 0.25), None);
        assert_eq!(picture.unsharp(&a, 0.375), raw_failed);
    }

    #[test]
    fn a_pair_whose_jpeg_wont_load_says_so_once_the_preview_is_what_shows() {
        let (a, pa) = fake("a");
        let mut picture = idle_with_textures(16_384);
        want(&mut picture, &a, &pa, 4000);
        let asked = take(&picture);
        // The JPEG is 4000 × 3000, and the RAF's preview of 400 × 300 comes in its place.
        let image = Image {
            pixels: egui::ColorImage::filled([400, 300], egui::Color32::RED),
            full: (4000, 3000),
            preview: None,
            orientation: 1,
            stood_in: false,
            jpeg_failed: Some(400),
        };
        let image = Some(image);
        picture.send.send(Done { asked, image }).unwrap();
        picture.poll();
        assert_eq!(picture.unsharp(&a, 1.0), Some(Unsharp::JpegFailed));
        assert_eq!(picture.unsharp(&a, 0.25), Some(Unsharp::JpegFailed));
        assert_eq!(picture.unsharp(&a, 0.05), None, "the preview is enough");
        want(&mut picture, &a, &pa, 4000);
        assert!(!waiting(&picture), "the preview is all there is");
    }

    #[test]
    fn a_raw_that_wont_develop_counts_by_its_preview() {
        let (a, pa) = fake("a");
        let mut picture = idle_with_textures(16_384);
        want(&mut picture, &a, &pa, 16_384);
        let preview = take(&picture);
        // A 100 MP raw, with a preview of 4000 × 3000.
        let full = (11_648, 8736);
        finish_of(&mut picture, preview, Some([4000, 3000]), full, Some(4000));
        want(&mut picture, &a, &pa, 16_384);
        let raw = take(&picture);
        finish(&mut picture, raw, None);
        let preview = 4000 * 3000 * 4;
        assert_eq!(picture.bytes(&a, px(16_384), true), preview);
        // Dropped and wanted again, as when stepped back to.
        picture.want(&[], 0);
        assert_eq!(picture.bytes(&a, px(16_384), true), preview);
        // Its file may be readable now, so it's developed again and counts at that size.
        picture.retry(&a);
        assert_eq!(picture.bytes(&a, px(16_384), true), 11_648 * 8736 * 4);
    }

    #[test]
    fn zooming_out_doesnt_wait_for_a_far_bigger_picture() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let small = take(&picture);
        finish(&mut picture, small, Some([100, 75]));
        want(&mut picture, &a, &pa, 1000);
        let whole = take(&picture);
        want(&mut picture, &a, &pa, 500);
        assert!(!waiting(&picture), "twice as big will do");
        want(&mut picture, &a, &pa, 400);
        let fit = take(&picture);
        assert_eq!(fit.size, px(400));
        // The far bigger one comes first, and is dropped.
        finish(&mut picture, whole, Some([1000, 750]));
        assert_eq!(size(&picture, &a), Some([100, 75]));
        finish(&mut picture, fit, Some([400, 300]));
        assert_eq!(size(&picture, &a), Some([400, 300]));
    }

    #[test]
    fn a_raw_that_wont_develop_leaves_the_preview_and_isnt_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        want(&mut picture, &a, &pa, 1000);
        let raw = take(&picture);
        finish(&mut picture, raw, None);
        assert_eq!(size(&picture, &a), Some([400, 300]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
        // Once its file changed, or the folder is opened again, it's tried again.
        for changed in [true, false] {
            match changed {
                true => picture.renew(&a),
                false => picture.clear(),
            }
            want(&mut picture, &a, &pa, 1000);
            let preview = take(&picture);
            finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
            want(&mut picture, &a, &pa, 1000);
            let raw = take(&picture);
            assert_eq!(raw.kind, Kind::Develop);
            finish(&mut picture, raw, None);
        }
    }

    #[test]
    fn a_smaller_picture_that_comes_late_doesnt_replace_a_bigger_one() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 500);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([500, 375]));
        want(&mut picture, &a, &pa, 200);
        let smaller = take(&picture);
        // Both are too small for this, so the bigger one stays until the right one comes.
        want(&mut picture, &a, &pa, 1000);
        finish(&mut picture, smaller, Some([200, 150]));
        assert_eq!(size(&picture, &a), Some([500, 375]));
    }

    #[test]
    fn a_picture_much_bigger_than_its_space_is_loaded_again_smaller() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([1000, 500]));
        // Up to twice the size asked for serves.
        want(&mut picture, &a, &pa, 500);
        assert!(!waiting(&picture));
        want(&mut picture, &a, &pa, 400);
        let smaller = take(&picture);
        assert_eq!(smaller.size, px(400));
        // The bigger picture shows until the smaller one comes.
        assert_eq!(size(&picture, &a), Some([1000, 500]));
        finish(&mut picture, smaller, Some([400, 200]));
        assert_eq!(size(&picture, &a), Some([400, 200]));
    }

    #[test]
    fn a_picture_loaded_whole_isnt_loaded_again_for_more_space() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([40, 20]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_failed_picture_isnt_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert!(matches!(picture.get(&a), Shown::Failed));
        want(&mut picture, &a, &pa, 2000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn only_what_failed_of_a_picture_is_tried_again() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        let ask = |picture: &mut Picture, long| {
            want(picture, &a, &pa, long);
            waiting(picture)
        };
        assert!(ask(&mut picture, 100));
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        picture.retry(&a);
        assert!(ask(&mut picture, 100));
        // One refused just before the file could be read.
        let asked = take(&picture);
        picture.retry(&a);
        finish(&mut picture, asked, None);
        assert!(matches!(picture.get(&a), Shown::Loading));
        assert!(ask(&mut picture, 100));
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 50]));
        picture.retry(&a);
        assert!(!ask(&mut picture, 100), "it shows already");
        // The one shown stays while a bigger one that failed is tried again.
        assert!(ask(&mut picture, 500));
        let bigger = take(&picture);
        finish(&mut picture, bigger, None);
        assert!(!ask(&mut picture, 500));
        picture.retry(&a);
        assert_eq!(size(&picture, &a), Some([100, 50]));
        assert!(ask(&mut picture, 500));
    }

    #[test]
    fn a_linked_photo_holds_up_no_raw_beside_it() {
        let [(a, pa), (b, pb)] = ["a", "b"].map(fake);
        let mut picture = idle();
        // The first's files are links to another drive.
        {
            let mut slot = lock(&picture.shared);
            let claim = slot.routes.claim(a.clone());
            slot.routes.learn(&a, claim, &[PathBuf::from("/nas")]);
        }
        let photos = [(a.clone(), pa), (b.clone(), pb)];
        let asked = |picture: &mut Picture| want_with(picture, &photos, 3000, 2);
        let raws = |picture: &Picture| {
            let slot = lock(&picture.shared);
            let keys = slot.develop.iter().map(|job| job.asked.key.clone());
            keys.collect::<Vec<_>>()
        };
        asked(&mut picture);
        let [first, second] = [take(&picture), take(&picture)];
        finish_raf(&mut picture, second, Some([1000, 750]), Some(1000));
        // The first has no picture, as while its drive doesn't answer.
        asked(&mut picture);
        assert_eq!(raws(&picture), std::slice::from_ref(&b));
        // Nor does its raw, once it has its preview.
        finish_raf(&mut picture, first, Some([1000, 750]), Some(1000));
        asked(&mut picture);
        assert_eq!(raws(&picture), [a.clone(), b.clone()]);
        picture.renew(&a);
        assert_eq!(raws(&picture), std::slice::from_ref(&b));
    }

    #[test]
    fn a_stand_in_that_was_on_its_way_shows_and_loads_again() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        let ask = |picture: &mut Picture| {
            want(picture, &a, &pa, 100);
            waiting(picture)
        };
        let stand_in = |picture: &mut Picture, asked| {
            let image = Some(Image {
                pixels: egui::ColorImage::filled([100, 75], egui::Color32::RED),
                full: (4000, 3000),
                preview: None,
                orientation: 1,
                stood_in: true,
                jpeg_failed: None,
            });
            picture.send.send(Done { asked, image }).unwrap();
            picture.poll();
        };
        assert!(ask(&mut picture));
        // A file may have been refused just before it could be read.
        let asked = take(&picture);
        picture.retry(&a);
        stand_in(&mut picture, asked);
        assert_eq!(size(&picture, &a), Some([100, 75]), "it shows meanwhile");
        assert!(ask(&mut picture));
        // One with nothing changed since it was asked for stays.
        let asked = take(&picture);
        stand_in(&mut picture, asked);
        assert!(!ask(&mut picture));
    }

    #[test]
    fn a_raw_that_couldnt_be_read_is_developed_once_it_can() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([100, 75]), Some(100));
        want(&mut picture, &a, &pa, 1000);
        let raw = take(&picture);
        assert_eq!(raw.kind, Kind::Develop);
        finish(&mut picture, raw.clone(), None);
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
        picture.retry(&a);
        want(&mut picture, &a, &pa, 1000);
        assert!(take(&picture) == raw);
    }

    #[test]
    fn a_picture_of_another_size_that_fails_leaves_the_one_shown() {
        let (a, pa) = fake("a");
        for (long, bad, then) in [(100, 500, 1000), (1000, 400, 400)] {
            let mut picture = idle();
            want(&mut picture, &a, &pa, long);
            let asked = take(&picture);
            let shown = [long as usize, long as usize / 2];
            finish(&mut picture, asked, Some(shown));
            want(&mut picture, &a, &pa, bad);
            let other = take(&picture);
            finish(&mut picture, other, None);
            assert_eq!(size(&picture, &a), Some(shown));
            // Nor is it tried again at that size, or bigger.
            want(&mut picture, &a, &pa, then);
            assert!(!waiting(&picture));
        }
    }

    #[test]
    fn the_latest_photo_asked_for_replaces_one_waiting() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        want(&mut picture, &b, &pb, 100);
        assert_eq!(take(&picture).key, b);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_picture_for_a_photo_stepped_away_from_is_dropped() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let for_a = take(&picture);
        want(&mut picture, &b, &pb, 100);
        finish(&mut picture, for_a, Some([4, 4]));
        assert!(matches!(picture.get(&a), Shown::Loading));
        assert!(matches!(picture.get(&b), Shown::Loading));
    }

    #[test]
    fn a_picture_on_its_way_isnt_asked_for_twice() {
        let (a, pa) = fake("a");
        let (b, pb) = fake("b");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let for_a = take(&picture);
        // Away to b and back to a. No frame has taken a's picture in yet.
        want(&mut picture, &b, &pb, 100);
        let for_b = take(&picture);
        want(&mut picture, &a, &pa, 100);
        assert!(!waiting(&picture), "a is on its way");
        finish(&mut picture, for_a, Some([100, 50]));
        assert_eq!(size(&picture, &a), Some([100, 50]));
        // b, taken in after, is dropped, but stays out of `making`.
        finish(&mut picture, for_b, Some([100, 50]));
        assert!(lock(&picture.shared).making.is_empty());
    }

    #[test]
    fn clear_drops_pictures_asked_for_before() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let before = take(&picture);
        picture.clear();
        assert!(matches!(picture.get(&a), Shown::Loading));
        // The same photo is asked for afresh, though one is on its way.
        want(&mut picture, &a, &pa, 100);
        let after = take(&picture);
        // The one from before comes first, and is dropped.
        finish(&mut picture, before, None);
        assert!(matches!(picture.get(&a), Shown::Loading));
        finish(&mut picture, after, Some([100, 50]));
        assert_eq!(size(&picture, &a), Some([100, 50]));
    }

    #[test]
    fn a_turned_photo_shows_as_it_was_until_its_new_picture_comes() {
        let photos = ["a", "b"].map(fake);
        let a = &photos[0].0;
        let mut picture = idle();
        want_all(&mut picture, &photos, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        // Bigger ones on their way as a turns.
        want_all(&mut picture, &photos, 1000);
        let before = take(&picture);
        let neighbour = take(&picture);
        picture.renew(a);
        want_all(&mut picture, &photos, 1000);
        let after = take(&picture);
        assert_eq!(after.key, *a);
        assert!(!waiting(&picture), "the neighbour's is still on its way");
        // The one from before the turn is left out.
        finish(&mut picture, before, Some([1000, 750]));
        assert_eq!(size(&picture, a), Some([100, 75]));
        finish(&mut picture, neighbour, Some([1000, 750]));
        assert_eq!(size(&picture, &photos[1].0), Some([1000, 750]));
        want_all(&mut picture, &photos, 1000);
        assert!(!waiting(&picture), "it's asked for once");
        // It comes with a size of its own, which the old one's doesn't stand in the way of.
        finish(&mut picture, after, Some([90, 60]));
        assert_eq!(size(&picture, a), Some([90, 60]));
    }

    #[test]
    fn a_turned_photo_that_wont_load_again_fails_once() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        picture.renew(&a);
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert!(matches!(picture.get(&a), Shown::Failed));
        want(&mut picture, &a, &pa, 100);
        assert!(!waiting(&picture));
    }

    #[test]
    fn neighbours_load_after_the_current_photo_and_stay_while_wanted() {
        let photos = ["a", "b", "c", "d"].map(fake);
        let mut picture = idle();
        want_all(&mut picture, &photos[..3], 100);
        for (key, _) in &photos[..3] {
            let asked = take(&picture);
            assert_eq!(&asked.key, key, "in the order asked for");
            finish(&mut picture, asked, Some([100, 75]));
        }
        // Stepped on to b: it's there at once, only d is loaded, and a is dropped.
        want_all(&mut picture, &photos[1..], 100);
        assert_eq!(size(&picture, &photos[1].0), Some([100, 75]));
        assert!(matches!(picture.get(&photos[0].0), Shown::Loading));
        assert_eq!(take(&picture).key, photos[3].0);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_picture_that_comes_after_stepping_on_is_kept_while_its_photo_is_wanted() {
        let photos = ["a", "b"].map(fake);
        let mut picture = idle();
        want(&mut picture, &photos[0].0, &photos[0].1, 100);
        let for_a = take(&picture);
        // On to b, with a behind it.
        let [a, b] = &photos;
        want_all(&mut picture, &[b.clone(), a.clone()], 100);
        finish(&mut picture, for_a, Some([100, 75]));
        assert_eq!(size(&picture, &a.0), Some([100, 75]));
    }

    #[test]
    fn a_neighbours_raw_isnt_developed() {
        let photos = ["a", "b"].map(fake);
        let mut picture = idle();
        want_all(&mut picture, &photos, 1000);
        for _ in &photos {
            let asked = take(&picture);
            finish_raf(&mut picture, asked, Some([400, 300]), Some(400));
        }
        want_all(&mut picture, &photos, 1000);
        let raw = take(&picture);
        assert_eq!((&raw.key, raw.kind), (&photos[0].0, Kind::Develop));
        assert!(
            !waiting(&picture),
            "b's preview is enough until it's current"
        );
        let [a, b] = photos;
        // On to b while a's raw develops. b's follows, and a's is kept for stepping back.
        want_all(&mut picture, &[b.clone(), a.clone()], 1000);
        assert_eq!(take(&picture).key, b.0);
        finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a.0), Some([1000, 750]));
    }

    #[test]
    fn both_photos_on_screen_get_their_raws_the_current_one_first() {
        let photos = ["a", "b", "c"].map(fake);
        let mut picture = idle();
        let ask = |picture: &mut Picture| want_with(picture, &photos, 1000, 2);
        ask(&mut picture);
        let previews = photos.each_ref().map(|(key, _)| {
            let preview = take(&picture);
            assert_eq!((&preview.key, preview.kind), (key, Kind::Load));
            preview
        });
        // The current photo's preview comes last, and its raw still goes first.
        for preview in previews.into_iter().rev() {
            ask(&mut picture);
            assert!(!waiting(&picture));
            finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        }
        let raws = [0, 1].map(|i| {
            ask(&mut picture);
            let raw = take(&picture);
            assert_eq!((&raw.key, raw.kind), (&photos[i].0, Kind::Develop));
            assert!(!waiting(&picture));
            raw
        });
        ask(&mut picture);
        assert!(!waiting(&picture), "c isn't on screen");
        for raw in raws {
            finish_raf(&mut picture, raw, Some([1000, 750]), Some(400));
        }
        ask(&mut picture);
        let sizes = photos.each_ref().map(|(key, _)| size(&picture, key));
        assert_eq!(sizes, [[1000, 750], [1000, 750], [400, 300]].map(Some));
        assert!(!waiting(&picture));
    }

    /// Pictures with one photo's raw developed at `long` px, past its preview of 400 px.
    fn developed(key: &Path, photo: &Photo, long: u32) -> Picture {
        let mut picture = idle();
        want(&mut picture, key, photo, long);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        want(&mut picture, key, photo, long);
        let raw = take(&picture);
        assert!(raw.kind == Kind::Develop && raw.sharpen);
        let long = long as usize;
        finish_raf(&mut picture, raw, Some([long, long * 3 / 4]), Some(400));
        picture
    }

    #[test]
    fn a_raw_is_developed_again_when_sharpening_changes() {
        let (a, pa) = fake("a");
        let mut picture = developed(&a, &pa, 1000);
        picture.sharpen_raws(true);
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture), "nothing changed");

        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 1000);
        let soft = take(&picture);
        assert_eq!((soft.kind, soft.sharpen), (Kind::Develop, false));
        assert!(!waiting(&picture), "the preview would be a step down");
        assert_eq!(size(&picture, &a), Some([1000, 750]), "until it comes");
        // Back on before it comes: it's dropped, and the one shown is right again.
        picture.sharpen_raws(true);
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
        finish_raf(&mut picture, soft, Some([998, 748]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));

        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 1000);
        let soft = take(&picture);
        finish_raf(&mut picture, soft, Some([999, 749]), Some(400));
        assert_eq!(size(&picture, &a), Some([999, 749]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture));
    }

    #[test]
    fn a_raw_on_its_way_when_sharpening_changes_is_dropped_and_developed_again() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 1000);
        let preview = take(&picture);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        want(&mut picture, &a, &pa, 1000);
        let sharp = take(&picture);
        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 1000);
        let soft = take(&picture);
        assert_eq!((soft.kind, soft.sharpen), (Kind::Develop, false));
        finish_raf(&mut picture, sharp, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([400, 300]));
        finish_raf(&mut picture, soft, Some([1000, 750]), Some(400));
        assert_eq!(size(&picture, &a), Some([1000, 750]));
    }

    #[test]
    fn a_raw_from_before_sharpening_changed_is_developed_even_when_its_preview_wont_load() {
        let (a, pa) = fake("a");
        let mut picture = developed(&a, &pa, 700);
        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 400);
        let preview = take(&picture);
        finish(&mut picture, preview, None);
        want(&mut picture, &a, &pa, 400);
        assert!(!waiting(&picture), "it isn't tried each frame");
        want(&mut picture, &a, &pa, 700);
        let soft = take(&picture);
        assert_eq!((soft.kind, soft.sharpen), (Kind::Develop, false));
        assert!(!waiting(&picture));
        finish_raf(&mut picture, soft, Some([699, 524]), Some(400));
        assert_eq!(size(&picture, &a), Some([699, 524]));
    }

    #[test]
    fn a_late_preview_doesnt_replace_a_raw_while_the_right_one_is_coming() {
        let (a, pa) = fake("a");
        let mut picture = developed(&a, &pa, 700);
        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 400);
        let preview = take(&picture);
        // Zoomed in again before it comes.
        want(&mut picture, &a, &pa, 700);
        assert_eq!(take(&picture).kind, Kind::Develop);
        finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
        assert_eq!(size(&picture, &a), Some([700, 525]));
    }

    #[test]
    fn where_the_preview_is_enough_it_replaces_a_raw_when_sharpening_changes() {
        let photos = ["a", "b"].map(fake);
        let [(a, pa), b] = &photos;
        for neighbour in [false, true] {
            let mut picture = developed(a, pa, 700);
            picture.sharpen_raws(false);
            if neighbour {
                want_all(&mut picture, &[b.clone(), (a.clone(), pa.clone())], 700);
                assert_eq!(take(&picture).key, b.0);
            } else {
                // Zoomed out, where the raw would do if it weren't for the change.
                want(&mut picture, a, pa, 400);
            }
            let preview = take(&picture);
            assert_eq!((preview.kind, preview.size), (Kind::Load, px(400)));
            finish_raf(&mut picture, preview, Some([400, 300]), Some(400));
            assert_eq!(size(&picture, a), Some([400, 300]), "{neighbour}");
        }
    }

    #[test]
    fn a_picture_from_a_jpeg_stays_when_sharpening_changes() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        picture.sharpen_raws(false);
        want(&mut picture, &a, &pa, 100);
        assert!(!waiting(&picture), "it's still on its way");
        finish(&mut picture, asked, Some([100, 75]));
        picture.sharpen_raws(true);
        want(&mut picture, &a, &pa, 100);
        assert!(!waiting(&picture));
        assert_eq!(size(&picture, &a), Some([100, 75]));
    }

    /// Zooms, steps, turns, switches of sharpening and pictures that come late, in thousands of random
    /// orders. However it went, loading ends once the view rests, with a picture that fits.
    #[test]
    fn loading_always_settles_on_a_picture_that_fits() {
        // The long side of each photo at 100%, that of its preview when it has only a RAF, and
        // whether its raw develops.
        let shapes = [
            (1000, None, true),
            (1000, Some(400), true),
            (700, Some(400), true),
            (1000, Some(400), false),
        ];
        let photos = ["a", "b", "c", "d"].map(fake);
        let shape = |key: &Path| shapes[photos.iter().position(|p| p.0 == key).unwrap()];
        // What the workers send for a picture.
        let make = |picture: &mut Picture, asked: Asked| {
            let (full, preview, develops) = shape(&asked.key);
            let most = match asked.kind {
                Kind::Load => preview.unwrap_or(full),
                Kind::Develop => full,
            };
            let long = asked.size.long((full, 2)).min(most) as usize;
            let made = asked.kind == Kind::Load || develops;
            let image = made.then(|| Image {
                pixels: egui::ColorImage::filled([long, 2], egui::Color32::RED),
                full: (full, 2),
                preview,
                orientation: 1,
                stood_in: false,
                jpeg_failed: None,
            });
            picture.send.send(Done { asked, image }).unwrap();
            picture.poll();
        };
        let mut seed = 7_u64;
        let mut random = |below: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) as usize % below
        };
        let sizes = [100, 190, 350, 400, 450, 600, 700, 1000, 1500, 3000];
        for round in 0..2000 {
            let mut picture = idle();
            let (mut at, mut size) = (0, px(100));
            let mut on_their_way: Vec<Asked> = Vec::new();
            let ask = |picture: &mut Picture, at: usize, size: Size| {
                let near = [at, (at + 1) % 4, (at + 3) % 4].map(|i| Wanted {
                    key: &photos[i].0,
                    photo: &photos[i].1,
                    size,
                });
                picture.want(&near, 1);
            };
            for _ in 0..random(100) {
                match random(11) {
                    0 => at = random(4),
                    1 => size = px(sizes[random(sizes.len())]),
                    2 => {
                        size = Size {
                            within: [u32::MAX; 2],
                            scale: [0.1, 0.25, 0.5, 1.0][random(4)],
                        }
                    }
                    3 => picture.sharpen_raws(!picture.sharpen),
                    4 => picture.renew(&photos[random(4)].0),
                    5..8 if !on_their_way.is_empty() => {
                        let next = on_their_way.swap_remove(random(on_their_way.len()));
                        make(&mut picture, next);
                    }
                    _ if waiting(&picture) => on_their_way.push(take(&picture)),
                    _ => {}
                }
                ask(&mut picture, at, size);
            }
            // At rest, a few pictures at most are still to come.
            let mut loads = 0;
            loop {
                ask(&mut picture, at, size);
                if waiting(&picture) {
                    on_their_way.push(take(&picture));
                    loads += 1;
                    assert!(loads < 12, "round {round}: loads without end");
                } else if let Some(next) = on_their_way.pop() {
                    make(&mut picture, next);
                } else {
                    break;
                }
            }
            let (full, preview, develops) = shape(&photos[at].0);
            let most = if develops { full } else { preview.unwrap() };
            let long = size.long((full, 2));
            let Shown::Ready(texture) = picture.get(&photos[at].0) else {
                panic!("round {round}: no picture");
            };
            let got = texture.resolution()[0] as u32;
            assert!(
                (long.min(most)..=2 * long).contains(&got),
                "round {round}: {got} px shown for {long} px of {most}"
            );
            let sharpened = picture.loaded[&photos[at].0].sharpened;
            assert!(
                sharpened.is_none_or(|s| s == picture.sharpen),
                "round {round}: a raw from before the switch"
            );
            assert!(
                picture.up_to_date(&photos[at].0).is_some(),
                "round {round}: a picture from before a turn"
            );
        }
    }

    /// Pictures with no workers, where a texture can be `side` px a side.
    fn idle_with_textures(side: usize) -> Picture {
        Picture::with_workers(&context_with_textures(side), Vec::new())
    }

    #[test]
    fn neighbours_past_the_memory_limit_arent_loaded() {
        // Not read yet, each counts as `MOST_PIXELS`, 256 MiB, so three fit.
        let photos = ["a", "b", "c", "d"].map(fake);
        let mut picture = idle_with_textures(usize::MAX);
        want_all(&mut picture, &photos, u32::MAX);
        assert_eq!(picture.wanted.len(), 3);
        // The current photo is loaded however big it is.
        let asked = take(&picture);
        assert_eq!(asked.key, photos[0].0);
        finish_huge(&mut picture, asked);
        want_all(&mut picture, &photos, u32::MAX);
        assert_eq!(picture.wanted.len(), 1);
        assert_eq!(take(&picture).kind, Kind::Develop);
    }

    #[test]
    fn both_photos_on_screen_load_however_big_they_are() {
        let photos = ["a", "b", "c"].map(fake);
        let mut picture = idle_with_textures(usize::MAX);
        want_with(&mut picture, &photos, u32::MAX, 2);
        for (key, _) in &photos[..2] {
            let asked = take(&picture);
            assert_eq!(&asked.key, key);
            finish_huge(&mut picture, asked);
        }
        want_with(&mut picture, &photos, u32::MAX, 2);
        let keys: Vec<_> = picture.wanted.iter().map(|(key, _)| key).collect();
        assert_eq!(keys, [&photos[0].0, &photos[1].0]);
        assert_eq!(take(&picture).kind, Kind::Develop);
    }

    #[test]
    fn a_picture_on_its_way_covers_one_a_little_smaller_whatever_its_shape() {
        let asked = |within, scale| Asked {
            key: PathBuf::from("a"),
            size: Size { within, scale },
            kind: Kind::Load,
            sharpen: false,
            generation: 0,
        };
        let coming = asked([1000, 800], 1.0);
        assert!(coming.covers(&coming, None));
        assert!(coming.covers(&asked([500, 400], 0.5), None), "twice as big");
        // Too small one way, or far too big one way, which a photo of some shape would show.
        assert!(!coming.covers(&asked([1100, 700], 1.0), None));
        assert!(!coming.covers(&asked([400, 800], 1.0), None));
        assert!(!coming.covers(&asked([1000, 800], 0.4), None));
        assert!(!asked([1000, 800], 0.5).covers(&coming, None));
    }

    #[test]
    fn stepping_to_a_zoomed_neighbour_doesnt_load_it_twice() {
        let (a, pa) = fake("a");
        // With a preview of 400 px, a load gives no more than that, however much is asked for.
        for (scale, zoomed, preview) in [
            (0.5, [2000, 1500], None),
            (1.0, [2048, 1536], None),
            (0.5, [400, 300], Some(400)),
        ] {
            let ask = |picture: &mut Picture, size| {
                let (key, photo) = (&a, &pa);
                picture.want(&[Wanted { key, photo, size }], 1);
            };
            let zoom = Size {
                within: [u32::MAX; 2],
                scale,
            };
            let mut picture = idle();
            ask(&mut picture, zoom);
            let whole = take(&picture);
            // Now it's the current photo, which loads at fit first, and that comes first.
            ask(&mut picture, px(100));
            let fit = take(&picture);
            finish_raf(&mut picture, fit, Some([100, 75]), preview);
            ask(&mut picture, zoom);
            assert!(lock(&picture.shared).load.is_empty(), "it's on its way");
            finish_raf(&mut picture, whole, Some(zoomed), preview);
            assert_eq!(size(&picture, &a), Some(zoomed));
        }
    }

    #[test]
    fn a_photo_that_changed_on_disk_shows_as_it_is_now() {
        let (a, pa) = fake("a");
        let mut picture = idle();
        want(&mut picture, &a, &pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, Some([100, 75]));
        want(&mut picture, &a, &pa, 1000);
        // It's 80 px now, less than the picture shown.
        let asked = take(&picture);
        let image = Some(Image {
            pixels: egui::ColorImage::filled([80, 60], egui::Color32::RED),
            full: (80, 60),
            preview: None,
            orientation: 1,
            stood_in: false,
            jpeg_failed: None,
        });
        picture.send.send(Done { asked, image }).unwrap();
        picture.poll();
        assert_eq!(size(&picture, &a), Some([80, 60]));
        want(&mut picture, &a, &pa, 1000);
        assert!(!waiting(&picture), "it would load again without end");
    }

    #[test]
    fn a_picture_counts_for_the_memory_it_takes() {
        let photos = ["a", "b"].map(fake);
        let [(a, pa), (b, pb)] = &photos;
        let mut picture = idle();
        let bytes = |p: &Picture, key: &Path, long, current| p.bytes(key, px(long), current) / 4;
        assert_eq!(bytes(&picture, a, 1000, true), 1000 * 1000, "no shape yet");
        want_all(&mut picture, &photos, 1000);
        let (for_a, for_b) = (take(&picture), take(&picture));
        finish(&mut picture, for_a, Some([1000, 750]));
        assert_eq!(
            bytes(&picture, a, 600, true),
            1000 * 750,
            "it serves as it is"
        );
        assert_eq!(bytes(&picture, a, 400, true), 400 * 300, "loaded again");
        assert_eq!(bytes(&picture, a, 9000, true), 4000 * 3000, "its full size");
        // A neighbour's raw isn't developed.
        finish_raf(&mut picture, for_b, Some([400, 300]), Some(400));
        assert_eq!(bytes(&picture, b, 4000, true), 4000 * 3000);
        assert_eq!(bytes(&picture, b, 4000, false), 400 * 300);
        // One that failed takes nothing.
        picture.clear();
        want(&mut picture, a, pa, 100);
        let asked = take(&picture);
        finish(&mut picture, asked, None);
        assert_eq!(bytes(&picture, a, 1000, true), 0);
        // With no photo to show, everything goes.
        want(&mut picture, b, pb, 100);
        picture.want(&[], 0);
        assert!(picture.loaded.is_empty() && !waiting(&picture));
    }

    #[test]
    fn starting_over_lets_go_of_the_photos_that_changed() {
        let mut picture = Picture::with_workers(&egui::Context::default(), Vec::new());
        picture.renew(Path::new("a"));
        let before = picture.generations.of(Path::new("a"));
        picture.clear();
        assert_eq!(picture.generations.remembered(), 0);
        assert_ne!(picture.generations.of(Path::new("a")), before);
    }
}
