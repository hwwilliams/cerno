//! Drives side by side in the window with generated photos (#316).

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, UNIX_EPOCH};

use cerno_app::app::{App, MIN_SIZE};
use cerno_core::{Mark, Settings};
use cerno_test_files::{picture_jpeg, solid_jpeg, upright_camera_jpeg};
use eframe::egui::{self, Key, Pos2, Rect, accesskit::Role, vec2};
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, Node};

mod one_device;
mod waits;

type Window = Harness<'static, App>;

const SIZE: [f32; 2] = [1000.0, 700.0];
const RED: [u8; 3] = [220, 30, 30];
const BLUE: [u8; 3] = [30, 30, 220];
const SIDES: [&str; 2] = ["Left side", "Right side"];

fn folder(files: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (minute, (name, bytes)) in (1..).zip(files) {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let when = UNIX_EPOCH + Duration::from_secs(60 * minute);
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(when).unwrap();
    }
    tmp
}

fn four() -> tempfile::TempDir {
    folder(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"].map(|name| (name, solid_jpeg(600, 400, RED))))
}

fn open(folder: &Path, settings: Settings) -> Window {
    let folder = folder.to_path_buf();
    let mut harness = one_device::builder()
        .with_size(SIZE)
        .with_max_steps(45)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |cc| {
            cerno_app::look::apply(&cc.egui_ctx);
            App::new(&cc.egui_ctx, Some(folder), None).with_settings(None, settings, None)
        });
    waits::until(&mut harness, "the first picture", |h| {
        !h.state().is_scanning() && h.query_by_label("Picture of a").is_some()
    });
    harness
}

#[track_caller]
fn wait_for(harness: &mut Window, text: &str) {
    waits::until(harness, text, |h| {
        h.query_all_by_label_contains(text).next().is_some()
    });
}

fn caption<'a>(harness: &'a Window, side: &'a str) -> Option<Node<'a>> {
    harness.query_by_label_contains(side)
}

#[track_caller]
fn pair(harness: &mut Window, names: [&str; 2], active: usize) {
    let pictures = names.map(|name| format!("Picture of {name}"));
    let labels: [String; 2] = std::array::from_fn(|i| {
        let active = if i == active { ", active" } else { "" };
        format!("{}{active}: {}", SIDES[i], names[i])
    });
    waits::until(harness, &labels.join(" and "), |h| {
        pictures
            .iter()
            .all(|label| h.query_by_role_and_label(Role::Image, label).is_some())
            && labels.iter().all(|label| caption(h, label).is_some())
    });
}

#[track_caller]
fn alone(harness: &mut Window, name: &str) {
    let label = format!("Picture of {name}");
    waits::until(harness, &format!("{label} alone"), |h| {
        h.query_by_role_and_label(Role::Image, &label).is_some()
            && SIDES.iter().all(|side| caption(h, side).is_none())
            && h.query_all_by_label_contains("Picture of ").count() == 1
    });
}

fn press(harness: &mut Window, key: Key) {
    harness.key_press(key);
    harness.run();
}

/// Presses `keys` in one frame, after the button that's down has come up. `Harness::key_press` takes a frame
/// for each event.
fn together(harness: &mut Window, release: Option<Pos2>, keys: &[Key]) {
    let release = release.map(|pos| button(pos, false));
    let presses = keys.iter().map(|&key| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    });
    let events: Vec<_> = release.into_iter().chain(presses).collect();
    harness.input_mut().events.extend(events);
    harness.step();
    for &key in keys {
        harness.key_up(key);
    }
    harness.run();
}

fn button(pos: Pos2, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        pressed,
        button: egui::PointerButton::Primary,
        modifiers: egui::Modifiers::NONE,
    }
}

fn compare_button(harness: &mut Window) {
    harness
        .get_by_role_and_label(Role::Button, "Side by side")
        .click();
    harness.run();
}

fn select(h: &mut Window, names: &[&str]) {
    for name in names {
        h.get_by_label_contains(&format!("{name}  ·"))
            .click_modifiers(egui::Modifiers::COMMAND);
        h.run();
    }
}

fn zoomed(harness: &mut Window, percent: &str) {
    let text = format!(", zoomed to {percent}");
    waits::until(harness, &format!("both captions say {percent}"), |h| {
        h.query_all_by_label_contains(&text).count() == 2
    });
}

