//! Measures CPU frame times while 3,000 RAF+JPG photos are copied into a subfolder of the folder
//! that's open, in the strip with a step every quarter of a second, and then in the grid. Each
//! frame's time covers egui's UI pass and the AccessKit update, not tessellation or GPU rendering.
//! The photos are the starts of the pairs in `CERNO_SAMPLES` or `test-photos` at the repo root: each
//! RAF up to the end of its preview, and the first 128 KB of each JPEG. Cerno reads no more than
//! that to show them here. Whole, they would be about 180 GB, twice over (#337). They still come
//! faster than any card can be read.
//! Run with `cargo test --release -p cerno-app --test copy_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::list::Row;
use cerno_core::{Cache, DEFAULT_LIMIT, Kind};
use eframe::egui;
use sample_pairs::sample_pairs;

mod one_device;
mod sample_pairs;
mod waits;

const PHOTOS: usize = 3000;
const FRAME: Duration = Duration::from_micros(16_667);
/// How many photos the folder has before the copy.
const BEFORE: usize = 100;

/// The first `length` bytes of the file at `path`.
fn start(path: &Path, length: u64) -> Vec<u8> {
    let mut start = Vec::new();
    let file = File::open(path).unwrap();
    file.take(length).read_to_end(&mut start).unwrap();
    start
}

/// The start of a RAF, up to the end of its preview and of its header directory. The RAF's own
/// header says where each begins, and how long it is.
fn raf_start(path: &Path) -> Vec<u8> {
    let header = start(path, 100);
    let number = |at: usize| u32::from_be_bytes(header[at..at + 4].try_into().unwrap());
    let end = |at| u64::from(number(at)) + u64::from(number(at + 4));
    start(path, end(84).max(end(92)))
}

/// Writes `photos`, by number, into `folder`, each RAF before its JPEG.
fn copy(pairs: &[[Vec<u8>; 2]], folder: &Path, photos: std::ops::Range<usize>) {
    for i in photos {
        for (file, extension) in pairs[i % pairs.len()].iter().zip(["raf", "jpg"]) {
            fs::write(folder.join(format!("frame-{i:04}.{extension}")), file).unwrap();
        }
    }
}

#[test]
#[ignore]
fn copying_3000_photos_into_the_open_folder_keeps_up() {
    let pairs: Vec<_> = sample_pairs()
        .iter()
        .map(|p| {
            [
                raf_start(p.raf().unwrap()),
                start(p.jpg().unwrap(), 128 * 1024),
            ]
        })
        .collect();
    let mut slow = Vec::new();
    for grid in [false, true] {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        let tmp = tempfile::tempdir_in(target).unwrap();
        let (open, cache) = (tmp.path().join("open"), tmp.path().join("cache"));
        let day = open.join("day");
        fs::create_dir_all(&day).unwrap();
        copy(&pairs, &open, 0..BEFORE);
        // Long enough for the files to count as whole.
        #[expect(
            clippy::disallowed_methods,
            reason = "the files count as whole only after a while"
        )]
        thread::sleep(Duration::from_secs(1));

        let cache = Arc::new(Cache::new(&cache, DEFAULT_LIMIT));
        let mut harness = one_device::builder()
            .with_size([1400.0, 900.0])
            .with_step_dt(FRAME.as_secs_f32())
            .build_eframe(move |cc| App::new(&cc.egui_ctx, Some(open), Some(cache)));
        waits::until(&mut harness, "the end of the scan", |harness| {
            !harness.state().is_scanning()
        });
        if grid {
            harness.key_press(egui::Key::G);
        }
        harness.run_steps(60);

        let from = pairs.clone();
        let copying = thread::spawn(move || {
            let began = Instant::now();
            copy(&from, &day, BEFORE..BEFORE + PHOTOS);
            (began.elapsed(), Instant::now())
        });
        // In the strip or the grid, each with both of its files.
        let all = |rows: &[Row]| {
            rows.len() == BEFORE + PHOTOS && rows.iter().all(|row| row.kind == Kind::RafJpg)
        };
        let mut times = Vec::new();
        let start = Instant::now();
        let shown = loop {
            assert!(start.elapsed() < Duration::from_secs(300), "never all came");
            if !grid && times.len() % 15 == 0 {
                harness.key_press(egui::Key::ArrowRight);
            }
            let before = Instant::now();
            harness.step();
            times.push(before.elapsed());
            if all(harness.state().rows()) {
                break Instant::now();
            }
            #[expect(
                clippy::disallowed_methods,
                reason = "it draws at the pace of a real window"
            )]
            thread::sleep(FRAME.saturating_sub(before.elapsed()));
        };
        let (took, copied) = copying.join().unwrap();
        times.sort_unstable();
        let at = |part: f64| {
            let count = (times.len() as f64 * part).ceil() as usize;
            times[count.max(1) - 1].as_secs_f64() * 1e3
        };
        let view = if grid { "Grid" } else { "Strip" };
        println!(
            "{view}: {PHOTOS} photos copied in {:.1} s, all shown {:.0} ms later. {} frames: median \
             {:.1} ms, p99 {:.1} ms, worst {:.1} ms",
            took.as_secs_f64(),
            shown.saturating_duration_since(copied).as_secs_f64() * 1e3,
            times.len(),
            at(0.5),
            at(0.99),
            at(1.0),
        );
        // A frame at 60 Hz has 16.7 ms. The one that takes in all the photos can be left out of
        // the 99%.
        if at(0.99) >= 16.0 || at(1.0) >= 25.0 {
            slow.push(view);
        }
    }
    // Only now, so that a slow strip doesn't hide the grid's times.
    assert!(slow.is_empty(), "too slow in: {slow:?}");
}
