//! Drives border mode in the window with egui_kittest (#319). `pictures.rs` compares how it looks.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use cerno_app::app::{App, MIN_SIZE};
use cerno_core::border::{BorderWords, WordChoices};
use cerno_core::export::{self, Export};
use cerno_core::{Border, BorderLayout, BorderShape, Crop, Mark, Photo, Rgb, Settings, Turn};
use eframe::egui::{self, Key, Pos2, Rect, accesskit::Role, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

mod one_device;
mod waits;

const SAVED: &str = "Border saved. Export adds it.";
const REMOVED: &str = "Border removed.";
const DUPLICATE: &str = "they would share a sidecar";

/// A JPEG of this size in soft colours, with the shot details that a border shows.
fn jpeg(width: usize, height: usize) -> Vec<u8> {
    let pixels = (0..height).flat_map(|y| {
        (0..width).flat_map(move |x| {
            [40 + x * 180 / width, 40 + y * 180 / height, 120].map(|part| part as u8)
        })
    });
    cerno_test_files::upright_camera_jpeg(width, height, &pixels.collect::<Vec<_>>())
}

/// A folder with these files, a minute apart.
fn folder(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (minute, (name, bytes)) in (1..).zip(files) {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * minute);
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(when).unwrap();
    }
    tmp
}

/// Three photos, `a.jpg` to `c.jpg`.
fn three() -> tempfile::TempDir {
    folder(&["a.jpg", "b.jpg", "c.jpg"].map(|name| (name, jpeg(600, 400))))
}

fn photo(folder: &Path, name: &str) -> Photo {
    cerno_core::pair([folder.join(name)]).remove(0)
}

/// The border in the sidecar of `name`.
fn border_of(folder: &Path, name: &str) -> Option<Border> {
    let fields = cerno_core::read_sidecar(&photo(folder, name)).unwrap();
    fields.border
}

/// A border unlike a new one.
fn other_border() -> Border {
    Border::from_line("#336699 0.02 1:1 columns camera date").unwrap()
}

fn save_border(folder: &Path, name: &str, border: Border) {
    cerno_core::write_border(&photo(folder, name), Some(border)).unwrap();
}

/// The window on `folder`, once its first photo's picture shows.
fn open(folder: &Path) -> Harness<'static, App> {
    open_with(folder, |app| app)
}

fn open_with(folder: &Path, set_up: impl FnOnce(App) -> App + 'static) -> Harness<'static, App> {
    let folder = folder.to_path_buf();
    let mut harness = one_device::builder()
        .with_size([1000.0, 700.0])
        .with_max_steps(45)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |cc| {
            cerno_app::look::apply(&cc.egui_ctx);
            set_up(App::new(&cc.egui_ctx, Some(folder), None))
        });
    until(&mut harness, "the picture", |harness| {
        !harness.state().is_scanning() && shows(harness, "Picture of ")
    });
    harness
}

#[track_caller]
fn until(harness: &mut Harness<'_, App>, what: &str, there: impl Fn(&Harness<'_, App>) -> bool) {
    waits::until(harness, what, |harness| there(harness));
    harness.run();
}

