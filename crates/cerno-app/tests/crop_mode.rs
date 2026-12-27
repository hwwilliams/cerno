//! Drives crop mode in the window with egui_kittest (#315). `pictures.rs` compares how it looks.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use cerno_app::app::{App, MIN_SIZE};
use cerno_core::{Crop, Mark, Photo, SavedCrop, Turn};
use eframe::egui::{self, Key, Pos2, Rect, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

mod one_device;

const SAVED: &str = "Crop saved. Export applies it.";
const REMOVED: &str = "Crop removed.";

/// The space that crop mode leaves around the picture.
const AROUND: f32 = 12.0;

/// A grey JPEG, `width` × `height` as it's stored, with an orientation of 1.
fn jpeg(width: usize, height: usize) -> Vec<u8> {
    cerno_test_files::upright_camera_jpeg(width, height, &[128].repeat(width * height * 3))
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

/// One photo, `a.jpg`, twice as wide as it's high, so that every ratio cuts something off.
fn wide() -> tempfile::TempDir {
    folder(&[("a.jpg", jpeg(600, 300))])
}

fn photo(folder: &Path, name: &str) -> Photo {
    cerno_core::pair([folder.join(name)]).remove(0)
}

/// The crop in the sidecar of `a.jpg`, as its left, top, right and bottom edges.
fn crop_of_a(folder: &Path) -> Option<[f64; 4]> {
    match cerno_core::read_crop(&photo(folder, "a.jpg")).unwrap()? {
        SavedCrop::Straight(crop) => Some(crop.edges()),
        other => panic!("{other:?}"),
    }
}

fn save_crop_of_a(folder: &Path, edges: [f64; 4]) {
    cerno_core::write_crop(&photo(folder, "a.jpg"), Crop::new(edges)).unwrap();
}

#[track_caller]
fn assert_near(edges: Option<[f64; 4]>, wanted: [f64; 4]) {
    let edges = edges.expect("a saved crop");
    let is_near = edges.iter().zip(wanted).all(|(a, b)| (a - b).abs() < 0.01);
    assert!(is_near, "{edges:?} for {wanted:?}");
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
        .build_eframe(move |cc| set_up(App::new(&cc.egui_ctx, Some(folder), None)));
    until(&mut harness, "the picture", |harness| {
        !harness.state().is_scanning() && shows(harness, "Picture of ")
    });
    harness
}

fn until(harness: &mut Harness<'_, App>, what: &str, there: impl Fn(&Harness<'_, App>) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !there(harness) {
        assert!(
            Instant::now() < deadline,
            "{what:?} never came. The window shows: {:#?}",
            harness.root()
        );
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    harness.run();
}

fn shows(harness: &Harness<'_, App>, text: &str) -> bool {
    harness.query_all_by_label_contains(text).next().is_some()
}

fn wait_for(harness: &mut Harness<'_, App>, text: &str) {
    until(harness, text, |harness| shows(harness, text));
}

fn press(harness: &mut Harness<'_, App>, key: Key) {
    harness.key_press(key);
    harness.run();
}

fn click(harness: &mut Harness<'_, App>, button: &str) {
    harness
        .get_by_role_and_label(egui::accesskit::Role::Button, button)
        .click();
    harness.run();
}

fn is_cropping(harness: &Harness<'_, App>) -> bool {
    harness.query_by_label("16:9").is_some()
}

/// The size of the crop's box, such as "450 × 300".
fn size(harness: &Harness<'_, App>) -> Option<String> {
    let node = harness.query_by_label_contains("Crop, ")?;
    let label = node.accesskit_node().label()?;
    let size = label.strip_prefix("Crop, ")?.strip_suffix(" pixels")?;
    Some(size.to_owned())
}

/// How far the picture is zoomed, as the crop bar says it to a screen reader.
fn zoom(harness: &Harness<'_, App>) -> Option<String> {
    let label = |node: &egui_kittest::kittest::AccessKitNode<'_>| {
        node.label().filter(|label| label.starts_with("Zoomed to "))
    };
    let node = harness.query_by(|node| label(node).is_some())?;
    label(&node.accesskit_node())
}

/// Where the photo `a` shows at fit in crop mode, when it's `width` × `height` as it shows.
fn picture(harness: &Harness<'_, App>, width: f32, height: f32) -> Rect {
    let space = harness.get_by_label("Picture of a").rect().shrink(AROUND);
    let scale = (space.width() / width).min(space.height() / height);
    Rect::from_center_size(space.center(), vec2(width, height) * scale)
}

fn button(pos: Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Drags with the left button between two places in `picture`, each given as parts of it.
fn drag(harness: &mut Harness<'_, App>, picture: Rect, from: [f32; 2], to: [f32; 2]) {
    let primary = egui::PointerButton::Primary;
    let [from, to] = [from, to].map(|[x, y]| picture.lerp_inside(vec2(x, y)));
    harness.event(egui::Event::PointerMoved(from));
    harness.run();
    harness.event(button(from, primary, true));
    for part in [0.25, 0.5, 0.75, 1.0] {
        harness.event(egui::Event::PointerMoved(from.lerp(to, part)));
    }
    harness.event(button(to, primary, false));
    harness.run();
}

#[test]
fn a_free_crop_is_drawn_saved_changed_and_removed_with_the_mouse() {
    let tmp = wide();
    let mut harness = open(tmp.path());
    click(&mut harness, "Crop");
    assert!(shows(&harness, "Drag across the picture"));
    assert_eq!(size(&harness), None);
    assert!(harness.query_by_label("Remove crop").is_none());
    let at = picture(&harness, 600.0, 300.0);
    // From any corner to the one across.
    drag(&mut harness, at, [0.6, 0.8], [0.2, 0.2]);
    click(&mut harness, "Save");
    wait_for(&mut harness, SAVED);
    assert!(!is_cropping(&harness));
    assert_near(crop_of_a(tmp.path()), [0.2, 0.2, 0.6, 0.8]);

    // It opens with its box, to move, and then to resize from a corner and from an edge.
    click(&mut harness, "Crop");
    assert!(size(&harness).is_some());
    drag(&mut harness, at, [0.4, 0.5], [0.5, 0.4]);
    drag(&mut harness, at, [0.7, 0.7], [0.8, 0.9]);
    drag(&mut harness, at, [0.3, 0.6], [0.1, 0.1]);
    click(&mut harness, "Save");
    until(&mut harness, "the changed crop", |_| {
        crop_of_a(tmp.path()).is_some_and(|crop| crop[0] < 0.15)
    });
    assert_near(crop_of_a(tmp.path()), [0.1, 0.1, 0.8, 0.9]);

    // A drag outside the box draws another.
    click(&mut harness, "Crop");
    drag(&mut harness, at, [0.95, 0.95], [0.85, 0.5]);
    click(&mut harness, "Save");
    until(&mut harness, "the new crop", |_| {
        crop_of_a(tmp.path()).is_some_and(|crop| crop[0] > 0.5)
    });
    assert_near(crop_of_a(tmp.path()), [0.85, 0.5, 0.95, 0.95]);

    click(&mut harness, "Crop");
    click(&mut harness, "Remove crop");
    wait_for(&mut harness, REMOVED);
    assert!(!is_cropping(&harness));
    // Cerno made the sidecar, and nothing else was in it (D-42).
    assert!(!tmp.path().join("a.xmp").exists());
}

/// Each ratio, how often C is pressed for it, and its largest box in a photo of 600 × 300, with
/// its edges.
const RATIOS: [(&str, usize, &str, f64); 5] = [
    ("3:2", 1, "450 × 300", 0.125),
    ("1:1", 2, "300 × 300", 0.25),
    ("4:5", 3, "375 × 300", 0.1875),
    ("3:4", 4, "400 × 300", 1.0 / 6.0),
    ("16:9", 5, "533 × 300", 0.055),
];

#[test]
fn each_ratio_is_made_saved_changed_and_removed_with_the_keys() {
    let tmp = wide();
    let mut harness = open(tmp.path());
    for (name, steps, wanted, edge) in RATIOS {
        press(&mut harness, Key::C);
        for _ in 0..steps {
            press(&mut harness, Key::C);
        }
        assert_eq!(size(&harness).as_deref(), Some(wanted), "{name}");
        press(&mut harness, Key::Enter);
        assert!(!is_cropping(&harness));
        until(&mut harness, name, |_| {
            crop_of_a(tmp.path()).is_some_and(|crop| (crop[0] - edge).abs() < 0.01)
        });
        assert_near(crop_of_a(tmp.path()), [edge, 0.0, 1.0 - edge, 1.0]);
    }
    // After the last one, C is back at Free, with no box (D-43).
    press(&mut harness, Key::C);
    assert!(size(&harness).is_some());
    for _ in 0..6 {
        press(&mut harness, Key::C);
    }
    assert_eq!(size(&harness), None);
    press(&mut harness, Key::Backspace);
    wait_for(&mut harness, REMOVED);
    assert_eq!(crop_of_a(tmp.path()), None);
}

#[test]
fn each_ratio_is_picked_and_moved_with_the_mouse() {
    let tmp = wide();
    let mut harness = open(tmp.path());
    for (name, _, wanted, edge) in RATIOS {
        click(&mut harness, "Crop");
        click(&mut harness, name);
        assert_eq!(size(&harness).as_deref(), Some(wanted), "{name}");
        let at = picture(&harness, 600.0, 300.0);
        // It moves wherever the drag starts, stops at the photo's edge, and keeps its size (D-34).
        drag(&mut harness, at, [0.01, 0.5], [0.9, 0.9]);
        assert_eq!(size(&harness).as_deref(), Some(wanted), "{name}");
        click(&mut harness, "Save");
        until(&mut harness, name, |_| {
            crop_of_a(tmp.path()).is_some_and(|crop| (crop[0] - 2.0 * edge).abs() < 0.01)
        });
        assert_near(crop_of_a(tmp.path()), [2.0 * edge, 0.0, 1.0, 1.0]);
    }
}

#[test]
fn a_ratio_on_a_portrait_photo_is_upright() {
    // Stored lying on its side, and turned 90° to the right to stand upright.
    let tmp = folder(&[("a.jpg", jpeg(600, 300))]);
    cerno_core::turn_photo(&photo(tmp.path(), "a.jpg"), Turn::Right).unwrap();
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    for wanted in ["300 × 450", "300 × 300", "300 × 375", "300 × 400"] {
        press(&mut harness, Key::C);
        assert_eq!(size(&harness).as_deref(), Some(wanted));
    }
    click(&mut harness, "3:2");
    let at = picture(&harness, 300.0, 600.0);
    drag(&mut harness, at, [0.5, 0.5], [0.5, 0.0]);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, SAVED);
    // The top of the photo as it shows is the left of the picture as it's stored.
    assert_near(crop_of_a(tmp.path()), [0.0, 0.0, 0.75, 1.0]);
}

#[test]
fn cancel_and_esc_leave_a_saved_crop_as_it_was() {
    let tmp = wide();
    save_crop_of_a(tmp.path(), [0.1, 0.2, 0.6, 0.9]);
    let sidecar = tmp.path().join("a.xmp");
    let before = fs::read(&sidecar).unwrap();
    let mut harness = open(tmp.path());
    let changes: [fn(&mut Harness<'_, App>); 3] = [
        |harness| {
            let at = picture(harness, 600.0, 300.0);
            drag(harness, at, [0.3, 0.5], [0.5, 0.5]);
        },
        |harness| press(harness, Key::C),
        |harness| click(harness, "Free"),
    ];
    for change in changes {
        for with_key in [false, true] {
            press(&mut harness, Key::C);
            let opened = size(&harness);
            assert_eq!(opened.as_deref(), Some("300 × 210"));
            change(&mut harness);
            match with_key {
                true => press(&mut harness, Key::Escape),
                false => click(&mut harness, "Cancel"),
            }
            assert!(!is_cropping(&harness));
            assert_eq!(fs::read(&sidecar).unwrap(), before);
        }
    }
    // So does Save with no box, or with the box as it was.
    press(&mut harness, Key::C);
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, "The crop hasn't changed.");
    press(&mut harness, Key::C);
    click(&mut harness, "Free");
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, "No crop drawn.");
    assert_eq!(fs::read(&sidecar).unwrap(), before);
}

