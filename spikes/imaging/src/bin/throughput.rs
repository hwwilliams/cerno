//! O-05 spike: 512 px thumbnails per second with every core busy, from camera JPEGs and from RAF previews.
//! Usage: throughput <folder>. Each file is done 20 times to make the run long enough. Throwaway code.
use std::{fs, path::PathBuf, sync::atomic::{AtomicUsize, Ordering}, time::Instant};
use fast_image_resize::{images::Image as Fir, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use turbojpeg::{Decompressor, Image, PixelFormat, ScalingFactor};

fn thumb(jpeg: &[u8]) {
    let mut d = Decompressor::new().unwrap();
    let h = d.read_header(jpeg).unwrap();
    let sf = ScalingFactor::new(1, 8);
    d.set_scaling_factor(sf).unwrap();
    let (w, ht) = (sf.scale(h.width), sf.scale(h.height));
    let mut px = vec![0u8; w * ht * 3];
    d.decompress(jpeg, Image { pixels: px.as_mut_slice(), width: w, pitch: w * 3, height: ht, format: PixelFormat::RGB }).unwrap();
    let src = Fir::from_vec_u8(w as u32, ht as u32, px, PixelType::U8x3).unwrap();
    let mut dst = Fir::new(512, (512 * ht / w) as u32, PixelType::U8x3);
    Resizer::new().resize(&src, &mut dst, &ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3))).unwrap();
}

fn raf_preview(raf: &[u8]) -> &[u8] {
    let be = |i: usize| u32::from_be_bytes(raf[i..i + 4].try_into().unwrap()) as usize;
    &raf[be(84)..be(84) + be(88)]
}

fn run(name: &str, data: &[Vec<u8>], f: fn(&[u8]) -> &[u8], threads: usize) {
    let jobs = data.len() * 20;
    let next = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| for _ in 0..threads { s.spawn(|| loop {
        let i = next.fetch_add(1, Ordering::Relaxed);
        if i >= jobs { break }
        thumb(f(&data[i % data.len()]));
    }); });
    let secs = t.elapsed().as_secs_f64();
    println!("{name:<16} {threads:>2} threads: {:>6.1} thumbnails/s ({:.1} s per 3,000 photos)", jobs as f64 / secs, 3000.0 * secs / jobs as f64);
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).unwrap());
    let load = |ext: &str| -> Vec<Vec<u8>> { let mut v: Vec<_> = fs::read_dir(&dir).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))).collect(); v.sort(); v.iter().map(|p| fs::read(p).unwrap()).collect() };
    let (jpgs, rafs) = (load("jpg"), load("raf"));
    let n = std::thread::available_parallelism().unwrap().get();
    for t in [1, n / 2, n] {
        run("camera JPEG", &jpgs, |d| d, t);
        run("RAF preview", &rafs, raf_preview, t);
    }
}