fn shows(harness: &Harness<'_, App>, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

#[track_caller]
fn wait_for(harness: &mut Harness<'_, App>, text: &str) {
    until(harness, text, |harness| shows(harness, text));
}

fn press(harness: &mut Harness<'_, App>, key: Key) {
    harness.key_press(key);
    harness.run();
}

fn click(harness: &mut Harness<'_, App>, button: &str) {
    harness.get_by_role_and_label(Role::Button, button).click();
    harness.run();
}

/// Selects the last photo with this name, or takes it out of the selection.
fn select(harness: &mut Harness<'_, App>, name: &str) {
    let name = format!("{name}  ·");
    let node = harness.query_all_by_label_contains(&name).last();
    node.expect("a thumbnail")
        .click_modifiers(egui::Modifiers::COMMAND);
    harness.run();
}

fn is_bordering(harness: &Harness<'_, App>) -> bool {
    harness.query_by_label("Recipe card").is_some()
}

/// The size of the photo and its border at 100%, such as "648 × 562".
fn size(harness: &Harness<'_, App>) -> Option<String> {
    let node = harness.query_by_label_contains("Photo and border, ")?;
    let label = node.accesskit_node().label()?;
    let size = label.strip_prefix("Photo and border, ")?;
    Some(size.strip_suffix(" pixels")?.to_owned())
}

/// Opens border mode and waits for the border to show.
fn start(harness: &mut Harness<'_, App>) {
    press(harness, Key::B);
    until(harness, "the border", |harness| size(harness).is_some());
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn a_border_is_made_changed_and_removed_with_the_mouse() {
    let tmp = three();
    let mut harness = open(tmp.path());
    click(&mut harness, "Border");
    assert!(harness.query_by_label("Remove border").is_none());
    // The first one is 4% wide and uses Tiers.
    harness.get_by_label("Width: 4%");
    click(&mut harness, "Save");
    wait_for(&mut harness, SAVED);
    assert!(!is_bordering(&harness));
    assert_eq!(border_of(tmp.path(), "a.jpg"), Some(Border::default()));

    click(&mut harness, "Border");
    until(&mut harness, "the border", |harness| {
        size(harness).is_some()
    });
    let before = size(&harness);
    for name in ["Black", "1:1", "Bottom bar", "Film", "Date"] {
        click(&mut harness, name);
    }
    until(&mut harness, "the change", |h| size(h) != before);
    // The slider's right end is 12%.
    let slider = harness.get_by_role(Role::Slider).rect();
    let at = |part| Pos2::new(egui::lerp(slider.x_range(), part), slider.center().y);
    harness.event(egui::Event::PointerMoved(at(0.3)));
    harness.event(button(at(0.3), true));
    harness.event(egui::Event::PointerMoved(at(1.0)));
    harness.event(button(at(1.0), false));
    harness.run();
    click(&mut harness, "Save");
    until(&mut harness, "the changed border", |_| {
        border_of(tmp.path(), "a.jpg") != Some(Border::default())
    });
    let saved = border_of(tmp.path(), "a.jpg").unwrap();
    assert_eq!(saved.colour, [0; 3]);
    assert_eq!(saved.width(), 0.12);
    assert_eq!(saved.shape, BorderShape::Square);
    assert_eq!(saved.layout, BorderLayout::BottomBar);
    assert!(!saved.text.film && saved.text.date);

    click(&mut harness, "Border");
    click(&mut harness, "Remove border");
    wait_for(&mut harness, REMOVED);
    assert!(!is_bordering(&harness));
    // Cerno made the sidecar, and nothing else was in it (D-42).
    assert!(!tmp.path().join("a.xmp").exists());

    // A new border starts from the last one saved, on any photo.
    press(&mut harness, Key::D);
    wait_for(&mut harness, "Picture of b");
    click(&mut harness, "Border");
    click(&mut harness, "Save");
    until(&mut harness, "the next photo's border", |_| {
        border_of(tmp.path(), "b.jpg").is_some()
    });
    assert_eq!(border_of(tmp.path(), "b.jpg"), Some(saved));
}

#[test]
fn a_border_is_made_changed_and_removed_with_the_keys() {
    let tmp = three();
    let mut harness = open(tmp.path());
    start(&mut harness);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, SAVED);

    start(&mut harness);
    // Enter does what the button with the focus does, and saves nothing.
    harness.get_by_label("4:5").focus();
    harness.run();
    press(&mut harness, Key::Enter);
    assert!(is_bordering(&harness));
    // Two steps of half a percent. A slider has no use for Enter, so Enter saves from there.
    harness.get_by_role(Role::Slider).focus();
    harness.run();
    press(&mut harness, Key::ArrowRight);
    press(&mut harness, Key::ArrowRight);
    harness.get_by_label("Width: 5%");
    press(&mut harness, Key::Enter);
    assert!(!is_bordering(&harness));
    until(&mut harness, "the changed border", |_| {
        border_of(tmp.path(), "a.jpg") != Some(Border::default())
    });
    let saved = border_of(tmp.path(), "a.jpg").unwrap();
    assert_eq!(
        (saved.shape, saved.width()),
        (BorderShape::FourByFive, 0.05)
    );

    start(&mut harness);
    press(&mut harness, Key::Backspace);
    wait_for(&mut harness, REMOVED);
    assert_eq!(border_of(tmp.path(), "a.jpg"), None);
}

#[test]
fn esc_leaves_the_colours_code_before_border_mode() {
    let tmp = three();
    let mut harness = open(tmp.path());
    start(&mut harness);
    click(&mut harness, "Other colour");
    harness.get_by_role(Role::TextInput).focus();
    harness.run();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, Key::A);
    harness.run();
    // The digits and the letters are keys of the window elsewhere.
    harness.get_by_role(Role::TextInput).type_text("#10c0ec");
    harness.run();
    press(&mut harness, Key::Escape);
    assert!(is_bordering(&harness));
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, SAVED);
    let saved = border_of(tmp.path(), "a.jpg").unwrap();
    assert_eq!(saved.colour, [0x10, 0xc0, 0xec]);
    // The same for a border that is given up.
    start(&mut harness);
    click(&mut harness, "Other colour");
    harness.get_by_role(Role::TextInput).focus();
    harness.run();
    press(&mut harness, Key::Escape);
    press(&mut harness, Key::Escape);
    assert!(!is_bordering(&harness));
}

