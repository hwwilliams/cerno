//! Sends a click and a key to the window in one frame (#469).

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cerno_app::app::App;
use cerno_core::{Mark, Settings};
use cerno_test_files::solid_jpeg;
use eframe::egui::{self, Key, Modifiers, PointerButton, Pos2};
use egui_kittest::{Harness, kittest::Queryable};

mod one_device;

type Window = Harness<'static, App>;

/// What one frame gets, in this order.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Input {
    Click,
    Press(Key),
}
use Input::{Click, Press};

fn folder(names: &[&str]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let jpeg = solid_jpeg(600, 400, [220, 30, 30]);
    for (minute, name) in (1..).zip(names) {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, &jpeg).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(60 * minute))
            .unwrap();
    }
    tmp
}

fn four() -> tempfile::TempDir {
    folder(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"])
}

fn open(path: &Path, go_to_next: bool) -> Window {
    let folder = path.to_path_buf();
    let mut settings = Settings {
        go_to_next,
        ..Settings::default()
    };
    settings.targets[0].folder = "./picks".into();
    settings.targets[0].name = "Keepers".into();
    let mut h = one_device::builder()
        .with_size([1200.0, 700.0])
        .with_max_steps(45)
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |cc| {
            cerno_app::look::apply(&cc.egui_ctx);
            App::new(&cc.egui_ctx, Some(folder), None).with_settings(None, settings, None)
        });
    until(&mut h, "the first picture", |h| {
        !h.state().is_scanning() && shows(h, "Picture of a")
    });
    h
}

