//! O-05 spike: times JPEG decode, resize and encode, and RAF decode, on the sample files.
//! Usage: imaging <folder>. Each step runs once per file after one warm-up file; times are in ms.
//! Throwaway code: it is not part of the app.

use std::{fs, path::{Path, PathBuf}, time::Instant};

use fast_image_resize::{images::Image as FirImage, FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use turbojpeg::{Compressor, Decompressor, Image, PixelFormat, ScalingFactor, Subsamp};

fn ms(t: Instant) -> f64 { t.elapsed().as_secs_f64() * 1000.0 }

fn files(dir: &Path, ext: &str) -> Vec<PathBuf> {
    let mut v: Vec<_> = fs::read_dir(dir).unwrap().flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext))).collect();
    v.sort();
    v
}

/// Decodes with libjpeg-turbo at the given scale and returns (width, height, RGB pixels).
fn tj_decode(data: &[u8], num: usize, den: usize) -> (usize, usize, Vec<u8>) {
    let mut d = Decompressor::new().unwrap();
    let h = d.read_header(data).unwrap();
    let sf = ScalingFactor::new(num, den);
    d.set_scaling_factor(sf).unwrap();
    let (w, ht) = (sf.scale(h.width), sf.scale(h.height));
    let mut px = vec![0u8; w * ht * 3];
    d.decompress(data, Image { pixels: px.as_mut_slice(), width: w, pitch: w * 3, height: ht, format: PixelFormat::RGB }).unwrap();
    (w, ht, px)
}

/// Resizes RGB pixels so the long edge is `long`, with the given filter.
fn resize(w: usize, h: usize, px: Vec<u8>, long: u32, alg: ResizeAlg) -> (u32, u32, Vec<u8>) {
    let src = FirImage::from_vec_u8(w as u32, h as u32, px, PixelType::U8x3).unwrap();
    let (dw, dh) = if w >= h { (long, (long as f64 * h as f64 / w as f64).round() as u32) }
                   else { ((long as f64 * w as f64 / h as f64).round() as u32, long) };
    let mut dst = FirImage::new(dw, dh, PixelType::U8x3);
    Resizer::new().resize(&src, &mut dst, &ResizeOptions::new().resize_alg(alg)).unwrap();
    (dw, dh, dst.into_vec())
}

fn encode(w: usize, h: usize, px: &[u8], q: i32) -> usize {
    let mut c = Compressor::new().unwrap();
    c.set_quality(q).unwrap();
    c.set_subsamp(Subsamp::Sub2x2).unwrap();
    c.compress_to_vec(Image { pixels: px, width: w, pitch: w * 3, height: h, format: PixelFormat::RGB }).unwrap().len()
}

/// The JPEG preview in a RAF file: its offset and length sit at bytes 84 and 88, big-endian.
fn raf_preview(raf: &[u8]) -> &[u8] {
    let be = |i: usize| u32::from_be_bytes(raf[i..i + 4].try_into().unwrap()) as usize;
    let (off, len) = (be(84), be(88));
    &raf[off..off + len]
}

struct Row { name: &'static str, vals: Vec<f64> }
impl Row {
    fn print(&self) {
        let mut v = self.vals.clone();
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let med = v[v.len() / 2];
        println!("{:<44} median {:>8.1}  min {:>8.1}  max {:>8.1}", self.name, med, v[0], v[v.len() - 1]);
    }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("folder"));
    let lanczos = ResizeAlg::Convolution(FilterType::Lanczos3);
    let bilinear = ResizeAlg::Convolution(FilterType::Bilinear);