#[test]
fn cancel_leaves_a_saved_border_as_it_was() {
    let tmp = three();
    save_border(tmp.path(), "a.jpg", other_border());
    let sidecar = tmp.path().join("a.xmp");
    let before = fs::read(&sidecar).unwrap();
    let mut harness = open(tmp.path());
    let ways: [fn(&mut Harness<'_, App>); 4] = [
        |harness| press(harness, Key::Escape),
        |harness| click(harness, "Cancel"),
        // The key and the button that started it leave it too.
        |harness| press(harness, Key::B),
        |harness| click(harness, "Border"),
    ];
    for leave in ways {
        start(&mut harness);
        let opened = size(&harness);
        for name in ["Black", "Even", "Recipe card", "Camera", "Film"] {
            click(&mut harness, name);
        }
        until(&mut harness, "the change", |h| size(h) != opened);
        leave(&mut harness);
        assert!(!is_bordering(&harness));
        start(&mut harness);
        assert_eq!(size(&harness), opened);
        press(&mut harness, Key::Escape);
        assert_eq!(fs::read(&sidecar).unwrap(), before);
    }
    // So does Save with nothing changed.
    start(&mut harness);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, "The border hasn't changed.");
    assert_eq!(fs::read(&sidecar).unwrap(), before);
    // A border that was cancelled isn't one that was saved.
    press(&mut harness, Key::D);
    wait_for(&mut harness, "Picture of b");
    start(&mut harness);
    harness.get_by_label("Width: 4%");
}

/// The part of the window with the photo and its border.
fn drawn(harness: &mut Harness<'_, App>) -> Rgb {
    let rect = harness.get_by_label_contains("Photo and border, ").rect();
    let window = harness.render().unwrap();
    let [left, top, width, height] =
        [rect.left(), rect.top(), rect.width(), rect.height()].map(|side| side.round() as u32);
    let pixels = (top..top + height).flat_map(|y| (left..left + width).map(move |x| (x, y)));
    let pixels = pixels.flat_map(|(x, y)| {
        let [red, green, blue, _] = window.get_pixel(x, y).0;
        [red, green, blue]
    });
    Rgb {
        width,
        height,
        pixels: pixels.collect(),
    }
}

