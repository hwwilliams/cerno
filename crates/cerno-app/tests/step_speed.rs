//! Measures picture waits at four steps a second, with clipped highlights (H) off and on, held-key
//! speed at fit, off and on too, and peak memory. Nothing is drawn on a GPU, so the pictures' own
//! memory is counted from egui's list of textures, apart from the program's. The samples are in
//! memory after the first pass, so no disk reads are measured.
//! The 3,000 photos link to RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the repo root.
//! Run with `cargo test --release -p cerno-app --test step_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build, real samples and a quiet machine.

use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
#[cfg(windows)]
use std::os::windows::fs::symlink_file as symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::look;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Kind, Size, load_picture, scan_folder};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use log::LevelFilter;

const PHOTOS: usize = 3000;
const FPS: u32 = 60;
const FRAMES_PER_PRESS: u32 = FPS / 4;
const PRESS_INTERVAL: Duration = Duration::from_millis(250);
/// The pictures' limit of 800 MB (D-107), with room for the thumbnails and for a picture that
/// is on its way out.
const MOST_TEXTURE_BYTES: usize = 1_000_000_000;

/// The linked photos, and the long side at 100% of each sample they link to, in turn.
fn shoot() -> Option<(tempfile::TempDir, Vec<usize>)> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let samples =
        std::env::var_os("CERNO_SAMPLES").map_or_else(|| root.join("test-photos"), PathBuf::from);
    let pairs = match fs::canonicalize(&samples).and_then(|path| scan_folder(&path)) {
        Ok(photos) => photos
            .into_iter()
            .filter(|photo| photo.kind() == Kind::RafJpg)
            .collect::<Vec<_>>(),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(err) => panic!("could not read samples at {}: {err}", samples.display()),
    };
    if pairs.is_empty() {
        println!(
            "Skipped: no RAF+JPG sample pairs at {}. Set CERNO_SAMPLES to their folder.",
            samples.display()
        );
        return None;
    }

    let target = root.join("target");
    fs::create_dir_all(&target).unwrap();
    let folder = tempfile::tempdir_in(target).unwrap();
    for (i, pair) in pairs.iter().cycle().take(PHOTOS).enumerate() {
        symlink(
            pair.raf().unwrap(),
            folder.path().join(format!("frame-{i:04}.raf")),
        )
        .unwrap();
        symlink(
            pair.jpg().unwrap(),
            folder.path().join(format!("frame-{i:04}.jpg")),
        )
        .unwrap();
    }
    println!("{PHOTOS} photos linked from {} sample pairs", pairs.len());
    let long_side = |pair| {
        let (width, height) = load_picture(pair, Size::long_side(100)).unwrap().full;
        width.max(height) as usize
    };
    Some((folder, pairs.iter().map(long_side).collect()))
}

fn key(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

fn tap(harness: &mut Harness<'_, App>, k: egui::Key) {
    harness
        .input_mut()
        .events
        .extend([key(k, true), key(k, false)]);
}

struct Picture {
    index: usize,
    shown: bool,
}

/// The photo in full view. It counts as shown once its picture is as many px on its long side as
/// `least` says, which holds a number for each photo and then starts over.
fn picture(harness: &Harness<'_, App>, least: &[usize]) -> Picture {
    // The focus point is an image too (D-98), so the picture is found by its label.
    let labels: Vec<String> = harness
        .query_all_by_role(egui::accesskit::Role::Image)
        .filter_map(|image| image.accesskit_node().label())
        .collect();
    let (index, shown) = labels
        .iter()
        .find_map(|label| {
            let shown = |prefix, shown| Some((label.strip_prefix(prefix)?, shown));
            shown("Picture of frame-", true)
                .or_else(|| shown("Loading the picture of frame-", false))
        })
        .unwrap_or_else(|| panic!("unexpected full-view pictures: {labels:?}"));
    let number: usize = index
        .parse()
        .expect("the photo name ends in a frame number");
    let least = least[number % least.len()];
    let textures = harness.ctx.tex_manager();
    let textures = textures.read();
    let big_enough = || {
        textures.allocated().any(|(_, texture)| {
            texture.name.starts_with("picture ")
                && texture.name.contains(&format!("frame-{index}."))
                && texture.resolution.into_iter().max() >= Some(least)
        })
    };
    Picture {
        shown: shown && big_enough(),
        index: number,
    }
}

fn wait_for_picture(harness: &mut Harness<'_, App>, index: usize, least: &[usize]) -> Picture {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let current = picture(harness, least);
        assert_eq!(current.index, index);
        if current.shown {
            return current;
        }
        assert!(Instant::now() < deadline, "frame-{index:04} never showed");
        thread::sleep(Duration::from_secs_f64(1.0 / f64::from(FPS)));
        harness.step();
    }
}

fn wait_for_frame(start: Instant, frame: u32) {
    let due = start + Duration::from_secs_f64(f64::from(frame) / f64::from(FPS));
    thread::sleep(due.saturating_duration_since(Instant::now()));
}

