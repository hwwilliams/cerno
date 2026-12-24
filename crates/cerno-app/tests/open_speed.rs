//! Times opening a folder of 3,000 photos: until the first screen of thumbnails shows, and until the
//! shot details of every photo have been read. It opens the folder with its files on the disk and an
//! empty cache, then with its files in memory and an empty cache, then with the cache filled.
//! Last, it opens the folder from memory with a check for a newer version that hangs, as one does
//! with no network, to show that the check doesn't slow the start (D-09).
//! The photos are the first 128 KB of the RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the
//! repo root, written under `target/`. Python takes the files out of memory.
//! Run with `cargo test --release -p cerno-app --test open_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine. Only Linux
//! can take the files out of memory like this, so elsewhere the first of the three is left out.

use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::update::Checker;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Cache, DEFAULT_LIMIT, Kind, scan_folder};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use log::LevelFilter;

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

fn shoot(samples: &Path, target: &Path) -> tempfile::TempDir {
    let pairs = scan_folder(samples).expect("the samples can be read");
    let pairs = pairs.iter().filter(|photo| photo.kind() == Kind::RafJpg);
    let start = |path: Option<&Path>| {
        let mut start = Vec::new();
        let file = File::open(path.unwrap()).unwrap();
        file.take(START).read_to_end(&mut start).unwrap();
        start
    };
    let pairs: Vec<_> = pairs.map(|p| [start(p.raf()), start(p.jpg())]).collect();
    assert!(!pairs.is_empty(), "no RAF+JPG pairs in the samples");
    let folder = tempfile::tempdir_in(target).unwrap();
    for (i, [raf, jpg]) in pairs.iter().cycle().take(PHOTOS).enumerate() {
        fs::write(folder.path().join(format!("frame-{i:04}.raf")), raf).unwrap();
        fs::write(folder.path().join(format!("frame-{i:04}.jpg")), jpg).unwrap();
    }
    folder
}

/// Whether every photo that shows in the grid has its thumbnail.
fn is_screen_full(harness: &Harness<'_, App>) -> bool {
    let cells = harness.query_all_by_label_contains("  ·  RAF+JPG");
    let cells: Vec<_> = cells.map(|cell| cell.rect()).collect();
    let thumbnails = harness.output().shapes.iter().filter_map(|paint| {
        let egui::Shape::Mesh(mesh) = &paint.shape else {
            return None;
        };
        let bounds = mesh.calc_bounds();
        let is_in_a_cell = cells.iter().any(|cell| cell.contains_rect(bounds));
        let is_picture = mesh.texture_id != egui::TextureId::default();
        (is_picture && is_in_a_cell).then_some((bounds, paint.clip_rect))
    });
    let thumbnails: Vec<_> = thumbnails.collect();
    // The grid also has cells past its edge, which don't show.
    let Some((_, grid)) = thumbnails.first() else {
        return false;
    };
    let mut shown = cells
        .iter()
        .filter(|cell| cell.intersect(*grid).is_positive());
    shown.all(|cell| thumbnails.iter().any(|(b, _)| cell.contains_rect(*b)))
}

/// A check for a newer version that waits as long as one with no network may, and then fails.
fn hanging() -> Checker {
    Arc::new(|| {
        thread::sleep(Duration::from_secs(60));
        Err(cerno_update::Error::Unreachable("no network".into()))
    })
}

/// Opens the folder in the grid, checking for a newer version with `checker` as Cerno does at start.
/// Gives the time to the first screen of thumbnails, and to the last photo's details.
fn open(folder: &Path, cache: &Path, checker: Option<Checker>) -> [Duration; 2] {
    let cache = Arc::new(Cache::new(cache, DEFAULT_LIMIT));
    let folder = folder.to_path_buf();
    let start = Instant::now();
    let mut harness = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| {
            let app = App::new(&cc.egui_ctx, Some(folder), Some(cache));
            match checker {
                Some(checker) => app.with_checker(checker),
                None => app,
            }
        });
    harness.key_press(egui::Key::G);
    let (mut screen, mut details) = (None, None);
    while screen.is_none() || details.is_none() {
        assert!(start.elapsed() < Duration::from_secs(60), "it never opened");
        harness.step();
        if details.is_none() && harness.state().has_all_details() {
            details = Some(start.elapsed());
        }
        if screen.is_none() && is_screen_full(&harness) {
            screen = Some(start.elapsed());
        }
        thread::sleep(Duration::from_millis(1));
    }
    [screen.unwrap(), details.unwrap()]
}

#[test]
#[ignore]
fn opening_3000_photos_is_quick() {
    // Writes the log at its default level, as Cerno does (D-152).
    let logs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/speed-logs");
    let _ = LogFile::start(logs, LevelFilter::Info, Homes::of_user(), None).install();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let samples =
        std::env::var_os("CERNO_SAMPLES").map_or_else(|| root.join("test-photos"), PathBuf::from);
    let target = root.join("target");
    fs::create_dir_all(&target).unwrap();
    let folder = shoot(&samples, &target);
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
            time("From the disk", open(folder.path(), cache.path(), None));
        }
        let empty = tempfile::tempdir_in(&target).unwrap();
        time("From memory", open(folder.path(), empty.path(), None));
        time(
            "With the cache filled",
            open(folder.path(), empty.path(), None),
        );
        let empty = tempfile::tempdir_in(&target).unwrap();
        let checking = open(folder.path(), empty.path(), Some(hanging()));
        time("From memory, with the check hanging", checking);
    }
}
