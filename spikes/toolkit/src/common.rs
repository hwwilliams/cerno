//! Shared by the egui and iced test apps (D-19): the photo list, the loader threads, and the scripted
//! benchmark both apps run. Throwaway code: it is not part of the app.

use std::collections::{HashSet, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use crossbeam_channel::{Receiver, Sender, unbounded};
use fast_image_resize::{PixelType, ResizeAlg, ResizeOptions, Resizer, images::Image as Fir};
use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};

/// The test shoot has this many photos. Photo i uses sample pair i % samples.
pub const N: usize = 3000;
/// Grid cell size in logical pixels: a 192 px thumbnail and an 8 px gap.
pub const CELL: f32 = 200.0;
pub const THUMB: f32 = 192.0;
/// Window size in logical pixels, the same for both apps.
pub const WIN: (f32, f32) = (1600.0, 1000.0);

pub struct Rgba { pub w: u32, pub h: u32, pub px: Vec<u8> }

pub struct Samples { pub jpg: Vec<PathBuf>, pub raf: Vec<PathBuf> }

impl Samples {
    /// Finds the RAF+JPG pairs in `dir`.
    pub fn find(dir: &Path) -> Samples {
        let mut jpg: Vec<PathBuf> = std::fs::read_dir(dir).unwrap().flatten().map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg"))).collect();
        jpg.sort();
        let raf = jpg.iter().map(|j| {
            ["raf", "RAF"].iter().map(|e| j.with_extension(e)).find(|p| p.exists()).expect("RAF for every JPEG")
        }).collect();
        Samples { jpg, raf }
    }
    pub fn len(&self) -> usize { self.jpg.len() }
}

fn tj(data: &[u8], den: usize) -> Rgba {
    let mut d = Decompressor::new().unwrap();
    let h = d.read_header(data).unwrap();
    let sf = ScalingFactor::new(1, den);
    d.set_scaling_factor(sf).unwrap();
    let (w, ht) = (sf.scale(h.width), sf.scale(h.height));
    let mut px = vec![0u8; w * ht * 4];
    d.decompress(data, Image { pixels: px.as_mut_slice(), width: w, pitch: w * 4, height: ht, format: PixelFormat::RGBA }).unwrap();
    Rgba { w: w as u32, h: ht as u32, px }
}

/// A 512 px thumbnail from the RAF's built-in preview, reading only the preview's bytes from the file.
pub fn thumbnail(raf: &Path) -> Rgba {
    let mut f = File::open(raf).unwrap();
    let mut head = [0u8; 92];
    f.read_exact(&mut head).unwrap();
    let be = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().unwrap()) as u64;
    let mut jpeg = vec![0u8; be(88) as usize];
    f.seek(SeekFrom::Start(be(84))).unwrap();
    f.read_exact(&mut jpeg).unwrap();
    let src = tj(&jpeg, 8);
    let s = 512.0 / src.w.max(src.h) as f32;
    let (dw, dh) = ((src.w as f32 * s).round() as u32, (src.h as f32 * s).round() as u32);
    let fir = Fir::from_vec_u8(src.w, src.h, src.px, PixelType::U8x4).unwrap();
    let mut dst = Fir::new(dw, dh, PixelType::U8x4);
    Resizer::new().resize(&fir, &mut dst, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(fast_image_resize::FilterType::Lanczos3))).unwrap();
    Rgba { w: dw, h: dh, px: dst.into_vec() }
}

/// The full 7728 x 5152 camera JPEG.
pub fn full_frame(jpg: &Path) -> Rgba { tj(&std::fs::read(jpg).unwrap(), 1) }

/// With FRAME=preview set, full view shows the RAF's 4416 x 2944 preview instead of the camera JPEG.
pub fn use_preview() -> bool { std::env::var("FRAME").is_ok_and(|v| v == "preview") }