/// The most that a pixel of `a` is apart from the same one of `b`, and the mean.
fn apart(a: &Rgb, b: &Rgb) -> (u8, f64) {
    let each = a.pixels.iter().zip(&b.pixels).map(|(a, b)| a.abs_diff(*b));
    let sum: u64 = each.clone().map(u64::from).sum();
    (each.max().unwrap(), sum as f64 / a.pixels.len() as f64)
}

#[test]
fn the_picture_is_the_one_that_export_makes() {
    let cases = [
        (
            "#ffffff 0.04 even tiers camera exposure film",
            None::<[f64; 4]>,
            None::<Turn>,
        ),
        ("#000000 0.12 1:1 card camera settings date", None, None),
        ("#336699 0 even bar camera exposure file", None, None),
        (
            "#e0c090 0.055 4:5 columns camera exposure film settings",
            Some([0.1, 0.2, 0.55, 0.9]),
            None,
        ),
        (
            "#ffffff 0.03 3:4 tiers ",
            Some([0.0, 0.25, 1.0, 0.75]),
            Some(Turn::Right),
        ),
    ];
    for (line, crop, turn) in cases {
        // A JPEG of this size is decoded smaller without rounding, which can take a row off the export.
        let tmp = folder(&[("a.jpg", jpeg(1600, 1200))]);
        let a = photo(tmp.path(), "a.jpg");
        if let Some(edges) = crop {
            cerno_core::write_crop(&a, Crop::new(edges)).unwrap();
        }
        if let Some(turn) = turn {
            cerno_core::turn_photo(&a, turn).unwrap();
        }
        save_border(tmp.path(), "a.jpg", Border::from_line(line).unwrap());
        let mut harness = open(tmp.path());
        start(&mut harness);
        // The picture for this size can come after the border. This has a loop of its own, so that a
        // failure says how far apart the two pictures are.
        let deadline = Instant::now() + waits::PATIENCE;
        loop {
            let window = drawn(&mut harness);
            let export = Export {
                long: Some(window.width.max(window.height)),
                quality: 95,
                most_bytes: None,
                from_raf: false,
                sharpen: false,
                crop: true,
                border: Some(WordChoices::from_settings(&Settings::default())),
            };
            let (export, _) = export::export_picture(&a, &export).unwrap();
            let sizes = [&window, &export].map(|rgb| (rgb.width, rgb.height));
            assert_eq!(sizes[0], sizes[1], "{line}");
            let (most, mean) = apart(&window, &export);
            if most <= 8 && mean < 1.0 {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "{line}: {most} apart, {mean} on average"
            );
            harness.step();
            #[expect(
                clippy::disallowed_methods,
                reason = "it compares two pictures until they match, and says how far apart they are"
            )]
            std::thread::sleep(Duration::from_millis(5));
        }
        // It says the size of a full-size export.
        let (width, height) = {
            let words = WordChoices::from_settings(&Settings::default());
            let full = export::full_size(&a, false, true, Some(&words)).unwrap();
            full.exported(None)
        };
        assert_eq!(size(&harness), Some(format!("{width} × {height}")));
    }
}

