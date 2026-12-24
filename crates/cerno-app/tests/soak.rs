//! Drives the window for an hour on photos linked to the sample set, and checks that what Cerno
//! holds stops growing after a warm-up (#234). A texture, an open file or a watch on a folder that
//! Cerno never lets go of would grow a little in each round.
//!
//! Each round opens the other of two folders, steps through photos at fit and at 100%, marks some,
//! changes the filter, opens and closes each dialog, and undoes the marks. Sixty times over the run
//! it records the resident memory, the texture memory, the open files and the folders watched. No
//! GPU draws the pictures, so their memory is counted from egui's list of textures, as in
//! `step_speed`. The numbers go to a CSV file in `target/soak/`, which names no photo.
//!
//! The test fails when the last sixth of the run averages more than 10% above the sixth after the
//! warm-up. For an hour, that compares minutes 50 to 60 with minutes 10 to 20.
//!
//! The photos link to RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the repo root. The
//! links, the sidecars, the cache and the log go in folders under `target/`. There is no settings
//! file and no trash, and nothing checks for updates.
//! `CERNO_SOAK_MINUTES` sets the length, 60 by default. Run with
//! `nice cargo test --release -p cerno-app --test soak -- --ignored --nocapture`.
//! Linux only, since the open files and the watches are counted in `/proc`.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use cerno_app::app::App;
use cerno_app::update::FOUND;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Cache, DEFAULT_LIMIT, Kind, Settings, Size, load_picture, scan_folder};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use log::LevelFilter;

const FPS: u32 = 60;
/// How many times the numbers are recorded over the run: once a minute in an hour.
const SAMPLES: usize = 60;
/// How far the last sixth of the run may average above the sixth after the warm-up.
const MOST_GROWTH: f64 = 1.10;
/// How many photos each subfolder holds.
const PER_FOLDER: usize = 40;
/// Photos stepped through in each round, at fit and at 100%.
const FIT_STEPS: usize = 20;
const FULL_STEPS: usize = 4;
/// Photos marked and unmarked in each round.
const MARKS: usize = 3;
const _: () = assert!(MARKS % 2 == 1);
/// How long a picture, a scan or a dialog may take. The machine may be busy with other work.
const PATIENCE: Duration = Duration::from_secs(60);
/// The version the Update dialog offers. Nothing downloads it.
const NEWER: &str = "99.0.0";

/// The two folders the rounds take turns on, and the kind of photo in each of their subfolders.
/// Photos with a RAF alone have their raw developed at 100%.
const FOLDERS: [(&str, &[Kind]); 2] = [
    ("a", &[Kind::RafJpg, Kind::RafJpg, Kind::Jpg]),
    ("b", &[Kind::RafJpg, Kind::Raf]),
];

/// The folders of links to the samples, the long side at 100% of each photo by its frame number,
/// and the samples' folder.
struct Shoot {
    tmp: tempfile::TempDir,
    full: HashMap<usize, usize>,
    samples: PathBuf,
}

impl Shoot {
    fn folder(&self, name: &str) -> PathBuf {
        self.tmp.path().join(name)
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn shoot() -> Option<Shoot> {
    let samples =
        std::env::var_os("CERNO_SAMPLES").map_or_else(|| root().join("test-photos"), PathBuf::from);
    let samples = match fs::canonicalize(&samples) {
        Ok(path) => path,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            println!(
                "Skipped: no samples at {}. Set CERNO_SAMPLES to their folder.",
                samples.display()
            );
            return None;
        }
        Err(err) => panic!("could not read samples at {}: {err}", samples.display()),
    };
    let pairs: Vec<_> = scan_folder(&samples)
        .unwrap()
        .into_iter()
        .filter(|photo| photo.kind() == Kind::RafJpg)
        .collect();
    if pairs.is_empty() {
        println!("Skipped: no RAF+JPG sample pairs at {}.", samples.display());
        return None;
    }

    let target = root().join("target");
    fs::create_dir_all(&target).unwrap();
    let tmp = tempfile::tempdir_in(target).unwrap();
    let mut pair = pairs.iter().cycle().enumerate();
    // Photos linked to the same sample, of the same kind, have the same size.
    let mut sizes = HashMap::new();
    let mut full = HashMap::new();
    for (folder, kinds) in FOLDERS {
        for (sub, &kind) in kinds.iter().enumerate() {
            let sub = tmp.path().join(folder).join((sub + 1).to_string());
            fs::create_dir_all(&sub).unwrap();
            for (i, photo) in pair.by_ref().take(PER_FOLDER) {
                let name = |ext| sub.join(format!("frame-{i:04}.{ext}"));
                if kind != Kind::Jpg {
                    symlink(photo.raf().unwrap(), name("raf")).unwrap();
                }
                if kind != Kind::Raf {
                    symlink(photo.jpg().unwrap(), name("jpg")).unwrap();
                }
            }
            for photo in scan_folder(&sub).unwrap() {
                let frame = frame_number(&photo.base().to_string_lossy());
                let long_side = sizes
                    .entry((frame % pairs.len(), kind != Kind::Jpg, kind != Kind::Raf))
                    .or_insert_with(|| {
                        let picture = load_picture(&photo, Size::long_side(100)).unwrap();
                        picture.full.0.max(picture.full.1) as usize
                    });
                full.insert(frame, *long_side);
            }
        }
    }
    Some(Shoot { tmp, full, samples })
}

/// The number in a photo's name, such as 12 for `frame-0012`.
fn frame_number(name: &str) -> usize {
    name.strip_prefix("frame-")
        .and_then(|number| number.parse().ok())
        .unwrap_or_else(|| panic!("{name} isn't a frame's name"))
}

/// The name, size and time of each file in `folder`, to check that the run changed none of them.
fn listing(folder: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut files: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            let meta = entry.metadata().unwrap();
            (entry.path(), meta.len(), meta.modified().unwrap())
        })
        .collect();
    files.sort();
    files
}

