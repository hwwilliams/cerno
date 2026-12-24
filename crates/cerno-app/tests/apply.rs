//! Applies marks through the window, on photos in a temp folder and with a trash of the test's own.

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, UNIX_EPOCH};

use cerno_app::app::App;
use cerno_app::run::Places;
use cerno_core::{Mark, Settings, Trash, pair, read_mark, write_mark};
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

const PLAN: &str = "Apply marks";

/// A folder with a photo for each path, and its mark. They sort in this order. A name with no ending
/// is a pair.
struct Shoot {
    tmp: tempfile::TempDir,
}

fn delete() -> Option<Mark> {
    Some(Mark::Delete)
}

fn move_to(folder: &str) -> Option<Mark> {
    Some(Mark::Move(folder.into()))
}

fn shoot(photos: &[(&str, Option<Mark>)]) -> Shoot {
    let tmp = tempfile::tempdir().unwrap();
    for (minute, (path, mark)) in (1..).zip(photos) {
        let path = tmp.path().join("shoot").join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let files: Vec<PathBuf> = match path.extension() {
            Some(_) => vec![path],
            None => ["jpg", "raf"].map(|ext| path.with_extension(ext)).into(),
        };
        for file in &files {
            // A colour of its own, so a picture of the dialog tells the photos apart.
            let shade = (minute * 37 % 200) as u8;
            let jpeg = jpeg(
                [240, 160][minute % 2],
                [160, 240][minute % 2],
                [shade, 120, 200 - shade],
            );
            fs::write(file, jpeg).unwrap();
            let when = UNIX_EPOCH + Duration::from_secs(60 * minute as u64);
            fs::File::open(file).unwrap().set_modified(when).unwrap();
        }
        if mark.is_some() {
            write_mark(&pair(files).remove(0), mark.as_ref()).unwrap();
        }
    }
    Shoot { tmp }
}

fn jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
    let pixels = rgb.repeat(width * height);
    let image = turbojpeg::Image {
        pixels: pixels.as_slice(),
        width,
        pitch: 3 * width,
        height,
        format: turbojpeg::PixelFormat::RGB,
    };
    (turbojpeg::compress(image, 90, turbojpeg::Subsamp::Sub2x2).unwrap()).to_vec()
}

impl Shoot {
    fn folder(&self) -> PathBuf {
        self.tmp.path().join("shoot")
    }

    /// Every file in the folder and those in it, apart from sidecars.
    fn photos(&self) -> Vec<String> {
        self.under("shoot", |name| !name.ends_with(".xmp"))
    }

    /// Every file in the trash.
    fn trashed(&self) -> Vec<String> {
        self.under("Trash/files", |_| true)
    }

    fn under(&self, folder: &str, takes: impl Fn(&str) -> bool) -> Vec<String> {
        let top = self.tmp.path().join(folder);
        let (mut names, mut folders) = (Vec::new(), vec![top.clone()]);
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).into_iter().flatten() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(&top).unwrap().to_str().unwrap();
                    names.extend(takes(name).then(|| name.to_owned()));
                }
            }
        }
        names.sort();
        names
    }

    fn mark(&self, file: &str) -> Option<Mark> {
        read_mark(&pair([self.folder().join(file)]).remove(0)).unwrap()
    }

    /// The window on the folder, with `./picks` as the first target, and `Best` as the second.
    fn open(&self) -> Harness<'static, App> {
        let places = Places {
            trash: Some(Trash::in_folder(self.tmp.path().join("Trash"))),
            home: Some(self.tmp.path().join("home")),
        };
        self.open_with(places)
    }

    fn open_with(&self, places: Places) -> Harness<'static, App> {
        let mut settings = Settings::default();
        settings.targets[0].folder = "./picks".into();
        settings.targets[1].name = "Best".into();
        settings.targets[1].folder = self.tmp.path().join("best").to_str().unwrap().into();
        let folder = self.folder();
        let mut harness = Harness::builder()
            .with_size([1000.0, 700.0])
            .with_max_steps(30)
            .build_eframe(move |cc| {
                App::new(&cc.egui_ctx, Some(folder), None)
                    .with_settings(None, settings, None)
                    .with_places(places)
            });
        wait(&mut harness, "the scan", |h| !h.state().is_scanning());
        harness
    }
}