#[test]
fn two_selected_photos_or_the_current_one_and_the_next_show_side_by_side() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    compare_button(&mut h);
    pair(&mut h, ["a", "b"], 0);
    press(&mut h, Key::S);
    alone(&mut h, "a");

    for (name, photos) in [("d", ["a", "b"]), ("b", ["b", "d"]), ("a", ["b", "c"])] {
        select(&mut h, &[name]);
        press(&mut h, Key::S);
        pair(&mut h, photos, 0);
        compare_button(&mut h);
        alone(&mut h, photos[0]);
    }
    press(&mut h, Key::Escape);
    press(&mut h, Key::End);
    press(&mut h, Key::S);
    wait_for(&mut h, "There's no next photo to compare with.");
    alone(&mut h, "d");
}

fn marks<const N: usize>(folder: &Path, names: [&str; N]) -> [Option<Mark>; N] {
    names.map(|name| {
        let photo = cerno_core::pair([folder.join(format!("{name}.jpg"))]).remove(0);
        cerno_core::read_mark(&photo).unwrap()
    })
}

#[test]
fn marking_changes_only_the_active_photo_and_steps_as_settings_say() {
    for go_to_next in [false, true] {
        let tmp = four();
        let mut settings = Settings {
            go_to_next,
            ..Settings::default()
        };
        settings.targets[0].folder = "./picks".to_owned();
        let mut h = open(tmp.path(), settings);
        select(&mut h, &["a", "b"]);
        wait_for(&mut h, "2 selected");
        press(&mut h, Key::S);
        pair(&mut h, ["a", "b"], 0);
        press(&mut h, Key::X);
        let left = if go_to_next { "c" } else { "a" };
        pair(&mut h, [left, "b"], 0);
        waits::until(&mut h, "a's delete mark on disk", |_| {
            marks(tmp.path(), ["a"]) == [Some(Mark::Delete)]
        });
        assert_eq!(marks(tmp.path(), ["b", "c", "d"]), [None, None, None]);

        press(&mut h, Key::Tab);
        pair(&mut h, [left, "b"], 1);
        press(&mut h, Key::Num1);
        pair(&mut h, [left, if go_to_next { "d" } else { "b" }], 1);
        let moved = Some(Mark::Move("./picks".to_owned()));
        waits::until(&mut h, "b's move mark on disk", |_| {
            marks(tmp.path(), ["b"]) == [moved.clone()]
        });
        assert_eq!(
            marks(tmp.path(), ["a", "c", "d"]),
            [Some(Mark::Delete), None, None]
        );
        if !go_to_next {
            press(&mut h, Key::Num0);
            waits::until(&mut h, "b alone loses its mark", |_| {
                marks(tmp.path(), ["a", "b"]) == [Some(Mark::Delete), None]
            });
        }
    }
}

#[test]
fn stepping_moves_only_the_active_side_and_passes_over_the_other_photo() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    for (key, name) in [(Key::ArrowRight, "c"), (Key::ArrowLeft, "a")] {
        press(&mut h, key);
        pair(&mut h, [name, "b"], 0);
    }
    h.get_by_label("Picture of b").click();
    h.run();
    pair(&mut h, ["a", "b"], 1);
    press(&mut h, Key::D);
    pair(&mut h, ["a", "c"], 1);
    h.get_by_label_contains("a  ·").click();
    h.run();
    pair(&mut h, ["a", "c"], 0);
    press(&mut h, Key::Tab);
    press(&mut h, Key::A);
    pair(&mut h, ["a", "b"], 1);
}

fn coloured(px: [u8; 4], rgb: [u8; 3]) -> bool {
    px.into_iter()
        .zip(rgb)
        .all(|(got, want)| got.abs_diff(want) < 20)
}

/// The seam between red and blue, on a row through the middle of each photo.
fn seams(h: &mut Window) -> [Option<i32>; 2] {
    let centers = ["a", "b"].map(|name| {
        h.get_by_label(&format!("Picture of {name}"))
            .rect()
            .center()
    });
    let drawn = h.render().unwrap();
    centers.map(|at| {
        let (x, y) = (at.x.round() as i32, at.y.round() as u32);
        (x - 85..x + 85).find(|&x| {
            let [r, _, b, _] = drawn.get_pixel(x as u32, y).0;
            b > r
        })
    })
}

