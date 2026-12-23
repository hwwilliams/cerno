//! Measures CPU frame times while the window steps through a shoot of 3,000 RAF+JPG photos and marks
//! some of them, as all 3,000 export behind it (D-47). After 20 seconds, Stop ends the export. Each
//! frame's time covers egui's UI pass and the AccessKit update, not tessellation or GPU rendering.
//! The photos link to the pairs in `CERNO_SAMPLES` or `test-photos` at the repo root. The links, the
//! marks and the exported files are all in a folder under `target/`, which is deleted at the end.
//! Run with `cargo test --release -p cerno-app --test export_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_core::{Cache, DEFAULT_LIMIT, Kind, Photo, Settings, scan_folder};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{By, Queryable};

const PHOTOS: usize = 3000;
const FRAME: Duration = Duration::from_micros(16_667);
/// How long the frames are measured while the export runs.
const MEASURED: Duration = Duration::from_secs(20);
/// A step to the next photo every quarter of a second, and a mark every second.
const FRAMES_PER_STEP: usize = 15;
const FRAMES_PER_MARK: usize = 60;

fn samples() -> Vec<Photo> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let samples =
        std::env::var_os("CERNO_SAMPLES").map_or_else(|| root.join("test-photos"), PathBuf::from);
    let mut photos = match fs::canonicalize(&samples).and_then(|path| scan_folder(&path)) {
        Ok(photos) => photos,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("could not read samples at {}: {err}", samples.display()),
    };
    photos.retain(|photo| photo.kind() == Kind::RafJpg);
    photos
}

/// Draws frames until `done`, or panics after `secs` seconds.
fn wait(
    harness: &mut Harness<'_, App>,
    what: &str,
    secs: u64,
    done: impl Fn(&Harness<'_, App>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(secs);
    while !done(harness) {
        assert!(Instant::now() < deadline, "{what} never came");
        harness.step();
        thread::sleep(Duration::from_millis(1));
    }
}

/// Clicks the node that `by` finds once the window has come to rest, as a click on a node that
/// moves misses it.
fn click<'a>(harness: &mut Harness<'_, App>, what: &str, by: impl Fn() -> By<'a>) {
    wait(harness, what, 10, |h| h.query(by()).is_some());
    harness.run_steps(10);
    harness.get(by()).click();
    harness.run_steps(2);
}

#[test]
#[ignore]
fn stepping_and_marking_keep_up_while_3000_photos_export() {
    let samples = samples();
    if samples.is_empty() {
        println!("Skipped: no RAF+JPG sample pairs. Set CERNO_SAMPLES to their folder.");
        return;
    }
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&target).unwrap();
    let tmp = tempfile::tempdir_in(target).unwrap();
    let (shoot, out, cache) = (
        tmp.path().join("shoot"),
        tmp.path().join("out"),
        tmp.path().join("cache"),
    );
    fs::create_dir_all(&shoot).unwrap();
    for (i, pair) in samples.iter().cycle().take(PHOTOS).enumerate() {
        for file in [pair.raf().unwrap(), pair.jpg().unwrap()] {
            let extension = file.extension().unwrap().to_str().unwrap();
            symlink(file, shoot.join(format!("frame-{i:04}.{extension}"))).unwrap();
        }
    }
    // A full path, so nothing is written beside the samples the links lead to.
    let settings = Settings {
        export_folder: out.to_str().unwrap().to_owned(),
        ..Settings::default()
    };
    let cache = Arc::new(Cache::new(&cache, DEFAULT_LIMIT));
    let mut harness = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(FRAME.as_secs_f32())
        .with_max_steps(100)
        .build_eframe(move |cc| {
            App::new(&cc.egui_ctx, Some(shoot), Some(cache)).with_settings(None, settings, None)
        });
    wait(&mut harness, "the scan", 30, |h| !h.state().is_scanning());
    harness.run_steps(60);

    harness.key_press(egui::Key::E);
    click(&mut harness, "the photo choices", || {
        By::new().predicate(|n| n.value().is_some_and(|v| v.starts_with("This photo")))
    });
    let all = format!("All photos in view ({PHOTOS})");
    click(&mut harness, &all, || By::new().label(&all));
    let export = format!("Export {PHOTOS} photos");
    click(&mut harness, &export, || By::new().label(&export));
    let began = Instant::now();
    let exporting = |h: &Harness<'_, App>| h.query_by_label_contains("Exporting ").is_some();
    wait(&mut harness, "the export", 10, exporting);

    let (mut times, mut marks) = (Vec::new(), 0);
    let start = Instant::now();
    while start.elapsed() < MEASURED {
        if times.len() % FRAMES_PER_STEP == 0 {
            harness.key_press(egui::Key::ArrowRight);
        }
        if times.len() % FRAMES_PER_MARK == 0 {
            harness.key_press(egui::Key::X);
            marks += 1;
        }
        let before = Instant::now();
        harness.step();
        times.push(before.elapsed());
        thread::sleep(FRAME.saturating_sub(before.elapsed()));
    }
    assert!(
        exporting(&harness),
        "the export ended before the {MEASURED:?} were up"
    );
    // Each mark was on a photo of its own, so the keys weren't lost on the way.
    let marked = format!("{marks} to delete");
    assert!(harness.query_by_label(&marked).is_some(), "no \"{marked}\"");
    click(&mut harness, "Stop", || By::new().label("Stop"));
    let stopped = |h: &Harness<'_, App>| h.query_by_label_contains("Stopped. Exported").is_some();
    wait(&mut harness, "the end of the export", 30, stopped);
    let took = began.elapsed().as_secs_f64();
    let exported = fs::read_dir(&out).unwrap().count();

    times.sort_unstable();
    let at = |part: f64| {
        let count = (times.len() as f64 * part).ceil() as usize;
        times[count.max(1) - 1].as_secs_f64() * 1e3
    };
    println!(
        "{exported} photos exported in {took:.1} s ({:.1} a second). {} frames: median {:.1} ms, \
         p99 {:.1} ms, worst {:.1} ms",
        exported as f64 / took,
        times.len(),
        at(0.5),
        at(0.99),
        at(1.0),
    );
    // A frame at 60 Hz has 16.7 ms.
    assert!(at(0.99) < 16.0, "p99 was {:.1} ms", at(0.99));
    assert!(at(1.0) < 25.0, "the worst frame took {:.1} ms", at(1.0));
}