/// Draws frames until `done`.
fn wait(harness: &mut Harness<'_, App>, what: &str, done: impl Fn(&Harness<'_, App>) -> bool) {
    // Applying waits for the disk for each file, which takes long on a busy machine.
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done(harness) {
        assert!(
            Instant::now() < deadline,
            "{what} never came. The window shows: {harness:#?}"
        );
        harness.step();
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn wait_for(harness: &mut Harness<'_, App>, label: &str) {
    wait(harness, label, |h| h.query_by_label(label).is_some());
}

/// Opens the plan, and waits until its button says `apply`.
fn open_plan(harness: &mut Harness<'_, App>, apply: &str) {
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    wait_for_plan(harness, apply);
}

/// Waits until the plan's button says `apply` and is on. It's off while marks are read.
fn wait_for_plan(harness: &mut Harness<'_, App>, apply: &str) {
    wait_for_still(harness, apply);
}

/// Waits until what has this label is on and has stayed in its place. The dialog moves as its content
/// changes, and a click goes to where the button was before.
fn wait_for_still(harness: &mut Harness<'_, App>, label: &str) {
    let (place, still) = (Cell::new(egui::Rect::NOTHING), Cell::new(0));
    wait(harness, label, |h| {
        let button = h.query_by_label(label);
        let now = button
            .filter(|button| !button.accesskit_node().is_disabled())
            .map_or(egui::Rect::NOTHING, |button| button.rect());
        let same = now != egui::Rect::NOTHING && now == place.replace(now);
        still.set(if same { still.get() + 1 } else { 0 });
        still.get() == 20
    });
}

/// Clicks the plan's button until it takes the click. News of a file from the system can come at any
/// time, and late on a Mac. Its mark is then read again, and the button is off for a moment.
fn click_apply(harness: &mut Harness<'_, App>, apply: &str) {
    let deadline = Instant::now() + Duration::from_secs(60);
    // Back goes once the marks are being applied.
    while harness.query_by_label("Back").is_some() {
        assert!(Instant::now() < deadline, "{apply} never took a click");
        wait_for_plan(harness, apply);
        harness.get_by_label(apply).click();
        harness.step();
        // The frame that takes the click still draws Back.
        harness.step();
    }
}

/// Adds the marks in other folders to the plan, once they've been read and there are `count`. It can
/// take more than one click, as with Apply.
fn include_others(harness: &mut Harness<'_, App>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(60);
    let ticked = |harness: &Harness<'_, App>| {
        let checkbox = harness.get_by_label_contains("Include marks in other folders");
        checkbox.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
    };
    while !ticked(harness) {
        assert!(Instant::now() < deadline, "the tick never came");
        let label = format!("Include marks in other folders ({count})");
        wait_for_still(harness, &label);
        harness.get_by_label(&label).click();
        harness.step();
        harness.step();
    }
}

fn is_open(harness: &Harness<'_, App>) -> bool {
    harness.query_by_label(PLAN).is_some()
}

fn click_at(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    harness.hover_at(at);
    harness.drag_at(at);
    harness.drop_at(at);
    harness.run();
}

/// The names of the photos in the plan that shows, with those left out in brackets.
fn planned(harness: &Harness<'_, App>) -> String {
    let photos = harness.get_all_by_role(egui::accesskit::Role::CheckBox);
    let names = photos.filter_map(|node| {
        let node = node.accesskit_node();
        let name = node.label().unwrap_or_default();
        let ticked = node.toggled() == Some(egui::accesskit::Toggled::True);
        (name.len() == 1).then(|| if ticked { name } else { format!("({name})") })
    });
    names.collect()
}

#[test]
fn apply_trashes_and_moves_the_photos_and_leaves_out_what_was_clicked() {
    let shoot = shoot(&[
        ("a", delete()),
        ("b.jpg", None),
        ("c.jpg", move_to("./picks")),
        ("d.jpg", delete()),
    ]);
    let mut harness = shoot.open();
    open_plan(&mut harness, "Apply 3 marks");
    harness.get_by_label("Move to the trash, 2 photos, 3 files");
    harness.get_by_label("Move to Target 1, ./picks, 1 photo, 1 file");
    assert_eq!(planned(&harness), "adc");
    harness.get_by_label("d").click();
    harness.run();
    harness.get_by_label("Move to the trash, 1 of 2 photos, 2 files");
    assert_eq!(planned(&harness), "a(d)c");
    assert_eq!(
        shoot.photos(),
        ["a.jpg", "a.raf", "b.jpg", "c.jpg", "d.jpg"]
    );

    click_apply(&mut harness, "Apply 2 marks");
    wait_for(
        &mut harness,
        "Done: 1 to the trash (2 files), 1 to Target 1. 1 still marked.",
    );
    assert!(!is_open(&harness));
    assert_eq!(shoot.photos(), ["b.jpg", "d.jpg", "picks/c.jpg"]);
    assert_eq!(shoot.trashed(), ["a.jpg", "a.raf", "a.xmp"]);
    assert_eq!(shoot.mark("d.jpg"), delete());
    assert_eq!(shoot.mark("picks/c.jpg"), None);
    // The list has the photos where they are now, and there's nothing of them to undo.
    wait_for(&mut harness, "c  ·  JPG only  ·  picks");
    wait(&mut harness, "the list without a", |h| {
        h.query_by_label_contains("a  ·  RAF+JPG").is_none()
    });
}

#[test]
fn holding_the_keys_that_open_the_plan_never_applies_it() {
    let shoot = shoot(&[("a.jpg", delete())]);
    let mut harness = shoot.open();
    let press = |harness: &mut Harness<'_, App>, pressed, modifiers| {
        let event = egui::Event::Key {
            key: egui::Key::Enter,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers,
        };
        harness.input_mut().events.push(event);
        harness.step();
    };
    press(&mut harness, true, egui::Modifiers::COMMAND);
    wait_for(&mut harness, "Apply 1 mark");
    for _ in 0..5 {
        press(&mut harness, true, egui::Modifiers::COMMAND);
        // Ctrl let go first.
        press(&mut harness, true, egui::Modifiers::NONE);
    }
    std::thread::sleep(Duration::from_millis(50));
    harness.run();
    assert!(is_open(&harness));
    assert_eq!(shoot.photos(), ["a.jpg"]);

    // Let go and pressed again, Enter applies the plan, since Apply has the focus.
    press(&mut harness, false, egui::Modifiers::NONE);
    harness.key_press(egui::Key::Enter);
    wait_for(&mut harness, "Done: 1 to the trash (1 file).");
    assert_eq!(shoot.trashed(), ["a.jpg", "a.xmp"]);
}