/// The RAF's built-in preview at full size.
pub fn preview_frame(raf: &Path) -> Rgba {
    let data = std::fs::read(raf).unwrap();
    let be = |i: usize| u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
    tj(&data[be(84)..be(84) + be(88)], 1)
}

type Queue = Arc<(Mutex<VecDeque<usize>>, Condvar)>;

/// Loader threads. The newest request runs first, and the oldest is dropped when the queue is full,
/// so fast scrolling never builds up a backlog.
pub struct Pool<T> { queue: Queue, rx: Receiver<(usize, T)>, pending: HashSet<usize>, cap: usize }

impl<T: Send + 'static> Pool<T> {
    pub fn new(threads: usize, cap: usize, work: impl Fn(usize) -> T + Send + Sync + 'static) -> Self {
        let queue: Queue = Arc::new((Mutex::new(VecDeque::new()), Condvar::new()));
        let (tx, rx): (Sender<(usize, T)>, _) = unbounded();
        let work = Arc::new(work);
        for _ in 0..threads {
            let (q, tx, work) = (queue.clone(), tx.clone(), work.clone());
            std::thread::spawn(move || loop {
                let i = {
                    let (m, cv) = &*q;
                    let mut g = m.lock().unwrap();
                    while g.is_empty() { g = cv.wait(g).unwrap(); }
                    g.pop_front().unwrap()
                };
                if tx.send((i, work(i))).is_err() { return; }
            });
        }
        Pool { queue, rx, pending: HashSet::new(), cap }
    }
    /// Asks for item i unless it's already done or queued. A queued item moves to the front.
    pub fn request(&mut self, i: usize) {
        let (m, cv) = &*self.queue;
        let mut g = m.lock().unwrap();
        if self.pending.contains(&i) {
            if let Some(p) = g.iter().position(|&x| x == i) { g.remove(p); g.push_front(i); }
            return;
        }
        self.pending.insert(i);
        g.push_front(i);
        if g.len() > self.cap { let old = g.pop_back().unwrap(); self.pending.remove(&old); }
        cv.notify_one();
    }
    /// Results finished since the last call.
    pub fn drain(&mut self) -> Vec<(usize, T)> {
        let v: Vec<_> = self.rx.try_iter().collect();
        v
    }
    /// Lets item i be requested again after the app dropped it.
    pub fn forget(&mut self, i: usize) { self.pending.remove(&i); }
}

/// What the app shows this frame.
pub enum Show { Grid { offset: f32 }, Full { index: usize }, Exit }

/// The scripted test, the same for both apps:
/// 1. 1.5 s still at the top of the grid, then 10 s scrolling at 2,400 px/s, then 1 s still.
/// 2. Full view, stepping every 400 ms for 30 photos (a careful cull).
/// 3. Full view, stepping every 50 ms for 60 photos (a held arrow key).
pub struct Bench {
    t0: Instant,
    first_frame: Option<f64>,
    phase: usize,
    phase_start: Instant,
    last_frame: Option<Instant>,
    frames: [Vec<f64>; 4],
    coverage: Vec<f64>,
    step: usize,
    step_at: Instant,
    shown: bool,
    latency: [Vec<f64>; 2],
    missed: [usize; 2],
}

const STEPS: [(f64, usize); 2] = [(0.400, 30), (0.050, 60)];
const SPEED: f32 = 2400.0;

impl Bench {
    pub fn new(t0: Instant) -> Self {
        let now = Instant::now();
        Bench { t0, first_frame: None, phase: 0, phase_start: now, last_frame: None, frames: Default::default(),
            coverage: vec![], step: 0, step_at: now, shown: true, latency: Default::default(), missed: [0; 2] }
    }