#[test]
fn esc_leaves_zoom_before_crop_mode_and_the_middle_button_pans() {
    let tmp = folder(&[("a.jpg", jpeg(3000, 1500))]);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    press(&mut harness, Key::C);
    press(&mut harness, Key::Z);
    until(&mut harness, "100%", |harness| {
        zoom(harness) == Some("Zoomed to 100%".into())
    });
    let shown = |harness: &Harness<'_, App>| harness.get_by_label_contains("Crop, ").rect();
    let view = harness.get_by_label("Picture of a").rect();
    let from = view.center();
    let to = from + vec2(500.0, 0.0);
    // Pans to the photo's left edge, which brings the box's left edge into view.
    assert_eq!(shown(&harness).left(), view.left());
    for _ in 0..3 {
        let middle = egui::PointerButton::Middle;
        harness.event(egui::Event::PointerMoved(from));
        harness.event(button(from, middle, true));
        harness.event(egui::Event::PointerMoved(from.lerp(to, 0.5)));
        harness.event(egui::Event::PointerMoved(to));
        harness.event(button(to, middle, false));
        harness.run();
    }
    assert!(shown(&harness).left() > view.left() + 100.0);
    assert_eq!(size(&harness).as_deref(), Some("2250 × 1500"));

    press(&mut harness, Key::Escape);
    assert!(is_cropping(&harness) && zoom(&harness).is_none());
    // The mouse wheel zooms too.
    harness.event(egui::Event::PointerMoved(from));
    harness.event(egui::Event::Zoom(4.0));
    harness.run();
    assert!(zoom(&harness).is_some());
    press(&mut harness, Key::Escape);
    assert!(is_cropping(&harness));
    press(&mut harness, Key::Escape);
    assert!(!is_cropping(&harness));
}