#[test]
fn save_gives_each_selected_photo_the_border_with_its_own_details() {
    let tmp = folder(&[
        ("a.jpeg", jpeg(600, 400)),
        // Its name is the first one's, so it's a duplicate, which can't have a border.
        ("a.jpg", jpeg(600, 400)),
        ("b.jpg", jpeg(600, 400)),
        ("c.jpg", jpeg(400, 600)),
        ("d.jpg", jpeg(600, 400)),
    ]);
    save_border(tmp.path(), "c.jpg", other_border());
    let mut harness = open(tmp.path());
    for name in ["a", "b", "c"] {
        select(&mut harness, name);
    }
    assert!(shows(&harness, "3 selected"));
    // The current photo gets it too, since it's the one that shows it.
    press(&mut harness, Key::B);
    click(&mut harness, "File name");
    click(&mut harness, "Save to 3 photos");
    wait_for(
        &mut harness,
        "Border saved to 3 photos. Export adds it. 1 of the selected files can't have one.",
    );
    let border = border_of(tmp.path(), "a.jpeg").unwrap();
    assert!(border.text.file_name);
    let mut wanted = Border::default();
    wanted.text.file_name = true;
    assert_eq!(border, wanted);
    let choices = WordChoices::from_settings(&Settings::default());
    let words = ["b.jpg", "c.jpg"].map(|name| {
        assert_eq!(border_of(tmp.path(), name), Some(border));
        BorderWords::of(&photo(tmp.path(), name), border.text, &choices)
    });
    // Each has its own file name.
    assert_ne!(words[0], words[1]);
    assert_eq!(border_of(tmp.path(), "d.jpg"), None);
    // The photos stay selected, and Remove border is for the one that shows.
    assert!(shows(&harness, "3 selected"));
    press(&mut harness, Key::B);
    press(&mut harness, Key::Backspace);
    wait_for(&mut harness, REMOVED);
    assert_eq!(border_of(tmp.path(), "a.jpeg"), None);
    assert_eq!(border_of(tmp.path(), "b.jpg"), Some(border));
}

#[test]
fn a_selected_photo_with_a_sidecar_that_cant_be_read_is_left_as_it_is() {
    let tmp = three();
    fs::write(tmp.path().join("b.xmp"), "<not xml").unwrap();
    let mut harness = open(tmp.path());
    for name in ["b", "c"] {
        select(&mut harness, name);
    }
    press(&mut harness, Key::B);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, "Can't change the border of b: ");
    assert_eq!(fs::read(tmp.path().join("b.xmp")).unwrap(), b"<not xml");
    for name in ["a.jpg", "c.jpg"] {
        assert_eq!(border_of(tmp.path(), name), Some(Border::default()));
    }
}

#[test]
fn nothing_covers_the_photo_in_any_view_or_in_the_smallest_window() {
    // A tall one fills the height of its space, and a wide one the width.
    for (width, height) in [(300, 600), (600, 300)] {
        let tmp = folder(&[("a.jpg", jpeg(width, height))]);
        save_border(tmp.path(), "a.jpg", Border::default());
        let mut harness = open(tmp.path());
        for window in [[1000.0, 700.0], MIN_SIZE] {
            harness.set_size(window.into());
            harness.run();
            for view in ["strip", "grid", "full view"] {
                match view {
                    "grid" => press(&mut harness, Key::G),
                    "full view" => press(&mut harness, Key::Enter),
                    _ => {}
                }
                start(&mut harness);
                for with_picker in [false, true] {
                    if with_picker {
                        click(&mut harness, "Other colour");
                    }
                    let at = format!("{view} at {window:?}, picker: {with_picker}");
                    let shown = |harness: &Harness<'_, App>| {
                        let photo = harness.get_by_label_contains("Photo and border, ").rect();
                        let view = harness.get_by_label("Picture of a").rect();
                        view.expand(0.5).contains_rect(photo)
                    };
                    // After the border is made again for the space that the picker leaves.
                    until(&mut harness, &at, shown);
                    let photo = harness.get_by_label_contains("Photo and border, ").rect();
                    assert!(photo.size().min_elem() > 60.0, "{at}: {photo:?}");
                    assert!(photo.size().max_elem() > 130.0, "{at}: {photo:?}");
                    for node in harness.query_all_by(|node| {
                        use Role::{Button, CheckBox, Label, Slider, TextInput};
                        matches!(node.role(), Label | Button | CheckBox | Slider | TextInput)
                    }) {
                        // What a scroll hides isn't over the photo.
                        let bar = harness.get_by_label("Cancel").rect().bottom() + 12.0;
                        let over = node.rect().intersect(photo);
                        let label = node.accesskit_node().label();
                        let is_over = over.is_positive() && node.rect().top() < bar;
                        assert!(!is_over, "{at}: {label:?} at {:?}", node.rect());
                    }
                    let whole = Rect::from_min_size(Pos2::ZERO, window.into());
                    for name in ["Remove border", "Cancel", "Save"] {
                        let rect = harness.get_by_label(name).rect();
                        assert!(whole.contains_rect(rect), "{at}: {name} at {rect:?}");
                    }
                }
                press(&mut harness, Key::Escape);
                if view == "full view" {
                    press(&mut harness, Key::Escape);
                }
            }
            press(&mut harness, Key::G);
        }
    }
}