#[test]
fn a_click_outside_closes_the_plan_only_when_it_wasnt_changed() {
    let shoot = shoot(&[("a.jpg", delete()), ("b.jpg", delete())]);
    let mut harness = shoot.open();
    let outside = egui::pos2(5.0, 350.0);
    open_plan(&mut harness, "Apply 2 marks");
    click_at(&mut harness, outside);
    assert!(!is_open(&harness));

    open_plan(&mut harness, "Apply 2 marks");
    harness.get_by_label("a").click();
    harness.run();
    click_at(&mut harness, outside);
    let ask = "You changed the plan. Apply it, or press Back.";
    harness.get_by_label(ask);
    // Taken in again, nothing is changed.
    harness.get_by_label("a").click();
    harness.run();
    assert!(harness.query_by_label(ask).is_none());
    harness.get_by_label("a").click();
    harness.run();
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness));
    // Opened again, it starts afresh.
    open_plan(&mut harness, "Apply 2 marks");
    harness.get_by_label("Back").click();
    harness.run();
    assert!(!is_open(&harness));
    assert_eq!(shoot.photos(), ["a.jpg", "b.jpg"]);
}

#[test]
fn a_group_and_the_marks_in_other_folders_can_be_ticked() {
    let shoot = shoot(&[
        ("day1/a.jpg", delete()),
        ("day1/b.jpg", move_to("./picks")),
        ("day2/c.jpg", delete()),
    ]);
    let mut harness = shoot.open();
    harness.get_by_label("day1").click();
    harness.run();
    open_plan(&mut harness, "Apply 2 marks");
    include_others(&mut harness, 1);
    wait_for_plan(&mut harness, "Apply 3 marks");
    harness.get_by_label("Move to the trash, day2, 1 photo, 1 file");
    harness
        .get_by_label("Move to the trash, day1, 1 photo, 1 file")
        .click();
    wait_for_plan(&mut harness, "Apply 2 marks");
    assert_eq!(planned(&harness), "(a)bc");
    click_apply(&mut harness, "Apply 2 marks");
    wait_for(
        &mut harness,
        "Done: 1 to the trash (1 file), 1 to Target 1. 1 still marked.",
    );
    assert_eq!(shoot.photos(), ["day1/a.jpg", "day1/picks/b.jpg"]);
    // It stays in the folder that was picked.
    wait_for(&mut harness, "b  ·  JPG only  ·  picks");
}

