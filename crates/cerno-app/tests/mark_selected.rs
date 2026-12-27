//! Drives the mark keys with selected photos in the window (D-190, D-191).

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant, UNIX_EPOCH};

use cerno_app::app::App;
use cerno_core::{Mark, Photo, Settings};
use cerno_test_files::{png, solid_jpeg};
use eframe::egui::{self, Key};
use egui_kittest::{Harness, kittest::Queryable};

mod one_device;

type Window = Harness<'static, App>;

const COLOUR: [u8; 3] = [220, 30, 30];
const FOUR: &[&str] = &["a.jpg", "b.jpg", "c.jpg", "d.jpg"];
const DELETED: &str = "2 photos marked for delete.";
const CLEARED: &str = "Marks cleared from 2 photos.";
const NO_MARKS: &str = "None of the selected photos has a mark.";
const RATED: &str = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
  <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
    <rdf:Description xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="3"/>
  </rdf:RDF>
</x:xmpmeta>
"#;

/// Makes the photos in the order they should show.
fn folder(names: &[&str]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let jpeg = solid_jpeg(300, 200, COLOUR);
    for (minute, name) in (1..).zip(names) {
        let path = tmp.path().join(name);
        let bytes = if name.ends_with(".png") {
            png(300, 200, COLOUR)
        } else {
            jpeg.clone()
        };
        fs::write(&path, bytes).unwrap();
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(60 * minute))
            .unwrap();
    }
    tmp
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

fn click(h: &mut Window, label: &str) {
    until(h, label, |h| h.query_by_label(label).is_some());
    h.get_by_label(label).click();
    h.run();
}

fn select(h: &mut Window, labels: &[&str]) {
    for label in labels {
        wait_for(h, label);
        h.query_all_by_label_contains(label)
            .last()
            .expect("a thumbnail")
            .click_modifiers(egui::Modifiers::COMMAND);
        h.run();
    }
    wait_for(h, &format!("{} selected", labels.len()));
}

fn undo(h: &mut Window) {
    h.key_press_modifiers(egui::Modifiers::COMMAND, Key::Z);
    h.run();
}

#[track_caller]
fn current_and_selected(h: &mut Window, name: &str, selected: usize) {
    wait_for(h, &format!("Picture of {name}"));
    if selected == 0 {
        until(h, "no selection", |h| !shows(h, " selected"));
    } else {
        wait_for(h, &format!("{selected} selected"));
    }
}

fn photo(folder: &Path, name: &str) -> Photo {
    cerno_core::pair([folder.join(format!("{name}.jpg"))]).remove(0)
}

fn sidecars(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".xmp"))
        .collect();
    names.sort();
    names
}

#[track_caller]
fn marked(h: &mut Window, folder: &Path, names: &[&str], mark: &Mark) {
    let files: Vec<_> = names.iter().map(|name| format!("{name}.xmp")).collect();
    until(h, &format!("{mark:?} in {files:?}"), |_| {
        sidecars(folder) == files
            && names.iter().all(|name| {
                cerno_core::read_mark(&photo(folder, name)).is_ok_and(|m| m.as_ref() == Some(mark))
            })
    });
}

#[test]
fn the_mark_keys_act_on_the_selection_in_both_layouts() {
    for grid in [false, true] {
        for go_to_next in [false, true] {
            let tmp = folder(FOUR);
            let root = tmp.path();
            let mut h = open(root, go_to_next);
            if grid {
                press(&mut h, Key::G);
            }
            select(&mut h, &["b  ·", "c  ·"]);
            press(&mut h, Key::X);
            wait_for(&mut h, DELETED);
            marked(&mut h, root, &["b", "c"], &Mark::Delete);
            if go_to_next {
                current_and_selected(&mut h, "d", 0);
                press(&mut h, Key::Home);
                select(&mut h, &["b  ·", "c  ·"]);
            }
            current_and_selected(&mut h, "a", 2);
            press(&mut h, Key::Num0);
            wait_for(&mut h, CLEARED);
            until(&mut h, "no sidecars", |_| sidecars(root).is_empty());
            current_and_selected(&mut h, "a", 2);
            press(&mut h, Key::Num0);
            wait_for(&mut h, NO_MARKS);

            press(&mut h, Key::Escape);
            select(&mut h, &["b  ·", "d  ·"]);
            press(&mut h, Key::Num1);
            wait_for(&mut h, "2 photos marked for 1 Keepers.");
            marked(&mut h, root, &["b", "d"], &Mark::Move("./picks".into()));
            let (name, count) = if go_to_next { ("d", 0) } else { ("a", 2) };
            current_and_selected(&mut h, name, count);
        }
    }
}

#[test]
fn a_mark_key_gives_its_mark_to_the_whole_group_or_clears_it_from_all() {
    let tmp = folder(FOUR);
    let root = tmp.path();
    cerno_core::write_mark(&photo(root, "b"), Some(&Mark::Delete)).unwrap();
    cerno_core::write_mark(&photo(root, "c"), Some(&Mark::Move("./picks".into()))).unwrap();
    let mut h = open(root, true);
    select(&mut h, &["b  ·", "c  ·", "d  ·"]);
    press(&mut h, Key::X);
    marked(&mut h, root, &["b", "c", "d"], &Mark::Delete);
    current_and_selected(&mut h, "d", 0);
    press(&mut h, Key::Home);
    select(&mut h, &["b  ·", "c  ·", "d  ·"]);
    press(&mut h, Key::X);
    wait_for(&mut h, "Marks cleared from 3 photos.");
    until(&mut h, "no sidecars", |_| sidecars(root).is_empty());
    current_and_selected(&mut h, "a", 3);
}

