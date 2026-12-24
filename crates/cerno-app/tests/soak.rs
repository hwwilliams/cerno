//! Drives the window for an hour on photos linked to the sample set, and checks that what Cerno
//! holds stops growing after a warm-up (#234). A texture, an open file or a watch on a folder that
//! Cerno never lets go of would grow a little in each round.
//!
//! Each round visits two folders in turn. In each one it steps through photos at fit and at 100%,
//! marks some, changes the filter, opens and closes each dialog, and undoes the marks. After a
//! round, once a minute in an hour, it records the memory in use, the texture memory, the open
//! files and the folders watched. No GPU draws the pictures, so their memory is counted from
//! egui's list of textures, as in `step_speed`. The numbers go to a CSV file in `target/soak/`,
//! which names no photo.
//!
//! The test fails when the last sixth of the run averages more than 10% above the sixth after the
//! warm-up. For an hour, that compares minutes 50 to 60 with minutes 10 to 20.
//!
//! The photos link to RAF and JPEG pairs in `CERNO_SAMPLES` or `test-photos` at the repo root. The
//! links, the sidecars, the cache and the log go in folders under `target/`. There is no settings
//! file and no trash, and nothing checks for updates.
//! `CERNO_SOAK_MINUTES` sets the length, 60 by default. Run with
//! `MALLOC_MMAP_THRESHOLD_=131072 MALLOC_TRIM_THRESHOLD_=131072 nice cargo test --release -p
//! cerno-app --test soak -- --ignored --nocapture`, on one line.
//! Linux only, since the open files and the watches are counted in `/proc`.

#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant, SystemTime};

use cerno_app::app::App;
use cerno_app::update::FOUND;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Cache, DEFAULT_LIMIT, Kind, Settings, Size, load_picture, scan_folder};
use cerno_test_files::sample_folder;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use log::LevelFilter;

