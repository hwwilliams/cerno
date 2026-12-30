//! Times opening a folder of 3,000 photos: until the first screen of thumbnails shows, and until the
//! shot details of every photo have been read. It opens the folder with its files on the disk and an
//! empty cache, then with its files in memory and an empty cache, then with the cache filled.
//! The photos are the first 128 KB of the RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the
//! repo root, written under `target/`. Python takes the files out of memory.
//! Run with `cargo test --release -p cerno-app --test open_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine. Only Linux
//! can take the files out of memory like this, so elsewhere the first of the three is left out.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Cache, DEFAULT_LIMIT};
use eframe::egui;
use egui_kittest::Harness;
use grid_cells::thumbnail_coverage;
use log::LevelFilter;
use sample_pairs::sample_pairs;

mod grid_cells;
mod one_device;
mod sample_pairs;

const PHOTOS: usize = 3000;
const START: u64 = 128 * 1024;
const TIMES: usize = 5;

/// Writes every file to the disk, and drops it from memory.
const DROP_FROM_MEMORY: &str = "
import os, sys
for entry in os.scandir(sys.argv[1]):
    file = os.open(entry.path, os.O_RDONLY)
    os.fsync(file)
    os.posix_fadvise(file, 0, 0, os.POSIX_FADV_DONTNEED)
    os.close(file)
";

fn shoot(target: &Path) -> tempfile::TempDir {
    let start = |path: Option<&Path>| {
        let mut start = Vec::new();
        let file = File::open(path.unwrap()).unwrap();
        file.take(START).read_to_end(&mut start).unwrap();
        start
    };
    let pairs: Vec<_> = sample_pairs()
        .iter()
        .map(|p| [start(p.raf()), start(p.jpg())])
        .collect();
    let folder = tempfile::tempdir_in(target).unwrap();
    for (i, [raf, jpg]) in pairs.iter().cycle().take(PHOTOS).enumerate() {
        fs::write(folder.path().join(format!("frame-{i:04}.raf")), raf).unwrap();
        fs::write(folder.path().join(format!("frame-{i:04}.jpg")), jpg).unwrap();
    }
    folder
}

/// Whether every photo that shows in the grid has its thumbnail.
fn is_screen_full(harness: &Harness<'_, App>) -> bool {
    let coverage = thumbnail_coverage(harness, "  ·  RAF+JPG");
    coverage.is_some_and(|(loaded, visible)| loaded == visible)
}

/// Opens the folder in the grid. Gives the time to the first screen of thumbnails, and to the last
/// photo's details.
fn open(folder: &Path, cache: &Path) -> [Duration; 2] {
    let cache = Arc::new(Cache::new(cache, DEFAULT_LIMIT));
    let folder = folder.to_path_buf();
    let start = Instant::now();
    let mut harness = one_device::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| App::new(&cc.egui_ctx, Some(folder), Some(cache)));
    harness.key_press(egui::Key::G);
    let (mut screen, mut details) = (None, None);
    // A loop of its own, since it takes the time of two things as they come.
    while screen.is_none() || details.is_none() {
        assert!(start.elapsed() < Duration::from_secs(60), "it never opened");
        harness.step();
        if details.is_none() && harness.state().has_all_details() {
            details = Some(start.elapsed());
        }
        if screen.is_none() && is_screen_full(&harness) {
            screen = Some(start.elapsed());
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "it times two things as they come"
        )]
        thread::sleep(Duration::from_millis(1));
    }
    [screen.unwrap(), details.unwrap()]
}

#[test]
#[ignore]
fn opening_3000_photos_is_quick() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&target).unwrap();
    // Writes the log at its default level, as Cerno does (D-152).
    let logs = target.join("speed-logs");
    let _ = LogFile::start(logs, LevelFilter::Info, Homes::of_user(), None).install();
    let folder = shoot(&target);
    let time = |name: &str, [screen, details]: [Duration; 2]| {
        println!(
            "{name}: first screen {} ms, every photo's details {} ms",
            screen.as_millis(),
            details.as_millis()
        );
    };
    for _ in 0..TIMES {
        if cfg!(target_os = "linux") {
            let cache = tempfile::tempdir_in(&target).unwrap();
            let dropped = Command::new("python3")
                .args(["-c", DROP_FROM_MEMORY])
                .arg(folder.path())
                .status();
            assert!(dropped.is_ok_and(|status| status.success()));
            time("From the disk", open(folder.path(), cache.path()));
        }
        let empty = tempfile::tempdir_in(&target).unwrap();
        time("From memory", open(folder.path(), empty.path()));
        time("With the cache filled", open(folder.path(), empty.path()));
    }
}