    // JPEG
    let jpgs = files(&dir, "jpg");
    let mut rows: Vec<Row> = [
        "read file (page cache)", "turbo decode full", "turbo decode 1/2", "turbo decode 1/4", "turbo decode 1/8",
        "zune decode full", "resize full -> 2560 lanczos3", "resize 1/2 -> 2560 lanczos3", "resize 1/2 -> 2560 bilinear",
        "resize 1/8 -> 512 lanczos3", "thumb 512: decode 1/8 + resize", "preview 2560: decode 1/2 + resize",
        "encode full q85", "encode 2048 q85 (from full, lanczos)",
    ].iter().map(|n| Row { name: n, vals: vec![] }).collect();
    let warm = fs::read(&jpgs[0]).unwrap();
    tj_decode(&warm, 1, 1);
    for p in &jpgs {
        let t = Instant::now(); let data = fs::read(p).unwrap(); rows[0].vals.push(ms(t));
        let t = Instant::now(); let (w, h, full) = tj_decode(&data, 1, 1); rows[1].vals.push(ms(t));
        let t = Instant::now(); let (w2, h2, half) = tj_decode(&data, 1, 2); rows[2].vals.push(ms(t));
        let t = Instant::now(); tj_decode(&data, 1, 4); rows[3].vals.push(ms(t));
        let t = Instant::now(); let (w8, h8, eighth) = tj_decode(&data, 1, 8); rows[4].vals.push(ms(t));
        let t = Instant::now();
        let mut z = zune_jpeg::JpegDecoder::new(zune_jpeg::zune_core::bytestream::ZCursor::new(&data));
        z.decode().unwrap(); rows[5].vals.push(ms(t));
        let t = Instant::now(); resize(w, h, full.clone(), 2560, lanczos); rows[6].vals.push(ms(t));
        let t = Instant::now(); resize(w2, h2, half.clone(), 2560, lanczos); rows[7].vals.push(ms(t));
        let t = Instant::now(); resize(w2, h2, half.clone(), 2560, bilinear); rows[8].vals.push(ms(t));
        let t = Instant::now(); resize(w8, h8, eighth.clone(), 512, lanczos); rows[9].vals.push(ms(t));
        let t = Instant::now(); let (a, b, e) = tj_decode(&data, 1, 8); resize(a, b, e, 512, lanczos); rows[10].vals.push(ms(t));
        let t = Instant::now(); let (a, b, e) = tj_decode(&data, 1, 2); resize(a, b, e, 2560, lanczos); rows[11].vals.push(ms(t));
        let t = Instant::now(); encode(w, h, &full, 85); rows[12].vals.push(ms(t));
        let t = Instant::now(); let (a, b, e) = resize(w, h, full, 2048, lanczos); encode(a as usize, b as usize, &e, 85); rows[13].vals.push(ms(t));
        eprint!(".");
    }
    eprintln!();
    println!("JPEG: {} files, {}x{}", jpgs.len(), tj_decode(&warm, 1, 1).0, tj_decode(&warm, 1, 1).1);
    rows.iter().for_each(Row::print);

    // RAF
    let rafs = files(&dir, "raf");
    let mut rows: Vec<Row> = [
        "read file (page cache)", "embedded preview: find + turbo decode full", "embedded preview: decode 1/8 (thumb)",
        "rawler: decode raw (unpack)", "rawler: develop to RGB (default steps)",
    ].iter().map(|n| Row { name: n, vals: vec![] }).collect();
    let mut pv = (0, 0);
    let mut fails = vec![];
    for p in &rafs {
        let t = Instant::now(); let data = fs::read(p).unwrap(); rows[0].vals.push(ms(t));
        let t = Instant::now(); let (pw, ph, _) = tj_decode(raf_preview(&data), 1, 1); rows[1].vals.push(ms(t)); pv = (pw, ph);
        let t = Instant::now(); tj_decode(raf_preview(&data), 1, 8); rows[2].vals.push(ms(t));
        let t = Instant::now();
        let src = rawler::rawsource::RawSource::new_from_slice(&data);
        match rawler::decode(&src, &rawler::decoders::RawDecodeParams::default()) {
            Ok(raw) => {
                rows[3].vals.push(ms(t));
                let t = Instant::now();
                match rawler::imgop::develop::RawDevelop::default().develop_intermediate(&raw) {
                    Ok(_) => rows[4].vals.push(ms(t)),
                    Err(e) => fails.push(format!("{}: develop: {e}", p.display())),
                }
            }
            Err(e) => fails.push(format!("{}: decode: {e}", p.display())),
        }
        eprint!(".");
    }
    eprintln!();
    println!("RAF: {} files, embedded preview {}x{}", rafs.len(), pv.0, pv.1);
    rows.iter().filter(|r| !r.vals.is_empty()).for_each(Row::print);
    for f in fails { println!("FAIL {f}"); }
}
