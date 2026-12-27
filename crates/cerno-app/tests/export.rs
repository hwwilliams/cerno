//! Exports photos through the window's Export dialog, from a temp folder into folders in it.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use cerno_app::app::App;
use cerno_core::{Mark, Settings, pair, write_mark};
use cerno_test_files::raf;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

mod one_device;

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
    let mut harness = one_device::builder()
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
fn apply_crops_sets_the_sizes_and_cuts_the_files_until_its_turned_off() {
    let tmp = shoot(&[("a", None), ("b", None)]);
    let file = |name: &str| tmp.path().join("shoot").join(name);
    for name in ["a.jpg", "b.jpg"] {
        let crop = cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0]);
        cerno_core::write_crop(&pair([file(name)]).remove(0), crop).unwrap();
    }
    // Another app tilted the second one.
    let text = fs::read_to_string(file("b.xmp")).unwrap();
    let tilted = text.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="2""#);
    assert_ne!(tilted, text);
    fs::write(file("b.xmp"), tilted).unwrap();
    let mut harness = open(tmp.path(), Settings::default());
    let badge = "a  ·  JPG only  ·  Cropped";
    wait(&mut harness, badge, |h| h.query_by_label(badge).is_some());
    let size = |name: &str| {
        let jpeg = fs::read(file("export").join(name)).unwrap();
        let header = turbojpeg::read_header(&jpeg).unwrap();
        (header.width, header.height)
    };

    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    harness.get_by_label("24 MP: 24 × 32 px (0.0 MP), quality 90");
    harness.get_by_label_contains(" 1 cropped.");
    harness.get_by_label("Export 1 photo").click();
    let done = "Exported 1 photo to ./export.";
    wait(&mut harness, done, |h| h.query_by_label(done).is_some());
    assert_eq!(size("a_24-mp.jpg"), (24, 32));

    // Turned off from the keyboard. The first message goes first, so the next one is told from it.
    wait(&mut harness, "the message's end", |h| {
        h.query_by_label(done).is_none()
    });
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    harness.get_by_label("Apply crops").focus();
    harness.run();
    harness.key_press(egui::Key::Space);
    harness.run();
    harness.get_by_label("24 MP: 48 × 32 px (0.0 MP), quality 90");
    assert!(harness.query_by_label_contains(" 1 cropped.").is_none());
    harness.get_by_label("Export 1 photo").click();
    wait(&mut harness, done, |h| h.query_by_label(done).is_some());
    assert_eq!(size("a_24-mp_2.jpg"), (48, 32));

    // The tilted one is saved whole, and the message says so.
    harness.key_press(egui::Key::D);
    harness.run();
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    harness.get_by_label_contains(" 1 has a tilted crop, so it's exported whole.");
    harness.get_by_label("Export 1 photo").click();
    let whole = "Exported 1 photo to ./export. 1 was saved whole, since Cerno can't apply its \
                 tilted crop.";
    wait(&mut harness, whole, |h| h.query_by_label(whole).is_some());
    assert_eq!(size("b_24-mp.jpg"), (48, 32));
}