#[test]
fn nothing_covers_the_photo_in_any_view_or_in_the_smallest_window() {
    // A tall one fills the height of its space, and a wide one the width.
    for (width, height) in [(300, 600), (600, 300)] {
        let tmp = folder(&[("a.jpg", jpeg(width, height))]);
        save_crop_of_a(tmp.path(), [0.0, 0.0, 0.5, 1.0]);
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
                press(&mut harness, Key::C);
                wait_for(&mut harness, "Picture of a");
                let photo = picture(&harness, width as f32, height as f32);
                let at = format!("{view} at {window:?}");
                assert!(photo.width() > 100.0 && photo.height() > 100.0, "{at}");
                // Every label and button, but not the box, or the containers around the photo.
                for node in harness.query_all_by(|node| {
                    use egui::accesskit::Role;
                    matches!(node.role(), Role::Label | Role::Button | Role::CheckBox)
                }) {
                    let over = node.rect().intersect(photo);
                    let label = node.accesskit_node().label();
                    assert!(!over.is_positive(), "{at}: {label:?} at {:?}", node.rect());
                }
                let whole = Rect::from_min_size(Pos2::ZERO, window.into());
                let mut buttons = vec!["Free", "3:2", "1:1", "4:5", "3:4", "16:9"];
                buttons.extend(["Remove crop", "Cancel", "Save"]);
                for name in buttons {
                    let rect = harness.get_by_label(name).rect();
                    assert!(whole.contains_rect(rect), "{at}: {name} at {rect:?}");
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
fn the_other_keys_wait_until_crop_mode_ends() {
    let tmp = folder(&[("a.jpg", jpeg(600, 300)), ("b.jpg", jpeg(600, 300))]);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    for key in [
        Key::X,
        Key::Num1,
        Key::D,
        Key::ArrowRight,
        Key::End,
        Key::G,
        Key::U,
        Key::CloseBracket,
        // There's no saved crop to remove.
        Key::Backspace,
    ] {
        press(&mut harness, key);
        assert!(is_cropping(&harness), "{key:?}");
        assert!(shows(&harness, "Picture of a"), "{key:?}");
    }
    assert!(!tmp.path().join("a.xmp").exists());
    // Enter on a button with the focus clicks it, and saves nothing.
    harness.get_by_label("1:1").focus();
    harness.run();
    press(&mut harness, Key::Enter);
    assert_eq!(size(&harness).as_deref(), Some("300 × 300"));
    assert_eq!(crop_of_a(tmp.path()), None);
}

#[test]
fn a_photo_that_cant_be_cropped_says_why() {
    let tmp = folder(&[
        ("a.jpeg", jpeg(600, 300)),
        // Its name is the first one's, so it's a duplicate.
        ("a.jpg", jpeg(600, 300)),
        ("b.jpg", jpeg(600, 300)),
        ("c.jpg", jpeg(600, 300)),
        ("d.jpg", b"broken".to_vec()),
    ]);
    let tilted = tmp.path().join("b.xmp");
    let crop = Crop::new([0.1, 0.1, 0.5, 0.5]);
    cerno_core::write_crop(&photo(tmp.path(), "b.jpg"), crop).unwrap();
    let text = fs::read_to_string(&tilted).unwrap();
    let text = text.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="3""#);
    fs::write(&tilted, &text).unwrap();
    fs::write(tmp.path().join("c.xmp"), "<not xml").unwrap();
    let mut harness = open(tmp.path());
    let refusals = [
        ("Picture of a", None),
        ("Picture of a", Some("they would share a sidecar")),
        ("Picture of b", Some("Cerno leaves a tilted crop as it is")),
        ("Picture of c", Some("Can't crop c: ")),
        ("Can't show d", Some("its picture can't be shown")),
    ];
    for (shown, refusal) in refusals {
        wait_for(&mut harness, shown);
        press(&mut harness, Key::C);
        match refusal {
            None => {
                assert!(is_cropping(&harness));
                press(&mut harness, Key::Escape);
            }
            Some(refusal) => wait_for(&mut harness, refusal),
        }
        assert!(!is_cropping(&harness), "{shown}");
        press(&mut harness, Key::D);
    }
    assert_eq!(fs::read_to_string(&tilted).unwrap(), text);
}

#[test]
fn a_crop_keeps_the_mark_the_turn_and_another_apps_fields() {
    let tmp = wide();
    let sidecar = tmp.path().join("a.xmp");
    let other = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.50"/></rdf:RDF></x:xmpmeta>"#;
    fs::write(&sidecar, other).unwrap();
    let a = photo(tmp.path(), "a.jpg");
    cerno_core::write_mark(&a, Some(&Mark::Delete)).unwrap();
    cerno_core::turn_photo(&a, Turn::Right).unwrap();
    let before = fs::read_to_string(&sidecar).unwrap();
    let kept = |harness: &mut Harness<'_, App>, message| {
        wait_for(harness, message);
        assert_eq!(cerno_core::read_mark(&a).unwrap(), Some(Mark::Delete));
        assert_eq!(cerno_core::read_orientation(&a).unwrap(), Some(6));
        let text = fs::read_to_string(&sidecar).unwrap();
        assert!(text.contains(r#"crs:Exposure2012="+0.50""#));
        text
    };
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    press(&mut harness, Key::C);
    press(&mut harness, Key::Enter);
    kept(&mut harness, SAVED);
    press(&mut harness, Key::C);
    press(&mut harness, Key::Backspace);
    assert_eq!(kept(&mut harness, REMOVED), before);
}

/// The fields of a crop whose left edge can't be read.
const DAMAGED_CROP: &str = r#" crs:HasCrop="True" crs:CropLeft="far left" crs:CropTop="0" crs:CropRight="0.5" crs:CropBottom="1" crs:CropAngle="0""#;

/// Writes the sidecar of `a.jpg` with a mark, a rating of another app and these crop fields.
fn write_sidecar_of_a(folder: &Path, crop: &str) {
    let text = format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="3"
    xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/" cerno:MoveTarget="./picks"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:Exposure2012="+0.35"{crop}/>
 </rdf:RDF>
</x:xmpmeta>
"#
    );
    fs::write(folder.join("a.xmp"), text).unwrap();
}

#[test]
fn a_crop_that_cant_be_read_can_be_removed_and_nothing_else_changes() {
    const DAMAGED: &str = "The saved crop can't be read";
    let tmp = wide();
    let sidecar = || fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
    write_sidecar_of_a(tmp.path(), "");
    let without = sidecar();
    for by_key in [false, true] {
        write_sidecar_of_a(tmp.path(), DAMAGED_CROP);
        let mut harness = open(tmp.path());
        press(&mut harness, Key::C);
        wait_for(&mut harness, DAMAGED);
        assert_eq!(size(&harness), None);
        if by_key {
            press(&mut harness, Key::Backspace);
        } else {
            click(&mut harness, "Remove crop");
        }
        wait_for(&mut harness, REMOVED);
        assert!(!is_cropping(&harness));
        assert_eq!(sidecar(), without);
        // Now it's a photo without a crop.
        press(&mut harness, Key::C);
        assert!(!shows(&harness, DAMAGED) && !shows(&harness, "Remove crop"));
    }

    // One that another app switched off isn't damaged.
    let off = DAMAGED_CROP.replace("True", "False");
    write_sidecar_of_a(tmp.path(), &off);
    let before = sidecar();
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    assert!(is_cropping(&harness));
    assert!(!shows(&harness, DAMAGED) && !shows(&harness, "Remove crop"));
    press(&mut harness, Key::Backspace);
    assert!(is_cropping(&harness));
    drop(harness);
    assert_eq!(sidecar(), before);
}

#[test]
fn crop_mode_ends_without_saving_when_another_photo_comes_up() {
    let tmp = folder(&[("x/a.jpg", jpeg(600, 300)), ("y/b.jpg", jpeg(600, 300))]);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    press(&mut harness, Key::C);
    harness.get_by_label("y").click();
    harness.run();
    wait_for(&mut harness, "Picture of b");
    assert!(!is_cropping(&harness));
    assert!(!tmp.path().join("x/a.xmp").exists());
    assert!(!tmp.path().join("y/b.xmp").exists());
}

#[test]
fn a_box_with_the_whole_photo_in_it_is_no_crop() {
    let tmp = folder(&[("a.jpg", jpeg(600, 400))]);
    let mut harness = open(tmp.path());
    for has_saved in [false, true] {
        if has_saved {
            click(&mut harness, "Crop");
            click(&mut harness, "1:1");
            click(&mut harness, "Save");
            wait_for(&mut harness, SAVED);
        }
        press(&mut harness, Key::C);
        click(&mut harness, "3:2");
        press(&mut harness, Key::Enter);
        wait_for(
            &mut harness,
            match has_saved {
                true => REMOVED,
                false => "No crop saved, since the whole photo is in it.",
            },
        );
        assert!(!tmp.path().join("a.xmp").exists());
    }
    drop(harness);

    // It takes the place of a crop that can't be read too.
    write_sidecar_of_a(tmp.path(), "");
    let without = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
    write_sidecar_of_a(tmp.path(), DAMAGED_CROP);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    click(&mut harness, "3:2");
    press(&mut harness, Key::Enter);
    wait_for(&mut harness, REMOVED);
    let left = fs::read_to_string(tmp.path().join("a.xmp")).unwrap();
    assert_eq!(left, without);
}

#[test]
fn opening_settings_keeps_a_darkness_between_two_steps_of_its_slider() {
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("settings.toml");
    let settings = cerno_core::Settings {
        crop_darkness: 62,
        ..Default::default()
    };
    settings.save(&file).unwrap();
    let tmp = wide();
    let kept = file.clone();
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(Some(kept), settings, None)
    });
    press(&mut harness, Key::Comma);
    click(&mut harness, "Viewing");
    assert!(shows(&harness, "Darkness outside the crop: 62%"));
    harness.get_by_role(egui::accesskit::Role::Slider).focus();
    harness.run();
    press(&mut harness, Key::ArrowRight);
    assert!(shows(&harness, "Darkness outside the crop: 65%"));
    // It stops at 100%, since Cerno can't read a file with more.
    for _ in 0..10 {
        press(&mut harness, Key::ArrowRight);
    }
    assert!(shows(&harness, "Darkness outside the crop: 100%"));
    for _ in 0..7 {
        press(&mut harness, Key::ArrowLeft);
    }
    click(&mut harness, "Save");
    until(&mut harness, "the end of the save", |harness| {
        !shows(harness, "Darkness outside the crop")
    });
    let saved = fs::read_to_string(&file).unwrap();
    assert!(saved.contains("crop_darkness = 65"), "{saved}");
}

#[test]
fn a_key_pressed_as_a_filter_hides_the_photo_leaves_the_next_photo_alone() {
    let tmp = folder(&[("a.jpg", jpeg(600, 300)), ("b.jpg", jpeg(600, 300))]);
    cerno_core::write_mark(&photo(tmp.path(), "b.jpg"), Some(&Mark::Delete)).unwrap();
    let crop = Crop::new([0.0, 0.0, 0.5, 1.0]);
    cerno_core::write_crop(&photo(tmp.path(), "b.jpg"), crop).unwrap();
    let before = fs::read(tmp.path().join("b.xmp")).unwrap();
    for key in [Key::Backspace, Key::Enter] {
        let mut harness = open(tmp.path());
        wait_for(&mut harness, "1 to delete");
        press(&mut harness, Key::C);
        press(&mut harness, Key::C);
        let filter = harness.get_by_label("Show Delete, 1 photo").rect().center();
        let primary = egui::PointerButton::Primary;
        harness.event(egui::Event::PointerMoved(filter));
        harness.event(button(filter, primary, true));
        harness.run();
        // Both in one frame.
        let events = [
            button(filter, primary, false),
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
        assert!(!is_cropping(&harness));
        drop(harness);
        assert_eq!(
            fs::read(tmp.path().join("b.xmp")).unwrap(),
            before,
            "{key:?}"
        );
        assert!(!tmp.path().join("a.xmp").exists(), "{key:?}");
    }
}

#[test]
fn a_crop_that_another_app_tilts_meanwhile_ends_crop_mode() {
    let tmp = wide();
    save_crop_of_a(tmp.path(), [0.1, 0.1, 0.5, 0.5]);
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    assert!(is_cropping(&harness));
    let sidecar = tmp.path().join("a.xmp");
    let text = fs::read_to_string(&sidecar).unwrap();
    let text = text.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="3""#);
    fs::write(&sidecar, &text).unwrap();
    wait_for(&mut harness, "Cerno leaves a tilted crop as it is");
    assert!(!is_cropping(&harness));
    assert_eq!(fs::read_to_string(&sidecar).unwrap(), text);
}

#[test]
fn messages_show_over_the_crop_bar_and_the_crash_warning_waits() {
    let tmp = folder(&[("a.jpg", jpeg(600, 900))]);
    let ending = cerno_core::crash::Ending::NotClosed;
    let mut harness = open_with(tmp.path(), move |app| app.with_crashes(Some(ending), None));
    const WARNING: &str = "Cerno didn't close properly last time.";
    assert!(shows(&harness, WARNING));
    harness.set_size(MIN_SIZE.into());
    for view in ["strip", "full view"] {
        if view == "full view" {
            press(&mut harness, Key::Enter);
        }
        press(&mut harness, Key::C);
        press(&mut harness, Key::Enter);
        press(&mut harness, Key::C);
        let message = harness.get_by_label("No crop drawn.").rect();
        assert!(is_cropping(&harness) && !shows(&harness, WARNING), "{view}");
        let view_rect = harness.get_by_label("Picture of a").rect();
        assert!(
            message.top() > view_rect.bottom() - AROUND,
            "{view}: {message:?}, {view_rect:?}"
        );
        press(&mut harness, Key::Escape);
        assert!(shows(&harness, WARNING), "{view}");
    }
}

#[test]
fn the_key_list_opens_again_after_shift_was_let_go_first() {
    let tmp = wide();
    let mut harness = open(tmp.path());
    press(&mut harness, Key::C);
    let key = |key, pressed, modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    };
    for time in ["first", "second"] {
        harness.event(key(Key::Questionmark, true, egui::Modifiers::SHIFT));
        harness.run();
        assert!(shows(&harness, "Moving around"), "the {time} time");
        // Without Shift, the same key comes up as a /.
        harness.event(key(Key::Slash, false, egui::Modifiers::NONE));
        press(&mut harness, Key::Escape);
        assert!(is_cropping(&harness) && !shows(&harness, "Moving around"));
    }
}

#[test]
fn clear_all_waits_until_crop_mode_ends() {
    let tmp = wide();
    cerno_core::write_mark(&photo(tmp.path(), "a.jpg"), Some(&Mark::Delete)).unwrap();
    let mut harness = open(tmp.path());
    wait_for(&mut harness, "1 to delete");
    let is_off = |harness: &Harness<'_, App>| {
        let clear = harness.get_by_label("Clear all");
        clear.accesskit_node().is_disabled()
    };
    assert!(!is_off(&harness));
    press(&mut harness, Key::C);
    assert!(is_off(&harness));
    press(&mut harness, Key::Escape);
    assert!(!is_off(&harness));
}
