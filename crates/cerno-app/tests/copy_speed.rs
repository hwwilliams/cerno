//! Measures CPU frame times while 3,000 RAF+JPG photos are copied into a subfolder of the folder
//! that's open, in the strip with a step every quarter of a second, and then in the grid. Each
//! frame's time covers egui's UI pass and the AccessKit update, not tessellation or GPU rendering.
//! The photos are copies of the pairs in `CERNO_SAMPLES` or `test-photos` at the repo root. A file
//! system that can share data between files makes them faster than any card can be read.
//! Run with `cargo test --release -p cerno-app --test copy_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::list::Row;
use cerno_core::{Cache, DEFAULT_LIMIT, Kind, Photo};
use eframe::egui;
use sample_pairs::sample_pairs;

mod one_device;
mod sample_pairs;
mod waits;

const PHOTOS: usize = 3000;
const FRAME: Duration = Duration::from_micros(16_667);
/// How many photos the folder has before the copy.
const BEFORE: usize = 100;

/// Copies `photos`, by number, into `folder`, each RAF before its JPEG.
fn copy(samples: &[Photo], folder: &Path, photos: std::ops::Range<usize>) {
    for i in photos {
        let pair = &samples[i % samples.len()];
        for file in [pair.raf().unwrap(), pair.jpg().unwrap()] {
            let extension = file.extension().unwrap().to_str().unwrap();
            fs::copy(file, folder.join(format!("frame-{i:04}.{extension}"))).unwrap();
        }
    }
}

#[test]
#[ignore]
fn copying_3000_photos_into_the_open_folder_keeps_up() {
    let samples = sample_pairs();
    for grid in [false, true] {
        let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
        fs::create_dir_all(&target).unwrap();
        let tmp = tempfile::tempdir_in(target).unwrap();
        let (open, cache) = (tmp.path().join("open"), tmp.path().join("cache"));
        let day = open.join("day");
        fs::create_dir_all(&day).unwrap();
        copy(&samples, &open, 0..BEFORE);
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

        let from = samples.clone();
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
        println!(
            "{}: {PHOTOS} photos copied in {:.1} s, all shown {:.1} s later. {} frames: median \
             {:.1} ms, p99 {:.1} ms, worst {:.1} ms",
            if grid { "Grid" } else { "Strip" },
            took.as_secs_f64(),
            shown.saturating_duration_since(copied).as_secs_f64(),
            times.len(),
            at(0.5),
            at(0.99),
            at(1.0),
        );
        // A frame at 60 Hz has 16.7 ms.
        assert!(at(0.99) < 16.0, "p99 was {:.1} ms", at(0.99));
        // The one that takes in all the photos can be left out of the 99%.
        assert!(at(1.0) < 25.0, "the worst frame took {:.1} ms", at(1.0));
    }
}