/// Every sidecar under `folder` and its subfolders.
fn sidecars(folder: &Path) -> usize {
    fs::read_dir(folder)
        .unwrap()
        .map(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                sidecars(&path)
            } else {
                usize::from(path.extension().is_some_and(|ext| ext == "xmp"))
            }
        })
        .sum()
}

/// eframe's storage, held in memory. It tells the window that a newer version is out, so the
/// Update dialog can open.
#[derive(Default)]
struct Memory(HashMap<String, String>);

impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

fn newer_found() -> Memory {
    let release = cerno_update::Release {
        version: cerno_update::Version::parse(NEWER).unwrap(),
        page: "https://example.com/release".into(),
        notes: String::new(),
        files: Vec::new(),
    };
    let mut storage = Memory::default();
    eframe::Storage::set_string(&mut storage, FOUND, release.to_json());
    storage
}

fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

fn tap_with(harness: &mut Harness<'_, App>, modifiers: egui::Modifiers, k: egui::Key) {
    harness
        .input_mut()
        .events
        .extend([key(k, true, modifiers), key(k, false, modifiers)]);
    frame(harness);
}

fn tap(harness: &mut Harness<'_, App>, k: egui::Key) {
    tap_with(harness, egui::Modifiers::NONE, k);
}

/// Draws one frame, at about the pace of a real window.
fn frame(harness: &mut Harness<'_, App>) {
    thread::sleep(Duration::from_secs_f64(1.0 / f64::from(FPS)));
    harness.step();
}

/// Draws frames until `done` holds.
fn until(harness: &mut Harness<'_, App>, what: &str, done: impl Fn(&Harness<'_, App>) -> bool) {
    let deadline = Instant::now() + PATIENCE;
    while !done(harness) {
        assert!(Instant::now() < deadline, "waited too long for {what}");
        frame(harness);
    }
}

/// The fewest px on its long side that each photo's picture needs, by its frame number.
type Least<'a> = &'a dyn Fn(usize) -> usize;

/// Any picture at all.
fn any_size(_: usize) -> usize {
    1
}

/// The frame number of the photo in full view, and whether its picture has at least `least` px on
/// its long side.
fn picture(harness: &Harness<'_, App>, least: Least<'_>) -> Option<(usize, bool)> {
    // The focus point is an image too (D-98), so the picture is found by its label.
    let (number, shown) = harness
        .query_all_by_role(egui::accesskit::Role::Image)
        .filter_map(|image| image.accesskit_node().label())
        .find_map(|label| {
            let number = |prefix, shown| Some((label.strip_prefix(prefix)?.to_owned(), shown));
            number("Picture of frame-", true)
                .or_else(|| number("Loading the picture of frame-", false))
        })?;
    let index = frame_number(&format!("frame-{number}"));
    let least = least(index);
    let textures = harness.ctx.tex_manager();
    let textures = textures.read();
    let big_enough = textures.allocated().any(|(_, texture)| {
        texture.name.starts_with("picture ")
            && texture.name.contains(&format!("frame-{number}."))
            && texture.resolution.into_iter().max() >= Some(least)
    });
    Some((index, shown && big_enough))
}

