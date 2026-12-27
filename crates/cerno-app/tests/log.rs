//! Writes the log while marks are applied through the window. Only one log can be installed in a
//! process, so this file holds one test, and the log goes to a temp folder.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use cerno_app::app::App;
use cerno_app::run::Places;
use cerno_core::log_file::{Homes, LogFile};
use cerno_core::{Cache, DEFAULT_LIMIT, Mark, Settings, Trash, pair, write_mark};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use log::LevelFilter;

mod one_device;
mod waits;

fn jpeg() -> Vec<u8> {
    let pixels = [200, 120, 40].repeat(160 * 120);
    let image = turbojpeg::Image {
        pixels: pixels.as_slice(),
        width: 160,
        pitch: 3 * 160,
        height: 120,
        format: turbojpeg::PixelFormat::RGB,
    };
    (turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2).unwrap()).to_vec()
}

/// Writes a photo at `path` in `folder`, with `mark`.
fn photo(folder: &Path, path: &str, mark: Option<Mark>) {
    let path = folder.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, jpeg()).unwrap();
    if let Some(mark) = mark {
        write_mark(&pair([path]).remove(0), Some(&mark)).unwrap();
    }
}

/// Waits until the button labelled `label` is on and has stayed in its place, then clicks it.
#[track_caller]
fn click_when_still(harness: &mut Harness<'_, App>, label: &str) {
    let (mut place, mut still) = (egui::Rect::NOTHING, 0);
    waits::until(harness, &format!("{label} in one place"), |h| {
        let now = h
            .query_by_label(label)
            .filter(|button| !button.accesskit_node().is_disabled())
            .map_or(egui::Rect::NOTHING, |button| button.rect());
        let same = now != egui::Rect::NOTHING && now == place;
        still = if same { still + 1 } else { 0 };
        place = now;
        still == 20
    });
    harness.get_by_label(label).click();
}

#[test]
fn applying_marks_logs_each_photo_and_why_one_stayed_and_debug_adds_the_times() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path();
    let logs = home.join("logs");
    let log = LogFile::start(
        logs.clone(),
        LevelFilter::Debug,
        Homes::new(&[home.into()]),
        None,
    )
    .install()
    .unwrap();
    assert_eq!(log.folder(), logs);

    let shoot = home.join("shoot");
    photo(&shoot, "a.jpg", Some(Mark::Delete));
    photo(&shoot, "b.jpg", Some(Mark::Move("./picks".into())));
    // A file with its name is in the way, so it stays (D-128).
    photo(&shoot, "c.jpg", Some(Mark::Move("./picks".into())));
    photo(&shoot, "picks/c.jpg", None);

    let places = Places {
        trash: Some(Trash::in_folder(home.join("Trash"))),
        home: Some(home.join("home")),
    };
    let mut settings = Settings::default();
    settings.targets[0].folder = "./picks".into();
    let folder = shoot.clone();
    let cache = Arc::new(Cache::new(&home.join("cache"), DEFAULT_LIMIT));
    let mut harness = one_device::builder()
        .with_size([1000.0, 700.0])
        .with_max_steps(30)
        .build_eframe(move |cc| {
            App::new(&cc.egui_ctx, Some(folder), Some(cache))
                .with_settings(None, settings, None)
                .with_places(places)
        });
    waits::until(&mut harness, "the scan", |h| !h.state().is_scanning());
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    click_when_still(&mut harness, "Apply 3 marks");
    waits::until(&mut harness, "the message", |h| {
        h.query_by_label_contains("Can't apply the mark of c:")
            .is_some()
    });
    log::logger().flush();

    let text = fs::read_dir(&logs)
        .unwrap()
        .map(|entry| fs::read_to_string(entry.unwrap().path()).unwrap())
        .collect::<String>();
    let lines: Vec<&str> = text.lines().filter_map(|line| line.get(24..)).collect();
    for expected in [
        "info  Applying the marks of 3 photos",
        "info  Put ~/shoot/a.jpg in the trash",
        "info  Moved ~/shoot/b.jpg to ~/shoot/picks",
        "error Can't move ~/shoot/c.jpg to ~/shoot/picks: ~/shoot/picks already has c.jpg",
        "info  Done: 1 to the trash (1 file), 1 to Target 1. 1 still marked.",
        // The warning on screen.
        "warn  Can't apply the mark of c: ~/shoot/picks already has c.jpg",
    ] {
        assert!(lines.contains(&expected), "{expected}\n{text}");
    }
    // At `debug`, how long the picture on screen took (D-150).
    let loaded =
        |l: &&str| l.starts_with("debug Took ") && l.contains(" ms to load ~/shoot/a.jpg at ");
    assert!(lines.iter().any(loaded), "{text}");
    let cached = |l: &&str| l.starts_with("debug The cache added the thumbnail of ~/shoot/");
    assert!(lines.iter().any(cached), "{text}");
    assert!(!text.contains(home.to_str().unwrap()), "{text}");
}