    /// Call once per frame. Returns what to show.
    pub fn frame(&mut self) -> Show {
        let now = Instant::now();
        if self.first_frame.is_none() { self.first_frame = Some((now - self.t0).as_secs_f64() * 1000.0); }
        let t = (now - self.phase_start).as_secs_f64();
        let bucket = match self.phase { 0 => Some(0), 1 => Some(1), 3 => Some(2), 4 => Some(3), _ => None };
        if let (Some(b), Some(last)) = (bucket, self.last_frame) { self.frames[b].push((now - last).as_secs_f64() * 1000.0); }
        self.last_frame = Some(now);
        let next = |s: &mut Self| { s.phase += 1; s.phase_start = now; s.step = 1; s.step_at = now; s.shown = false; };
        match self.phase {
            0 => { if t > 1.5 { next(self) } Show::Grid { offset: 0.0 } }
            1 => { if t > 10.0 { next(self) } Show::Grid { offset: SPEED * t as f32 } }
            2 => { if t > 1.0 { next(self) } Show::Grid { offset: SPEED * 10.0 } }
            3 | 4 => {
                let k = self.phase - 3;
                let (every, count) = STEPS[k];
                if (now - self.step_at).as_secs_f64() >= every {
                    if !self.shown { self.missed[k] += 1; }
                    if self.step == count { next(self); } else { self.step += 1; self.step_at = now; self.shown = false; }
                }
                if self.phase > 4 { Show::Exit } else { Show::Full { index: self.step - 1 } }
            }
            _ => Show::Exit,
        }
    }

    /// The app reports that the full image for `index` is on screen this frame.
    pub fn shown(&mut self, index: usize) {
        if (self.phase == 3 || self.phase == 4) && !self.shown && index + 1 == self.step {
            self.shown = true;
            self.latency[self.phase - 3].push(self.step_at.elapsed().as_secs_f64() * 1000.0);
        }
    }

    /// The share of visible grid cells that had their thumbnail this frame, while scrolling.
    pub fn cover(&mut self, have: usize, visible: usize) {
        if self.phase == 1 && visible > 0 { self.coverage.push(have as f64 / visible as f64); }
    }

    pub fn report(&self, name: &str) {
        let stats = |v: &[f64]| {
            if v.is_empty() { return "no samples".to_string(); }
            let mut s = v.to_vec();
            s.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let p = |q: f64| s[((s.len() - 1) as f64 * q) as usize];
            format!("n {:>4}  p50 {:>6.1}  p95 {:>6.1}  p99 {:>6.1}  max {:>6.1}  over 25 ms {:>3}",
                s.len(), p(0.5), p(0.95), p(0.99), s[s.len() - 1], s.iter().filter(|&&x| x > 25.0).count())
        };
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        let mem = |k: &str| status.lines().find(|l| l.starts_with(k)).map(|l| l.split_whitespace().nth(1).unwrap().parse::<f64>().unwrap() / 1024.0).unwrap_or(0.0);
        let cov = if self.coverage.is_empty() { 0.0 } else { self.coverage.iter().sum::<f64>() / self.coverage.len() as f64 };
        println!("== {name}");
        println!("first frame after start: {:.0} ms", self.first_frame.unwrap_or(0.0));
        println!("frame interval, grid still   (ms): {}", stats(&self.frames[0]));
        println!("frame interval, grid scroll  (ms): {}", stats(&self.frames[1]));
        println!("thumbnails present while scrolling: {:.0}% of visible cells", cov * 100.0);
        for k in 0..2 {
            println!("frame interval, step every {:>3} ms (ms): {}", (STEPS[k].0 * 1000.0) as u32, stats(&self.frames[2 + k]));
            println!("  step to full image on screen (ms): {}", stats(&self.latency[k]));
            println!("  steps moved on before the full image showed: {} of {}", self.missed[k], STEPS[k].1);
        }
        println!("memory: {:.0} MB now, {:.0} MB peak", mem("VmRSS:"), mem("VmHWM:"));
    }
}

/// Which photos to keep decoded around photo `i` in full view: one behind, three ahead.
pub fn preload(i: usize) -> impl Iterator<Item = usize> { (i.saturating_sub(1)..=(i + 3).min(N - 1)).rev().chain(std::iter::once(i)) }