const FPS: u32 = 60;
/// How many times the numbers are recorded over the run at most: once a minute in an hour. A
/// round that takes longer leaves fewer.
const SAMPLES: u32 = 60;
/// The longest side of a texture, as on most GPUs.
const MAX_TEXTURE_SIDE: usize = 8192;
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
/// The settings that make glibc give freed memory back to the system. By default it keeps hundreds of
/// MB of it for later, and the amount changes over an hour. That would count as memory in use, and
/// it would hide a small leak. glibc reads them only as the program starts, so the test can't set
/// them itself.
const GIVE_MEMORY_BACK: [(&str, &str); 2] = [
    ("MALLOC_MMAP_THRESHOLD_", "131072"),
    ("MALLOC_TRIM_THRESHOLD_", "131072"),
];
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

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn shoot() -> Option<Shoot> {
    let samples = sample_folder();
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

/// The name, size and time of every sidecar under `folder` and its subfolders.
fn sidecars(folder: &Path) -> Vec<(PathBuf, u64, SystemTime)> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            found.extend(sidecars(&path));
        } else if path.extension().is_some_and(|ext| ext == "xmp") {
            let meta = fs::metadata(&path).unwrap();
            found.push((path, meta.len(), meta.modified().unwrap()));
        }
    }
    found.sort();
    found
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
        changes: String::new(),
        files: Vec::new(),
    };
    Memory(HashMap::from([(
        FOUND.to_owned(),
        cerno_update::Newer::from(release).to_json(),
    )]))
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
    let (name, shown) = harness
        .query_all_by_role(egui::accesskit::Role::Image)
        .filter_map(|image| image.accesskit_node().label())
        .find_map(|label| {
            let name = |prefix, shown| Some((label.strip_prefix(prefix)?.to_owned(), shown));
            name("Picture of ", true).or_else(|| name("Loading the picture of ", false))
        })?;
    let index = frame_number(&name);
    // A bigger picture is cut into tiles or made smaller.
    let least = least(index).min(MAX_TEXTURE_SIDE);
    let file = format!("{name}.");
    let textures = harness.ctx.tex_manager();
    let textures = textures.read();
    let big_enough = textures.allocated().any(|(_, texture)| {
        texture.name.starts_with("picture ")
            && texture.name.contains(&file)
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

/// Opens `folder` and steps through photos at fit and at 100%. Then it marks some, changes the
/// filter, opens each dialog and undoes the marks.
fn visit(harness: &mut Harness<'_, App>, folder: &Path, photos: usize, full: Least<'_>) {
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
    let before = sidecars(folder);
    for _ in 0..MARKS {
        tap(harness, egui::Key::X);
        tap(harness, egui::Key::ArrowRight);
    }
    // The marks go to sidecars beside the links, never beside the samples.
    until(harness, "the marks to be written", |_| {
        sidecars(folder) != before
    });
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

/// The numbers recorded after a round, once a minute.
#[derive(Debug)]
struct Sample {
    elapsed: Duration,
    rounds: usize,
    /// In RAM and in swap. Other programs can push some of it to swap.
    memory: u64,
    /// The average after each round since the last sample. It depends on the photos a round ends
    /// on, and they come around again every few rounds. So one reading a minute could seem to grow
    /// by chance.
    textures: u64,
    open_files: u64,
    watches: u64,
}

const HEADER: &str = "minute,rounds,memory_bytes,texture_bytes,open_files,watches";

impl Sample {
    fn take(elapsed: Duration, rounds: usize, textures: u64) -> Sample {
        let (open_files, watches) = files_and_watches();
        // Cerno goes on without watching when it can't, and zeros would pass the growth check.
        assert!(watches > 0, "no folder is watched");
        Sample {
            elapsed,
            rounds,
            memory: memory(),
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
            self.memory,
            self.textures,
            self.open_files,
            self.watches
        )
    }
}

/// The memory the pictures and thumbnails would take on a GPU.
fn texture_bytes(harness: &Harness<'_, App>) -> u64 {
    let textures = harness.ctx.tex_manager();
    let textures = textures.read();
    textures
        .allocated()
        .map(|(_, t)| t.bytes_used() as u64)
        .sum()
}

/// The memory this process has in RAM and in swap now.
fn memory() -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    let bytes = |field| {
        let kib = status
            .lines()
            .find_map(|line| line.strip_prefix(field))
            .and_then(|value| value.trim().strip_suffix(" kB"))
            .and_then(|kib| kib.trim().parse::<u64>().ok())
            .unwrap_or_else(|| panic!("{field} in KiB"));
        kib * 1024
    };
    bytes("VmRSS:") + bytes("VmSwap:")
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

/// The averages the growth check compares, from values taken at the given minutes of a run that
/// lasts `length` minutes. The first is from one sixth to one third of the way in, after the
/// warm-up, and the second is the last sixth.
fn windows(values: &[(f64, u64)], length: f64) -> (f64, f64) {
    let mean = |from: f64, to: f64| {
        let part: Vec<_> = values
            .iter()
            .filter(|&&(minute, _)| from <= minute && minute < to)
            .map(|&(_, value)| value as f64)
            .collect();
        assert!(
            !part.is_empty(),
            "no samples from minute {from:.1} to {to:.1}; each round took too long"
        );
        part.iter().sum::<f64>() / part.len() as f64
    };
    (
        mean(length / 6.0, length / 3.0),
        mean(length - length / 6.0, f64::INFINITY),
    )
}

/// Says how a number grew, when the last sixth averages more than 10% above the sixth after the
/// warm-up.
fn growth(name: &str, values: &[(f64, u64)], length: f64) -> Option<String> {
    let (warm, last) = windows(values, length);
    (last > warm * MOST_GROWTH).then(|| {
        format!(
            "{name} kept growing: {last:.0} on average at the end, against {warm:.0} after the \
             warm-up"
        )
    })
}

/// Every number that kept growing in a run that lasts `length` minutes.
fn growths(samples: &[Sample], length: f64) -> Vec<String> {
    let column = |get: fn(&Sample) -> u64| {
        samples
            .iter()
            .map(|sample| (sample.elapsed.as_secs_f64() / 60.0, get(sample)))
            .collect::<Vec<_>>()
    };
    [
        ("memory in use", column(|s| s.memory)),
        ("texture memory", column(|s| s.textures)),
        ("open files", column(|s| s.open_files)),
        ("watched folders", column(|s| s.watches)),
    ]
    .into_iter()
    .filter_map(|(name, values)| growth(name, &values, length))
    .collect()
}

fn minutes() -> f64 {
    let Ok(minutes) = std::env::var("CERNO_SOAK_MINUTES") else {
        return 60.0;
    };
    match minutes.parse::<f64>() {
        Ok(minutes) if minutes.is_finite() && minutes > 0.0 => minutes,
        _ => panic!("CERNO_SOAK_MINUTES is {minutes:?}, not a number of minutes above 0"),
    }
}

#[test]
#[ignore]
fn an_hour_of_use_leaves_nothing_growing() {
    let soak = root().join("target/soak");
    fs::create_dir_all(&soak).unwrap();
    // Writes the log at its default level, as Cerno does (D-152).
    let _ = LogFile::start(soak.join("logs"), LevelFilter::Info, Homes::of_user(), None).install();
    let Some(shoot) = shoot() else { return };
    for (name, value) in GIVE_MEMORY_BACK {
        assert_eq!(
            std::env::var(name).as_deref(),
            Ok(value),
            "run the test with {name}={value}, or freed memory counts as memory in use"
        );
    }
    let before = listing(&shoot.samples);
    let unchanged = || {
        assert_eq!(
            listing(&shoot.samples),
            before,
            "the run changed the samples"
        )
    };
    let folders: Vec<_> = FOLDERS
        .iter()
        .map(|&(name, kinds)| (shoot.tmp.path().join(name), kinds.len() * PER_FOLDER))
        .collect();
    let full = |frame| shoot.full[&frame];

    let cache = Arc::new(Cache::new(&shoot.tmp.path().join("cache"), DEFAULT_LIMIT));
    let mut harness = Harness::builder()
        .with_size([1920.0, 1080.0])
        .with_step_dt(1.0 / FPS as f32)
        .build_eframe(move |cc| {
            // The lazy renderer otherwise keeps every texture upload until it renders.
            cc.egui_ctx.on_end_pass(
                "discard texture uploads",
                Arc::new(|ctx| ctx.tex_manager().write().take_delta().clear()),
            );
            let storage = newer_found();
            App::new(&cc.egui_ctx, None, Some(cache))
                .with_settings(None, Settings::default(), Some(&storage))
                .without_check_at_start()
        });
    harness.input_mut().max_texture_side = Some(MAX_TEXTURE_SIDE);

    let minutes = minutes();
    let length = Duration::from_secs_f64(minutes * 60.0);
    let every = length / SAMPLES;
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
    let mut samples = Vec::new();
    let mut textures = Vec::new();
    let mut rounds = 0;
    while start.elapsed() < length {
        // Each round ends in the same folder, since the folders differ in how many subfolders are
        // watched.
        for (folder, photos) in &folders {
            visit(&mut harness, folder, *photos, &full);
        }
        rounds += 1;
        // Lets the loaders finish with their files. A 100% picture that finished loading late also
        // gives way to a smaller one, which would otherwise look like growth.
        for _ in 0..FPS {
            frame(&mut harness);
        }
        textures.push(texture_bytes(&harness));
        if rounds == 1 {
            unchanged();
        }
        if start.elapsed() >= every * (samples.len() as u32 + 1) {
            let average = textures.iter().sum::<u64>() / textures.len() as u64;
            textures.clear();
            let sample = Sample::take(start.elapsed(), rounds, average);
            println!("{}", sample.row());
            writeln!(out, "{}", sample.row()).unwrap();
            samples.push(sample);
        }
    }
    unchanged();
    let grown = growths(&samples, minutes);
    assert!(grown.is_empty(), "{}", grown.join("\n"));
}

mod growth_check {
    use super::*;

    /// One value a minute for an hour, from minute 1 to minute 60.
    fn hour(value: impl Fn(u64) -> u64) -> Vec<(f64, u64)> {
        (1..=60)
            .map(|minute| (minute as f64, value(minute)))
            .collect()
    }

    #[test]
    fn a_flat_line_with_noise_passes() {
        assert_eq!(growth("x", &hour(|m| 1000 + (m * 37 % 11)), 60.0), None);
    }

    #[test]
    fn a_steady_climb_fails() {
        assert!(growth("x", &hour(|m| 1000 + m * 10), 60.0).is_some());
    }

    #[test]
    fn a_climb_during_the_warm_up_passes() {
        assert_eq!(growth("x", &hour(|m| 500 + 50 * m.min(10)), 60.0), None);
    }

    #[test]
    fn a_spike_in_the_middle_passes() {
        let spike = |m| if (30..40).contains(&m) { 5000 } else { 1000 };
        assert_eq!(growth("x", &hour(spike), 60.0), None);
    }

    #[test]
    fn growth_just_under_ten_percent_passes_and_just_over_fails() {
        let with_end = |end| hour(move |m| if m >= 50 { end } else { 1000 });
        assert_eq!(growth("x", &with_end(1099), 60.0), None);
        assert!(growth("x", &with_end(1101), 60.0).is_some());
    }

    #[test]
    fn the_windows_are_minutes_10_to_20_and_50_to_60_of_an_hour() {
        assert_eq!(windows(&hour(|m| m), 60.0), (14.5, 55.0));
    }

    #[test]
    fn a_shorter_run_compares_the_same_sixths_of_it() {
        let values: Vec<_> = (1..=12).map(|tenth| (tenth as f64 / 10.0, tenth)).collect();
        assert_eq!(windows(&values, 1.2), (2.5, 11.0));
    }

    #[test]
    #[should_panic(expected = "each round took too long")]
    fn rounds_too_slow_to_fill_a_window_fail() {
        windows(&[(1.0, 1), (59.0, 1)], 60.0);
    }

    #[test]
    fn each_number_is_checked_on_its_own() {
        let samples: Vec<Sample> = (1..=60)
            .map(|minute| Sample {
                elapsed: Duration::from_secs(60 * minute),
                rounds: minute as usize,
                memory: 1000,
                textures: 1000,
                open_files: 20 + u64::from(minute >= 30),
                watches: 6 + minute / 10,
            })
            .collect();
        let grown = growths(&samples, 60.0);
        assert_eq!(grown.len(), 1, "{grown:?}");
        assert!(grown[0].starts_with("watched folders"), "{grown:?}");
    }
}