/// How soon the pictures showed in one run at four steps a second.
struct Pace {
    name: &'static str,
    steps: u32,
    /// How many showed at once.
    instant: usize,
    worst: Duration,
}

impl Pace {
    /// Asserts that at least `least` pictures showed at once, and each one before the next step. A
    /// few may take a moment, on a machine that is busy with something else.
    fn check(&self, least: usize) {
        let Pace {
            name,
            steps,
            instant,
            worst,
        } = self;
        assert!(
            *instant >= least,
            "{name}: only {instant}/{steps} showed at once"
        );
        assert!(
            *worst < PRESS_INTERVAL,
            "{name}: worst picture wait was {worst:?}"
        );
    }
}

/// Steps through `steps` photos from the first, at four a second.
fn steady_pace(
    harness: &mut Harness<'_, App>,
    name: &'static str,
    steps: u32,
    least: &[usize],
) -> Pace {
    let start = Instant::now();
    for frame in 0..FRAMES_PER_PRESS {
        wait_for_frame(start, frame);
        harness.step();
    }

    let mut waits = Vec::with_capacity(steps as usize);
    let mut missed = 0;
    for index in 1..=steps {
        let mut pressed_at = Instant::now();
        let mut wait = None;
        for offset in 0..FRAMES_PER_PRESS {
            wait_for_frame(start, index * FRAMES_PER_PRESS + offset);
            if offset == 0 {
                pressed_at = Instant::now();
                tap(harness, egui::Key::ArrowRight);
            }
            harness.step();
            if wait.is_none() {
                let current = picture(harness, least);
                assert_eq!(current.index, index as usize);
                if current.shown {
                    wait = Some(if offset == 0 {
                        Duration::ZERO
                    } else {
                        pressed_at.elapsed()
                    });
                }
            }
        }
        // The next press ends the wait if this photo still hasn't shown.
        missed += usize::from(wait.is_none());
        waits.push(wait.unwrap_or(PRESS_INTERVAL));
    }

    waits.sort_unstable();
    let instant = waits.iter().filter(|&&w| w.is_zero()).count();
    let median = (waits[(waits.len() - 1) / 2] + waits[waits.len() / 2]) / 2;
    let p99 = waits[(waits.len() * 99).div_ceil(100) - 1];
    let worst = *waits.last().unwrap();
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    println!(
        "{name}: {instant}/{steps} shown at once ({:.1}%); median {:.3} ms, p99 {:.3} ms, worst {:.3} ms",
        instant as f64 / f64::from(steps) * 100.0,
        ms(median),
        ms(p99),
        ms(worst),
    );
    if missed > 0 {
        println!("{name}: {missed} not shown before the next press, counted as 250 ms");
    }
    Pace {
        name,
        steps,
        instant,
        worst,
    }
}

fn hold_right(harness: &mut Harness<'_, App>, mut current: Picture, seconds: u32) -> Picture {
    let start = Instant::now();
    let deadline = start + Duration::from_secs(u64::from(seconds));
    for frame in 0..seconds * FPS {
        wait_for_frame(start, frame);
        if Instant::now() >= deadline {
            break;
        }
        // Two presses in one frame must not step past an unseen picture.
        let press = key(egui::Key::ArrowRight, true);
        harness.input_mut().events.extend([press.clone(), press]);
        harness.step();
        let next = picture(harness, &[1]);
        if next.index != current.index {
            assert_eq!(
                next.index,
                current.index + 1,
                "the held key skipped a photo"
            );
            assert!(current.shown, "frame-{:04} never showed", current.index);
            current = next;
        } else {
            current.shown |= next.shown;
        }
        if current.index == PHOTOS - 1 && current.shown {
            return current;
        }
    }
    thread::sleep(deadline.saturating_duration_since(Instant::now()));
    current
}

/// Lets the right arrow key go, and waits for the photo it stopped at.
fn let_go(harness: &mut Harness<'_, App>, current: Picture) -> Picture {
    harness
        .input_mut()
        .events
        .push(key(egui::Key::ArrowRight, false));
    harness.step();
    wait_for_picture(harness, current.index, &[1])
}

/// Goes back to the first photo, and waits for it.
fn first_picture(harness: &mut Harness<'_, App>, least: &[usize]) {
    tap(harness, egui::Key::Home);
    harness.step();
    wait_for_picture(harness, 0, least);
}

/// Presses H, and checks that it turned clipped highlights on or off, as `on` says.
fn press_h(harness: &mut Harness<'_, App>, on: bool) {
    tap(harness, egui::Key::H);
    harness.step();
    let red = harness.output().shapes.iter().any(|paint| {
        matches!(&paint.shape, egui::Shape::Mesh(mesh)
            if mesh.vertices.iter().any(|vertex| vertex.color == look::CLIPPED))
    });
    assert_eq!(red, on, "H didn't switch clipped highlights");
}