#[track_caller]
fn until(h: &mut Window, what: &str, there: impl Fn(&Window) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !there(h) {
        assert!(
            Instant::now() < deadline,
            "{what} never showed. Window: {:#?}",
            h.root()
        );
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn shows(h: &Window, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

#[track_caller]
fn wait_for(h: &mut Window, text: &str) {
    until(h, text, |h| shows(h, text));
}

fn press(h: &mut Window, key: Key) {
    h.key_press(key);
    h.run();
}

fn select(h: &mut Window, names: &[&str]) {
    for name in names {
        let label = format!("{name}  ·");
        wait_for(h, &label);
        h.get_by_label_contains(&label)
            .click_modifiers(Modifiers::COMMAND);
        h.run();
    }
}

/// Where the control or the photo with this label is.
#[track_caller]
fn at(h: &mut Window, label: &str) -> Pos2 {
    wait_for(h, label);
    let whole = h.query_by_label(label);
    let mut parts = h.query_all_by_label_contains(label);
    whole.or_else(|| parts.next()).unwrap().rect().center()
}

fn button(pos: Pos2, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers,
    }
}

fn key_event(key: Key, pressed: bool, modifiers: Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: Some(key),
        pressed,
        repeat: false,
        modifiers,
    }
}

/// Holds the button down on what's there.
fn hold(h: &mut Window, at: Pos2, modifiers: Modifiers) {
    h.event(egui::Event::PointerMoved(at));
    h.event(button(at, true, modifiers));
    h.step();
}

/// Sends `inputs` in one frame. The button went down in the frame before, as it does with a real mouse.
fn in_one_frame(h: &mut Window, at: Pos2, modifiers: Modifiers, inputs: &[Input]) {
    hold(h, at, modifiers);
    let events = inputs.iter().map(|input| match *input {
        Click => button(at, false, modifiers),
        Press(key) => key_event(key, true, Modifiers::NONE),
    });
    h.input_mut().events.extend(events);
    h.step();
    for input in inputs {
        if let Press(key) = input {
            h.key_up(*key);
        }
    }
    h.run();
}

/// The photos in the folder with a mark for delete, with one for a move target, and with a saved turn.
fn changed(folder: &Path) -> [String; 3] {
    let mut names = [const { String::new() }; 3];
    for name in ["a", "b", "c", "d"] {
        let photo = cerno_core::pair([folder.join(format!("{name}.jpg"))]).remove(0);
        match cerno_core::read_mark(&photo).unwrap() {
            Some(Mark::Delete) => names[0] += name,
            Some(Mark::Move(_)) => names[1] += name,
            _ => {}
        }
        if cerno_core::read_orientation(&photo).unwrap().is_some() {
            names[2] += name;
        }
    }
    names
}

#[track_caller]
fn wait_changed(h: &mut Window, folder: &Path, expected: [&str; 3], case: &str) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while changed(folder) != expected {
        let now = changed(folder);
        assert!(
            Instant::now() < deadline,
            "{case}: {now:?}, not {expected:?}"
        );
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    // Nothing else is still on its way to a sidecar.
    std::thread::sleep(Duration::from_millis(100));
    h.run();
    assert_eq!(changed(folder), expected, "{case}, a moment later");
}

fn both_orders(key: Key) -> [[Input; 2]; 2] {
    [[Press(key), Click], [Click, Press(key)]]
}

#[test]
fn a_key_with_a_click_on_a_filter_or_a_folder_changes_the_photo_that_was_on_screen() {
    let filter = "Show Delete, 1 photo";
    // With the photo that shows in the end. The filter shows a once it's marked.
    for (label, key, first, expected) in [
        (filter, Key::X, "a", ["ab", "", ""]),
        (filter, Key::CloseBracket, "b", ["b", "", "a"]),
        ("x", Key::X, "c", ["ab", "", ""]),
    ] {
        for inputs in both_orders(key) {
            let tmp = folder(&["a.jpg", "b.jpg", "x/c.jpg", "x/d.jpg"]);
            let b = cerno_core::pair([tmp.path().join("b.jpg")]).remove(0);
            cerno_core::write_mark(&b, Some(&Mark::Delete)).unwrap();
            let mut h = open(tmp.path(), false);
            let at = at(&mut h, label);
            in_one_frame(&mut h, at, Modifiers::NONE, &inputs);
            let case = format!("{inputs:?} on {label}");
            wait_for(&mut h, &format!("Picture of {first}"));
            wait_changed(&mut h, tmp.path(), expected, &case);
            assert_eq!(changed(&tmp.path().join("x")), ["", "", ""], "{case}");
        }
    }
}

#[test]
fn a_key_with_a_click_on_a_filter_changes_the_selected_photos_that_were_on_screen() {
    for inputs in both_orders(Key::X) {
        let tmp = four();
        let mut h = open(tmp.path(), false);
        select(&mut h, &["b", "c"]);
        let at = at(&mut h, "Show Unmarked, 4 photos");
        in_one_frame(&mut h, at, Modifiers::NONE, &inputs);
        wait_changed(&mut h, tmp.path(), ["bc", "", ""], &format!("{inputs:?}"));
    }
}

#[test]
fn a_key_with_a_click_on_the_other_side_changes_the_side_active_when_it_was_pressed() {
    for (first, key) in [
        (None, Key::X),
        (None, Key::CloseBracket),
        (Some(Key::G), Key::X),
        (Some(Key::Enter), Key::X),
    ] {
        for (inputs, name) in both_orders(key).into_iter().zip(["a", "b"]) {
            let tmp = four();
            let mut h = open(tmp.path(), false);
            press(&mut h, Key::S);
            if let Some(first) = first {
                press(&mut h, first);
            }
            let at = at(&mut h, "Picture of b");
            in_one_frame(&mut h, at, Modifiers::NONE, &inputs);
            let expected = match key {
                Key::X => [name, "", ""],
                _ => ["", "", name],
            };
            let case = format!("{inputs:?} after {first:?}");
            wait_changed(&mut h, tmp.path(), expected, &case);
            wait_for(&mut h, "Right side, active: b");
        }
    }
}

#[test]
fn a_mark_key_with_a_click_on_a_photo_acts_on_the_selection_when_it_was_pressed() {
    for (grid, modifiers, after) in [
        (false, Modifiers::COMMAND, "bcd"),
        (false, Modifiers::NONE, "d"),
        (true, Modifiers::COMMAND, "bcd"),
    ] {
        for (inputs, marked) in both_orders(Key::X).into_iter().zip(["bc", after]) {
            let tmp = four();
            let mut h = open(tmp.path(), false);
            if grid {
                press(&mut h, Key::G);
            }
            select(&mut h, &["b", "c"]);
            let at = at(&mut h, "d  ·");
            in_one_frame(&mut h, at, modifiers, &inputs);
            let case = format!("{inputs:?} with {modifiers:?}, grid {grid}");
            wait_changed(&mut h, tmp.path(), [marked, "", ""], &case);
        }
    }
}

#[test]
fn a_mark_key_and_a_click_on_another_ones_button_mark_in_their_order() {
    for (inputs, expected) in both_orders(Key::X)
        .into_iter()
        .zip([["a", "b", ""], ["b", "a", ""]])
    {
        let tmp = four();
        let mut h = open(tmp.path(), true);
        let at = at(&mut h, "1 Keepers");
        in_one_frame(&mut h, at, Modifiers::NONE, &inputs);
        wait_changed(&mut h, tmp.path(), expected, &format!("{inputs:?}"));
    }
}

#[test]
fn enter_after_a_click_on_cancel_saves_no_crop() {
    for (inputs, is_saved) in both_orders(Key::Enter).into_iter().zip([true, false]) {
        let tmp = four();
        let mut h = open(tmp.path(), false);
        press(&mut h, Key::C);
        let square = at(&mut h, "1:1");
        in_one_frame(&mut h, square, Modifiers::NONE, &[Click]);
        let cancel = at(&mut h, "Cancel");
        in_one_frame(&mut h, cancel, Modifiers::NONE, &inputs);
        until(&mut h, "crop mode's end", |h| !shows(h, "1:1"));
        let sidecar = tmp.path().join("a.xmp");
        if is_saved {
            until(&mut h, "the crop", |_| sidecar.exists());
        } else {
            wait_for(&mut h, "Exit full view");
            std::thread::sleep(Duration::from_millis(100));
            h.run();
            assert!(!sidecar.exists());
        }
    }
}

#[test]
fn a_click_on_a_filter_isnt_lost_when_enter_opens_full_view_before_it() {
    let tmp = four();
    let b = cerno_core::pair([tmp.path().join("b.jpg")]).remove(0);
    cerno_core::write_mark(&b, Some(&Mark::Delete)).unwrap();
    let mut h = open(tmp.path(), false);
    let at = at(&mut h, "Show Delete, 1 photo");
    in_one_frame(&mut h, at, Modifiers::NONE, &[Press(Key::Enter), Click]);
    wait_for(&mut h, "Exit full view");
    wait_for(&mut h, "Picture of b");
}

#[test]
fn a_key_held_down_since_a_frame_with_a_click_acts_once() {
    let tmp = four();
    let mut h = open(tmp.path(), true);
    let on_b = at(&mut h, "b  ·");
    let press = |pressed| key_event(Key::Num1, pressed, Modifiers::NONE);
    h.input_mut().events.push(press(true));
    h.step();
    wait_changed(&mut h, tmp.path(), ["", "a", ""], "the first press");
    hold(&mut h, on_b, Modifiers::NONE);
    let click = button(on_b, false, Modifiers::NONE);
    h.input_mut()
        .events
        .extend([press(false), press(true), click]);
    h.step();
    h.run();
    // The system repeats the key while it's down.
    for _ in 0..3 {
        h.input_mut().events.push(press(true));
        h.step();
    }
    h.run();
    wait_changed(&mut h, tmp.path(), ["", "ab", ""], "the second press");
}

#[test]
fn a_mark_key_between_two_clicks_in_one_frame_marks_nothing() {
    let tmp = four();
    let mut h = open(tmp.path(), false);
    let [on_b, on_c] = ["b  ·", "c  ·"].map(|label| at(&mut h, label));
    hold(&mut h, on_b, Modifiers::NONE);
    h.input_mut().events.extend([
        button(on_b, false, Modifiers::NONE),
        key_event(Key::X, true, Modifiers::NONE),
        egui::Event::PointerMoved(on_c),
        button(on_c, true, Modifiers::NONE),
        button(on_c, false, Modifiers::NONE),
    ]);
    h.step();
    h.key_up(Key::X);
    h.run();
    wait_for(&mut h, "Picture of c");
    wait_changed(&mut h, tmp.path(), ["", "", ""], "X between two clicks");
}

#[test]
fn shift_tab_after_a_click_in_side_by_side_still_moves_the_keyboard() {
    let tmp = four();
    let mut h = open(tmp.path(), false);
    press(&mut h, Key::S);
    let at = at(&mut h, "Picture of a");
    hold(&mut h, at, Modifiers::NONE);
    h.get_by_label("Show Unmarked, 4 photos").focus();
    h.step();
    let before = h.ctx.memory(|memory| memory.focused());
    assert!(before.is_some());
    h.input_mut().events.extend([
        button(at, false, Modifiers::NONE),
        egui::Event::ModifiersChanged(Modifiers::SHIFT),
        key_event(Key::Tab, true, Modifiers::SHIFT),
    ]);
    h.step();
    h.event(egui::Event::ModifiersChanged(Modifiers::NONE));
    h.run();
    let now = h.ctx.memory(|memory| memory.focused());
    assert!(now.is_some() && now != before, "{before:?}, then {now:?}");
}

#[test]
fn a_mark_key_with_a_click_that_leaves_full_views_photo_marks_that_photo() {
    for exits in [false, true] {
        for inputs in both_orders(Key::X) {
            let tmp = four();
            let mut h = open(tmp.path(), false);
            select(&mut h, &["b", "c"]);
            press(&mut h, Key::Enter);
            let exit = at(&mut h, "Exit full view");
            let next = Pos2::new(1100.0, 350.0);
            let at = if exits { exit } else { next };
            in_one_frame(&mut h, at, Modifiers::NONE, &inputs);
            let shown = if exits { "2 selected" } else { "Picture of b" };
            wait_for(&mut h, shown);
            let case = format!("{inputs:?}, exits: {exits}");
            wait_changed(&mut h, tmp.path(), ["a", "", ""], &case);
        }
    }
}