fn wait_for_picture(harness: &mut Harness<'_, App>, least: Least<'_>) -> usize {
    until(harness, "the picture", |harness| {
        picture(harness, least).is_some_and(|(_, shown)| shown)
    });
    picture(harness, least).unwrap().0
}

/// Steps to the next photo in full view and waits for its picture. At the last photo, it goes back
/// to the first.
fn step(harness: &mut Harness<'_, App>, least: Least<'_>) {
    let before = wait_for_picture(harness, least);
    tap(harness, egui::Key::ArrowRight);
    frame(harness);
    if picture(harness, least).is_some_and(|(index, _)| index == before) {
        tap(harness, egui::Key::Home);
    }
    wait_for_picture(harness, least);
}

/// Opens `folder` and waits for its scan to end.
fn open(harness: &mut Harness<'_, App>, folder: &Path, photos: usize) {
    harness.state_mut().open(folder.to_path_buf());
    until(harness, "the scan", |harness| {
        !harness.state().is_scanning()
    });
    let title = format!(" · {photos} photos");
    until(harness, "the photo count", |harness| {
        harness.query_by_label_contains(&title).is_some()
    });
}

fn pick_filter(harness: &mut Harness<'_, App>, name: &str) {
    let label = format!("Show {name}, ");
    until(harness, &label, |harness| {
        harness.query_by_label_contains(&label).is_some()
    });
    harness.get_by_label_contains(&label).click();
    frame(harness);
}