fn drag(h: &mut Window, from: Pos2, to: Pos2) {
    h.event(egui::Event::PointerMoved(from));
    h.event(button(from, true));
    h.step();
    for part in [0.25, 0.5, 0.75, 1.0] {
        h.event(egui::Event::PointerMoved(from.lerp(to, part)));
        h.step();
    }
    h.event(button(to, false));
    h.run();
}

#[test]
fn zoom_and_pan_move_both_the_landscape_and_the_portrait_together() {
    let split = |width, height| {
        let pixels: Vec<u8> = (0..width * height)
            .flat_map(|i| if i % width < width / 2 { RED } else { BLUE })
            .collect();
        picture_jpeg(width, height, &pixels)
    };
    let tmp = folder(&[("a.jpg", split(1200, 800)), ("b.jpg", split(800, 1200))]);
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    for full in [false, true] {
        if full {
            press(&mut h, Key::Enter);
        }
        pair(&mut h, ["a", "b"], 0);
        h.event(egui::Event::PointerGone);
        press(&mut h, Key::Z);
        zoomed(&mut h, "100%");

        let [Some(a), Some(b)] = seams(&mut h) else {
            panic!("Both photos need a visible seam")
        };
        let from = h.get_by_label("Picture of a").rect().center();
        drag(&mut h, from, from + vec2(48.0, 0.0));
        let after = seams(&mut h);
        let delta = after[0].zip(after[1]).map(|(x, y)| [x - a, y - b]);
        assert!(
            delta.is_some_and(|[x, y]| (x - 48).abs() <= 2 && (x - y).abs() <= 2),
            "full view {full}, pan by {delta:?} pixels"
        );

        h.event(egui::Event::Zoom(1.5));
        h.run();
        zoomed(&mut h, "150%");
        press(&mut h, Key::Escape);
    }
}

#[test]
fn two_photos_from_the_grid_show_as_large_as_from_the_strip_and_g_goes_back_to_the_grid() {
    // Enough photos for a second row in the grid.
    let names = [
        "a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg", "g.jpg", "h.jpg",
    ];
    let tmp = folder(&names.map(|name| (name, solid_jpeg(600, 400, RED))));
    let mut h = open(tmp.path(), Settings::default());
    let places = |h: &Window| {
        ["Picture of a", "Picture of b", "a  ·", "b  ·"]
            .map(|label| h.get_by_label_contains(label).rect())
    };
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    let from_strip = places(&h);
    press(&mut h, Key::G);
    alone(&mut h, "a");
    let grid = h.get_by_label_contains("a  ·").rect();
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    assert_eq!(places(&h), from_strip);
    // The strip has no rows, so this goes nowhere.
    press(&mut h, Key::ArrowDown);
    pair(&mut h, ["a", "b"], 0);
    for key in [Key::Escape, Key::G] {
        press(&mut h, key);
        alone(&mut h, "a");
        assert_eq!(
            h.get_by_label_contains("a  ·").rect(),
            grid,
            "after {key:?}"
        );
        press(&mut h, Key::S);
        pair(&mut h, ["a", "b"], 0);
    }
}

#[test]
fn the_captions_line_up_below_the_photos_in_every_view_of_the_smallest_window() {
    let a = solid_jpeg(1200, 800, RED);
    let b = solid_jpeg(800, 1200, BLUE);
    let tmp = folder(&[("a.jpg", a), ("b.jpg", b)]);
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    h.set_size(MIN_SIZE.into());
    h.run();
    for view in ["strip", "full view"] {
        if view == "full view" {
            press(&mut h, Key::Enter);
        }
        pair(&mut h, ["a", "b"], 0);
        press(&mut h, Key::Z);
        zoomed(&mut h, "100%");
        let [left, right] = SIDES.map(|side| caption(&h, side).unwrap().rect());
        assert_eq!(left.y_range(), right.y_range(), "{view}");
        let window = Rect::from_min_size(Pos2::ZERO, MIN_SIZE.into());
        let picture = h.render().unwrap();
        for (rect, colour) in [(left, RED), (right, BLUE)] {
            assert!(
                window.contains_rect(rect) && rect.is_positive(),
                "{view}: {rect}"
            );
            let [x, y] = [rect.center().x as u32, rect.top().floor() as u32];
            let above = picture.get_pixel(x, y - 3).0;
            assert!(
                coloured(above, colour),
                "{view}: photo missing above {rect}"
            );
            for y in rect.top().ceil() as u32..rect.bottom().floor() as u32 {
                let covers = (rect.left().ceil() as u32..rect.right().floor() as u32).any(|x| {
                    let pixel = picture.get_pixel(x, y).0;
                    coloured(pixel, RED) || coloured(pixel, BLUE)
                });
                assert!(!covers, "{view}: photo on row {y} inside {rect}");
            }
        }
        press(&mut h, Key::Escape);
    }
}