#[test]
fn the_sizes_follow_the_first_photos_files_while_the_dialog_is_open() {
    let tmp = shoot(&[("a", None), ("b", None)]);
    let folder = tmp.path().join("shoot");
    fs::write(folder.join("a.raf"), raf(&jpeg(60, 40), None)).unwrap();
    let mut harness = open(tmp.path(), Settings::default());
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    let size = |width, height| format!("24 MP: {width} × {height} px (0.0 MP), quality 90");
    // Another app saves the file at another size, twice.
    let replace_twice = |harness: &mut Harness<'_, App>, name: &str| {
        for (width, height) in [(80, 40), (24, 64)] {
            let picture = jpeg(width, height);
            let is_raf = name.ends_with(".raf");
            let new = tmp.path().join("new");
            fs::write(&new, if is_raf { raf(&picture, None) } else { picture }).unwrap();
            fs::rename(new, folder.join(name)).unwrap();
            let label = size(width, height);
            wait(harness, &label, |h| h.query_by_label(&label).is_some());
        }
    };
    harness.get_by_label(&size(48, 32));
    replace_twice(&mut harness, "a.jpg");
    harness.get_by_label("The RAF, converted").click();
    harness.run();
    harness.get_by_label(&size(60, 40));
    replace_twice(&mut harness, "a.raf");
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
fn the_top_bar_button_opens_it_and_cancel_or_esc_closes_it() {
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

/// Types `text` in place of what the field called `label` holds.
fn type_in(harness: &mut Harness<'_, App>, label: &str, text: &str) {
    harness.get_by_label(label).focus();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.key_press(egui::Key::Backspace);
    harness.get_by_label(label).type_text(text);
    harness.run();
}

fn click_at(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    harness.hover_at(at);
    harness.drag_at(at);
    harness.drop_at(at);
    harness.run();
}

#[test]
fn enter_presses_export_once_it_is_on() {
    let tmp = shoot(&[("a", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    harness.key_press(egui::Key::Enter);
    let done = "Exported 1 photo to ./export.";
    wait(&mut harness, done, |h| h.query_by_label(done).is_some());
    assert_eq!(exported(tmp.path()), ["a_24-mp.jpg"]);
}

#[test]
fn a_click_outside_closes_the_dialog_only_when_nothing_was_changed() {
    let tmp = shoot(&[("a", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    let outside = egui::pos2(4.0, 4.0);
    harness.key_press(egui::Key::E);
    harness.run();
    click_at(&mut harness, outside);
    assert!(!is_open(&harness));
    harness.key_press(egui::Key::E);
    harness.run();
    harness.get_by_label("The RAF, converted").click();
    harness.run();
    click_at(&mut harness, outside);
    assert!(is_open(&harness));
    harness.get_by_label_contains("You changed the options. Export, or Cancel.");
    harness.get_by_label("Cancel").click();
    harness.run();
    assert!(!is_open(&harness));
}

#[test]
fn enter_in_a_field_that_keeps_export_off_leaves_the_dialog_open() {
    let tmp = shoot(&[("a", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    harness.key_press(egui::Key::E);
    harness.run();
    type_in(&mut harness, "File names", "{name");
    harness.get_by_label_contains("Close {name with a }.");
    for _ in 0..2 {
        harness.key_press(egui::Key::Enter);
        harness.run();
    }
    assert!(is_open(&harness));
    assert!(!is_on(&mut harness, "Export 1 photo"));
}

#[test]
fn in_a_short_window_export_and_cancel_stay_in_view_with_every_problem() {
    let tmp = shoot(&[("a", None)]);
    let mut settings = Settings {
        artist: "x".repeat(1001),
        ..Settings::default()
    };
    settings.presets[0].quality = 40;
    let mut harness = open(tmp.path(), settings);
    harness.set_size(egui::vec2(700.0, 460.0));
    harness.run();
    harness.key_press(egui::Key::E);
    harness.run();
    type_in(&mut harness, "Output folder", "export");
    type_in(
        &mut harness,
        "File names",
        &format!("{{name}}{}", "y".repeat(300)),
    );
    harness.run();
    let window = harness.ctx.content_rect();
    for button in ["Export 1 photo", "Cancel"] {
        let rect = harness.get_by_label(button).rect();
        assert!(
            window.contains_rect(rect),
            "{button} at {rect:?} is outside {window:?}"
        );
    }
}

#[test]
fn a_click_in_the_dialog_leaves_the_keyboard_on_cancel() {
    let tmp = shoot(&[("a", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
        harness.key_press(egui::Key::E);
        assert!(is_on(&mut harness, "Export 1 photo"));
        assert!(harness.get_by_label("Export 1 photo").is_focused());
        harness.get_by_label("Cancel").focus();
        harness.run();
        harness.get_by_label("Apply crops").click_button(button);
        harness.run();
        assert!(harness.get_by_label("Cancel").is_focused(), "{button:?}");
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(!is_open(&harness));
        assert!(exported(tmp.path()).is_empty());
    }
}

/// Where the dialog is, and its buttons.
fn places(harness: &Harness<'_, App>) -> [egui::Rect; 3] {
    let id = egui::Id::unique("export");
    let dialog = harness.ctx.memory(|memory| memory.area_rect(id)).unwrap();
    let export = harness.get_by(|node| {
        let label = node.label().unwrap_or_default();
        label.starts_with("Export ") && label.contains(" photo")
    });
    let cancel = harness.get_by_label("Cancel");
    [dialog, export.rect(), cancel.rect()]
}

/// Picks `choice` in the list that shows `now`.
fn pick(harness: &mut Harness<'_, App>, now: &str, choice: &str) {
    harness.get_by_value(now).scroll_to_me();
    harness.run();
    harness.get_by_value(now).click();
    harness.run();
    harness.get_by_label(choice).click();
    harness.run();
}

#[test]
fn no_choice_and_no_problem_moves_the_buttons_or_the_dialogs_edges() {
    let long = "long".repeat(50);
    let tmp = shoot(&[("a", None), (&long, None), ("c", Some(Mark::Delete))]);
    for size in [[1000.0, 900.0], [720.0, 480.0]] {
        let mut harness = open(tmp.path(), Settings::default());
        harness.set_size(size.into());
        harness.run();
        harness.key_press(egui::Key::E);
        assert!(is_on(&mut harness, "Export 1 photo"));
        let first = places(&harness);
        let window = harness.ctx.content_rect();
        assert!(window.contains_rect(first[0]), "{first:?} in {window:?}");
        let same = |harness: &Harness<'_, App>, after: &str| {
            assert_eq!(places(harness), first, "after {after}, at {size:?}");
        };

        for preset in Settings::default().presets {
            let label = format!("{}: ", preset.name);
            harness.get_by_label_contains(&label).click();
            harness.run();
            same(&harness, &label);
        }
        harness.get_by_label_contains("Custom: ").click();
        harness.run();
        same(&harness, "Custom");
        type_in(&mut harness, "Quality", "5");
        harness.get_by_label("Type a quality from 50 to 100.");
        same(&harness, "a wrong quality");
        type_in(&mut harness, "Quality", "80");
        same(&harness, "the right quality");

        let all = "All photos in view (3)";
        pick(&mut harness, "This photo (a)", all);
        same(&harness, all);
        if size[1] == 900.0 {
            // Custom and a photo's name have both added a line, and the choices still show in full.
            let last = harness.get_by_value("Add a number: _2, _3…").rect();
            let summary = harness.get_by_label_contains("3 photos to ./export").rect();
            assert!(last.bottom() < summary.top(), "{last:?}, {summary:?}");
        }
        harness.get_by_label("The RAF, converted").scroll_to_me();
        harness.run();
        harness.get_by_label("The RAF, converted").click();
        harness.run();
        same(&harness, "The RAF, converted");
        pick(&mut harness, "Add a number: _2, _3…", "Skip that photo");
        same(&harness, "Skip that photo");

        type_in(&mut harness, "File names", "{preset}");
        harness.get_by_label_contains("2 files repeat a name");
        same(&harness, "names that repeat");
        type_in(&mut harness, "Output folder", "export");
        type_in(&mut harness, "File names", "{name");
        harness.get_by_label("Start the folder with ./, ~/ or /.");
        same(&harness, "two problems");
        type_in(&mut harness, "File names", "{name}");
        type_in(&mut harness, "Output folder", &format!("~/{long}/{long}"));
        pick(&mut harness, all, "This photo (a)");
        type_in(&mut harness, "File names", &format!("{long}_{{name}}"));
        let first_file = format!("First file: {long}_a.jpg.");
        // All of it shows, between the choices and the buttons.
        let summary = harness.get_by_label_contains(&first_file).rect();
        assert!(summary.top() > first[0].top() + 80.0, "{summary:?}");
        assert!(summary.bottom() < first[1].top(), "{summary:?}");
        same(&harness, "a long folder and a long file name");
        type_in(&mut harness, "Output folder", "./export");
        same(&harness, "a short folder");
    }
}

#[test]
fn fewer_photos_with_wider_digits_move_no_button() {
    // 1 is the narrowest digit, and 0 the widest.
    let names: Vec<String> = (10..21).map(|n| format!("photo{n}")).collect();
    let mut photos: Vec<_> = names.iter().map(|name| (name.as_str(), None)).collect();
    photos[10].1 = Some(Mark::Delete);
    let tmp = shoot(&photos);
    let mut harness = open(tmp.path(), Settings::default());
    let marked = "Show Unmarked, 10 photos";
    wait(&mut harness, marked, |h| h.query_by_label(marked).is_some());
    harness.key_press(egui::Key::E);
    assert!(is_on(&mut harness, "Export 1 photo"));
    let first = places(&harness);
    let all = "All photos in view (11)";
    pick(&mut harness, "This photo (photo10)", all);
    assert_eq!(places(&harness), first);
    pick(&mut harness, all, "Unmarked photos (10)");
    harness.get_by_label("Export 10 photos");
    assert_eq!(places(&harness), first);
}

#[test]
fn a_window_with_room_shows_every_choice_with_a_custom_size_and_many_photos() {
    let tmp = shoot(&[("DSCF0001", None), ("DSCF0002", None)]);
    let mut harness = open(tmp.path(), Settings::default());
    harness.set_size(egui::vec2(1000.0, 900.0));
    harness.run();
    harness.key_press(egui::Key::E);
    harness.run();
    harness.get_by_label_contains("Custom: ").click();
    harness.run();
    pick(
        &mut harness,
        "This photo (DSCF0001)",
        "All photos in view (2)",
    );
    // The summary fills its two lines, so it leaves the choices no more room than they need.
    let summary = harness.get_by_label_contains("First file: DSCF0001_custom.jpg.");
    assert!(summary.rect().height() > 30.0);
    let size = harness.get_by_label("Size").rect();
    harness.hover_at(size.center());
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -50.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run();
    assert_eq!(harness.get_by_label("Size").rect(), size);
}