/// Steps through 200 photos at fit, then holds the key for 10 seconds. Gives the photo it stopped
/// at too.
fn fit_pace(harness: &mut Harness<'_, App>, name: &'static str) -> (Pace, Picture) {
    first_picture(harness, &[1]);
    let pace = steady_pace(harness, name, 200, &[1]);
    let current = wait_for_picture(harness, 200, &[1]);
    let current = hold_right(harness, current, 10);
    let shown = current.index - 200 - usize::from(!current.shown);
    println!(
        "{name}, held key: {shown} photos shown in 10 s ({:.1} photos/s)",
        shown as f64 / 10.0
    );
    assert!(shown > 0, "the held key did not show any new photos");
    (pace, let_go(harness, current))
}

fn peak_rss() -> Option<u64> {
    #[cfg(target_os = "linux")]
    {
        let status = fs::read_to_string("/proc/self/status").expect("read peak resident memory");
        let kib = status
            .lines()
            .find_map(|line| line.strip_prefix("VmHWM:"))
            .and_then(|value| value.trim().strip_suffix(" kB"))
            .and_then(|kib| kib.trim().parse::<u64>().ok())
            .expect("VmHWM in KiB");
        Some(kib * 1024)
    }
    #[cfg(not(target_os = "linux"))]
    None
}

#[test]
#[ignore]
fn stepping_through_3000_photos_keeps_up() {
    // Writes the log at its default level, as Cerno does (D-152).
    let logs = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/speed-logs");
    let _ = LogFile::start(logs, LevelFilter::Info, Homes::of_user(), None).install();
    let Some((tmp, full)) = shoot() else { return };
    let folder = tmp.path().to_path_buf();
    let most_textures = Arc::new(AtomicUsize::new(0));
    let count = most_textures.clone();
    let mut harness = Harness::builder()
        .with_size([1920.0, 1080.0])
        .with_step_dt(1.0 / FPS as f32)
        .build_eframe(move |cc| {
            // The lazy renderer otherwise keeps every texture upload until it renders.
            cc.egui_ctx.on_end_pass(
                "discard texture uploads",
                Arc::new(move |ctx| {
                    let textures = ctx.tex_manager();
                    let mut textures = textures.write();
                    textures.take_delta().clear();
                    let bytes = textures.allocated().map(|(_, t)| t.bytes_used()).sum();
                    count.fetch_max(bytes, Ordering::Relaxed);
                }),
            );
            App::new(&cc.egui_ctx, Some(folder), None)
        });
    harness.input_mut().max_texture_side = Some(8192);
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.state().is_scanning() {
        assert!(Instant::now() < deadline, "the scan never ended");
        harness.step();
        thread::sleep(Duration::from_millis(1));
    }
    harness.get_by_label_contains(" · 3000 photos");
    tap(&mut harness, egui::Key::Enter);
    harness.step();

    let (fit_off, _) = fit_pace(&mut harness, "Fit, H off");
    press_h(&mut harness, true);
    let (fit_on, current) = fit_pace(&mut harness, "Fit, H on");

    let start = peak_rss();
    let before_walk = current.index;
    let current = hold_right(&mut harness, current, 60);
    let end = peak_rss();
    let mib = |bytes: u64| bytes as f64 / (1024.0 * 1024.0);
    let textures = || mib(most_textures.load(Ordering::Relaxed) as u64);
    println!(
        "Continued hold: stepped through {} more photos, reaching {}/{PHOTOS}",
        current.index - before_walk,
        current.index + 1,
    );
    if let (Some(start), Some(end)) = (start, end) {
        println!(
            "Peak resident memory: {:.1} MiB at start, {:.1} MiB at end",
            mib(start),
            mib(end)
        );
    } else {
        println!("Peak resident memory: skipped outside Linux");
    }
    println!("Peak texture memory at fit: {:.1} MiB", textures());
    let_go(&mut harness, current);

    first_picture(&mut harness, &[1]);
    tap(&mut harness, egui::Key::Z);
    harness.step();
    assert!(
        harness.output().shapes.iter().any(|paint| {
            matches!(&paint.shape, egui::Shape::Mesh(mesh)
                if mesh.texture_id != egui::TextureId::default()
                    && mesh.calc_bounds().width() > paint.clip_rect.width())
        }),
        "Z did not zoom the picture beyond the window"
    );
    // H is still on.
    first_picture(&mut harness, &full);
    let zoomed_on = steady_pace(&mut harness, "100% zoom, H on", 40, &full);
    press_h(&mut harness, false);
    first_picture(&mut harness, &full);
    let zoomed_off = steady_pace(&mut harness, "100% zoom, H off", 40, &full);
    if let Some(peak) = peak_rss() {
        println!("Peak resident memory at 100%: {:.1} MiB", mib(peak));
    }
    println!("Peak texture memory at 100%: {:.1} MiB", textures());

    for (pace, least) in [
        (fit_off, 190),
        (fit_on, 190),
        (zoomed_on, 36),
        (zoomed_off, 36),
    ] {
        pace.check(least);
    }
    let most = most_textures.load(Ordering::Relaxed);
    assert!(
        most <= MOST_TEXTURE_BYTES,
        "the textures took {most} bytes at most"
    );
    if let (Some(start), Some(end)) = (start, end) {
        assert!(
            end - start <= 1_500_000_000,
            "peak resident memory grew by more than 1.5 GB"
        );
    }
}