#[test]
fn the_captions_name_differing_shot_details_and_leave_equal_ones_unmarked() {
    let exposed = || upright_camera_jpeg(600, 400, &RED.repeat(600 * 400));
    let tmp = folder(&[
        ("a.jpg", exposed()),
        ("b.jpg", exposed()),
        ("c.jpg", solid_jpeg(400, 600, BLUE)),
    ]);
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    waits::until(&mut h, "equal shot details", |h| {
        h.state().has_all_details()
            && h.query_by_label("Left side, active: a, 1/250 s, f/5.6, ISO 400")
                .is_some()
            && h.query_by_label("Right side: b, 1/250 s, f/5.6, ISO 400")
                .is_some()
    });
    press(&mut h, Key::Tab);
    press(&mut h, Key::D);
    waits::until(&mut h, "shot details that differ", |h| {
        h.query_by_label("Left side: a, 1/250 s (differs), f/5.6 (differs), ISO 400 (differs)")
            .is_some()
            && h.query_by_label("Right side, active: c").is_some()
    });
}

#[test]
fn esc_leaves_zoom_then_side_by_side_then_the_selection_then_full_view() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    select(&mut h, &["a", "c"]);
    wait_for(&mut h, "2 selected");
    press(&mut h, Key::S);
    press(&mut h, Key::Enter);
    pair(&mut h, ["a", "c"], 0);
    press(&mut h, Key::Z);
    zoomed(&mut h, "100%");
    press(&mut h, Key::Escape);
    pair(&mut h, ["a", "c"], 0);
    assert!(h.query_all_by_label_contains("zoomed to ").next().is_none());

    for left in ["side by side", "the selection"] {
        press(&mut h, Key::Escape);
        alone(&mut h, "a");
        assert!(
            h.query_by_label("Side by side").is_none(),
            "full view after leaving {left}"
        );
    }
    press(&mut h, Key::Escape);
    wait_for(&mut h, "Side by side");
    assert!(h.query_by_label("2 selected").is_none());
    alone(&mut h, "a");
}

#[test]
fn a_key_with_a_click_on_a_filter_marks_the_active_photo_and_a_deleted_one_leaves_its_partner() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    select(&mut h, &["a", "c"]);
    press(&mut h, Key::S);
    pair(&mut h, ["a", "c"], 0);
    let empty = "Show Delete, 0 photos";
    wait_for(&mut h, empty);
    let at = h.get_by_label(empty).rect().center();
    h.event(egui::Event::PointerMoved(at));
    h.event(button(at, true));
    h.step();
    together(&mut h, Some(at), &[Key::X]);
    // It's the only one that the filter shows.
    alone(&mut h, "a");
    let marked = [Some(Mark::Delete), None, None, None];
    waits::until(&mut h, "the mark of a", |_| {
        marks(tmp.path(), ["a", "b", "c", "d"]) == marked
    });
    h.get_by_label("Show All, 4 photos").click();
    h.run();
    alone(&mut h, "a");

    select(&mut h, &["a", "c"]);
    press(&mut h, Key::S);
    pair(&mut h, ["a", "c"], 0);
    fs::remove_file(tmp.path().join("a.jpg")).unwrap();
    alone(&mut h, "c");
}

#[test]
fn crop_and_border_open_on_the_active_photo_and_return_to_the_pair() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    press(&mut h, Key::Tab);
    pair(&mut h, ["a", "b"], 1);
    for (key, label) in [(Key::C, "16:9"), (Key::B, "Photo and border, ")] {
        press(&mut h, key);
        wait_for(&mut h, label);
        alone(&mut h, "b");
        press(&mut h, Key::Escape);
        pair(&mut h, ["a", "b"], 1);
    }
}