/// Opens a dialog with `open`, checks that its heading shows, closes it with `close` and checks
/// that it went.
fn open_and_close(
    harness: &mut Harness<'_, App>,
    heading: &str,
    open: impl FnOnce(&mut Harness<'_, App>),
    close: impl FnOnce(&mut Harness<'_, App>),
) {
    let count = |harness: &Harness<'_, App>| harness.query_all_by_label(heading).count();
    let before = count(harness);
    open(harness);
    until(harness, heading, |harness| count(harness) > before);
    close(harness);
    until(harness, &format!("{heading} to close"), |harness| {
        count(harness) == before
    });
}

fn escape(harness: &mut Harness<'_, App>) {
    tap(harness, egui::Key::Escape);
}

fn click(label: impl AsRef<str>) -> impl FnOnce(&mut Harness<'_, App>) {
    move |harness| {
        harness.get_by_label(label.as_ref()).click();
        frame(harness);
    }
}

fn every_dialog(harness: &mut Harness<'_, App>) {
    open_and_close(harness, "Settings", |h| tap(h, egui::Key::Comma), escape);
    open_and_close(
        harness,
        "Keys",
        |h| tap_with(h, egui::Modifiers::SHIFT, egui::Key::Questionmark),
        escape,
    );
    open_and_close(harness, "Export", |h| tap(h, egui::Key::E), escape);
    open_and_close(
        harness,
        "Apply marks",
        |h| tap_with(h, egui::Modifiers::COMMAND, egui::Key::Enter),
        escape,
    );
    // Clear all is on once the marks are read.
    until(harness, "Clear all", |harness| {
        harness
            .query_by_label("Clear all")
            .is_some_and(|button| !button.accesskit_node().is_disabled())
    });
    open_and_close(harness, "Clear marks", click("Clear all"), escape);
    open_and_close(
        harness,
        &format!("Cerno {NEWER} is out"),
        click(format!("Update to {NEWER}")),
        click(cerno_app::update_dialog::NOT_NOW),
    );
}

/// One round: steps through photos in `folder` at fit and at 100%, marks some and changes the
/// filter, opens each dialog, then undoes the marks.
fn round(harness: &mut Harness<'_, App>, folder: &Path, photos: usize, full: Least<'_>) {
    open(harness, folder, photos);
    tap(harness, egui::Key::Enter);
    for _ in 0..FIT_STEPS {
        step(harness, &any_size);
    }
    tap(harness, egui::Key::Z);
    for _ in 0..FULL_STEPS {
        step(harness, full);
    }
    tap(harness, egui::Key::Z);
    // Leaves full view, where the filter and its buttons are.
    escape(harness);

    // At the last photo, two marks fall on one photo and the second takes the first off. With an
    // odd number of presses, at least one photo keeps its mark.
    for _ in 0..MARKS {
        tap(harness, egui::Key::X);
        tap(harness, egui::Key::ArrowRight);
    }
    // The marks go to sidecars beside the links, never beside the samples.
    until(harness, "a sidecar", |_| sidecars(folder) > 0);
    pick_filter(harness, "Delete");
    pick_filter(harness, "Unmarked");
    pick_filter(harness, "All");
    every_dialog(harness);
    for _ in 0..MARKS {
        tap_with(harness, egui::Modifiers::COMMAND, egui::Key::Z);
    }
    until(harness, "the marks to go", |harness| {
        harness
            .query_by_label_contains("Show Delete, 0 photos")
            .is_some()
    });
}

/// The numbers recorded once a minute.
#[derive(Debug, Clone, Copy)]
struct Sample {
    elapsed: Duration,
    rounds: usize,
    resident: u64,
    textures: u64,
    open_files: u64,
    watches: u64,
}

const HEADER: &str = "minute,rounds,resident_bytes,texture_bytes,open_files,watches";

impl Sample {
    fn take(elapsed: Duration, rounds: usize, textures: u64) -> Sample {
        let (open_files, watches) = files_and_watches();
        Sample {
            elapsed,
            rounds,
            resident: resident(),
            textures,
            open_files,
            watches,
        }
    }

    fn row(&self) -> String {
        format!(
            "{:.2},{},{},{},{},{}",
            self.elapsed.as_secs_f64() / 60.0,
            self.rounds,
            self.resident,
            self.textures,
            self.open_files,
            self.watches
        )
    }
}

/// The memory this process has in RAM now.
fn resident() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let kib = status
        .lines()
        .find_map(|line| line.strip_prefix("VmRSS:"))
        .and_then(|value| value.trim().strip_suffix(" kB"))
        .and_then(|kib| kib.trim().parse::<u64>().ok())
        .expect("VmRSS in KiB");
    kib * 1024
}

/// How many files this process has open, and how many folders its inotify instances watch.
fn files_and_watches() -> (u64, u64) {
    let mut files = 0;
    let mut watches = 0;
    for entry in fs::read_dir("/proc/self/fd").unwrap() {
        let entry = entry.unwrap();
        // A file can close while it's counted.
        let Ok(target) = fs::read_link(entry.path()) else {
            continue;
        };
        files += 1;
        if target.as_os_str() == "anon_inode:inotify" {
            let info = Path::new("/proc/self/fdinfo").join(entry.file_name());
            if let Ok(info) = fs::read_to_string(info) {
                watches += info
                    .lines()
                    .filter(|line| line.starts_with("inotify wd:"))
                    .count() as u64;
            }
        }
    }
    // The listing of /proc/self/fd is open while it's read.
    (files - 1, watches)
}

/// The averages the growth check compares: from one sixth to one third of the way in, after the
/// warm-up, and the last sixth.
fn windows(values: &[u64]) -> (f64, f64) {
    let n = values.len();
    assert!(n >= 6, "too few samples to compare: {n}");
    let mean = |part: &[u64]| part.iter().sum::<u64>() as f64 / part.len() as f64;
    (mean(&values[n / 6..n / 3]), mean(&values[n - n / 6..]))
}

/// Says how a number grew, when the last sixth averages more than 10% above the sixth after the
/// warm-up.
fn growth(name: &str, values: &[u64]) -> Option<String> {
    let (warm, last) = windows(values);
    (last > warm * MOST_GROWTH).then(|| {
        format!(
            "{name} kept growing: {last:.0} on average at the end, against {warm:.0} after the \
             warm-up"
        )
    })
}

/// Every number that kept growing.
fn growths(samples: &[Sample]) -> Vec<String> {
    let column = |get: fn(&Sample) -> u64| samples.iter().map(get).collect::<Vec<_>>();
    [
        ("resident memory", column(|s| s.resident)),
        ("texture memory", column(|s| s.textures)),
        ("open files", column(|s| s.open_files)),
        ("watched folders", column(|s| s.watches)),
    ]
    .into_iter()
    .filter_map(|(name, values)| growth(name, &values))
    .collect()
}

fn minutes() -> f64 {
    std::env::var("CERNO_SOAK_MINUTES").map_or(60.0, |minutes| {
        minutes
            .parse()
            .expect("CERNO_SOAK_MINUTES is a number of minutes")
    })
}

#[test]
#[ignore]
fn an_hour_of_use_leaves_nothing_growing() {
    let soak = root().join("target/soak");
    fs::create_dir_all(&soak).unwrap();
    // Writes the log at its default level, as Cerno does (D-152).
    let _ = LogFile::start(soak.join("logs"), LevelFilter::Info, Homes::of_user(), None).install();
    let Some(shoot) = shoot() else { return };
    let before = listing(&shoot.samples);
    let folders: Vec<_> = FOLDERS
        .iter()
        .map(|&(name, kinds)| (shoot.folder(name), kinds.len() * PER_FOLDER))
        .collect();
    let full = |frame| shoot.full[&frame];

    let textures = Arc::new(AtomicUsize::new(0));
    let count = textures.clone();
    let cache = Arc::new(Cache::new(&shoot.tmp.path().join("cache"), DEFAULT_LIMIT));
    let first = folders[0].0.clone();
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
                    count.store(bytes, Ordering::Relaxed);
                }),
            );
            let storage = newer_found();
            App::new(&cc.egui_ctx, Some(first), Some(cache))
                .with_settings(None, Settings::default(), Some(&storage))
                .without_check_at_start()
        });
    harness.input_mut().max_texture_side = Some(8192);

    let minutes = minutes();
    let every = Duration::from_secs_f64(minutes * 60.0 / SAMPLES as f64);
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let csv = soak.join(format!("soak-{stamp}.csv"));
    let mut out = File::create(&csv).unwrap();
    writeln!(out, "{HEADER}").unwrap();
    println!(
        "{minutes} minutes, a sample every {every:?}, written to {}",
        csv.display()
    );
    println!("{HEADER}");

    let start = Instant::now();
    let mut samples = Vec::with_capacity(SAMPLES);
    let mut rounds = 0;
    while samples.len() < SAMPLES {
        let (folder, photos) = &folders[rounds % folders.len()];
        round(&mut harness, folder, *photos, &full);
        rounds += 1;
        if rounds == 1 {
            assert_eq!(
                listing(&shoot.samples),
                before,
                "the run changed the samples"
            );
        }
        // Samples are taken with the same folder open each time, since the folders differ in how
        // many subfolders are watched.
        let due = start.elapsed() >= every * (samples.len() as u32 + 1);
        if due && rounds % folders.len() == 0 {
            let bytes = textures.load(Ordering::Relaxed) as u64;
            let sample = Sample::take(start.elapsed(), rounds, bytes);
            println!("{}", sample.row());
            writeln!(out, "{}", sample.row()).unwrap();
            samples.push(sample);
        }
    }
    assert_eq!(
        listing(&shoot.samples),
        before,
        "the run changed the samples"
    );
    let grown = growths(&samples);
    assert!(grown.is_empty(), "{}", grown.join("\n"));
}

