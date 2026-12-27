//! Times each dialog, from the key press or the click that opens it until it shows in full, with
//! 3,000 photos open and half of them marked (#348). It also gives the time to the first frame that
//! shows the dialog, and the time to draw the slowest frame. Slow work in a dialog then stands out
//! from the fade.
//! The photos are the first 128 KB of the RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the
//! repo root, written under `target/`. Nothing is drawn on a GPU.
//! Run with `cargo test --release -p cerno-app --test dialog_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine.

use std::fs::{self, File};
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::look;
use cerno_core::{Cache, DEFAULT_LIMIT, Mark, Settings, scan_folder, write_mark};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use newer_found::{NEWER, newer_found};
use sample_pairs::sample_pairs;
use shade::shade;

mod newer_found;
mod one_device;
mod sample_pairs;
mod shade;

const PHOTOS: usize = 3000;
const START: u64 = 128 * 1024;
const FPS: u32 = 60;
const TIMES: usize = 9;
/// How long a scan or a dialog may take. The machine may be busy with other work.
const PATIENCE: Duration = Duration::from_secs(60);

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
    for photo in scan_folder(folder.path()).unwrap().iter().step_by(2) {
        write_mark(photo, Some(&Mark::Delete)).unwrap();
    }
    folder
}

/// The window, whose clock runs in real time.
struct Window {
    harness: Harness<'static, App>,
    start: Instant,
}

impl Window {
    fn open(folder: &Path, cache: &Path) -> Window {
        let cache = Arc::new(Cache::new(cache, DEFAULT_LIMIT));
        let folder = folder.to_path_buf();
        let harness = one_device::builder()
            .with_size([1920.0, 1080.0])
            .with_step_dt(1.0 / FPS as f32)
            .build_eframe(move |cc| {
                // The changes of a real version are after its heading.
                let changelog = include_str!("../../../CHANGELOG.md");
                let (_, changes) = changelog.split_once("\n## ").unwrap();
                let (_, changes) = changes.split_once('\n').unwrap();
                let storage = newer_found(changes);
                App::new(&cc.egui_ctx, Some(folder), Some(cache))
                    .with_settings(None, Settings::default(), Some(&storage))
                    .without_check_at_start()
            });
        // egui_kittest turned the fades off, so this puts back what a real window has.
        look::apply(&harness.ctx);
        Window {
            harness,
            start: Instant::now(),
        }
    }

    /// Draws one frame, and gives how long that took. Then it waits until the next one is due at 60
    /// a second.
    fn frame(&mut self) -> Duration {
        let began = Instant::now();
        // Past what the clock reached while the window was made.
        let clock = 1000.0 + self.start.elapsed().as_secs_f64();
        self.harness.input_mut().time = Some(clock);
        self.harness.step();
        let took = began.elapsed();
        #[expect(
            clippy::disallowed_methods,
            reason = "it draws at the pace of a real window"
        )]
        thread::sleep(Duration::from_secs_f64(1.0 / f64::from(FPS)).saturating_sub(took));
        took
    }

    /// Draws frames until `done` holds, at the pace of a real window.
    fn until(&mut self, what: &str, done: impl Fn(&Window) -> bool) {
        let deadline = Instant::now() + PATIENCE;
        while !done(self) {
            assert!(Instant::now() < deadline, "waited too long for {what}");
            self.frame();
        }
    }

    /// Opens a dialog with `open` and closes it again. Gives the time until it first shows, the
    /// time until it shows in full, and the time the slowest frame took to draw.
    fn time(&mut self, open: &Open) -> [Duration; 3] {
        let pressed = Instant::now();
        open.press(&mut self.harness);
        let (mut first, mut slowest) = (None, Duration::ZERO);
        let full = loop {
            assert!(pressed.elapsed() < PATIENCE, "a dialog never opened");
            let began = pressed.elapsed();
            let took = self.frame();
            slowest = slowest.max(took);
            let shown = shade(&self.harness);
            if shown > 0.0 {
                first.get_or_insert(began + took);
            }
            if shown >= 1.0 {
                break began + took;
            }
        };
        press(&mut self.harness, egui::Key::Escape, egui::Modifiers::NONE);
        self.until("a dialog to close", |window| shade(&window.harness) == 0.0);
        [first.unwrap(), full, slowest]
    }
}

/// What opens a dialog.
enum Open {
    Key(egui::Modifiers, egui::Key),
    Button(String),
}

impl Open {
    fn press(&self, harness: &mut Harness<'_, App>) {
        match self {
            Open::Key(modifiers, key) => press(harness, *key, *modifiers),
            // All in one frame, since kittest's own click takes three.
            Open::Button(label) => {
                let pos = harness.get_by_label(label).rect().center();
                let button = |pressed| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                };
                let click = [egui::Event::PointerMoved(pos), button(true), button(false)];
                harness.input_mut().events.extend(click);
            }
        }
    }
}

fn press(harness: &mut Harness<'_, App>, key: egui::Key, modifiers: egui::Modifiers) {
    let event = |pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    let events = [event(true), event(false)];
    harness.input_mut().events.extend(events);
}

#[test]
#[ignore]
fn every_dialog_opens_quickly() {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&target).unwrap();
    let folder = shoot(&target);
    let cache = tempfile::tempdir_in(&target).unwrap();
    let mut window = Window::open(folder.path(), cache.path());
    window.until("the photos", |window| {
        let app = window.harness.state();
        !app.is_scanning() && app.has_all_details()
    });
    let marked = format!("Show Delete, {} photos", PHOTOS / 2);
    window.until("the marks", |window| {
        let filter = window.harness.query_by_label_contains(&marked);
        filter.is_some()
    });
    let (none, shift, command) = (
        egui::Modifiers::NONE,
        egui::Modifiers::SHIFT,
        egui::Modifiers::COMMAND,
    );
    for (name, open) in [
        ("Settings", Open::Key(none, egui::Key::Comma)),
        ("Keys", Open::Key(shift, egui::Key::Questionmark)),
        ("Export", Open::Key(none, egui::Key::E)),
        ("Apply marks", Open::Key(command, egui::Key::Enter)),
        ("Clear marks", Open::Button("Clear all".into())),
        ("Update", Open::Button(format!("Update to {NEWER}"))),
    ] {
        let mut times: [Vec<Duration>; 3] = Default::default();
        for _ in 0..TIMES {
            for (times, time) in times.iter_mut().zip(window.time(&open)) {
                times.push(time);
            }
        }
        let [first, full, slowest] = times.map(|mut times| {
            let at_first = times[0];
            times.sort();
            let ms = |time: Duration| time.as_secs_f64() * 1000.0;
            format!("{:.0} ms ({:.0})", ms(times[TIMES / 2]), ms(at_first))
        });
        println!("{name}: shows after {first}, in full after {full}, slowest frame {slowest}");
    }
    println!("Each is the median of {TIMES}. The first time it opened is in brackets.");
}