#[test]
fn the_other_keys_wait_until_border_mode_ends() {
    let tmp = three();
    let mut harness = open(tmp.path());
    start(&mut harness);
    let opened = size(&harness);
    for key in [
        Key::X,
        Key::Num1,
        Key::D,
        Key::ArrowRight,
        Key::End,
        Key::G,
        Key::U,
        Key::C,
        Key::Z,
        Key::CloseBracket,
        // There's no saved border to remove.
        Key::Backspace,
    ] {
        press(&mut harness, key);
        assert!(is_bordering(&harness), "{key:?}");
        assert!(shows(&harness, "Picture of a"), "{key:?}");
        assert_eq!(size(&harness), opened, "{key:?}");
    }
    assert!(!tmp.path().join("a.xmp").exists());
    // In crop mode, B does nothing.
    press(&mut harness, Key::Escape);
    press(&mut harness, Key::C);
    press(&mut harness, Key::B);
    assert!(!is_bordering(&harness) && harness.query_by_label("16:9").is_some());
    let border = harness.get_by_role_and_label(Role::Button, "Border");
    assert!(border.accesskit_node().is_disabled());
}

/// Presses these keys in one frame, as happens when it takes long.
fn press_at_once(harness: &mut Harness<'_, App>, keys: &[Key]) {
    for &key in keys {
        for pressed in [true, false] {
            harness.input_mut().events.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }
    harness.run();
}

fn focus(harness: &mut Harness<'_, App>, role: Role, name: &str) {
    harness.get_by_role_and_label(role, name).focus();
    harness.run();
}

#[test]
fn the_width_sliders_arrows_change_only_the_width() {
    let tmp = three();
    let mut harness = open(tmp.path());
    start(&mut harness);
    focus(&mut harness, Role::Slider, "Width: 4%");
    // These would go to another control, and Enter would press it.
    press(&mut harness, Key::ArrowUp);
    press(&mut harness, Key::ArrowDown);
    let slider = harness.get_by_role_and_label(Role::Slider, "Width: 4%");
    assert!(slider.accesskit_node().is_focused());
    press_at_once(&mut harness, &[Key::ArrowRight, Key::Enter]);
    wait_for(&mut harness, SAVED);
    assert!(!is_bordering(&harness));
    assert_eq!(border_of(tmp.path(), "a.jpg").unwrap().width(), 0.045);
}

#[test]
fn enter_on_the_border_button_only_leaves_border_mode() {
    let tmp = three();
    let mut harness = open(tmp.path());
    start(&mut harness);
    focus(&mut harness, Role::Button, "Border");
    press_at_once(&mut harness, &[Key::Enter]);
    assert!(!is_bordering(&harness));
    // Full view has no top bar.
    harness.get_by_label("Open folder");
}

#[test]
fn a_border_that_hasnt_changed_still_says_who_cant_have_one() {
    let tmp = folder(&[("a.jpeg", jpeg(600, 400)), ("a.jpg", jpeg(600, 400))]);
    save_border(tmp.path(), "a.jpeg", other_border());
    let mut harness = open(tmp.path());
    select(&mut harness, "a");
    start(&mut harness);
    press(&mut harness, Key::Enter);
    let text = "The border hasn't changed. 1 of the selected files can't have one.";
    wait_for(&mut harness, text);
}

#[test]
fn a_photo_without_a_picture_gets_no_border_however_fast_the_keys_come() {
    let tmp = folder(&[("a.jpg", jpeg(600, 400)), ("b.jpg", b"broken".to_vec())]);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::D);
    wait_for(&mut harness, "Can't show b");
    press_at_once(&mut harness, &[Key::B, Key::Enter]);
    wait_for(&mut harness, "its picture can't be shown.");
    assert!(!is_bordering(&harness) && !shows(&harness, SAVED));
    assert!(!tmp.path().join("b.xmp").exists());
}