#[test]
fn the_mark_message_counts_the_files_that_cant_be_marked() {
    let tmp = folder(&["a.jpeg", "a.jpg", "b.jpg", "c.jpg", "d.png", "e.png"]);
    let root = tmp.path();
    let mut h = open(root, false);
    let skipped = format!("{DELETED} 1 of the selected files can't be marked.");
    // The second a is the duplicate.
    for label in ["d  ·", "a  ·"] {
        select(&mut h, &["b  ·", "c  ·", label]);
        press(&mut h, Key::X);
        wait_for(&mut h, &skipped);
        marked(&mut h, root, &["b", "c"], &Mark::Delete);
        press(&mut h, Key::Num0);
        wait_for(&mut h, CLEARED);
        press(&mut h, Key::Escape);
    }
    select(&mut h, &["d  ·", "e  ·"]);
    press(&mut h, Key::X);
    wait_for(&mut h, "None of the selected files can be marked.");
    until(&mut h, "no sidecars", |_| sidecars(root).is_empty());
}

#[test]
fn the_status_bar_marks_the_selection_and_full_view_marks_the_picture() {
    let tmp = folder(FOUR);
    let root = tmp.path();
    let mut h = open(root, false);
    select(&mut h, &["b  ·", "c  ·"]);
    click(&mut h, "X Delete");
    wait_for(&mut h, DELETED);
    marked(&mut h, root, &["b", "c"], &Mark::Delete);
    press(&mut h, Key::Num0);
    wait_for(&mut h, CLEARED);
    press(&mut h, Key::Enter);
    wait_for(&mut h, "Exit full view");
    press(&mut h, Key::X);
    marked(&mut h, root, &["a"], &Mark::Delete);
    click(&mut h, "Exit full view");
    current_and_selected(&mut h, "a", 2);
}

#[test]
fn a_mark_reaches_the_other_photos_when_a_sidecar_is_read_only_or_a_photo_is_gone() {
    for gone in [false, true] {
        let tmp = folder(FOUR);
        let root = tmp.path();
        let sidecar = root.join("b.xmp");
        if !gone {
            fs::write(&sidecar, RATED).unwrap();
            let mut permissions = fs::metadata(&sidecar).unwrap().permissions();
            permissions.set_readonly(true);
            fs::set_permissions(&sidecar, permissions).unwrap();
        }
        let mut h = open(root, false);
        select(&mut h, &["b  ·", "c  ·", "d  ·"]);
        if gone {
            fs::remove_file(root.join("b.jpg")).unwrap();
        }
        press(&mut h, Key::X);
        if !gone {
            let warning = "Can't change the mark of b: the sidecar is read-only";
            wait_for(&mut h, warning);
        }
        let files: &[&str] = if gone {
            &["c.xmp", "d.xmp"]
        } else {
            &["b.xmp", "c.xmp", "d.xmp"]
        };
        wait_for(&mut h, DELETED);
        until(&mut h, "only c and d have delete marks", |_| {
            sidecars(root) == files
                && ["c", "d"].iter().all(|name| {
                    cerno_core::read_mark(&photo(root, name)).is_ok_and(|m| m == Some(Mark::Delete))
                })
                && (gone || fs::read(&sidecar).is_ok_and(|bytes| bytes == RATED.as_bytes()))
        });
    }
}

#[test]
fn one_undo_puts_back_the_groups_sidecars_byte_for_byte() {
    let tmp = folder(FOUR);
    let root = tmp.path();
    fs::write(root.join("c.xmp"), RATED).unwrap();
    cerno_core::write_mark(&photo(root, "d"), Some(&Mark::Move("./picks".into()))).unwrap();
    let bytes = || ["a", "b", "c", "d"].map(|name| fs::read(root.join(format!("{name}.xmp"))).ok());
    let before = bytes();
    let mut h = open(root, false);
    select(&mut h, &["b  ·", "c  ·", "d  ·"]);
    press(&mut h, Key::X);
    marked(&mut h, root, &["b", "c", "d"], &Mark::Delete);
    undo(&mut h);
    until(&mut h, "the original sidecars", |_| bytes() == before);
    current_and_selected(&mut h, "d", 3);
}

#[test]
fn marked_photos_stay_in_unmarked_and_undo_shows_them_after_a_filter_change() {
    let tmp = folder(FOUR);
    let mut h = open(tmp.path(), false);
    click(&mut h, "Show Unmarked, 4 photos");
    select(&mut h, &["b  ·", "c  ·"]);
    press(&mut h, Key::X);
    wait_for(&mut h, DELETED);
    until(&mut h, "all four photos still in view", |h| {
        h.state().rows().len() == 4
    });
    click(&mut h, "Show All, 4 photos");
    click(&mut h, "Show Unmarked, 2 photos");
    until(&mut h, "only the unmarked photos", |h| {
        h.state().rows().len() == 2
    });
    undo(&mut h);
    until(&mut h, "all four photos back in view", |h| {
        h.state().rows().len() == 4
    });
    current_and_selected(&mut h, "c", 0);
}

#[test]
fn two_presses_in_one_frame_use_the_selection_left_by_the_first_press() {
    for go_to_next in [false, true] {
        let tmp = folder(FOUR);
        let root = tmp.path();
        let mut h = open(root, go_to_next);
        select(&mut h, &["b  ·", "c  ·"]);
        let event = |pressed| egui::Event::Key {
            key: Key::X,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        h.input_mut()
            .events
            .extend([true, false, true, false].map(event));
        h.step();
        h.run();
        if go_to_next {
            marked(&mut h, root, &["b", "c", "d"], &Mark::Delete);
            current_and_selected(&mut h, "d", 0);
        } else {
            wait_for(&mut h, CLEARED);
            until(&mut h, "no sidecars", |_| sidecars(root).is_empty());
            current_and_selected(&mut h, "a", 2);
        }
    }
}