#[test]
fn photos_that_fail_stay_and_one_message_says_so() {
    let shoot = shoot(&[
        ("a.jpg", delete()),
        ("b.jpg", delete()),
        ("c.jpg", move_to("./picks")),
        ("picks/c.jpg", None),
    ]);
    // With no trash either.
    let mut harness = shoot.open_with(Places::default());
    open_plan(&mut harness, "Apply 3 marks");
    click_apply(&mut harness, "Apply 3 marks");
    wait(&mut harness, "the message", |h| {
        h.query_by_label_contains("Can't apply the marks of 3 photos. The first is a:")
            .is_some()
    });
    assert_eq!(shoot.photos(), ["a.jpg", "b.jpg", "c.jpg", "picks/c.jpg"]);
    assert_eq!(shoot.mark("a.jpg"), delete());
    assert_eq!(shoot.mark("c.jpg"), move_to("./picks"));
}

#[test]
fn with_nothing_marked_the_plan_says_so() {
    let shoot = shoot(&[("a.jpg", None)]);
    let mut harness = shoot.open();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    wait_for(&mut harness, "Nothing is marked in this folder.");
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness), "Back has the focus");
}

#[test]
fn with_no_folder_open_the_keys_go_on_working() {
    let mut harness = Harness::builder().build_eframe(|cc| App::new(&cc.egui_ctx, None, None));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    harness.run();
    assert!(!is_open(&harness));
    harness.key_press(egui::Key::Questionmark);
    harness.run();
    harness.get_by_label("This list");
}

#[test]
fn after_apply_the_place_the_tree_and_undo_stay() {
    let shoot = shoot(&[
        ("2026/day1/a.jpg", None),
        ("2026/day1/b.jpg", None),
        ("2026/day1/c.jpg", None),
        ("2026/day1/d.jpg", None),
        ("2025/trip/e.jpg", None),
    ]);
    let mut harness = shoot.open();
    // The arrow that opens a folder is just left of its name.
    for folder in ["2025", "2026"] {
        let arrow = harness.get_by_label(folder).rect().left_center() - egui::vec2(16.0, 0.0);
        click_at(&mut harness, arrow);
    }
    harness.get_by_label("day1").click();
    harness.run();
    harness.get_by_label("a · JPG only");
    // Marking a photo goes on to the next one.
    harness.key_press(egui::Key::X);
    harness.run();
    harness.key_press(egui::Key::X);
    harness.run();
    harness.key_press(egui::Key::X);
    harness.run();
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    harness.get_by_label("c · JPG only");
    open_plan(&mut harness, "Apply 3 marks");
    harness.get_by_label("a").click();
    harness.run();
    click_apply(&mut harness, "Apply 2 marks");
    wait_for(
        &mut harness,
        "Done: 2 to the trash (2 files). 1 still marked.",
    );
    // The one after those that went is current, and the folders that were opened still are.
    wait_for(&mut harness, "d · JPG only");
    wait(&mut harness, "the scan", |h| !h.state().is_scanning());
    harness.get_by_label("trip");
    assert_eq!(
        shoot.photos(),
        ["2025/trip/e.jpg", "2026/day1/a.jpg", "2026/day1/d.jpg"]
    );
    // Undo still has the mark that was left out.
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    wait(&mut harness, "the cleared mark", |_| {
        shoot.mark("2026/day1/a.jpg").is_none()
    });
}