#[test]
fn a_photo_that_cant_have_a_border_says_why() {
    let tmp = folder(&[
        ("a.jpeg", jpeg(600, 400)),
        ("a.jpg", jpeg(600, 400)),
        ("b.jpg", jpeg(600, 400)),
        ("c.jpg", b"broken".to_vec()),
        ("d.png", cerno_test_files::png(60, 40, [90; 3])),
    ]);
    fs::write(tmp.path().join("b.xmp"), "<not xml").unwrap();
    let mut harness = open(tmp.path());
    let refusals = [
        ("Picture of a", None),
        ("Picture of a", Some(DUPLICATE)),
        ("Picture of b", Some("Can't add a border to b: ")),
        (
            "Can't show c",
            Some("Can't add a border to c: its picture can't be shown."),
        ),
        (
            "Picture of d",
            Some("d.png can't be given a border. Cerno only shows PNG files"),
        ),
    ];
    for (shown, refusal) in refusals {
        wait_for(&mut harness, shown);
        press(&mut harness, Key::B);
        match refusal {
            None => {
                assert!(is_bordering(&harness));
                press(&mut harness, Key::Escape);
            }
            Some(refusal) => wait_for(&mut harness, refusal),
        }
        assert!(!is_bordering(&harness), "{shown}");
        press(&mut harness, Key::D);
    }
}

#[test]
fn a_border_keeps_the_mark_the_crop_and_another_apps_fields() {
    let tmp = three();
    let sidecar = tmp.path().join("a.xmp");
    let other = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.50"/></rdf:RDF></x:xmpmeta>"#;
    fs::write(&sidecar, other).unwrap();
    let a = photo(tmp.path(), "a.jpg");
    let crop = Crop::new([0.1, 0.1, 0.5, 0.5]);
    cerno_core::write_mark(&a, Some(&Mark::Delete)).unwrap();
    cerno_core::write_crop(&a, crop).unwrap();
    let before = fs::read_to_string(&sidecar).unwrap();
    let mut harness = open(tmp.path());
    press(&mut harness, Key::B);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, SAVED);
    let fields = cerno_core::read_sidecar(&a).unwrap();
    assert_eq!(fields.mark, Some(Mark::Delete));
    assert_eq!(fields.border, Some(Border::default()));
    assert_eq!(cerno_core::read_crop(&a).unwrap().unwrap().applied(), crop);
    let text = fs::read_to_string(&sidecar).unwrap();
    assert!(text.contains(r#"crs:Exposure2012="+0.50""#));
    press(&mut harness, Key::B);
    press(&mut harness, Key::Backspace);
    wait_for(&mut harness, REMOVED);
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), before);
}