#[cfg(test)]
mod growth_check {
    use super::*;

    #[test]
    fn a_flat_line_with_noise_passes() {
        let values: Vec<u64> = (0..60).map(|i| 1000 + (i * 37 % 11)).collect();
        assert_eq!(growth("x", &values), None);
    }

    #[test]
    fn a_steady_climb_fails() {
        let values: Vec<u64> = (0..60).map(|i| 1000 + i * 10).collect();
        assert!(growth("x", &values).is_some());
    }

    #[test]
    fn a_climb_during_the_warm_up_passes() {
        let values: Vec<u64> = (0..60).map(|i| 500 + 50 * i.min(10)).collect();
        assert_eq!(growth("x", &values), None);
    }

    #[test]
    fn a_spike_in_the_middle_passes() {
        let mut values = vec![1000; 60];
        values[30..40].fill(5000);
        assert_eq!(growth("x", &values), None);
    }

    #[test]
    fn growth_just_under_ten_percent_passes_and_just_over_fails() {
        let with_end = |end| {
            let mut values = vec![1000; 60];
            values[50..].fill(end);
            values
        };
        assert_eq!(growth("x", &with_end(1099)), None);
        assert!(growth("x", &with_end(1101)).is_some());
    }

    #[test]
    fn the_windows_are_minutes_10_to_20_and_50_to_60_of_an_hour() {
        let values: Vec<u64> = (0..60).collect();
        // Minute 11 to 20 is the 11th to 20th sample, numbered from 0.
        assert_eq!(windows(&values), (14.5, 54.5));
    }

    #[test]
    fn each_number_is_checked_on_its_own() {
        let samples: Vec<Sample> = (0..60)
            .map(|i| Sample {
                elapsed: Duration::from_secs(60 * (i + 1)),
                rounds: i as usize,
                resident: 1000,
                textures: 1000,
                open_files: 20 + u64::from(i >= 30),
                watches: 6 + i / 10,
            })
            .collect();
        let grown = growths(&samples);
        assert_eq!(grown.len(), 1, "{grown:?}");
        assert!(grown[0].starts_with("watched folders"), "{grown:?}");
    }
}