#[test]
fn the_plan_opens_in_full_view_too() {
    let shoot = shoot(&[("a.jpg", delete())]);
    let mut harness = shoot.open();
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.query_by_label("Open folder").is_none());
    open_plan(&mut harness, "Apply 1 mark");
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!is_open(&harness));
    assert!(harness.query_by_label("Open folder").is_none());
}

#[test]
fn the_keyboard_stays_in_the_plan_when_apply_turns_off_and_on() {
    let shoot = shoot(&[("a.jpg", delete())]);
    let mut harness = shoot.open();
    open_plan(&mut harness, "Apply 1 mark");
    for label in ["Back", "Apply 1 mark"] {
        harness.get_by_label("a").click();
        harness.run();
        let button = harness.get_by_label(label);
        assert!(button.accesskit_node().is_focused(), "{label}");
    }
}

#[test]
fn the_button_under_the_filters_opens_the_plan() {
    let shoot = shoot(&[
        ("day1/a.jpg", None),
        ("day1/b.jpg", None),
        ("day2/c.jpg", delete()),
    ]);
    let mut harness = shoot.open();
    let is_on = |harness: &Harness<'_, App>, label: &str| {
        let label = format!("{label}, shows the plan first");
        let button = harness.get_by_label(&label);
        !button.accesskit_node().is_disabled()
    };
    wait_for(&mut harness, "Apply 1 mark, shows the plan first");
    // The mark is in another folder.
    harness.get_by_label("day1").click();
    harness.run();
    assert!(is_on(&harness, "Apply marks"));
    harness.key_press(egui::Key::X);
    harness.run();
    let button = "Apply 1 mark, shows the plan first";
    harness.get_by_label(button).click();
    wait_for(&mut harness, "Apply 1 mark");
    include_others(&mut harness, 1);
    click_apply(&mut harness, "Apply 2 marks");
    wait_for(&mut harness, "Done: 2 to the trash (2 files).");
    // Now no photo has one.
    wait(&mut harness, "no marks", |h| {
        h.query_by_label("Apply marks, shows the plan first")
            .is_some()
            && !is_on(h, "Apply marks")
    });
}

#[test]
fn a_mark_made_just_before_is_in_the_plan() {
    let shoot = shoot(&[("a.jpg", None)]);
    let mut harness = shoot.open();
    harness.key_press(egui::Key::X);
    open_plan(&mut harness, "Apply 1 mark");
    click_apply(&mut harness, "Apply 1 mark");
    wait_for(&mut harness, "Done: 1 to the trash (1 file).");
    assert_eq!(shoot.trashed(), ["a.jpg", "a.xmp"]);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    wait_for(&mut harness, "Nothing to undo.");
    assert!(shoot.under("shoot", |_| true).is_empty());
}