#[test]
fn a_border_follows_another_apps_change_until_it_is_changed_here() {
    let tmp = three();
    save_border(tmp.path(), "a.jpg", Border::default());
    let mut harness = open(tmp.path());
    start(&mut harness);
    save_border(tmp.path(), "a.jpg", other_border());
    wait_for(&mut harness, "Width: 2%");
    click(&mut harness, "Black");
    let mut third = other_border();
    third.shape = BorderShape::ThreeByFour;
    save_border(tmp.path(), "a.jpg", third);
    // The mark comes in with the border, or after it. Save still acts on what is shown.
    cerno_core::write_mark(&photo(tmp.path(), "a.jpg"), Some(&Mark::Delete)).unwrap();
    wait_for(&mut harness, "1 to delete");
    harness.get_by_label("Width: 2%");
    press(&mut harness, Key::Enter);
    let mut wanted = other_border();
    wanted.colour = [0; 3];
    until(&mut harness, "the border", |_| {
        border_of(tmp.path(), "a.jpg") == Some(wanted)
    });
}

#[test]
fn border_mode_ends_without_saving_when_another_photo_comes_up() {
    let tmp = folder(&[("x/a.jpg", jpeg(600, 400)), ("y/b.jpg", jpeg(600, 400))]);
    let mut harness = open(tmp.path());
    start(&mut harness);
    click(&mut harness, "Black");
    harness.get_by_label("y").click();
    harness.run();
    wait_for(&mut harness, "Picture of b");
    assert!(!is_bordering(&harness));
    assert!(!tmp.path().join("x/a.xmp").exists());
    assert!(!tmp.path().join("y/b.xmp").exists());
}

#[test]
fn a_key_pressed_as_a_filter_hides_the_photo_leaves_the_next_photo_alone() {
    let tmp = folder(&[("a.jpg", jpeg(600, 400)), ("b.jpg", jpeg(600, 400))]);
    cerno_core::write_mark(&photo(tmp.path(), "b.jpg"), Some(&Mark::Delete)).unwrap();
    save_border(tmp.path(), "b.jpg", other_border());
    let before = fs::read(tmp.path().join("b.xmp")).unwrap();
    for key in [Key::Backspace, Key::Enter] {
        let mut harness = open(tmp.path());
        wait_for(&mut harness, "1 to delete");
        press(&mut harness, Key::B);
        let filter = harness.get_by_label("Show Delete, 1 photo").rect().center();
        harness.event(egui::Event::PointerMoved(filter));
        harness.event(button(filter, true));
        harness.run();
        // Both in one frame.
        let events = [
            button(filter, false),
            egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            },
        ];
        harness.input_mut().events.extend(events);
        harness.run();
        wait_for(&mut harness, "Picture of b");
        assert!(!is_bordering(&harness));
        drop(harness);
        let now = fs::read(tmp.path().join("b.xmp")).unwrap();
        assert_eq!(now, before, "{key:?}");
        assert!(!tmp.path().join("a.xmp").exists(), "{key:?}");
    }
}

#[test]
fn messages_show_over_the_border_bar_and_the_crash_warning_waits() {
    let tmp = folder(&[("a.jpg", jpeg(600, 900))]);
    save_border(tmp.path(), "a.jpg", other_border());
    let ending = cerno_core::crash::Ending::NotClosed;
    let mut harness = open_with(tmp.path(), move |app| app.with_crashes(Some(ending), None));
    const WARNING: &str = "Cerno didn't close properly last time.";
    assert!(shows(&harness, WARNING));
    harness.set_size(MIN_SIZE.into());
    for view in ["strip", "full view"] {
        if view == "full view" {
            press(&mut harness, Key::Enter);
        }
        press(&mut harness, Key::B);
        press(&mut harness, Key::Enter);
        press(&mut harness, Key::B);
        let message = harness.get_by_label("The border hasn't changed.").rect();
        assert!(
            is_bordering(&harness) && !shows(&harness, WARNING),
            "{view}"
        );
        let photo = harness.get_by_label("Picture of a").rect();
        let photo = photo.shrink2(vec2(0.0, 12.0));
        assert!(
            message.top() > photo.bottom(),
            "{view}: {message:?}, {photo:?}"
        );
        press(&mut harness, Key::Escape);
        assert!(shows(&harness, WARNING), "{view}");
    }
}