#[test]
fn a_broken_photo_warns_on_its_side_and_the_other_side_still_zooms() {
    let a = solid_jpeg(1200, 800, RED);
    let tmp = folder(&[("a.jpg", a), ("b.jpg", b"broken JPEG".to_vec())]);
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    wait_for(&mut h, "Can't show b");
    let good = h.get_by_role_and_label(Role::Image, "Picture of a").rect();
    let failed = h.get_by_role_and_label(Role::Image, "Can't show b").rect();
    assert!(good.right() < failed.left());
    press(&mut h, Key::Z);
    wait_for(&mut h, "Left side, active: a, zoomed to 100%");
    waits::until(&mut h, "the broken side stays unzoomed", |h| {
        h.query_by_label("Right side: b").is_some()
    });
}

#[test]
fn tab_leaves_the_keyboard_focus_alone() {
    let tmp = four();
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    for active in [1, 0] {
        press(&mut h, Key::Tab);
        pair(&mut h, ["a", "b"], active);
        assert_eq!(h.ctx.memory(|memory| memory.focused()), None);
    }
    // Both in one frame.
    press(&mut h, Key::S);
    together(&mut h, None, &[Key::S, Key::Tab]);
    pair(&mut h, ["a", "b"], 1);
    assert_eq!(h.ctx.memory(|memory| memory.focused()), None);
}

#[test]
fn the_message_for_a_mark_doesnt_move_to_the_side_picked_next() {
    let tmp = four();
    let settings = Settings {
        go_to_next: false,
        ..Settings::default()
    };
    let mut h = open(tmp.path(), settings);
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    let shown = |h: &Window| h.query_all_by_label("Delete").count();
    let before = shown(&h);
    together(&mut h, None, &[Key::X]);
    assert_eq!(shown(&h), before + 1);
    together(&mut h, None, &[Key::Tab]);
    assert_eq!(shown(&h), before);
}

#[test]
fn each_side_shows_the_outline_of_its_saved_crop() {
    let tmp = four();
    for name in ["a.jpg", "b.jpg"] {
        let photo = cerno_core::pair([tmp.path().join(name)]).remove(0);
        cerno_core::write_crop(&photo, cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0])).unwrap();
    }
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    waits::until(&mut h, "both crops", |h| {
        h.query_all_by_label("Saved crop").count() == 2
    });
    for name in ["a", "b"] {
        let photo = h.get_by_label(&format!("Picture of {name}")).rect();
        let mut crops = h.query_all_by_label("Saved crop");
        assert!(crops.any(|crop| photo.contains_rect(crop.rect())), "{name}");
    }
    press(&mut h, Key::I);
    assert_eq!(h.query_all_by_label("Saved crop").count(), 0);
}

#[test]
fn full_view_stays_zoomed_as_one_side_goes_before_its_picture_has_loaded() {
    // The last one is too far off to load ahead.
    let photo = solid_jpeg(3000, 2000, RED);
    let names = [
        "a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg", "g.jpg", "h.jpg",
    ];
    let tmp = folder(&names.map(|name| (name, photo.clone())));
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::Enter);
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    press(&mut h, Key::Z);
    zoomed(&mut h, "100%");
    together(&mut h, None, &[Key::End, Key::S]);
    alone(&mut h, "h");
    wait_for(&mut h, "Zoomed to 100%");
}

#[test]
fn a_jpeg_of_another_size_beside_the_other_sides_raf_goes_back_to_fit() {
    let raf = cerno_test_files::raf(&solid_jpeg(1200, 800, BLUE), None);
    let tmp = folder(&[("a.jpg", solid_jpeg(1200, 800, RED)), ("b.raf", raf)]);
    let mut h = open(tmp.path(), Settings::default());
    press(&mut h, Key::S);
    pair(&mut h, ["a", "b"], 0);
    press(&mut h, Key::Z);
    zoomed(&mut h, "100%");
    fs::write(tmp.path().join("b.jpg"), solid_jpeg(2400, 800, BLUE)).unwrap();
    waits::until(&mut h, "both at fit", |h| {
        h.query_all_by_label_contains(", zoomed to ").count() == 0
    });
}
