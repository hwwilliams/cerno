//! Exports photos through the window's Export dialog, from a temp folder into folders in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use cerno_app::app::App;
use cerno_core::{Mark, Settings, pair, write_mark};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

/// A folder `shoot` with a small JPEG for each name, and its mark. They sort in this order.
fn shoot(photos: &[(&str, Option<Mark>)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let folder = tmp.path().join("shoot");
    fs::create_dir(&folder).unwrap();
    for (minute, (name, mark)) in (1..).zip(photos) {
        let file = folder.join(format!("{name}.jpg"));
        fs::write(&file, jpeg(48, 32)).unwrap();
        let when = UNIX_EPOCH + Duration::from_secs(60 * minute);
        fs::File::open(&file).unwrap().set_modified(when).unwrap();
        if mark.is_some() {
            write_mark(&pair([file]).remove(0), mark.as_ref()).unwrap();
        }
    }
    tmp
}

fn jpeg(width: usize, height: usize) -> Vec<u8> {
    let pixels = [90, 140, 200].repeat(width * height);
    let image = turbojpeg::Image {
        pixels: pixels.as_slice(),
        width,
        pitch: 3 * width,
        height,
        format: turbojpeg::PixelFormat::RGB,
    };
    (turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2).unwrap()).to_vec()
}

/// The window on the folder `shoot` in `tmp`, with `settings`, once the scan has ended.
fn open(tmp: &Path, settings: Settings) -> Harness<'static, App> {
    let folder = tmp.join("shoot");
    let mut harness = Harness::builder()
        .with_size([1000.0, 800.0])
        .with_max_steps(30)
        .build_eframe(move |cc| {
            App::new(&cc.egui_ctx, Some(folder), None).with_settings(None, settings, None)
        });
    wait(&mut harness, "the scan", |h| !h.state().is_scanning());
    harness.run();
    harness
}

/// Draws frames until `done`.
fn wait(harness: &mut Harness<'_, App>, what: &str, done: impl Fn(&Harness<'_, App>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !done(harness) {
        assert!(Instant::now() < deadline, "{what} never came");
        harness.step();
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Waits until the button `label` is there, and says whether it's on.
fn is_on(harness: &mut Harness<'_, App>, label: &str) -> bool {
    wait(harness, label, |h| h.query_by_label(label).is_some());
    harness.run();
    !harness.get_by_label(label).accesskit_node().is_disabled()
}

/// Every file in the folder `export` of the shoot, by name.
fn exported(tmp: &Path) -> Vec<String> {
    let folder = tmp.join("shoot").join("export");
    let names = fs::read_dir(folder).into_iter().flatten();
    let mut names: Vec<String> = names
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_open(harness: &Harness<'_, App>) -> bool {
    harness.query_by_label("Cancel").is_some()
}

#[test]
fn e_opens_the_dialog_and_export_saves_this_photo_in_the_export_folder() {
    let tmp = shoot(&[("a", None), ("b", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    harness.get_by_value("This photo (a)");
    harness.get_by_label_contains("1 photo to ./export, at most 6000 px on the long side");
    harness.get_by_label("Export 1 photo").click();
    harness.run();
    assert!(!is_open(&harness));
    let done = "Exported 1 photo to ./export.";
    wait(&mut harness, done, |h| h.query_by_label(done).is_some());
    assert_eq!(exported(tmp.path()), ["a_24-mp.jpg"]);
}

#[test]
fn the_group_the_filter_shows_is_chosen_and_only_its_photos_export() {
    let delete = Some(Mark::Delete);
    let tmp = shoot(&[("a", None), ("b", delete.clone()), ("c", delete)]);
    let mut harness = open(tmp.path(), Settings::default());
    let filter = "Show Delete, 2 photos";
    wait(&mut harness, filter, |h| h.query_by_label(filter).is_some());
    harness.get_by_label(filter).click();
    harness.run();
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 2 photos"));
    harness.get_by_value("Photos marked for delete (2)");
    harness.get_by_label("Export 2 photos").click();
    let done = "Exported 2 photos to ./export.";
    wait(&mut harness, done, |h| h.query_by_label(done).is_some());
    assert_eq!(exported(tmp.path()), ["b_24-mp.jpg", "c_24-mp.jpg"]);
}

#[test]
fn names_that_would_repeat_with_numbering_off_keep_export_off() {
    let tmp = shoot(&[("a", None), ("b", None), ("c", Some(Mark::Delete))]);
    let settings = Settings {
        name_pattern: "{preset}".to_owned(),
        number_repeated_names: false,
        ..Settings::default()
    };
    let mut harness = open(tmp.path(), settings);
    let filter = "Show Unmarked, 2 photos";
    wait(&mut harness, filter, |h| h.query_by_label(filter).is_some());
    harness.get_by_label(filter).click();
    harness.run();
    harness.key_press(egui::Key::E);
    assert!(!is_on(&mut harness, "Export 2 photos"));
    harness.get_by_label_contains("1 file would repeat a name.");
    assert!(exported(tmp.path()).is_empty());
}

#[test]
fn the_title_bar_button_opens_it_and_cancel_or_esc_closes_it() {
    let tmp = shoot(&[("a", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    harness.get_by_label("Export").click();
    harness.run();
    assert!(is_open(&harness));
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(!is_open(&harness));
    harness.key_press(egui::Key::E);
    harness.run();
    assert!(is_open(&harness));
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness));
    // Nothing was written.
    let folder: PathBuf = tmp.path().join("shoot").join("export");
    assert!(!folder.exists());
}