#[test]
fn the_photo_keys_do_nothing_while_the_plan_is_open() {
    let shoot = shoot(&[("a.jpg", delete()), ("b.jpg", None)]);
    let mut harness = shoot.open();
    open_plan(&mut harness, "Apply 1 mark");
    for key in [egui::Key::Num0, egui::Key::Num1, egui::Key::ArrowRight] {
        harness.key_press(key);
        harness.run();
    }
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
    harness.get_by_label("Apply 1 mark");
    assert_eq!(shoot.mark("a.jpg"), delete());
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.query_by_label("Nothing to undo.").is_none());
    // The first photo is still the current one.
    harness.key_press(egui::Key::Num0);
    wait(&mut harness, "the cleared mark", |_| {
        shoot.mark("a.jpg").is_none()
    });
}

#[test]
fn the_plan_and_its_buttons_fit_in_a_small_window() {
    let names: Vec<String> = (0..30).map(|i| format!("{i:02}.jpg")).collect();
    let photos: Vec<_> = names.iter().map(|name| (name.as_str(), delete())).collect();
    let shoot = shoot(&photos);
    let mut harness = shoot.open();
    harness.set_size(egui::vec2(420.0, 360.0));
    open_plan(&mut harness, "Apply 30 marks");
    harness.run();
    for label in [PLAN, "Back", "Apply 30 marks"] {
        let rect = harness.get_by_label(label).rect();
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(420.0, 360.0));
        assert!(window.contains_rect(rect), "{label} is at {rect:?}");
    }
}

/// Draws the dialog to `target/ui-shots`, to look at.
#[test]
#[ignore]
fn renders_the_plan_to_pngs() {
    let names: Vec<String> = (0..34).map(|i| format!("DSCF{i:04}.jpg")).collect();
    let marks = [
        delete(),
        move_to("./picks"),
        move_to("./old/keepers"),
        delete(),
    ];
    let photos: Vec<(&str, Option<Mark>)> = (names.iter().enumerate())
        .map(|(i, name)| (name.as_str(), marks[(i / 5) % 4].clone()))
        .collect();
    let shoot = shoot(&photos);
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
    fs::create_dir_all(&out).unwrap();
    let mut harness = shoot.open();
    open_plan(&mut harness, "Apply 34 marks");
    let save = |harness: &mut Harness<'_, App>, name: &str| {
        // The thumbnails take a moment.
        for _ in 0..60 {
            harness.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        harness.render().unwrap().save(out.join(name)).unwrap();
    };
    save(&mut harness, "apply.png");
    harness.get_by_label("DSCF0001").click();
    harness.run();
    harness.hover_at(egui::pos2(5.0, 350.0));
    harness.drag_at(egui::pos2(5.0, 350.0));
    harness.drop_at(egui::pos2(5.0, 350.0));
    save(&mut harness, "apply-changed.png");
    harness.set_size(egui::vec2(420.0, 360.0));
    save(&mut harness, "apply-small.png");
}

/// Draws the Clear all button and the Clear marks dialog to `target/ui-shots`, to look at.
#[test]
#[ignore]
fn renders_the_clear_dialog_to_pngs() {
    let shoot = shoot(&[
        ("DSCF0001.jpg", delete()),
        ("DSCF0002.jpg", move_to("./picks")),
        ("DSCF0003.jpg", None),
        ("day2/DSCF0004.jpg", delete()),
        ("day2/DSCF0005.jpg", move_to("./picks")),
    ]);
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
    fs::create_dir_all(&out).unwrap();
    let mut harness = shoot.open();
    let save = |harness: &mut Harness<'_, App>, name: &str| {
        for _ in 0..60 {
            harness.step();
            std::thread::sleep(Duration::from_millis(5));
        }
        harness.render().unwrap().save(out.join(name)).unwrap();
    };
    save(&mut harness, "clear-buttons.png");
    harness.get_by_label("Clear all").click();
    save(&mut harness, "clear.png");
    harness.key_press(egui::Key::Escape);
    harness.get_by_label_contains("Show Delete").click();
    harness.run();
    harness.get_by_label("Clear all").click();
    save(&mut harness, "clear-filter.png");
    harness.set_size(egui::vec2(420.0, 360.0));
    save(&mut harness, "clear-small.png");
}
