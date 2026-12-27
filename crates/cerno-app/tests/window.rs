//! Drives the window with egui_kittest and checks its labels and rendered photos.
//! No real window or display is needed.

use std::fs::{self, File};
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use cerno_app::look;
use cerno_core::log_file::Homes;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use exif::experimental::Writer;
use exif::{Field, In, Rational, Tag, Value};
use shade::shade;

mod one_device;
mod shade;

/// How far a frame moves the window's clock, in seconds. With egui_kittest's own quarter of a second,
/// a few frames more change what the window does: a mouse button held down for four is no click any
/// more, and full view's button hides after eight. How many `Harness::run` draws depends on how fast
/// the photos load.
const FRAME: f32 = 1.0 / 60.0;

/// The most frames that `Harness::run` draws. That's enough for thumbnails coming in and a fade of 20
/// frames, and takes less than the 0.8 seconds that a click may last.
const MOST_FRAMES: u64 = 45;

/// Empty photo files under a temp folder. Each sorts by its modified time, given in minutes.
fn shoot(files: &[(&str, i64)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (rel, minute) in files {
        let path = tmp.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * *minute as u64);
        File::create(&path).unwrap().set_modified(when).unwrap();
    }
    tmp
}

/// Opens the window on `folder` and draws frames until the scan has ended.
fn open(folder: &Path) -> Harness<'static, App> {
    open_with(folder, |app| app)
}

/// The window on `folder`, once its scan has ended. `set_up` changes the app before it's drawn.
fn open_with(folder: &Path, set_up: impl FnOnce(App) -> App + 'static) -> Harness<'static, App> {
    start(folder, None, set_up)
}

/// The window on `folder` with its cache in `cache`, as when Cerno starts, once its scan has ended.
fn open_cached(folder: &Path, cache: &Path) -> Harness<'static, App> {
    let cache = cerno_core::Cache::new(cache, cerno_core::DEFAULT_LIMIT);
    start(folder, Some(Arc::new(cache)), |app| app)
}

fn start(
    folder: &Path,
    cache: Option<Arc<cerno_core::Cache>>,
    set_up: impl FnOnce(App) -> App + 'static,
) -> Harness<'static, App> {
    let folder = folder.to_path_buf();
    let mut harness = one_device::builder()
        .with_size([1000.0, 700.0])
        .with_max_steps(MOST_FRAMES)
        .with_step_dt(FRAME)
        .build_eframe(move |cc| set_up(App::new(&cc.egui_ctx, Some(folder), cache)));
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.state().is_scanning() {
        assert!(Instant::now() < deadline, "the scan never ended");
        harness.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    harness.run();
    harness
}

/// Draws frames until `seconds` have passed on the window's clock.
fn let_pass(harness: &mut Harness<'_, App>, seconds: f32) {
    harness.run_steps((seconds / FRAME).ceil() as usize);
}

#[test]
fn the_title_counts_every_photo_and_subfolder() {
    let tmp = shoot(&[("a.jpg", 3), ("x/b.jpg", 2), ("x/y/c.raf", 1)]);
    let harness = open(tmp.path());
    harness.get_by_label_contains("3 photos, including 2 subfolders");
    // The tree shows each folder's count, subfolders included.
    harness.get_by_label("x");
    harness.get_by_label("2");
}

#[test]
fn the_export_folder_shows_its_copies_and_the_folders_above_leave_them_out() {
    let tmp = shoot(&[
        ("a.jpg", 1),
        ("b.jpg", 2),
        ("export/a_share.jpg", 3),
        ("x/c.jpg", 4),
        ("x/export/c_share.jpg", 5),
    ]);
    let mut harness = open(tmp.path());
    harness.get_by_label_contains("3 photos, including 1 subfolder");
    assert!(harness.query_by_label_contains("a_share").is_none());
    // The tree counts the copies only in the export folders' own rows.
    harness.get_by_label("3");
    assert!(harness.query_by_label("5").is_none());
    harness.get_by_label("export").click();
    harness.run();
    harness.get_by_label("a_share  ·  JPG only");
    harness.get_by_label_contains(" · 1 photo");
    assert!(harness.query_by_label_contains("a  ·  JPG only").is_none());
}

#[test]
fn copies_exported_while_the_folder_is_open_leave_its_view_as_it_was() {
    let tmp = shoot(&[("a.jpg", 1), ("b.jpg", 2)]);
    let root = tmp.path();
    let mut harness = open(root);
    harness.get_by_label_contains(" · 2 photos");
    fs::create_dir(root.join("export")).unwrap();
    put(&root.join("export"), "a_share.jpg", b"");
    put(&root.join("export"), "b_share.jpg", b"");
    until(&mut harness, "the export folder", |h| {
        h.query_by_label("export").is_some()
    });
    harness.run();
    harness.get_by_label_contains(" · 2 photos");
    assert!(harness.query_by_label_contains("a_share").is_none());
    harness.get_by_label("export").click();
    harness.run();
    // Each copy shows once its file has settled, so either may come first.
    wait_for_label(&mut harness, "a_share  ·  JPG only");
    wait_for_label(&mut harness, "b_share  ·  JPG only");
    // The folder above leaves them out now that they're in.
    let top = root.file_name().unwrap().to_str().unwrap();
    harness.get_by_label(top).click();
    harness.run();
    harness.get_by_label_contains(" · 2 photos");
    harness.get_by_label("a  ·  JPG only");
    assert!(harness.query_by_label_contains("_share").is_none());
}

/// The buttons at the right end of the top bar, from left to right, each with the key it shows.
const TOOLS: [(&str, &str); 9] = [
    ("Strip", "G"),
    ("Grid", "G"),
    ("Side by side", "S"),
    ("Full view", "Enter"),
    ("Crop", "C"),
    ("Border", "B"),
    ("Export", "E"),
    ("Settings", ","),
    ("Keys", "?"),
];

/// Where the top bar ends, with a little to spare.
const TOP_BAR_BOTTOM: f32 = 44.0;

/// The button called `name` in the top bar. A dialog can have the same word lower down.
fn tool<'a>(harness: &'a Harness<'_, App>, name: &'a str) -> egui_kittest::Node<'a> {
    let mut nodes = harness.get_all_by_role_and_label(egui::accesskit::Role::Button, name);
    nodes
        .find(|node| node.rect().bottom() < TOP_BAR_BOTTOM)
        .unwrap()
}

/// Whether Strip and Grid are lit in the top bar.
fn lit_layouts(harness: &Harness<'_, App>) -> [bool; 2] {
    use egui::accesskit::Toggled;
    ["Strip", "Grid"].map(|name| {
        let toggled = tool(harness, name).accesskit_node().toggled();
        toggled == Some(Toggled::True)
    })
}

#[test]
fn the_top_bars_buttons_do_what_their_keys_do() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    assert_eq!(lit_layouts(&harness), [true, false]);
    // A click on the layout in use leaves it.
    for (name, lit) in [
        ("Strip", [true, false]),
        ("Grid", [false, true]),
        ("Grid", [false, true]),
        ("Strip", [true, false]),
    ] {
        tool(&harness, name).click();
        harness.run();
        assert_eq!(lit_layouts(&harness), lit, "after a click on {name}");
    }
    press(&mut harness, egui::Key::G);
    assert_eq!(lit_layouts(&harness), [false, true]);

    for (name, shows) in [
        ("Export", "Output folder"),
        ("Settings", "Move targets"),
        ("Keys", "Moving around"),
    ] {
        assert!(harness.query_by_label(shows).is_none());
        tool(&harness, name).click();
        harness.run();
        assert!(harness.query_all_by_label(shows).next().is_some(), "{name}");
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label(shows).is_none());
    }

    tool(&harness, "Full view").click();
    harness.run();
    assert!(harness.query_by_label("Open folder").is_none());
    harness.get_by_label("Exit full view").click();
    harness.run();
    harness.get_by_label("Open folder");
}

#[test]
fn a_button_in_the_top_bar_shows_its_key_under_the_mouse() {
    let tmp = numbered(1);
    let mut harness = open(tmp.path());
    for (name, key) in TOOLS {
        assert!(harness.query_by_label(key).is_none(), "{name}");
        tool(&harness, name).hover();
        let_pass(&mut harness, 1.0);
        harness.get_by_label(key);
        harness.hover_at(egui::pos2(500.0, 300.0));
        harness.run();
    }
}

#[test]
fn the_top_bars_buttons_fit_beside_a_long_path_and_a_long_filter() {
    let folder = "a folder with a name that goes on and on ".repeat(5);
    let names: Vec<_> = (0..1000).map(|i| format!("{folder}/{i}.jpg")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), 0)).collect();
    let tmp = shoot(&files);
    let mut settings = with_targets(&["./picks"]);
    settings.targets[0].name = "The best ones of the whole trip, to print for the family".into();
    let shoot = tmp.path().join(folder);
    for path in ["0.jpg", "1.jpg"] {
        mark(&shoot.join(path), cerno_core::Mark::Move("./picks".into()));
    }
    let mut harness = open_with(&shoot, |app| app.with_settings(None, settings, None));
    let picks = "Show 1 The best ones of the whole trip, to print for the family, 2 photos";
    for filter in ["Show All, 1000 photos", "Show Unmarked, 998 photos", picks] {
        pick_filter(&mut harness, filter);
        for size in [[1200.0, 800.0], cerno_app::app::MIN_SIZE] {
            harness.set_size(size.into());
            harness.run();
            let mut parts = vec![harness.get_by_label("Cerno").rect()];
            parts.push(harness.get_by_label("Open folder").rect());
            let in_the_bar = |label| {
                let nodes = harness.query_all_by_label_contains(label);
                let mut rects = nodes.map(|node| node.rect());
                rects.find(|rect| rect.bottom() < TOP_BAR_BOTTOM)
            };
            // The path starts with the temp folder. The filter and its count follow it.
            parts.push(in_the_bar(tmp.path().to_str().unwrap()).unwrap());
            if !filter.contains("All") {
                parts.push(in_the_bar("Show: ").unwrap());
                // Its word gives way in the smallest window.
                let count = filter.split(", ").last().unwrap();
                let number = count.split(' ').next().unwrap();
                parts.push(in_the_bar(&format!("({number}")).unwrap());
            }
            parts.extend(TOOLS.map(|(name, _)| tool(&harness, name).rect()));
            let at = format!("at {size:?} with {filter}: {parts:?}");
            for pair in parts.windows(2) {
                assert!(pair[0].right() <= pair[1].left(), "{at}");
            }
            assert!(parts.iter().all(|part| part.width() > 5.0), "{at}");
            assert!(parts[parts.len() - 1].right() <= size[0], "{at}");
        }
    }
}

#[test]
fn the_top_bar_shows_the_home_folder_as_a_tilde_and_the_whole_path_under_the_mouse() {
    let tmp = shoot(&[("anna/Pictures/Iceland/a.jpg", 1), ("annabel/a.jpg", 1)]);
    // How many tooltips say `text`: the labels under the top bar.
    let tips = |harness: &Harness<'_, App>, text: &str| {
        let nodes = harness.query_all_by_label(text);
        nodes.filter(|node| node.rect().top() > 30.0).count()
    };
    let iceland = "anna/Pictures/Iceland";
    for (folder, short, counts) in [
        (iceland, Some("~/Pictures/Iceland"), "1 photo"),
        ("anna", Some("~"), "1 photo, including 2 subfolders"),
        ("annabel", None, "1 photo"),
    ] {
        let path = tmp.path().join(folder);
        let whole = format!("{} · {counts}", path.display());
        let in_bar = short.map_or(whole.clone(), |short| format!("{short} · {counts}"));
        let homes = Homes::new(&[tmp.path().join("anna")]);
        let mut harness = open_with(&path, |app| app.with_homes(homes));
        // The path has room in the first window, and is cut short in the second.
        for width in [1600.0, 720.0] {
            harness.set_size(egui::vec2(width, 480.0));
            harness.run();
            assert_eq!(tips(&harness, &whole), 0, "{folder} at {width}");
            if short.is_some() {
                // A screen reader gets the whole path without the mouse.
                let node = harness.get_by_label(&in_bar).accesskit_node();
                assert_eq!(
                    node.description().as_ref(),
                    Some(&whole),
                    "{folder} at {width}"
                );
            }
            harness.get_by_label(&in_bar).hover();
            let_pass(&mut harness, 1.0);
            let has_tip = short.is_some() || width == 720.0;
            let at = format!("{folder} at {width}");
            assert_eq!(tips(&harness, &whole), usize::from(has_tip), "{at}");
            if short.is_some() {
                assert_eq!(tips(&harness, &in_bar), 0, "{at}");
            }
            harness.hover_at(egui::pos2(width / 2.0, 300.0));
            let_pass(&mut harness, 1.0);
        }
    }
}

#[test]
fn with_no_folder_the_buttons_that_need_one_are_off_in_the_top_bar() {
    let mut harness = one_device::builder()
        .with_max_steps(MOST_FRAMES)
        .with_step_dt(FRAME)
        .build_eframe(|cc| App::new(&cc.egui_ctx, None, None));
    for (name, _) in TOOLS {
        let is_off = tool(&harness, name).accesskit_node().is_disabled();
        assert_eq!(
            is_off,
            ["Side by side", "Full view", "Crop", "Border", "Export"].contains(&name),
            "{name}"
        );
    }
    // It still shows its key.
    tool(&harness, "Export").hover();
    let_pass(&mut harness, 1.0);
    harness.get_by_label("E");
    tool(&harness, "Keys").click();
    harness.run();
    harness.get_by_label("Moving around");
}

#[test]
fn a_double_click_on_the_full_view_button_only_opens_full_view() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    let first = pictured(&harness);
    // The button is over full view's right quarter in the wide window, and over its middle in the
    // narrow one.
    for width in [1600.0, 800.0] {
        harness.set_size(egui::vec2(width, 700.0));
        harness.run();
        let at = tool(&harness, "Full view").rect().center();
        assert_eq!(at.x > 0.75 * width, width == 1600.0);
        harness.event(egui::Event::PointerMoved(at));
        harness.step();
        for _ in 0..2 {
            let click = [true, false];
            let click = click.map(|down| pointer_button(at, egui::PointerButton::Primary, down));
            harness.input_mut().events.extend(click);
            harness.step();
        }
        harness.run();
        assert!(harness.query_by_label("Open folder").is_none(), "{width}");
        assert_eq!(pictured(&harness), first, "{width}");
        press(&mut harness, egui::Key::Escape);
    }
}

#[test]
fn buttons_that_dont_fit_in_the_top_bar_scroll_into_view() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    // Narrower than the window gets by itself, as with egui's zoom or a tiling window manager.
    let width = 400.0;
    harness.set_size(egui::vec2(width, 480.0));
    harness.run();
    assert!(tool(&harness, "Keys").rect().right() > width);
    let over = tool(&harness, "Strip").rect().center();
    harness.hover_at(over);
    for _ in 0..5 {
        let down = egui::vec2(0.0, -100.0);
        harness.event(scroll(egui::MouseWheelSource::Wheel, down));
        harness.run();
    }
    assert!(tool(&harness, "Keys").rect().right() <= width);
    tool(&harness, "Keys").click();
    harness.run();
    harness.get_by_label("Moving around");
    press(&mut harness, egui::Key::Escape);
    // The keyboard brings a button into view too.
    tool(&harness, "Strip").focus();
    harness.run();
    assert!(tool(&harness, "Strip").rect().left() >= 0.0);
    let strip = tool(&harness, "Strip").rect();
    assert!(strip.left() >= harness.get_by_label("Open folder").rect().right());
}

#[test]
fn the_list_sorts_across_folders_by_time() {
    let tmp = shoot(&[("a.jpg", 3), ("x/b.jpg", 2), ("x/y/c.raf", 1)]);
    let harness = open(tmp.path());
    let rows: Vec<String> = harness
        .get_all_by_label_contains("  ·  ")
        .map(|n| n.accesskit_node().label().unwrap_or_default())
        .collect();
    assert_eq!(
        rows,
        [
            "c  ·  RAF only  ·  x/y",
            "b  ·  JPG only  ·  x",
            "a  ·  JPG only"
        ]
    );
}

#[test]
fn clicking_a_subfolder_narrows_the_list() {
    let tmp = shoot(&[("a.jpg", 3), ("x/b.jpg", 2), ("x/y/c.raf", 1)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("x").click();
    harness.run();
    assert!(harness.query_by_label_contains("a  ·  JPG only").is_none());
    harness.get_by_label("b  ·  JPG only");
    harness.get_by_label("c  ·  RAF only  ·  y");
    harness.get_by_label_contains("2 photos, including 1 subfolder");
}

#[test]
fn the_first_photo_shows_with_its_subfolder_then_the_one_clicked() {
    let tmp = shoot(&[("a.jpg", 3), ("x/y/c.raf", 1)]);
    let mut harness = open(tmp.path());
    assert_eq!(pictured(&harness), "c");
    harness.get_by_label("in x/y");
    harness.get_by_label("a  ·  JPG only").click();
    harness.run();
    assert_eq!(pictured(&harness), "a");
    assert!(harness.query_by_label("in x/y").is_none());
}

/// Moves a file into place whole, as a file manager does.
fn put(root: &Path, name: &str, bytes: &[u8]) {
    let hidden = root.join(".moving");
    fs::write(&hidden, bytes).unwrap();
    fs::rename(hidden, root.join(name)).unwrap();
}

#[test]
fn photos_that_come_and_go_while_the_folder_is_open_show() {
    let tmp = shoot(&[("b.jpg", 1), ("d.jpg", 2), ("e.jpg", 3)]);
    let root = tmp.path();
    let mut harness = open(root);
    harness.get_by_label("d  ·  JPG only").click();
    harness.run();
    // The view stays with its photo as others come before it, and as it gets a RAF.
    put(root, "a.jpg", b"");
    put(root, "c.jpg", b"");
    put(root, "d.raf", b"");
    wait_for_text(&mut harness, " · 5 photos");
    wait_for_label(&mut harness, "d  ·  RAF+JPG");
    assert_eq!(pictured(&harness), "d");
    let rows: Vec<String> = harness
        .get_all_by_label_contains("  ·  ")
        .map(|n| n.accesskit_node().label().unwrap_or_default()[..1].to_owned())
        .collect();
    assert_eq!(rows, ["a", "b", "c", "d", "e"]);
    // It gives way to the next one when it goes.
    fs::remove_file(root.join("d.jpg")).unwrap();
    fs::remove_file(root.join("d.raf")).unwrap();
    wait_for_text(&mut harness, " · 4 photos");
    harness.run();
    assert_eq!(pictured(&harness), "e");
}

#[test]
fn a_photo_that_changes_shows_as_it_is_now() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    put(root, "a.jpg", b"broken");
    let mut harness = open(root);
    wait_for_text(&mut harness, "Can't show a");
    put(root, "a.jpg", &jpeg(30, 20, [200, 0, 0]));
    wait_for_text(&mut harness, "Picture of a");
}

#[test]
fn a_photo_that_changes_gets_a_new_thumbnail_and_new_details() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "a.jpg", &exposed_jpeg((1, 11), 20, 100));
    let mut harness = open(tmp.path());
    let details = |iso| format!("Shot details: a, 1/11 s, f/2, ISO {iso}");
    wait_for_label(&mut harness, &details(100));
    let grey = thumbnail(&harness, "a  ·").center();
    wait_for_pixels(&mut harness, &[((grey.x, grey.y), [90; 3])], |_| true);
    put(tmp.path(), "a.jpg", &jpeg(60, 40, RED));
    wait_for_pixels(&mut harness, &[((grey.x, grey.y), RED)], |_| true);
    until(&mut harness, "a photo with no ISO", |harness| {
        harness.query_by_label(&details(100)).is_none()
    });
    put(tmp.path(), "a.jpg", &exposed_jpeg((1, 11), 20, 800));
    wait_for_label(&mut harness, &details(800));
}

#[test]
fn a_photo_isnt_said_to_have_failed_while_it_may_still_be_written() {
    let tmp = tempfile::tempdir().unwrap();
    let written = Instant::now();
    fs::write(tmp.path().join("a.jpg"), b"half of it").unwrap();
    let mut harness = open(tmp.path());
    // It counts as whole a second after it was written.
    while written.elapsed() < Duration::from_millis(900) {
        harness.step();
        let failed = harness.query_by_label_contains("Can't show a").is_some();
        assert!(!failed || written.elapsed() >= Duration::from_secs(1));
        std::thread::sleep(Duration::from_millis(5));
    }
    wait_for_text(&mut harness, "Can't show a");
}

#[test]
fn a_zoomed_photo_saved_in_another_shape_goes_back_to_fit() {
    let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(900.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    wait_for_pixels(&mut harness, &[((100.0, 350.0), BLUE)], |_| true);
    // One of the same shape stays zoomed on the same part.
    put(tmp.path(), "photo.jpg", &split_jpeg(BLUE, RED));
    wait_for_pixels(&mut harness, &[((100.0, 350.0), RED)], |_| true);
    let tall = [RED.repeat(1000 * 2000), BLUE.repeat(1000 * 2000)].concat();
    put(tmp.path(), "photo.jpg", &encode_jpeg(1000, 4000, &tall));
    let whole = [((500.0, 10.0), RED), ((500.0, 690.0), BLUE)];
    wait_for_pixels(&mut harness, &whole, |near| {
        near((100.0, 350.0), rgb(look::VIEW))
    });
}

#[test]
fn a_photo_changed_without_a_trace_shows_as_it_is_now_with_a_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let (root, cache) = (tmp.path().join("open"), tmp.path().join("cache"));
    fs::create_dir(&root).unwrap();
    // Both have the same size and time.
    let hidden = root.join(".moving");
    let put = |iso| {
        fs::write(&hidden, exposed_jpeg((1, 11), 20, iso)).unwrap();
        let file = File::options().write(true).open(&hidden).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
        fs::rename(&hidden, root.join("a.jpg")).unwrap();
    };
    put(100);
    let mut harness = open_cached(&root, &cache);
    wait_for_label(&mut harness, "Shot details: a, 1/11 s, f/2, ISO 100");
    put(800);
    wait_for_label(&mut harness, "Shot details: a, 1/11 s, f/2, ISO 800");
}

/// A RAF with this JPEG as its preview, and no raw data.
fn raf(preview: &[u8]) -> Vec<u8> {
    let mut raf = b"FUJIFILMCCD-RAW ".to_vec();
    raf.resize(84, 0);
    raf.extend(100u32.to_be_bytes());
    raf.extend((preview.len() as u32).to_be_bytes());
    raf.resize(100, 0);
    raf.extend(preview);
    raf
}

#[test]
fn a_zoomed_raf_that_gets_a_bigger_jpeg_goes_back_to_fit() {
    let tmp = tempfile::tempdir().unwrap();
    put(tmp.path(), "photo.raf", &raf(&split_jpeg(RED, BLUE)));
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    press(&mut harness, egui::Key::I);
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(900.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    wait_for_pixels(&mut harness, &[((100.0, 350.0), BLUE)], |_| true);
    // Its size at 100% is the JPEG's now.
    let row = [RED.repeat(4000), BLUE.repeat(4000)].concat();
    let bigger = encode_jpeg(8000, 2000, &row.repeat(2000));
    put(tmp.path(), "photo.jpg", &bigger);
    wait_for_split_photo_at_fit(&mut harness);
}

#[test]
fn a_folder_that_goes_while_it_shows_says_so() {
    let tmp = shoot(&[("a.jpg", 1), ("x/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("x").click();
    harness.run();
    fs::remove_dir_all(tmp.path().join("x")).unwrap();
    wait_for_text(&mut harness, "This folder isn't there any more.");
    assert!(harness.query_by_label_contains("No photos").is_none());
}

#[test]
fn a_folder_that_goes_says_so_in_full_view_too_until_its_back_and_when_its_the_one_opened() {
    for gone in ["", "x"] {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("open");
        fs::create_dir_all(root.join("x")).unwrap();
        put(&root, "x/b.jpg", &jpeg(30, 20, RED));
        let mut harness = open(&root);
        if !gone.is_empty() {
            harness.get_by_label(gone).click();
            harness.run();
        }
        enter_full_view(&mut harness);
        fs::remove_dir_all(root.join(gone)).unwrap();
        wait_for_text(&mut harness, "This folder isn't there any more.");
        press(&mut harness, egui::Key::Enter);
        wait_for_text(&mut harness, "This folder isn't there any more.");
        assert!(harness.query_by_label_contains("Can't read").is_none());
        // Its photos show by themselves once it's back.
        fs::create_dir_all(root.join("x")).unwrap();
        put(&root, "x/b.jpg", &jpeg(30, 20, RED));
        wait_for_text(&mut harness, "b  ·");
        assert!(harness.query_by_label_contains("isn't there").is_none());
    }
}

#[test]
fn the_open_folder_counts_as_gone_once_one_above_it_is_renamed() {
    let tmp = shoot(&[("above/open/a.jpg", 1)]);
    let above = tmp.path().join("above");
    let mut harness = open(&above.join("open"));
    fs::rename(&above, tmp.path().join("other")).unwrap();
    // The system gives another error with a file there.
    fs::write(&above, "").unwrap();
    wait_for_text(&mut harness, "This folder isn't there any more.");
    fs::remove_file(&above).unwrap();
    fs::rename(tmp.path().join("other"), &above).unwrap();
    wait_for_text(&mut harness, "a  ·");
}

#[test]
fn a_missing_folder_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let harness = open(&tmp.path().join("gone"));
    harness.get_by_label_contains("Can't open");
}

/// Scrolls the browser under its first thumbnail as far as it goes.
fn scroll_to_the_end(harness: &mut Harness<'static, App>, first_row: &str) {
    harness.get_by_label_contains(first_row).hover();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -1.0e7),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    // The scroll eases into place.
    let_pass(harness, 1.0);
}

/// A folder of `count` empty photos, p0000 and on, in that order.
fn numbered(count: usize) -> tempfile::TempDir {
    let files: Vec<String> = (0..count).map(|i| format!("p{i:04}.jpg")).collect();
    shoot(&files.iter().map(|f| (f.as_str(), 0)).collect::<Vec<_>>())
}

#[test]
fn the_last_of_3000_photos_scrolls_to_the_end_of_the_strip() {
    let tmp = numbered(3000);
    let mut harness = open(tmp.path());
    harness.set_size(egui::vec2(600.0, 400.0));
    harness.run();
    scroll_to_the_end(&mut harness, "p0000  ·");
    let last = harness.get_by_label_contains("p2999  ·").rect();
    let picture = the_picture(&harness).rect();
    // The last thumbnail ends at the right of the strip, under the picture's right edge: not
    // past it, nor before a gap, which would mean the cells aren't where the scroll area
    // expects them.
    let gap = picture.right() - last.right();
    assert!(
        (0.0..last.width()).contains(&gap),
        "the last thumbnail ends {gap} px left of the picture's edge"
    );
}

#[test]
fn keys_step_through_the_photos() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    assert_eq!(pictured(&harness), "p0000");
    for (key, name) in [
        (egui::Key::ArrowRight, "p0001"),
        (egui::Key::D, "p0002"),
        (egui::Key::ArrowLeft, "p0001"),
        (egui::Key::A, "p0000"),
        (egui::Key::A, "p0000"),
        (egui::Key::End, "p0003"),
        (egui::Key::D, "p0003"),
        (egui::Key::Home, "p0000"),
        // ↓ moves only in the grid.
        (egui::Key::ArrowDown, "p0000"),
    ] {
        harness.key_press(key);
        harness.run();
        assert_eq!(pictured(&harness), name);
    }
}

#[test]
fn keys_count_in_the_order_pressed_and_only_without_modifiers() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    // Two presses in one frame, in order: End, then back one.
    harness.key_press(egui::Key::End);
    harness.key_press(egui::Key::ArrowLeft);
    harness.run();
    assert_eq!(pictured(&harness), "p0002");
    // A held key's repeats in one frame each count.
    harness.key_press(egui::Key::Home);
    harness.key_press(egui::Key::D);
    harness.key_press(egui::Key::D);
    harness.run();
    assert_eq!(pictured(&harness), "p0002");
    // Shift, Alt and Ctrl stay free for other commands.
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::ALT,
        egui::Modifiers::COMMAND,
    ] {
        harness.key_press_modifiers(modifiers, egui::Key::D);
        harness.key_press_modifiers(modifiers, egui::Key::ArrowRight);
        harness.run();
        assert_eq!(pictured(&harness), "p0002");
    }
}

#[test]
fn an_arrow_key_moves_the_photo_not_the_keyboard_focus() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::Tab);
    harness.run();
    let focused = harness.ctx.memory(|m| m.focused());
    assert!(focused.is_some(), "Tab focuses a widget");
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(pictured(&harness), "p0001");
    assert_eq!(harness.ctx.memory(|m| m.focused()), focused);
}

#[test]
fn a_tiny_window_squeezes_the_picture_out() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    for size in [egui::vec2(1000.0, 150.0), egui::vec2(230.0, 700.0)] {
        harness.set_size(size);
        harness.run();
        // The strip stays under the top bar, and the picture shows only when it has room,
        // above the strip.
        let cell = harness.get_by_label_contains("p0000  ·").rect();
        let title = harness.get_by_label("Open folder").rect();
        assert!(
            cell.top() >= title.bottom(),
            "the strip is over the top bar"
        );
        if let Some(picture) = query_picture(&harness) {
            let picture = picture.rect();
            assert!(
                picture.top() >= title.bottom(),
                "the picture is over the top bar"
            );
            assert!(
                picture.bottom() <= cell.top(),
                "the picture is over the strip"
            );
            assert!(picture.width() >= 1.0 && picture.height() >= 1.0);
        }
    }
}

#[test]
fn a_key_scrolls_the_strip_to_the_current_photo() {
    let tmp = numbered(3000);
    let mut harness = open(tmp.path());
    assert!(harness.query_by_label_contains("p2999  ·").is_none());
    harness.key_press(egui::Key::End);
    // The scroll eases into place.
    let_pass(&mut harness, 1.0);
    harness.get_by_label_contains("p2999  ·");
    assert!(harness.query_by_label_contains("p0000  ·").is_none());
    harness.key_press(egui::Key::Home);
    let_pass(&mut harness, 1.0);
    harness.get_by_label_contains("p0000  ·");
}

#[test]
fn a_key_that_stays_put_scrolls_back_to_the_current_photo() {
    let tmp = numbered(3000);
    let mut harness = open(tmp.path());
    scroll_to_the_end(&mut harness, "p0000  ·");
    assert!(harness.query_by_label_contains("p0000  ·").is_none());
    // p0000 is current already, so Home doesn't move it.
    harness.key_press(egui::Key::Home);
    let_pass(&mut harness, 1.0);
    harness.get_by_label_contains("p0000  ·");
}

#[test]
fn a_picked_folder_opens_at_the_start_of_its_strip() {
    let tmp = shoot(
        &(0..200)
            .map(|i| (if i < 100 { "x" } else { "z" }, i))
            .collect::<Vec<_>>()
            .iter()
            .enumerate()
            .map(|(i, (d, m))| (format!("{d}/p{i:03}.jpg"), *m))
            .collect::<Vec<_>>()
            .iter()
            .map(|(f, m)| (f.as_str(), *m))
            .collect::<Vec<_>>(),
    );
    let mut harness = open(tmp.path());
    scroll_to_the_end(&mut harness, "p000  ·");
    assert!(harness.query_by_label_contains("p000  ·").is_none());
    harness.get_by_label("z").click();
    harness.run();
    harness.get_by_label_contains("p100  ·");
}

#[test]
fn a_folder_picked_again_opens_at_the_start() {
    let tmp = shoot(
        &(0..200)
            .map(|i| {
                (
                    format!("{}/p{i:03}.jpg", if i < 100 { "x" } else { "z" }),
                    i,
                )
            })
            .collect::<Vec<_>>()
            .iter()
            .map(|(f, m)| (f.as_str(), *m))
            .collect::<Vec<_>>(),
    );
    let mut harness = open(tmp.path());
    harness.get_by_label("x").click();
    harness.run();
    scroll_to_the_end(&mut harness, "p000  ·");
    assert!(harness.query_by_label_contains("p000  ·").is_none());
    harness.get_by_label("z").click();
    harness.run();
    harness.get_by_label("x").click();
    harness.run();
    harness.get_by_label_contains("p000  ·");
}

#[cfg(unix)]
#[test]
fn an_unreadable_subfolder_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = shoot(&[("a.jpg", 1), ("locked/b.jpg", 2)]);
    let folder = tmp.path().join("locked");
    // Unlocks the folder also when the test fails, so it can be deleted.
    struct Locked<'a>(&'a Path);
    impl Drop for Locked<'_> {
        fn drop(&mut self) {
            let _ = fs::set_permissions(self.0, fs::Permissions::from_mode(0o700));
        }
    }
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
    let locked = Locked(&folder);
    // Root reads anything, so the folder isn't unreadable there.
    if fs::read_dir(&folder).is_ok() {
        return;
    }
    let mut harness = open(tmp.path());
    harness.get_by_label("can't read");
    harness.get_by_label("locked").click();
    harness.run();
    harness.get_by_label_contains("Can't read");
    // It's read again by itself.
    drop(locked);
    wait_for_text(&mut harness, "b  ·");
}

/// Renders the window to `target/ui-shots/window.png`, to look at by eye. Run with
/// `cargo test -p cerno-app --test window -- --ignored`.
#[test]
#[ignore]
fn renders_the_window_to_a_png() {
    let tmp = shoot(&[
        ("DSCF0001.jpg", 1),
        ("DSCF0001.raf", 1),
        ("morning/DSCF0002.jpg", 2),
        ("morning/DSCF0003.raf", 3),
        ("evening/late/DSCF0004.jpg", 4),
    ]);
    let mut harness = open(tmp.path());
    harness.get_by_label_contains("DSCF0003").click();
    harness.run();
    let image = harness.render().unwrap();
    let out = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-shots");
    fs::create_dir_all(&out).unwrap();
    image.save(out.join("window.png")).unwrap();
}

/// A JPEG of one colour.
fn jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
    encode_jpeg(width, height, &rgb.repeat(width * height))
}

/// A 4000 × 1000 JPEG with these colours on its left and right halves.
fn split_jpeg(left: [u8; 3], right: [u8; 3]) -> Vec<u8> {
    let mut row = left.repeat(2000);
    row.extend(right.repeat(2000));
    encode_jpeg(4000, 1000, &row.repeat(1000))
}

fn encode_jpeg(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
    turbojpeg::compress(
        turbojpeg::Image {
            pixels,
            width,
            pitch: width * 3,
            height,
            format: turbojpeg::PixelFormat::RGB,
        },
        90,
        turbojpeg::Subsamp::Sub2x2,
    )
    .unwrap()
    .to_vec()
}

const fn rgb(colour: egui::Color32) -> [u8; 3] {
    let [r, g, b, _] = colour.to_array();
    [r, g, b]
}

/// Draws frames until every point in `checks` is near its colour and `also` holds for the
/// image. It gives up after 10 seconds, but only once 2 seconds have passed on the window's clock
/// too, since a slow computer may draw only a few frames in 10 seconds.
fn wait_for_pixels(
    harness: &mut Harness<'_, App>,
    checks: &[((f32, f32), [u8; 3])],
    also: impl Fn(&dyn Fn((f32, f32), [u8; 3]) -> bool) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut on_the_clock = 0.0;
    loop {
        harness.step();
        on_the_clock += FRAME;
        let image = harness.render().unwrap();
        let near =
            |(x, y): (f32, f32), rgb| is_near(&image.get_pixel(x as u32, y as u32).0, rgb, 30);
        if checks.iter().all(|&(at, rgb)| near(at, rgb)) && also(&near) {
            return;
        }
        assert!(
            Instant::now() < deadline || on_the_clock < 2.0,
            "the pixels never showed"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn thumbnails_and_the_picture_show_their_photos_fitted() {
    let tmp = tempfile::tempdir().unwrap();
    // A red landscape photo, then a blue portrait one, in time order.
    for (name, bytes, minute) in [
        ("land.jpg", jpeg(300, 200, [220, 0, 0]), 1u64),
        ("tall.jpg", jpeg(200, 300, [0, 0, 220]), 2),
    ] {
        let path = tmp.path().join(name);
        fs::write(&path, bytes).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * minute);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    let mut harness = open(tmp.path());
    // The shot details would cover the bottom of the picture.
    press(&mut harness, egui::Key::I);
    let [land, tall] = ["land  ·", "tall  ·"].map(|label| thumbnail(&harness, label));
    let at = |rect: egui::Rect, x: f32, y: f32| (rect.min.x + x, rect.min.y + y);
    // The landscape photo fills its box. The portrait one stands in the middle, about 61 wide,
    // with nothing either side.
    let thumbs = [
        (at(land, 4.0, 46.0), [220, 0, 0]),
        (at(land, 134.0, 46.0), [220, 0, 0]),
        (at(tall, 69.0, 46.0), [0, 0, 220]),
    ];
    wait_for_pixels(&mut harness, &thumbs, |near| {
        !near(at(tall, 4.0, 46.0), [0, 0, 220]) && !near(at(tall, 134.0, 46.0), [0, 0, 220])
    });
    // The first photo is current, and its picture fills the space above the strip as far as
    // its shape lets it.
    wait_for_label(&mut harness, "Picture of land");
    let picture = harness.get_by_label("Picture of land").rect();
    let (c, size) = (picture.center(), picture.size());
    let fit = |w: f32, h: f32| {
        let scale = (size.x / w).min(size.y / h);
        egui::vec2(w * scale, h * scale) / 2.0
    };
    let land_half = fit(300.0, 200.0);
    let red = [
        ((c.x, c.y), [220, 0, 0]),
        ((c.x - land_half.x + 4.0, c.y), [220, 0, 0]),
        ((c.x + land_half.x - 4.0, c.y), [220, 0, 0]),
        ((c.x, c.y - land_half.y + 4.0), [220, 0, 0]),
        ((c.x, c.y + land_half.y - 4.0), [220, 0, 0]),
    ];
    wait_for_pixels(&mut harness, &red, |_| true);
    // A key steps to the portrait photo, which stands upright in the middle, top to bottom.
    harness.key_press(egui::Key::D);
    wait_for_label(&mut harness, "Picture of tall");
    let tall_half = fit(200.0, 300.0);
    let blue = [
        ((c.x, c.y), [0, 0, 220]),
        ((c.x, c.y - tall_half.y + 4.0), [0, 0, 220]),
        ((c.x, c.y + tall_half.y - 4.0), [0, 0, 220]),
    ];
    wait_for_pixels(&mut harness, &blue, |near| {
        !near((c.x - tall_half.x - 4.0, c.y), [0, 0, 220])
            && !near((c.x + tall_half.x + 4.0, c.y), [0, 0, 220])
    });
}

/// Draws frames until a node with `label` shows.
fn wait_for_label(harness: &mut Harness<'_, App>, label: &str) {
    until(harness, label, |harness| {
        harness.query_by_label(label).is_some()
    });
}

/// Draws frames until a node with `text` in its label shows.
fn wait_for_text(harness: &mut Harness<'_, App>, text: &str) {
    until(harness, text, |harness| {
        harness.query_by_label_contains(text).is_some()
    });
}

/// Draws frames until `there` holds, which shows `what`.
fn until<'a>(
    harness: &mut Harness<'a, App>,
    what: &str,
    there: impl Fn(&Harness<'a, App>) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !there(harness) {
        assert!(
            Instant::now() < deadline,
            "{what:?} never showed. The window shows: {:#?}",
            harness.root()
        );
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn g_switches_to_the_grid_and_back_keeping_the_current_photo() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::End);
    let_pass(&mut harness, 1.0);
    let strip_picture = the_picture(&harness).rect();
    harness.key_press(egui::Key::G);
    let_pass(&mut harness, 1.0);
    // The grid scrolled to the current photo, and its picture moved under the tree.
    assert_eq!(pictured(&harness), "p0039");
    harness.get_by_label_contains("p0039  ·");
    assert!(harness.query_by_label_contains("p0000  ·").is_none());
    let grid_picture = the_picture(&harness).rect();
    let tree = harness
        .get_by_label(&tmp.path().file_name().unwrap().to_string_lossy())
        .rect();
    assert!(
        grid_picture.top() > tree.bottom(),
        "the picture is under the tree"
    );
    assert!(grid_picture.right() < strip_picture.left());
    // Back to the start in the grid, so the strip, still at the end, has to scroll to it.
    harness.key_press(egui::Key::Home);
    let_pass(&mut harness, 1.0);
    harness.key_press(egui::Key::G);
    let_pass(&mut harness, 1.0);
    assert_eq!(pictured(&harness), "p0000");
    harness.get_by_label_contains("p0000  ·");
    assert!(harness.query_by_label_contains("p0039  ·").is_none());
}

#[test]
fn a_down_pressed_as_the_window_narrows_moves_by_the_new_row() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    // The window narrows and ↓ is pressed, in one frame.
    harness.set_size(egui::vec2(700.0, 700.0));
    harness
        .input_mut()
        .events
        .extend([true, false].map(|pressed| egui::Event::Key {
            key: egui::Key::ArrowDown,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }));
    let_pass(&mut harness, 1.0);
    let top = harness.get_by_label_contains("p0000  ·").rect().top();
    let columns = (0..40)
        .filter(|i| {
            let label = format!("p{i:04}  ·");
            let cell = harness.query_by_label_contains(&label);
            cell.is_some_and(|c| c.rect().top() == top)
        })
        .count();
    assert!((2..5).contains(&columns), "{columns} columns");
    assert_eq!(pictured(&harness), format!("p{columns:04}"));
}

#[test]
fn the_tree_keeps_its_open_folders_when_g_switches_the_layout() {
    let tmp = shoot(&[("a.jpg", 1), ("x/y/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    assert!(harness.query_by_label("y").is_none(), "x starts closed");
    // Opens x with the arrow left of its name.
    let x = harness.get_by_label("x").rect();
    let arrow = egui::pos2(x.left() - 8.0, x.center().y);
    harness.event(egui::Event::PointerMoved(arrow));
    for pressed in [true, false] {
        harness.event(egui::Event::PointerButton {
            pos: arrow,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }
    harness.run_steps(10);
    harness.get_by_label("y");
    for _ in 0..2 {
        harness.key_press(egui::Key::G);
        harness.run_steps(10);
        harness.get_by_label("y");
    }
}

#[test]
fn g_held_down_switches_once_and_a_move_with_it_takes_a_whole_row() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    let key = |key, pressed| egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // G and ↓ in one frame, before the grid has ever been drawn, move down a whole row. Put in
    // the frame's input directly, since queued events each get a frame of their own.
    harness.input_mut().events.extend([
        key(egui::Key::G, true),
        key(egui::Key::ArrowDown, true),
        key(egui::Key::G, false),
        key(egui::Key::ArrowDown, false),
    ]);
    let_pass(&mut harness, 1.0);
    let top = harness.get_by_label_contains("p0000  ·").rect().top();
    let columns = (0..40)
        .filter(|i| {
            let label = format!("p{i:04}  ·");
            let cell = harness.query_by_label_contains(&label);
            cell.is_some_and(|c| c.rect().top() == top)
        })
        .count();
    assert!(columns > 1);
    assert_eq!(pictured(&harness), format!("p{columns:04}"));
    // G held down switches to the strip once, and its repeats leave it there, so ↓ does nothing.
    for pressed in [true, true, false] {
        harness.event(key(egui::Key::G, pressed));
        harness.run();
    }
    harness.key_press(egui::Key::ArrowDown);
    let_pass(&mut harness, 1.0);
    assert_eq!(pictured(&harness), format!("p{columns:04}"));
}

#[test]
fn up_and_down_move_a_row_in_the_grid() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    let first = harness.get_by_label_contains("p0000  ·").rect();
    // The cells are at least 150 wide and fill each row.
    let columns = (0..40)
        .filter(|i| {
            let label = format!("p{i:04}  ·");
            let cell = harness.query_by_label_contains(&label);
            cell.is_some_and(|c| c.rect().top() == first.top())
        })
        .count();
    assert!(columns > 1);
    assert!(first.width() >= 150.0);
    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(pictured(&harness), format!("p{columns:04}"));
    let below = harness
        .get_by_label_contains(&format!("p{columns:04}  ·"))
        .rect();
    assert_eq!(below.left(), first.left());
    assert!(below.top() >= first.bottom());
    harness.key_press(egui::Key::ArrowRight);
    harness.key_press(egui::Key::ArrowUp);
    harness.run();
    assert_eq!(pictured(&harness), "p0001");
}

/// Writes `mark` to the sidecar of the photo whose file is `path`.
fn mark(path: &Path, mark: cerno_core::Mark) {
    let photo = cerno_core::pair([path.to_path_buf()]).remove(0);
    cerno_core::write_mark(&photo, Some(&mark)).unwrap();
}

#[test]
fn marks_show_on_the_cells_and_in_the_status_bar() {
    let tmp = numbered(4);
    let picks = cerno_core::Mark::Move("./picks".into());
    mark(&tmp.path().join("p0000.jpg"), cerno_core::Mark::Delete);
    mark(&tmp.path().join("p0002.jpg"), picks);
    mark(&tmp.path().join("p0003.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    // The marks are read in the background.
    wait_for_label(&mut harness, "2 to delete · 1 to move");
    harness.get_by_label("p0000  ·  JPG only  ·  marked for delete");
    harness.get_by_label("p0001  ·  JPG only");
    harness.get_by_label("p0002  ·  JPG only  ·  marked to move to ./picks");
    assert_eq!(pictured(&harness), "p0000");
    assert_eq!(lit_keys(&harness), ["X Delete"]);
    harness.key_press(egui::Key::D);
    harness.run();
    assert_eq!(pictured(&harness), "p0001");
    assert_eq!(lit_keys(&harness), ["0 No mark"]);
    // No target has its folder, so no key can say where it goes.
    harness.key_press(egui::Key::D);
    harness.run();
    assert_eq!(pictured(&harness), "p0002");
    harness.get_by_label("marked to move to ./picks");
    assert_eq!(lit_keys(&harness), [""; 0]);
}

#[test]
fn a_mark_and_a_turn_from_another_app_show() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a.jpg");
    put(tmp.path(), "a.jpg", &split_jpeg(RED, BLUE));
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::I);
    wait_for_label(&mut harness, "a  ·  JPG only");
    // Another app writes a rating of -1, which is a delete mark (D-16).
    put(tmp.path(), "a.xmp", rated(-1).as_bytes());
    wait_for_label(&mut harness, "a  ·  JPG only  ·  marked for delete");
    put(tmp.path(), "a.xmp", rated(3).as_bytes());
    wait_for_label(&mut harness, "a  ·  JPG only");
    let photo = cerno_core::pair([file]).remove(0);
    cerno_core::turn_photo(&photo, cerno_core::Turn::Right).unwrap();
    wait_for_both_upright(&mut harness, "a  ·");
}

/// A sidecar as another app writes it, with this rating.
fn rated(rating: i32) -> String {
    format!(
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Rating="{rating}"/>
 </rdf:RDF>
</x:xmpmeta>"#
    )
}

#[test]
fn a_photo_that_takes_the_name_of_a_marked_one_has_no_mark() {
    let tmp = shoot(&[("sub/a.jpg", 1), (".other/a.jpg", 2)]);
    let sub = tmp.path().join("sub");
    mark(&sub.join("a.jpg"), cerno_core::Mark::Delete);
    // Long enough ago that Cerno doesn't keep an eye on it.
    let sidecar = File::options().write(true).open(sub.join("a.xmp"));
    (sidecar.unwrap().set_modified(std::time::UNIX_EPOCH)).unwrap();
    let mut harness = open(tmp.path());
    let label = "a  ·  JPG only  ·  sub";
    wait_for_label(&mut harness, &format!("{label}  ·  marked for delete"));
    // Another folder takes the place of its own, so nothing happens to the sidecar itself.
    fs::rename(&sub, tmp.path().join(".gone")).unwrap();
    fs::rename(tmp.path().join(".other"), &sub).unwrap();
    wait_for_label(&mut harness, label);
}

#[test]
fn a_photo_that_takes_the_name_of_one_that_went_out_of_view_is_filtered_by_its_own_mark() {
    let files = ["x/a.jpg", "x/b.jpg", "x/c.jpg", "x/d.jpg", "y/e.jpg"];
    let tmp = shoot(&files.map(|file| (file, 1)));
    let x = tmp.path().join("x");
    mark(&x.join("a.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    harness.get_by_label("x").click();
    harness.run();
    pick_filter(&mut harness, "Show Unmarked, 3 photos");
    assert_eq!(cells(&harness), ["b", "c", "d"]);
    harness.get_by_label("y").click();
    harness.run();
    for file in ["a.jpg", "a.xmp"] {
        fs::remove_file(x.join(file)).unwrap();
    }
    // The folder's count in the tree.
    wait_for_label(&mut harness, "3");
    harness.get_by_label("x").click();
    harness.run();
    assert_eq!(cells(&harness), ["b", "c", "d"]);
    put(&x, "a.jpg", b"");
    until(&mut harness, "a", |harness| {
        cells(harness) == ["a", "b", "c", "d"]
    });
}

#[test]
fn undo_finds_a_photo_that_got_its_jpeg_since_it_was_marked() {
    let tmp = shoot(&[("sub/a.raf", 1), ("sub/b.jpg", 2)]);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    press(&mut harness, egui::Key::X);
    wait_for_mark(
        &tmp.path().join("sub/a.raf"),
        Some(cerno_core::Mark::Delete),
    );
    put(&tmp.path().join("sub"), "a.jpg", b"");
    wait_for_label(&mut harness, "a  ·  RAF+JPG  ·  sub  ·  marked for delete");
    // The mark is gone at once, so a key pressed in the same moment marks the photo again.
    let undo = (egui::Key::Z, egui::Modifiers::COMMAND);
    press_in_one_frame(&mut harness, &[undo, X]);
    harness.run();
    let photo = tmp.path().join("sub/a.jpg");
    harness.get_by_label("a  ·  RAF+JPG  ·  sub  ·  marked for delete");
    press_undo(&mut harness);
    harness.get_by_label("Mark undone.");
    // The top folder is still the one in view.
    assert_eq!(pictured(&harness), "a");
    harness.get_by_label("in sub");
    harness.get_by_label("a  ·  RAF+JPG  ·  sub");
    drop(harness);
    wait_for_mark(&photo, None);
}

#[test]
fn undo_finds_a_photo_whose_jpeg_was_replaced_by_one_with_another_extension() {
    let tmp = shoot(&[("sub/a.raf", 1), ("sub/a.jpg", 1), ("sub/b.jpg", 2)]);
    let sub = tmp.path().join("sub");
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    press(&mut harness, egui::Key::X);
    wait_for_mark(&sub.join("a.jpg"), Some(cerno_core::Mark::Delete));
    fs::rename(sub.join("a.jpg"), sub.join("a.jpeg")).unwrap();
    until(&mut harness, "a.jpeg", |harness| {
        harness.state().rows()[0].key == sub.join("a.jpeg")
    });
    wait_for_label(&mut harness, "a  ·  RAF+JPG  ·  sub  ·  marked for delete");
    // The mark is gone at once, so a key pressed in the same moment marks the photo again.
    let undo = (egui::Key::Z, egui::Modifiers::COMMAND);
    press_in_one_frame(&mut harness, &[undo, X]);
    harness.run();
    harness.get_by_label("a  ·  RAF+JPG  ·  sub  ·  marked for delete");
    press_undo(&mut harness);
    harness.get_by_label("a  ·  RAF+JPG  ·  sub");
    // The top folder is still the one in view.
    assert_eq!(pictured(&harness), "a");
    harness.get_by_label("in sub");
    drop(harness);
    wait_for_mark(&sub.join("a.jpeg"), None);
}

/// On a Mac, both sidecars would be the same file.
#[cfg(target_os = "linux")]
#[test]
fn a_mark_goes_to_the_sidecar_that_another_app_put_first() {
    let tmp = shoot(&[("a.jpg", 1)]);
    let root = tmp.path();
    fs::write(root.join("a.xmp"), rated(3)).unwrap();
    let deletes = |name| fs::read_to_string(root.join(name)).is_ok_and(|text| text.contains("-1"));
    let mut harness = open_to_mark(root, with_targets(&[]));
    press(&mut harness, egui::Key::X);
    until(&mut harness, "the mark in a.xmp", |_| deletes("a.xmp"));
    // The photo goes by a.XMP from now on, as its name comes first (D-72).
    put(root, "a.XMP", rated(3).as_bytes());
    wait_for_label(&mut harness, "a  ·  JPG only");
    press(&mut harness, egui::Key::X);
    until(&mut harness, "the mark in a.XMP", |_| deletes("a.XMP"));
}

/// As above.
#[cfg(target_os = "linux")]
#[test]
fn undo_goes_to_the_sidecar_that_another_app_put_first() {
    let tmp = shoot(&[("a.jpg", 1)]);
    let root = tmp.path();
    fs::write(root.join("a.xmp"), rated(3)).unwrap();
    let deletes = |name| fs::read_to_string(root.join(name)).is_ok_and(|text| text.contains("-1"));
    let mut harness = open_to_mark(root, with_targets(&[]));
    press(&mut harness, egui::Key::X);
    until(&mut harness, "the mark in a.xmp", |_| deletes("a.xmp"));
    put(root, "a.XMP", rated(-1).as_bytes());
    // The photo goes by a.XMP from now on, which shows nothing new.
    until(&mut harness, "a.XMP as the photo's sidecar", |harness| {
        harness.state().rows()[0].photo.sidecar() == Some(root.join("a.XMP").as_path())
    });
    press_undo(&mut harness);
    until(&mut harness, "no mark in a.XMP", |_| !deletes("a.XMP"));
    assert!(deletes("a.xmp"));
}

#[test]
fn a_zoomed_photo_stays_where_it_is_when_another_app_rates_it() {
    let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(600.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    // The seam is 100 points left of the mouse at fit, and 400 at 100%.
    let seam = [((194.0, 350.0), RED), ((206.0, 350.0), BLUE)];
    wait_for_pixels(&mut harness, &seam, |_| true);
    press(&mut harness, egui::Key::I);
    // Some apps write the camera's orientation along with the rating.
    let upright = r#"xmlns:tiff="http://ns.adobe.com/tiff/1.0/" tiff:Orientation="1" xmp:Rating"#;
    let sidecar = rated(-1).replace("xmp:Rating", upright);
    put(tmp.path(), "photo.xmp", sidecar.as_bytes());
    wait_for_text(&mut harness, "Delete");
    // The picture loads again behind the one that shows, from the frame in which the mark comes.
    assert!(harness.state().is_outdated(), "it didn't load again");
    wait_until_up_to_date(&mut harness);
    wait_for_pixels(&mut harness, &seam, |_| true);
}

/// A mark key in the status bar.
#[derive(Debug, PartialEq)]
struct MarkKey {
    label: String,
    rect: egui::Rect,
    lit: bool,
}

/// The mark keys, from left to right.
fn mark_keys(harness: &Harness<'_, App>) -> Vec<MarkKey> {
    // A photo's cell has two spaces after its name.
    let is_key = |label: &str| {
        let mut chars = label.chars();
        chars.next().is_some_and(|c| c == 'X' || c.is_ascii_digit())
            && chars.next() == Some(' ')
            && chars.next() != Some(' ')
    };
    let mut keys: Vec<_> = (harness.query_all_by_role(egui::accesskit::Role::Button))
        .filter_map(|button| {
            let node = button.accesskit_node();
            let label = node.label().filter(|label| is_key(label))?;
            Some(MarkKey {
                label,
                rect: button.rect(),
                lit: node.toggled() == Some(egui::accesskit::Toggled::True),
            })
        })
        .collect();
    keys.sort_by(|a, b| a.rect.left().total_cmp(&b.rect.left()));
    keys
}

/// The labels of the mark keys that are lit.
fn lit_keys(harness: &Harness<'_, App>) -> Vec<String> {
    let lit = mark_keys(harness).into_iter().filter(|key| key.lit);
    lit.map(|key| key.label).collect()
}

#[test]
fn a_click_on_a_mark_key_does_what_the_key_does() {
    let tmp = numbered(3);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks", "~/family"]));
    let labels: Vec<_> = mark_keys(&harness)
        .into_iter()
        .map(|key| key.label)
        .collect();
    assert_eq!(
        labels,
        ["X Delete", "1 Target 1", "2 Target 2", "0 No mark"]
    );
    let file = |i: usize| tmp.path().join(format!("p000{i}.jpg"));
    let click = |harness: &mut Harness<'_, App>, label: &str| {
        let button = egui::accesskit::Role::Button;
        harness.get_by_role_and_label(button, label).click();
        harness.run();
    };
    // Each goes on to the next photo.
    click(&mut harness, "X Delete");
    assert_current(&harness, "p0001");
    click(&mut harness, "2 Target 2");
    assert_current(&harness, "p0002");
    wait_for_mark(&file(0), Some(cerno_core::Mark::Delete));
    wait_for_mark(&file(1), move_to("~/family"));
    press(&mut harness, egui::Key::A);
    assert_eq!(lit_keys(&harness), ["2 Target 2"]);
    // The lit one clears the mark and stays, and so does 0.
    click(&mut harness, "2 Target 2");
    assert_current(&harness, "p0001");
    assert_eq!(lit_keys(&harness), ["0 No mark"]);
    press(&mut harness, egui::Key::A);
    click(&mut harness, "0 No mark");
    assert_current(&harness, "p0000");
    wait_for_mark(&file(0), None);
    wait_for_mark(&file(1), None);
}

#[test]
fn with_no_photo_the_mark_keys_are_off_and_none_is_lit() {
    let tmp = tempfile::tempdir().unwrap();
    let harness = open(tmp.path());
    assert_eq!(mark_keys(&harness).len(), 2);
    assert_eq!(lit_keys(&harness), [""; 0]);
    let delete = harness.get_by_label("X Delete");
    assert!(delete.accesskit_node().is_disabled());
}

#[test]
fn no_mark_key_is_lit_for_a_mark_that_cant_be_read() {
    let tmp = numbered(2);
    fs::write(tmp.path().join("p0000.xmp"), b"\xff\xfe").unwrap();
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::D);
    // The marks are read in the background.
    let deadline = Instant::now() + Duration::from_secs(10);
    while lit_keys(&harness) != ["0 No mark"] {
        assert!(Instant::now() < deadline, "the marks never came");
        harness.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    press(&mut harness, egui::Key::A);
    assert_eq!(lit_keys(&harness), [""; 0]);
}

#[test]
fn mark_keys_with_their_names_leave_room_for_the_photos_notes() {
    let tmp = mixed_notes();
    let mut settings = with_targets(&["./a", "./b", "./c", "./d", "./e"]);
    for target in &mut settings.targets[..5] {
        target.name = "A name of some length".into();
    }
    let mut harness = open_to_mark(tmp.path(), settings);
    wait_for_label(&mut harness, "Burst 1 of 2");
    let whole = |harness: &Harness<'_, App>| {
        ["in day1", "Burst 1 of 2"].map(|note| harness.get_by_label(note).rect().width())
    };
    let named = |harness: &Harness<'_, App>| {
        let keys = mark_keys(harness);
        keys.len() == 7 && keys.iter().all(|key| key.rect.width() > 60.0)
    };
    harness.set_size(egui::vec2(2000.0, 700.0));
    harness.run();
    let widths = whole(&harness);
    assert!(named(&harness));
    // The narrowest window, to 10 points, where every key has its name.
    let mut width = 2000.0;
    while named(&harness) {
        assert_eq!(whole(&harness), widths, "at {width}");
        width -= 10.0;
        harness.set_size(egui::vec2(width, 700.0));
        harness.run();
    }
    assert!(width > 700.0, "the keys keep their names");
}

/// Four photos: one marked for delete, one for a move to `./picks`, one for a move to `./gone`, and
/// one with no mark.
fn four_with_marks() -> tempfile::TempDir {
    let tmp = numbered(4);
    let files = ["p0000.jpg", "p0001.jpg", "p0002.jpg"].map(|name| tmp.path().join(name));
    mark(&files[0], cerno_core::Mark::Delete);
    mark(&files[1], cerno_core::Mark::Move("./picks".into()));
    mark(&files[2], cerno_core::Mark::Move("./gone".into()));
    tmp
}

#[test]
fn the_text_beside_the_mark_keys_stays_put_whichever_is_lit() {
    let tmp = four_with_marks();
    let mut settings = with_targets(&["./picks", "./family", "./prints"]);
    settings.targets[0].name = "A name too long to show in full, however wide the window is".into();
    // Every key has its name, then only the lit one's shows, then that one is alone.
    for (width, keys) in [
        (1200.0, [5; 4]),
        (560.0, [5; 4]),
        (360.0, [1, 1, 0, 1]),
        // Its name doesn't fit beside the counts.
        (280.0, [1, 1, 0, 1]),
    ] {
        let mut harness = open_to_mark(tmp.path(), settings.clone());
        wait_for_label(&mut harness, "1 to delete · 2 to move");
        harness.set_size(egui::vec2(width, 500.0));
        harness.run();
        let seen = keys.map(|count| {
            let keys = mark_keys(&harness);
            assert_eq!(keys.len(), count, "at {width}");
            assert!(keys.iter().all(|key| key.rect.right() <= width));
            let counts = harness.get_by_label("1 to delete · 2 to move").rect();
            assert!(keys.iter().all(|key| key.rect.left() >= counts.right()));
            press(&mut harness, egui::Key::D);
            assert!(counts.left() >= 0.0, "at {width}: {counts}");
            (counts, keys)
        });
        for (counts, keys) in &seen {
            assert_eq!(counts, &seen[0].0, "at {width}");
            if keys.len() == 5 {
                let rects = |keys: &[MarkKey]| keys.iter().map(|key| key.rect).collect::<Vec<_>>();
                assert_eq!(rects(keys), rects(&seen[0].1), "every key stays too");
            }
        }
    }
}

/// What the one node whose label starts with `start` says after that.
fn text_after(harness: &Harness<'_, App>, start: &str) -> Option<String> {
    // A label that's drawn as text has a second node for that, with the same words.
    let node = harness.query_by(|node| {
        let is_label = node.role() == egui::accesskit::Role::Label;
        is_label && node.value().is_some_and(|text| text.starts_with(start))
    })?;
    Some(node.accesskit_node().value()?[start.len()..].to_owned())
}

/// The current photo's place, such as "3 of 12". The status bar has it, or the shot details in full
/// view.
fn place(harness: &Harness<'_, App>) -> Option<String> {
    text_after(harness, "Photo ")
}

#[test]
fn the_status_bar_gives_the_current_photos_place_in_the_view() {
    let tmp = shoot(&[("a.jpg", 1), ("b.jpg", 2), ("x/c.jpg", 3), ("x/d.jpg", 4)]);
    let root = tmp.path();
    mark(&root.join("b.jpg"), cerno_core::Mark::Delete);
    mark(&root.join("x/d.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(root);
    wait_for_label(&mut harness, "2 to delete");
    assert_eq!(place(&harness).as_deref(), Some("1 of 4"));
    press(&mut harness, egui::Key::D);
    assert_eq!(place(&harness).as_deref(), Some("2 of 4"));
    press(&mut harness, egui::Key::End);
    assert_eq!(place(&harness).as_deref(), Some("4 of 4"));
    // The filter keeps the photo, and counts only those it shows.
    pick_filter(&mut harness, "Show Delete, 2 photos");
    assert_eq!(place(&harness).as_deref(), Some("2 of 2"));
    pick_filter(&mut harness, "Show All, 4 photos");
    assert_eq!(place(&harness).as_deref(), Some("4 of 4"));
    harness.get_by_label("x").click();
    harness.run();
    assert_eq!(place(&harness).as_deref(), Some("1 of 2"));
    // Another app adds a photo before it, and removes one after it.
    put(&root.join("x"), "0.jpg", b"");
    let old = std::time::UNIX_EPOCH + Duration::from_secs(1);
    File::options()
        .write(true)
        .open(root.join("x/0.jpg"))
        .and_then(|file| file.set_modified(old))
        .unwrap();
    until(&mut harness, "2 of 3", |h| {
        place(h).as_deref() == Some("2 of 3")
    });
    fs::remove_file(root.join("x/d.jpg")).unwrap();
    until(&mut harness, "2 of 2", |h| {
        place(h).as_deref() == Some("2 of 2")
    });
}

#[test]
fn full_view_gives_the_place_that_the_status_bar_does_until_i_hides_it() {
    let tmp = numbered(12);
    for name in ["p0001.jpg", "p0003.jpg", "p0004.jpg"] {
        mark(&tmp.path().join(name), cerno_core::Mark::Delete);
    }
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "3 to delete");
    for (filter, photos) in [("All", 12), ("Delete", 3)] {
        pick_filter(&mut harness, &format!("Show {filter}, {photos} photos"));
        press(&mut harness, egui::Key::Home);
        press(&mut harness, egui::Key::D);
        let expected = format!("2 of {photos}");
        // Only the status bar has it, though the shot details show too.
        assert!(overlay_shows(&harness));
        assert_eq!(place(&harness), Some(expected.clone()));
        enter_full_view(&mut harness);
        assert_eq!(place(&harness), Some(expected));
        press(&mut harness, egui::Key::D);
        assert_eq!(place(&harness), Some(format!("3 of {photos}")));
        press(&mut harness, egui::Key::I);
        assert_eq!(place(&harness), None);
        press(&mut harness, egui::Key::I);
        press(&mut harness, egui::Key::Escape);
        assert_eq!(place(&harness), Some(format!("3 of {photos}")));
    }
}

#[test]
fn the_place_in_full_view_stays_put_from_a_marked_photo_to_one_without_a_mark() {
    let tmp = numbered(4);
    let long = "./a folder with a long name for the photos to print";
    mark(&tmp.path().join("p0001.jpg"), cerno_core::Mark::Delete);
    let to_print = cerno_core::Mark::Move(long.into());
    mark(&tmp.path().join("p0002.jpg"), to_print);
    let mut settings = with_targets(&[long]);
    settings.overlay = cerno_core::Detail::ALL.into();
    let mut harness = open_to_mark(tmp.path(), settings);
    wait_for_label(&mut harness, "1 to delete · 1 to move");
    enter_full_view(&mut harness);
    let [width, height] = cerno_app::app::MIN_SIZE;
    // In the narrow one, the mark needs a line of its own.
    for size in [[width, height], [1200.0, 800.0], [260.0, height]] {
        harness.set_size(size.into());
        press(&mut harness, egui::Key::Home);
        let at = |harness: &Harness<'_, App>, n: usize| {
            let label = format!("Photo {n} of 4");
            harness.get_by_label(&label).rect().right_center()
        };
        let first = at(&harness, 1);
        for n in 2..=4 {
            press(&mut harness, egui::Key::D);
            let off = at(&harness, n).distance(first);
            assert!(off < 0.1, "{n} of 4 at {size:?} is off by {off}");
        }
    }
}

#[test]
fn with_no_photo_in_view_the_status_bar_gives_no_place() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    let keys = mark_keys(&harness);
    assert_eq!(place(&harness).as_deref(), Some("1 of 3"));
    pick_filter(&mut harness, "Show Delete, 0 photos");
    assert_eq!(place(&harness), None);
    let rects = |keys: &[MarkKey]| keys.iter().map(|key| key.rect).collect::<Vec<_>>();
    assert_eq!(rects(&mark_keys(&harness)), rects(&keys), "the keys move");
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(place(&open(empty.path())), None);
}

#[test]
fn the_text_beside_the_place_stays_put_while_stepping() {
    let tmp = numbered(112);
    let settings = with_targets(&["./a", "./b", "./c"]);
    let mut harness = open_to_mark(tmp.path(), settings);
    let seen = |harness: &Harness<'_, App>| {
        let place = harness
            .get_by_label(&format!("Photo {}", place(harness).unwrap()))
            .rect();
        (
            place,
            mark_keys(harness)
                .iter()
                .map(|key| key.rect)
                .collect::<Vec<_>>(),
        )
    };
    harness.set_size(egui::vec2(1200.0, 500.0));
    harness.run();
    let first = seen(&harness);
    // Past 9 to 10, and back past 100 to 99.
    let forward = std::iter::repeat_n(egui::Key::D, 11);
    let back = std::iter::repeat_n(egui::Key::A, 14);
    for key in forward.chain([egui::Key::End]).chain(back) {
        press(&mut harness, key);
        assert_eq!(seen(&harness), first, "at {:?}", place(&harness));
    }
    assert_eq!(place(&harness).as_deref(), Some("98 of 112"));
}

#[test]
fn in_the_smallest_window_the_place_shows_with_nine_move_targets() {
    let folders = [
        "./a", "./b", "./c", "./d", "./e", "./f", "./g", "./h", "./i",
    ];
    let [width, height] = cerno_app::app::MIN_SIZE;
    for (photos, targets, keys_shown) in [
        (48, 5, 7),
        (48, 9, 11),
        // The place comes before the keys that aren't lit.
        (3000, 9, 1),
    ] {
        let tmp = numbered(photos);
        let mut harness = open_to_mark(tmp.path(), with_targets(&folders[..targets]));
        harness.set_size(egui::vec2(width, height));
        harness.run();
        // No key is lit until the photo's mark is read, and the narrowest bar shows only that one.
        until(&mut harness, "a lit key", |harness| {
            !lit_keys(harness).is_empty()
        });
        let at = |harness: &Harness<'_, App>, what: &str| {
            let what = format!("{targets} targets, {photos} photos, {what}");
            let label = format!("Photo {}", place(harness).expect(&what));
            let place = harness.get_by_label(&label).rect();
            let keys = mark_keys(harness);
            let (first, last) = (keys[0].rect, keys.last().unwrap().rect);
            assert!(place.right() <= width, "{what}: {place}");
            assert!(place.left() >= last.right(), "{what}: {place}");
            assert!(first.left() >= 0.0, "{what}: {first}");
            keys.len()
        };
        assert_eq!(at(&harness, "plain"), keys_shown);
        harness
            .get_by_label_contains("p0000  ·")
            .click_modifiers(egui::Modifiers::COMMAND);
        harness.run();
        at(&harness, "with a selection");
        pick_filter(&mut harness, &format!("Show Unmarked, {photos} photos"));
        at(&harness, "with a filter");
    }
}

#[test]
fn the_filters_name_gives_way_to_the_place_in_the_smallest_window() {
    let tmp = numbered(3000);
    let picked = cerno_core::Mark::Move("./a".into());
    mark(&tmp.path().join("p0000.jpg"), picked);
    let mut settings = with_targets(&["./a"]);
    settings.targets[0].name = "The best ones of the whole trip".into();
    let mut harness = open_to_mark(tmp.path(), settings);
    let [width, height] = cerno_app::app::MIN_SIZE;
    harness.set_size(egui::vec2(width, height));
    harness.run();
    pick_filter(
        &mut harness,
        "Show 1 The best ones of the whole trip, 1 photo",
    );
    harness
        .get_by_label_contains("p0000  ·")
        .click_modifiers(egui::Modifiers::COMMAND);
    harness.run();
    harness.get_by_label("1 selected");
    assert_eq!(place(&harness).as_deref(), Some("1 of 1"));
    let name = status_texts(&harness)
        .into_iter()
        .find(|(text, _)| text.starts_with("Show: "));
    assert!(name.unwrap().1.left() >= 0.0);
}

#[test]
fn the_status_bar_counts_the_photos_selected_and_the_keys_stay_put_while_selecting() {
    let tmp = four_with_marks();
    let mut settings = with_targets(&["./picks", "./family", "./prints"]);
    settings.targets[0].name = "A name too long to show in full, however wide the window is".into();
    // Only the lit key has its name in the narrow window.
    for width in [1200.0, 560.0] {
        let mut harness = open_to_mark(tmp.path(), settings.clone());
        wait_for_label(&mut harness, "1 to delete · 2 to move");
        harness.set_size(egui::vec2(width, 500.0));
        harness.run();
        let mut seen = Vec::new();
        for (name, count) in [("p0001", "1 selected"), ("p0000", "2 selected")] {
            harness
                .get_by_label_contains(&format!("{name}  ·"))
                .click_modifiers(egui::Modifiers::COMMAND);
            harness.run();
            let selected = harness.get_by_label(count).rect();
            let counts = harness.get_by_label("1 to delete · 2 to move").rect();
            let keys = mark_keys(&harness);
            assert!(selected.left() >= 0.0, "at {width}: {selected}");
            assert!(selected.right() <= counts.left(), "at {width}");
            assert!(keys.iter().all(|key| key.rect.left() >= counts.right()));
            assert!(keys.iter().all(|key| key.rect.right() <= width));
            seen.push(keys.iter().map(|key| key.rect).collect::<Vec<_>>());
        }
        assert_eq!(seen[0], seen[1], "the keys move at {width}");
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label_contains("selected").is_none());
    }
}

#[test]
fn the_count_of_photos_selected_takes_its_room_from_the_mark_keys() {
    let tmp = four_with_marks();
    let settings = with_targets(&["./picks", "./family", "./prints"]);
    let mut harness = open_to_mark(tmp.path(), settings);
    wait_for_label(&mut harness, "1 to delete · 2 to move");
    let keys_width = |harness: &Harness<'_, App>| -> f32 {
        mark_keys(harness).iter().map(|key| key.rect.width()).sum()
    };
    let named = keys_width(&harness);
    // The narrowest window, to 10 points, where every key has its name.
    let mut width = 1200.0;
    loop {
        assert!(width > 300.0, "the keys keep their names");
        harness.set_size(egui::vec2(width - 10.0, 500.0));
        harness.run();
        if keys_width(&harness) < named - 1.0 {
            break;
        }
        width -= 10.0;
    }
    harness.set_size(egui::vec2(width, 500.0));
    harness.run();
    assert!((keys_width(&harness) - named).abs() < 1.0);
    harness
        .get_by_label_contains("p0001  ·")
        .click_modifiers(egui::Modifiers::COMMAND);
    harness.run();
    harness.get_by_label("1 selected");
    assert!(keys_width(&harness) < named - 1.0, "at {width}");
}

#[test]
fn the_mark_keys_keep_their_names_as_the_count_of_photos_selected_gains_a_digit() {
    let tmp = numbered(12);
    let settings = with_targets(&["./picks", "./family", "./prints"]);
    let mut harness = open_to_mark(tmp.path(), settings);
    press(&mut harness, egui::Key::G);
    let select = |harness: &mut Harness<'_, App>, i: usize| {
        harness
            .get_by_label_contains(&format!("p{i:04}  ·"))
            .click_modifiers(egui::Modifiers::COMMAND);
        harness.run();
    };
    // The last one is at the top, so it shows in the narrow window too.
    for i in 3..12 {
        select(&mut harness, i);
    }
    harness.get_by_label("9 selected");
    let keys_width = |harness: &Harness<'_, App>| -> f32 {
        mark_keys(harness).iter().map(|key| key.rect.width()).sum()
    };
    let named = keys_width(&harness);
    // The narrowest window, to 1 point, where every key has its name.
    let mut width = 1200.0;
    for step in [20.0, 1.0] {
        loop {
            assert!(width > 300.0, "the keys keep their names");
            harness.set_size(egui::vec2(width - step, 700.0));
            harness.run();
            if keys_width(&harness) < named - 1.0 {
                break;
            }
            width -= step;
        }
    }
    harness.set_size(egui::vec2(width, 700.0));
    harness.run();
    select(&mut harness, 0);
    harness.get_by_label("10 selected");
    assert!((keys_width(&harness) - named).abs() < 1.0, "at {width}");
}

#[test]
fn the_lit_marks_name_shows_after_the_last_key_when_the_names_dont_fit() {
    let tmp = four_with_marks();
    // Too many for their names, in a wide window, and too narrow for them.
    for (targets, width) in [(6, 1200.0), (3, 560.0)] {
        let folders = ["./picks", "./b", "./c", "./d", "./e", "./f"];
        let mut settings = with_targets(&folders[..targets]);
        settings.targets[0].name = "A name too long to show in full ".repeat(3);
        let mut harness = open_to_mark(tmp.path(), settings);
        wait_for_label(&mut harness, "1 to delete · 2 to move");
        harness.set_size(egui::vec2(width, 500.0));
        harness.run();
        // The space each photo's name for its mark takes after the last key, with its gap.
        let [delete, long, gone, none] = [0; 4].map(|_| {
            let keys = mark_keys(&harness);
            assert_eq!(keys.len(), targets + 2);
            let after = keys.last().unwrap().rect;
            // The narrow window has no room for the photo's place.
            let place = harness.query_by_label_contains("Photo ");
            let end = place.map_or(width, |place| place.rect().left());
            let after = after.with_min_x(after.right().ceil()).with_max_x(end);
            let pixels = pixels(&mut harness, after);
            press(&mut harness, egui::Key::D);
            let across = after.width() as usize;
            let bright = (pixels.iter().enumerate()).filter(|(_, px)| px[0] > 0x90);
            bright.map(|(i, _)| i % across).max().unwrap_or(0)
        });
        assert_eq!(gone, 0, "it has no target");
        // The widest a name gets is 120.
        assert!((100..=126).contains(&long), "{long} at {width}");
        assert!((20..80).contains(&delete), "{delete} at {width}");
        assert!((20..80).contains(&none), "{none} at {width}");
    }
}

#[test]
fn a_cut_name_after_the_last_mark_key_shows_whole_under_the_mouse() {
    let tmp = numbered(1);
    mark(
        &tmp.path().join("p0000.jpg"),
        cerno_core::Mark::Move("./a".into()),
    );
    let mut settings = with_targets(&["./a", "./b", "./c", "./d", "./e", "./f"]);
    settings.targets[0].name = "A name too long to show in full".into();
    let label = "1 A name too long to show in full";
    let mut harness = open_to_mark(tmp.path(), settings);
    wait_for_label(&mut harness, "1 to move");
    let last = mark_keys(&harness).last().unwrap().rect;
    // One is the key's own.
    assert_eq!(harness.query_all_by_label(label).count(), 1);
    harness.hover_at(last.right_center() + egui::vec2(30.0, 0.0));
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.query_all_by_label(label).count() < 2 {
        assert!(Instant::now() < deadline, "the whole name never showed");
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Settings with these folders as move targets, for the keys from 1 on.
fn with_targets(folders: &[&str]) -> cerno_core::Settings {
    let mut settings = cerno_core::Settings::default();
    for (target, folder) in settings.targets.iter_mut().zip(folders) {
        target.folder = (*folder).into();
    }
    settings
}

/// The window on `folder` with `settings` in use.
fn open_to_mark(folder: &Path, settings: cerno_core::Settings) -> Harness<'static, App> {
    open_with(folder, move |app| app.with_settings(None, settings, None))
}

/// Waits until `read` gives `expected` for the photo whose file is `path`.
fn wait_for_sidecar<T: PartialEq + std::fmt::Debug>(
    path: &Path,
    read: impl Fn(&cerno_core::Photo) -> std::io::Result<T>,
    expected: T,
) {
    let photo = cerno_core::pair([path.to_path_buf()]).remove(0);
    let deadline = Instant::now() + Duration::from_secs(10);
    while read(&photo).unwrap() != expected {
        assert!(Instant::now() < deadline, "{expected:?} was never written");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Waits until the sidecar of the photo whose file is `path` holds `mark`.
fn wait_for_mark(path: &Path, mark: Option<cerno_core::Mark>) {
    wait_for_sidecar(path, cerno_core::read_mark, mark);
}

/// Waits until the sidecar of the photo whose file is `path` holds this orientation.
fn wait_for_orientation(path: &Path, orientation: Option<u16>) {
    wait_for_sidecar(path, cerno_core::read_orientation, orientation);
}

fn move_to(folder: &str) -> Option<cerno_core::Mark> {
    Some(cerno_core::Mark::Move(folder.into()))
}

/// The current photo's picture, in the browser view or full view.
fn the_picture<'a>(harness: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
    query_picture(harness).expect("a picture")
}

/// The logo and the focus point are images too (D-98), so the picture is found by its label.
fn query_picture<'a>(harness: &'a Harness<'_, App>) -> Option<egui_kittest::Node<'a>> {
    let starts = ["Picture of ", "Loading the picture of ", "Can't show "];
    harness.query_by(move |node| {
        let is_picture = |label: String| starts.iter().any(|start| label.starts_with(start));
        node.role() == egui::accesskit::Role::Image && node.label().is_some_and(is_picture)
    })
}

/// The name of the photo in the picture, in the browser view or full view.
fn pictured(harness: &Harness<'_, App>) -> String {
    let picture = the_picture(harness);
    let label = picture.accesskit_node().label().unwrap();
    label.split_whitespace().last().unwrap().to_owned()
}

#[test]
fn u_skips_marked_photos_in_both_layouts_and_in_full_view() {
    for opens in [None, Some(egui::Key::G), Some(egui::Key::Enter)] {
        let tmp = numbered(8);
        for (i, to) in [
            (0, cerno_core::Mark::Delete),
            (2, cerno_core::Mark::Delete),
            (3, cerno_core::Mark::Move("./picks".into())),
            (7, cerno_core::Mark::Delete),
        ] {
            mark(&tmp.path().join(format!("p000{i}.jpg")), to);
        }
        // Its mark can't be read, so it isn't known to be unmarked.
        fs::write(tmp.path().join("p0006.xmp"), b"\xff\xfe").unwrap();
        let mut harness = open(tmp.path());
        if let Some(opens) = opens {
            press(&mut harness, opens);
        }
        let (next, previous) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
        let after = "No unmarked photo after this one.";
        let before = "No unmarked photo before this one.";
        for (modifiers, name, message) in [
            (next, "p0001", None),
            (next, "p0004", None),
            (next, "p0005", None),
            (next, "p0005", Some(after)),
            (previous, "p0004", None),
            (previous, "p0001", None),
            (previous, "p0001", Some(before)),
        ] {
            harness.key_press_modifiers(modifiers, egui::Key::U);
            harness.run();
            assert_eq!(pictured(&harness), name, "{opens:?}");
            if let Some(text) = message {
                assert!(harness.query_by_label(text).is_some(), "{opens:?}: {text}");
            }
        }
        // The mark goes to the photo that U went to, even in the same frame.
        press_in_one_frame(&mut harness, &[(egui::Key::U, next), X]);
        harness.run();
        wait_for_mark(
            &tmp.path().join("p0004.jpg"),
            Some(cerno_core::Mark::Delete),
        );
    }
}

#[test]
fn u_passes_over_photos_that_cant_be_marked() {
    // The .jpg of each pair of names is the duplicate.
    let files = ["a.jpg", "b.jpeg", "b.jpg", "c.jpg", "d.jpeg", "d.jpg"];
    let tmp = shoot(&files.map(|name| (name, 1)));
    let mut harness = open(tmp.path());
    let (next, previous) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    let after = "No unmarked photo after this one.";
    for (modifiers, name, message) in [
        (next, "b", None),
        (next, "c", None),
        (next, "d", None),
        // Only a duplicate is left.
        (next, "d", Some(after)),
        (previous, "c", None),
        (previous, "b", None),
        (previous, "a", None),
    ] {
        harness.key_press_modifiers(modifiers, egui::Key::U);
        harness.run();
        assert_eq!(pictured(&harness), name);
        if let Some(text) = message {
            assert!(harness.query_by_label(text).is_some(), "{text}");
        }
    }
}

#[test]
fn u_with_no_unmarked_photo_left_leaves_a_scrolled_strip_where_it_is() {
    let tmp = numbered(300);
    for i in 1..300 {
        mark(
            &tmp.path().join(format!("p{i:04}.jpg")),
            cerno_core::Mark::Delete,
        );
    }
    let mut harness = open(tmp.path());
    scroll_to_the_end(&mut harness, "p0000  ·");
    press(&mut harness, egui::Key::U);
    harness.get_by_label("No unmarked photo after this one.");
    assert_eq!(pictured(&harness), "p0000");
    assert!(harness.query_by_label_contains("p0000  ·").is_none());
    // One that goes to a photo brings it into view.
    press(&mut harness, egui::Key::End);
    let_pass(&mut harness, 1.0);
    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::U);
    let_pass(&mut harness, 1.0);
    harness.get_by_label_contains("p0000  ·");
}

#[test]
fn u_held_down_keeps_its_way_and_says_only_once_that_none_is_left() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    // The grid doesn't wait for the pictures, which these photos don't have.
    press(&mut harness, egui::Key::G);
    press(&mut harness, egui::Key::End);
    let hold = |harness: &mut Harness<'_, App>, modifiers| {
        harness.event(key(egui::Key::U, true, modifiers));
        harness.run_steps(2);
    };
    hold(&mut harness, egui::Modifiers::SHIFT);
    // Shift is let go first.
    hold(&mut harness, egui::Modifiers::NONE);
    assert_eq!(pictured(&harness), "p0001");
    hold(&mut harness, egui::Modifiers::NONE);
    hold(&mut harness, egui::Modifiers::NONE);
    let message = |harness: &Harness<'_, App>| {
        let message = harness.get_by_label("No unmarked photo before this one.");
        message.accesskit_node().id()
    };
    let first = message(&harness);
    hold(&mut harness, egui::Modifiers::NONE);
    assert_eq!(message(&harness), first, "the same message still shows");
    // Pressed once more with nothing left, let go, and then held the other way, all in one frame.
    harness.event(key(egui::Key::U, false, egui::Modifiers::NONE));
    press(&mut harness, egui::Key::End);
    press_in_one_frame(&mut harness, &[(egui::Key::U, egui::Modifiers::NONE)]);
    let back = key(egui::Key::U, true, egui::Modifiers::SHIFT);
    harness.input_mut().events.push(back);
    harness.run_steps(2);
    assert_eq!(pictured(&harness), "p0002");
    hold(&mut harness, egui::Modifiers::SHIFT);
    assert_eq!(pictured(&harness), "p0001");
    hold(&mut harness, egui::Modifiers::SHIFT);
    // Pressed again, it goes the other way.
    harness.event(key(egui::Key::U, false, egui::Modifiers::NONE));
    press(&mut harness, egui::Key::U);
    assert_eq!(pictured(&harness), "p0001");
    for modifiers in [egui::Modifiers::ALT, egui::Modifiers::COMMAND] {
        harness.key_press_modifiers(modifiers, egui::Key::U);
        harness.run();
        assert_eq!(pictured(&harness), "p0001");
    }
}

/// The names of the sidecars in `folder`.
fn sidecars(folder: &Path) -> Vec<String> {
    let files = fs::read_dir(folder).unwrap();
    let mut names: Vec<_> = files
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.ends_with(".xmp"))
        .collect();
    names.sort();
    names
}

#[test]
fn a_mark_key_marks_the_photo_and_goes_on_to_the_next() {
    for full_view in [false, true] {
        let tmp = numbered(4);
        // A pair, marked through one sidecar.
        fs::write(tmp.path().join("p0000.raf"), b"").unwrap();
        let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks", "~/family"]));
        let file = |i: usize| tmp.path().join(format!("p000{i}.jpg"));
        if full_view {
            enter_full_view(&mut harness);
        }
        press(&mut harness, egui::Key::X);
        press(&mut harness, egui::Key::Num2);
        press(&mut harness, egui::Key::Num1);
        wait_for_mark(&file(0), Some(cerno_core::Mark::Delete));
        wait_for_mark(&file(1), move_to("~/family"));
        wait_for_mark(&file(2), move_to("./picks"));
        assert_eq!(
            sidecars(tmp.path()),
            ["p0000.xmp", "p0001.xmp", "p0002.xmp"]
        );
        // There's no photo after the last one.
        press(&mut harness, egui::Key::X);
        wait_for_mark(&file(3), Some(cerno_core::Mark::Delete));
        if full_view {
            press(&mut harness, egui::Key::Escape);
        }
        harness.get_by_label("p0000  ·  RAF+JPG  ·  marked for delete");
        harness.get_by_label("p0001  ·  JPG only  ·  marked to move to ~/family");
        assert_eq!(pictured(&harness), "p0003");
        assert_eq!(lit_keys(&harness), ["X Delete"]);
        harness.get_by_label("2 to delete · 2 to move");
    }
}

#[test]
fn the_same_key_again_or_0_clears_the_mark_and_stays_on_the_photo() {
    let tmp = numbered(3);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks", "~/family"]));
    let first = tmp.path().join("p0000.jpg");
    let delete = Some(cerno_core::Mark::Delete);
    for (marks, clears, mark) in [
        (egui::Key::X, egui::Key::X, delete),
        (egui::Key::Num2, egui::Key::Num2, move_to("~/family")),
        (egui::Key::Num1, egui::Key::Num0, move_to("./picks")),
    ] {
        press(&mut harness, marks);
        assert_eq!(pictured(&harness), "p0001");
        // Written first, or the wait for no mark would end before the mark is there.
        wait_for_mark(&first, mark);
        press(&mut harness, egui::Key::Home);
        press(&mut harness, clears);
        assert_eq!(pictured(&harness), "p0000");
        wait_for_mark(&first, None);
        assert!(sidecars(tmp.path()).is_empty());
    }
    // Another key's mark takes the place of the one it has.
    press(&mut harness, egui::Key::X);
    press(&mut harness, egui::Key::Home);
    press(&mut harness, egui::Key::Num1);
    assert_eq!(pictured(&harness), "p0001");
    wait_for_mark(&first, move_to("./picks"));
}

#[test]
fn a_mark_stays_on_the_photo_when_settings_say_so() {
    let tmp = numbered(3);
    let settings = cerno_core::Settings {
        go_to_next: false,
        ..Default::default()
    };
    let mut harness = open_to_mark(tmp.path(), settings);
    press(&mut harness, egui::Key::X);
    assert_eq!(pictured(&harness), "p0000");
    assert_eq!(lit_keys(&harness), ["X Delete"]);
}

#[test]
fn a_mark_key_held_down_or_with_a_modifier_marks_no_more_photos() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    // egui counts a second press without a release as a repeat.
    for _ in 0..3 {
        harness.event(key(egui::Key::X, true, egui::Modifiers::NONE));
        harness.run();
    }
    harness.event(key(egui::Key::X, false, egui::Modifiers::NONE));
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::ALT,
        egui::Modifiers::COMMAND,
    ] {
        harness.key_press_modifiers(modifiers, egui::Key::X);
        harness.run();
    }
    assert_eq!(pictured(&harness), "p0001");
    harness.get_by_label("1 to delete");
}

#[test]
fn a_key_whose_target_cant_be_used_says_so_and_marks_nothing() {
    let tmp = numbered(2);
    let settings = with_targets(&["./picks", "picks", "./same", "./same"]);
    let mut harness = open_to_mark(tmp.path(), settings);
    for (key, message) in [
        (
            egui::Key::Num5,
            "Move target 5 isn't set. Press , to open Settings.",
        ),
        (
            egui::Key::Num2,
            "Move target 2 can't be used. Press , to correct it.",
        ),
        (
            egui::Key::Num4,
            "Move target 4 can't be used. Press , to correct it.",
        ),
    ] {
        press(&mut harness, key);
        harness.get_by_label(message);
        assert_eq!(pictured(&harness), "p0000");
    }
    assert!(sidecars(tmp.path()).is_empty());
}

#[test]
fn a_duplicate_says_why_it_cant_be_marked() {
    let tmp = shoot(&[("a.jpeg", 1), ("a.jpg", 2)]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::D);
    // The first by name is the photo, so the .jpg is the duplicate.
    harness.get_by_label("duplicate name, not paired");
    press(&mut harness, egui::Key::X);
    harness.get_by_label_contains("a.jpg can't be marked.");
    harness.get_by_label("duplicate name, not paired");
    assert!(sidecars(tmp.path()).is_empty());
}

#[test]
fn a_view_only_file_shows_but_cant_be_marked_turned_or_cropped() {
    let gif = cerno_test_files::gif(300, 200, &[BLUE, [200, 0, 0]]);
    let png = cerno_test_files::png(300, 200, BLUE);
    let webp = cerno_test_files::webp(300, 200, BLUE);
    let svg = cerno_test_files::svg(300, 200, r#"<path fill="blue" d="M0 0H300V200H0Z"/>"#);
    for (ext, name, file) in [
        ("gif", "GIF", gif),
        ("png", "PNG", png.clone()),
        ("webp", "WebP", webp),
        ("svg", "SVG", svg.into_bytes()),
        ("bmp", "BMP", cerno_test_files::bmp(300, 200, BLUE)),
        (
            "ico",
            "ICO",
            cerno_test_files::ico(&[(0, 0, 32, png.clone())]),
        ),
    ] {
        let tmp = in_order(&[
            (&*format!("0.{ext}"), file),
            ("1.jpg", jpeg(300, 200, BLUE)),
        ]);
        let mut harness = open(tmp.path());
        harness.get_by_label(&format!("0  ·  {name}"));
        assert_eq!(pictured(&harness), "0");
        for (key, done) in [
            (egui::Key::X, "marked"),
            (egui::Key::CloseBracket, "turned"),
            (egui::Key::C, "cropped"),
        ] {
            press(&mut harness, key);
            harness.get_by_label(&format!(
                "0.{ext} can't be {done}. Cerno only shows {name} files, and can't mark, turn, \
                 crop or export them."
            ));
            assert_eq!(pictured(&harness), "0");
        }
        enter_full_view(&mut harness);
        assert_eq!(pictured(&harness), "0");
        assert!(sidecars(tmp.path()).is_empty());
    }
}

#[test]
fn a_gifs_menu_has_its_file() {
    let gif = cerno_test_files::gif(30, 20, &[BLUE]);
    let tmp = in_order(&[("0.gif", gif)]);
    let mut harness = open(tmp.path());
    the_picture(&harness).click_secondary();
    harness.run();
    harness.get_by_label("Show in folder: 0.gif");
}

#[test]
fn the_export_dialog_picks_no_photos_on_a_gif() {
    let gif = cerno_test_files::gif(30, 20, &[BLUE]);
    let tmp = in_order(&[("0.gif", gif), ("1.jpg", jpeg(30, 20, BLUE))]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::E);
    harness.get_by_label("GIF files can't be exported.");
    harness.get_by_label("No photos to export.");
}

#[test]
fn going_to_an_unmarked_photo_passes_over_a_gif() {
    let gif = cerno_test_files::gif(30, 20, &[BLUE]);
    let photo = || jpeg(30, 20, BLUE);
    let tmp = in_order(&[("0.jpg", photo()), ("1.gif", gif), ("2.jpg", photo())]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::U);
    assert_eq!(pictured(&harness), "2");
}

#[test]
fn a_mark_that_cant_be_written_says_why_and_goes_away() {
    let tmp = numbered(2);
    // Not a sidecar that Cerno can edit.
    fs::write(tmp.path().join("p0000.xmp"), b"\xff\xfe").unwrap();
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::X);
    wait_for_label(
        &mut harness,
        "Can't change the mark of p0000: the sidecar isn't UTF-8 text",
    );
    harness.get_by_label("p0000  ·  JPG only");
    assert_eq!(fs::read(tmp.path().join("p0000.xmp")).unwrap(), b"\xff\xfe");
}

#[test]
fn a_mark_shows_over_the_picture_for_a_moment() {
    let photos = ["0.jpg", "1.jpg"].map(|name| (name, jpeg(300, 200, BLUE)));
    for full_view in [false, true] {
        let tmp = in_order(&photos);
        let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
        if full_view {
            enter_full_view(&mut harness);
        }
        wait_for_label(&mut harness, "Picture of 0");
        let picture = the_picture(&harness).rect();
        // Near the pill's left end, clear of the text in it.
        let left = |by: f32| (picture.center().x - by, picture.center().y);
        let middle = left(32.0);
        wait_for_pixels(&mut harness, &[(middle, BLUE)], |_| true);
        for (key, colour, at, text) in [
            (egui::Key::X, look::DELETE, middle, "Delete"),
            (egui::Key::Num1, look::MOVE, middle, "1 Target 1"),
            (egui::Key::Num0, look::CLEARED, left(62.0), "Mark cleared"),
        ] {
            harness.key_press(key);
            harness.step();
            // For a screen reader, which says it at once.
            let is_live = |node: egui_kittest::Node<'_>| {
                node.accesskit_node().live() == egui::accesskit::Live::Polite
            };
            // The browser view's mark key may have the same label.
            assert!(harness.get_all_by_label(text).any(is_live), "{key:?}");
            let image = harness.render().unwrap();
            let shown = image.get_pixel(at.0 as u32, at.1 as u32).0;
            assert_eq!(shown[..3], rgb(colour), "{key:?}, full view: {full_view}");
            let_pass(&mut harness, 1.0);
            assert!(!harness.query_all_by_label(text).any(is_live), "{key:?}");
            wait_for_pixels(&mut harness, &[(at, BLUE)], |_| true);
        }
        // The mark goes from the picture as it's taken back.
        press_in_one_frame(&mut harness, &[X, UNDO]);
        harness.step();
        let image = harness.render().unwrap();
        let shown = image.get_pixel(middle.0 as u32, middle.1 as u32).0;
        assert_eq!(shown[..3], BLUE, "undone, full view: {full_view}");
    }
}

/// Five photos, of which the second and fourth are marked for delete and the third for `./picks`.
fn five_with_marks() -> tempfile::TempDir {
    let tmp = numbered(5);
    for (i, to) in [
        (1, cerno_core::Mark::Delete),
        (2, cerno_core::Mark::Move("./picks".into())),
        (3, cerno_core::Mark::Delete),
    ] {
        mark(&tmp.path().join(format!("p000{i}.jpg")), to);
    }
    tmp
}

/// Picks a filter in the Show section by its label, once it has the count that the label ends with.
fn pick_filter(harness: &mut Harness<'_, App>, label: &str) {
    wait_for_label(harness, label);
    harness.get_by_label(label).click();
    harness.run();
}

/// The names of the thumbnails on screen, in order.
fn cells(harness: &Harness<'_, App>) -> Vec<String> {
    let cells = harness.get_all_by_label_contains("  ·  ");
    let labels = cells.map(|cell| cell.accesskit_node().label().unwrap_or_default());
    let name = |label: String| label.split("  ·  ").next().unwrap().to_owned();
    labels.map(name).collect()
}

#[test]
fn a_filter_shows_its_photos_and_the_bars_name_it() {
    for grid in [false, true] {
        let tmp = five_with_marks();
        let mut settings = with_targets(&["./picks", "~/family"]);
        settings.targets[1].name = "Family".into();
        let mut harness = open_to_mark(tmp.path(), settings);
        if grid {
            press(&mut harness, egui::Key::G);
        }
        assert!(harness.query_by_label_contains("Show: ").is_none());
        pick_filter(&mut harness, "Show Delete, 2 photos");
        assert_eq!(cells(&harness), ["p0001", "p0003"]);
        // In the top bar and the status bar.
        assert_eq!(harness.get_all_by_label("Show: Delete").count(), 2);
        harness.get_by_label("(2 photos)");
        // Keys and full view go only through these.
        assert_eq!(pictured(&harness), "p0001");
        press(&mut harness, egui::Key::D);
        assert_eq!(pictured(&harness), "p0003");
        press(&mut harness, egui::Key::Enter);
        press(&mut harness, egui::Key::A);
        harness.get_by_label("Can't show p0001");
        press(&mut harness, egui::Key::Enter);
        // Another mark changes the counts, and leaves the photo where it is.
        press(&mut harness, egui::Key::Num1);
        assert_eq!(cells(&harness), ["p0001", "p0003"]);
        harness.get_by_label("Show Delete, 1 photo");
        pick_filter(&mut harness, "Show 1 Target 1, 2 photos");
        assert_eq!(cells(&harness), ["p0001", "p0002"]);
        assert_eq!(harness.get_all_by_label("Show: 1 Target 1").count(), 2);
        pick_filter(&mut harness, "Show Unmarked, 2 photos");
        assert_eq!(cells(&harness), ["p0000", "p0004"]);
        // None of them has this mark. The filters stay where they were.
        let all = harness.get_by_label("Show All, 5 photos").rect();
        pick_filter(&mut harness, "Show 2 Family, 0 photos");
        harness.get_by_label(
            "No photos here are marked for 2 Family. Pick All under Show to see every photo.",
        );
        assert_eq!(harness.get_by_label("Show All, 5 photos").rect(), all);
        press(&mut harness, egui::Key::Enter);
        harness.get_by_label_contains("No photos here are marked for 2 Family.");
        press(&mut harness, egui::Key::Enter);
        pick_filter(&mut harness, "Show All, 5 photos");
        assert_eq!(cells(&harness).len(), 5);
        assert!(harness.query_by_label_contains("Show: ").is_none());
    }
}

#[test]
fn the_current_filter_has_a_blue_bar_and_its_marks_colour() {
    let tmp = five_with_marks();
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    pick_filter(&mut harness, "Show Delete, 2 photos");
    // The mouse lights the row it's on.
    harness.hover_at(egui::pos2(600.0, 300.0));
    harness.run();
    for (label, on, mark) in [
        ("Show Delete, 2 photos", true, Some(look::DELETE)),
        ("Show 1 Target 1, 1 photo", false, Some(look::MOVE)),
        ("Show Unmarked, 2 photos", false, None),
    ] {
        let row = harness.get_by_label(label).rect();
        let bar = row.with_min_x(0.0).with_max_x(3.0);
        let blue = count_pixels(&mut harness, bar, rgb(look::HERE));
        assert_eq!(blue > 60, on, "{label}: {blue} blue pixels");
        for colour in [look::DELETE, look::MOVE] {
            let found = count_pixels(&mut harness, row, rgb(colour)) > 100;
            assert_eq!(found, mark == Some(colour), "{label}: {colour:?}");
        }
    }
}

#[test]
fn the_filters_stay_in_view_and_scroll_only_in_a_short_window() {
    let names: Vec<_> = (0..60).map(|i| format!("z{i:02}/q.jpg")).collect();
    let files: Vec<_> = names.iter().map(|name| (name.as_str(), 0)).collect();
    let tmp = shoot(&files);
    let folders = ["a", "b", "c", "d", "e", "f", "g", "h", "i"].map(|name| format!("./{name}"));
    let mut harness = open_to_mark(tmp.path(), with_targets(&folders.each_ref().map(|f| &**f)));
    // More folders than fit, and nine targets.
    for (height, all_fit) in [(700.0, true), (300.0, false)] {
        harness.set_size(egui::vec2(1000.0, height));
        harness.run();
        let status = harness.get_by_label("in z00").rect().top();
        let last = harness.query_by_label("Show 9 Target 9, 0 photos");
        let fits = last.is_some_and(|row| row.rect().bottom() <= status);
        assert_eq!(fits, all_fit, "{height}");
        let first = harness.get_by_label("Show All, 60 photos").rect();
        assert!(first.bottom() <= status, "{first:?}");
    }
    // Tab goes on to the last filter, which scrolls into view.
    let mut tabs = 0;
    loop {
        harness.key_press(egui::Key::Tab);
        harness.run();
        if let Some(last) = harness.query_by_label("Show 9 Target 9, 0 photos")
            && last.is_focused()
        {
            let status = harness.get_by_label("in z00").rect().top();
            assert!(last.rect().bottom() <= status, "{:?}", last.rect());
            break;
        }
        tabs += 1;
        assert!(tabs < 100, "Tab never came to the last filter");
    }
    harness.key_press(egui::Key::Space);
    harness.run();
    harness.get_by_label_contains("No photos here are marked for 9 Target 9.");
    // Too short for a single filter, and then for anything.
    for height in [120.0, 60.0, 10.0] {
        harness.set_size(egui::vec2(1000.0, height));
        harness.run();
        assert!(harness.query_by_label("Show All, 60 photos").is_none());
    }
}

#[test]
fn a_long_target_name_leaves_the_count_and_the_status_in_view() {
    let tmp = five_with_marks();
    let mut settings = with_targets(&["./picks"]);
    settings.targets[0].name = "The best ones of the whole trip, to print for the family".into();
    let mut harness = open_to_mark(tmp.path(), settings.clone());
    let name = format!("1 {}", settings.targets[0].name);
    pick_filter(&mut harness, &format!("Show {name}, 1 photo"));
    harness.set_size(egui::vec2(700.0, 500.0));
    harness.run();
    let named: Vec<_> = harness
        .get_all_by_label_contains("Show: 1 The best")
        .map(|text| text.rect())
        .collect();
    assert_eq!(named.len(), 2);
    for rect in named {
        assert!(rect.right() < 700.0 && rect.width() <= 200.0, "{rect:?}");
    }
    let height = 500.0;
    for (width, keys) in [(1200.0, 3), (700.0, 3), (400.0, 1), (330.0, 1)] {
        harness.set_size(egui::vec2(width, height));
        harness.run();
        // A narrow top bar shows the count without its word.
        let count = if width > 1000.0 { "(1 photo)" } else { "(1)" };
        let count = harness.get_by_label(count).rect();
        assert!(count.right() < width, "{count:?}");
        // In the status bar, the name gives way to the counts and the mark keys.
        let shown = harness.get_all_by_label_contains("Show: 1 The best");
        let name = (shown.map(|text| text.rect())).find(|rect| rect.top() > height / 2.0);
        let counts = harness.get_by_label("1 to move").rect();
        let shown = mark_keys(&harness);
        assert_eq!(shown.len(), keys, "at {width}");
        let name = name.unwrap();
        assert!(name.left() >= 0.0, "at {width}: {name:?}");
        assert!(name.right() <= counts.left(), "at {width}: {name:?}");
        assert!(counts.right() <= shown[0].rect.left(), "at {width}");
        assert!(shown[keys - 1].rect.right() <= width, "at {width}");
    }
    harness.set_size(egui::vec2(700.0, height));
    harness.run();
    // The whole name shows under the mouse.
    assert!(harness.query_by_label(&settings.targets[0].name).is_none());
    harness
        .get_by_label(&format!("Show {name}, 1 photo"))
        .hover();
    let_pass(&mut harness, 1.0);
    harness.get_by_label(&settings.targets[0].name);
}

/// A key, and what's held down with it.
type Pressed = (egui::Key, egui::Modifiers);
const X: Pressed = (egui::Key::X, egui::Modifiers::NONE);
const D: Pressed = (egui::Key::D, egui::Modifiers::NONE);
const UNDO: Pressed = (egui::Key::Z, egui::Modifiers::COMMAND);
const SHIFT_Z: Pressed = (egui::Key::Z, egui::Modifiers::SHIFT);

/// Presses the keys and lets them go, all in the next frame. The harness gives each event sent the
/// other way a frame of its own.
fn press_in_one_frame(harness: &mut Harness<'_, App>, keys: &[Pressed]) {
    for (pressed, modifiers) in keys {
        for down in [true, false] {
            let event = key(*pressed, down, *modifiers);
            harness.input_mut().events.push(event);
        }
    }
}

fn press_undo(harness: &mut Harness<'_, App>) {
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    harness.run();
}

#[test]
fn undo_takes_back_the_last_marks_and_goes_back_to_their_photos() {
    for full_view in [false, true] {
        let tmp = numbered(4);
        mark(&tmp.path().join("p0001.jpg"), cerno_core::Mark::Delete);
        let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
        if full_view {
            enter_full_view(&mut harness);
        }
        for key in [egui::Key::X, egui::Key::Num1, egui::Key::X, egui::Key::Home] {
            press(&mut harness, key);
        }
        // Written first, or a wait for no mark would end before the mark is there.
        let delete = Some(cerno_core::Mark::Delete);
        for (i, mark) in [(0, delete.clone()), (1, move_to("./picks")), (2, delete)] {
            wait_for_mark(&tmp.path().join(format!("p000{i}.jpg")), mark);
        }
        for (i, before) in [(2, None), (1, Some(cerno_core::Mark::Delete)), (0, None)] {
            press_undo(&mut harness);
            harness.get_by_label("Mark undone.");
            let picture = the_picture(&harness);
            let picture = picture.accesskit_node().label().unwrap();
            assert!(picture.ends_with(&format!("p000{i}")), "{picture}");
            wait_for_mark(&tmp.path().join(format!("p000{i}.jpg")), before);
        }
        press_undo(&mut harness);
        harness.get_by_label("Nothing to undo.");
        assert_eq!(sidecars(tmp.path()), ["p0001.xmp"]);
    }
}

#[test]
fn undo_goes_to_the_photos_folder_when_its_not_in_view() {
    let tmp = shoot(&[("x/a.jpg", 1), ("x/b.jpg", 2), ("y/c.jpg", 3)]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::D);
    press(&mut harness, egui::Key::X);
    harness.get_by_label("y").click();
    harness.run();
    assert_eq!(pictured(&harness), "c");
    let marked = tmp.path().join("x/b.jpg");
    wait_for_mark(&marked, Some(cerno_core::Mark::Delete));
    press_undo(&mut harness);
    assert_eq!(pictured(&harness), "b");
    harness.get_by_label("a  ·  JPG only");
    assert!(harness.query_by_label("c  ·  JPG only").is_none());
    wait_for_mark(&marked, None);
}

#[test]
fn undo_brings_the_photo_and_its_folder_into_view() {
    let names: Vec<_> = (0..200).map(|i| format!("a/deep/p{i:03}.jpg")).collect();
    let mut files: Vec<_> = (names.iter().zip(1..))
        .map(|(n, i)| (n.as_str(), i))
        .collect();
    let others: Vec<_> = (0..60).map(|i| format!("z{i:02}/q.jpg")).collect();
    files.extend(others.iter().map(|name| (name.as_str(), 0)));
    for grid in [false, true] {
        let tmp = shoot(&files);
        let mut harness = open(tmp.path());
        if grid {
            press(&mut harness, egui::Key::G);
        }
        press(&mut harness, egui::Key::End);
        press(&mut harness, egui::Key::X);
        assert!(
            harness.query_by_label("deep").is_none(),
            "its parent is closed"
        );
        harness.get_by_label("z00").click();
        harness.run();
        assert_eq!(pictured(&harness), "q");
        press_undo(&mut harness);
        harness.run();
        assert_eq!(pictured(&harness), "p199");
        // Only the cells in view have a label.
        harness.get_by_label("p199  ·  JPG only");
        assert!(harness.query_by_label("p000  ·  JPG only").is_none());
        harness.get_by_label("deep");
    }
}

#[test]
fn keys_right_after_an_undo_act_on_the_folder_it_went_to() {
    let tmp = shoot(&[
        ("x/a.jpg", 1),
        ("x/b.jpg", 2),
        ("y/c.jpg", 3),
        ("y/d.jpg", 4),
    ]);
    let mut harness = open(tmp.path());
    // Marks c, then a, and shows y again.
    press(&mut harness, egui::Key::End);
    press(&mut harness, egui::Key::A);
    press(&mut harness, egui::Key::X);
    press(&mut harness, egui::Key::Home);
    press(&mut harness, egui::Key::X);
    harness.get_by_label("y").click();
    harness.run();
    assert_eq!(pictured(&harness), "c");
    assert_eq!(lit_keys(&harness), ["X Delete"]);
    press_in_one_frame(&mut harness, &[UNDO, D]);
    harness.run();
    assert_eq!(pictured(&harness), "b");
    press_undo(&mut harness);
    assert_eq!(pictured(&harness), "c");
    harness.get_by_label("d  ·  JPG only");

    press(&mut harness, egui::Key::X);
    harness.get_by_label("x").click();
    harness.run();
    press(&mut harness, egui::Key::X);
    harness.get_by_label("y").click();
    harness.run();
    press_in_one_frame(&mut harness, &[UNDO, UNDO]);
    harness.run();
    assert_eq!(pictured(&harness), "c");
    harness.get_by_label("d  ·  JPG only");
}

#[test]
fn opening_another_folder_leaves_nothing_to_undo() {
    let (first, second) = (numbered(2), numbered(2));
    let mut harness = open(first.path());
    press(&mut harness, egui::Key::X);
    harness.state_mut().open(second.path().to_path_buf());
    wait_for_label(&mut harness, "Can't show p0000");
    press_undo(&mut harness);
    harness.get_by_label("Nothing to undo.");
    wait_for_mark(
        &first.path().join("p0000.jpg"),
        Some(cerno_core::Mark::Delete),
    );
}

#[test]
fn clearing_a_mark_that_cant_be_read_says_why() {
    let tmp = numbered(2);
    fs::write(tmp.path().join("p0000.xmp"), b"\xff\xfe").unwrap();
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::Num0);
    harness.get_by_label("Can't read the mark of p0000: the sidecar isn't UTF-8 text");
    // Nothing to say about a photo with no mark.
    press(&mut harness, egui::Key::D);
    press(&mut harness, egui::Key::Num0);
    assert!(
        harness
            .query_by_label_contains("the mark of p0001")
            .is_none()
    );
}

#[test]
fn a_target_typed_another_way_still_clears_its_marks() {
    let tmp = numbered(2);
    let first = tmp.path().join("p0000.jpg");
    mark(&first, cerno_core::Mark::Move("./picks".into()));
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks/"]));
    press(&mut harness, egui::Key::Num1);
    assert_eq!(pictured(&harness), "p0000");
    wait_for_mark(&first, None);
}

/// A key as a keyboard sends it: what it types, and where it sits on a US keyboard.
fn typed(types: egui::Key, sits: egui::Key, pressed: bool, shift: bool) -> egui::Event {
    egui::Event::Key {
        key: types,
        physical_key: Some(sits),
        pressed,
        repeat: false,
        modifiers: if shift {
            egui::Modifiers::SHIFT
        } else {
            egui::Modifiers::NONE
        },
    }
}

#[test]
fn a_digit_let_go_with_shift_down_works_the_next_time() {
    use egui::Key::{Exclamationmark, Num1, Num4, Quote};
    // On a US keyboard, and on a French one, where 4 types a ' without Shift.
    for (sits, plain, shifted) in [(Num1, Num1, Exclamationmark), (Num4, Quote, Num4)] {
        let tmp = numbered(4);
        let targets = with_targets(&["./1", "./2", "./3", "./4"]);
        let mut harness = open_to_mark(tmp.path(), targets);
        for next in ["p0001", "p0002"] {
            harness.event(typed(plain, sits, true, false));
            harness.run();
            assert_eq!(pictured(&harness), next);
            // Held down, it marks no more.
            harness.event(typed(plain, sits, true, false));
            harness.run();
            assert_eq!(pictured(&harness), next);
            harness.event(typed(shifted, sits, false, true));
            harness.run();
        }
    }
}

#[test]
fn letting_go_of_a_digit_leaves_another_one_held() {
    use egui::Key::{Num1, Num4, Quote};
    let tmp = numbered(5);
    let targets = with_targets(&["./1", "./2", "./3", "./4"]);
    let mut harness = open_to_mark(tmp.path(), targets);
    // On a French keyboard, where 4 types a ' without Shift.
    for (types, sits, pressed) in [
        (Quote, Num4, true),
        (Num1, Num1, true),
        (Num1, Num1, false),
        // The 4 repeats.
        (Quote, Num4, true),
        (Quote, Num4, true),
    ] {
        harness.event(typed(types, sits, pressed, false));
        harness.run();
    }
    assert_eq!(pictured(&harness), "p0002");
    harness.get_by_label("2 to move");
}

#[test]
fn the_number_pad_without_num_lock_marks_nothing() {
    let tmp = numbered(3);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    harness.event(typed(egui::Key::End, egui::Key::Num1, true, false));
    harness.run();
    assert_eq!(pictured(&harness), "p0002");
    assert!(harness.query_by_label_contains("to move").is_none());
}

#[test]
fn the_mark_keys_do_nothing_while_a_dialog_is_open() {
    let tmp = numbered(2);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    for (opens, label) in DIALOGS {
        press(&mut harness, opens);
        harness.get_by_label(label);
        for key in [egui::Key::X, egui::Key::Num1, egui::Key::Num2] {
            press(&mut harness, key);
        }
        press_undo(&mut harness);
        assert!(harness.query_by_label("Nothing to undo.").is_none());
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label(label).is_none());
        assert_eq!(pictured(&harness), "p0000");
    }
    assert!(sidecars(tmp.path()).is_empty());
}

#[test]
fn the_mark_keys_do_nothing_while_a_photos_menu_is_open() {
    let tmp = numbered(2);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./picks"]));
    the_picture(&harness).click_secondary();
    harness.run();
    for key in [egui::Key::X, egui::Key::Num1, egui::Key::Num2] {
        press(&mut harness, key);
        harness.get_by_label("Show in folder: p0000.jpg");
    }
    press_undo(&mut harness);
    assert!(harness.query_by_label("Nothing to undo.").is_none());
    press(&mut harness, egui::Key::Escape);
    assert_eq!(pictured(&harness), "p0000");
    assert!(sidecars(tmp.path()).is_empty());
    // With the menu closed, they mark again.
    press(&mut harness, egui::Key::X);
    wait_for_mark(
        &tmp.path().join("p0000.jpg"),
        Some(cerno_core::Mark::Delete),
    );
}

/// Photos in two subfolders and in the folder itself. Some are in bursts, one is a duplicate, and two
/// have a mark that no target is set for.
fn mixed_notes() -> tempfile::TempDir {
    let tmp = in_order(&[
        ("day1/a.jpg", frame(1)),
        ("day1/b.jpg", frame(2)),
        ("day1/c.jpg", frame(0)),
        ("the second day/d.jpg", frame(1)),
        ("the second day/e.jpg", frame(2)),
        ("the second day/f.jpeg", frame(0)),
        ("the second day/f.jpg", frame(0)),
        ("g.jpg", frame(1)),
        ("h.jpg", frame(2)),
        ("i.jpg", frame(0)),
        ("j.jpeg", frame(0)),
        ("j.jpg", frame(0)),
    ]);
    for name in ["day1/b.jpg", "h.jpg"] {
        let gone = cerno_core::Mark::Move("./gone".into());
        mark(&tmp.path().join(name), gone);
    }
    tmp
}

/// The texts in the status bar and where they are, from the left. Each is whole even where it's drawn cut
/// short. A photo's cell and the shot details are above it.
fn status_texts(harness: &Harness<'_, App>) -> Vec<(String, egui::Rect)> {
    let bar = harness.get_by_label_contains("Photo ").rect().y_range();
    let mut texts: Vec<_> = (harness.query_all_by_role(egui::accesskit::Role::Label))
        .filter(|node| bar.contains(node.rect().center().y))
        .filter_map(|node| {
            let text = node.accesskit_node().value()?;
            (!text.is_empty()).then(|| (text, node.rect()))
        })
        .collect();
    texts.sort_by(|a, b| a.1.left().total_cmp(&b.1.left()));
    texts
}

#[test]
fn stepping_moves_nothing_in_the_status_bar_that_shows_for_both_photos() {
    let tmp = mixed_notes();
    let [narrowest, height] = cerno_app::app::MIN_SIZE;
    for width in [1400.0, 1000.0, narrowest] {
        let mut harness = open_to_mark(tmp.path(), with_targets(&["./a", "./b"]));
        harness.set_size(egui::vec2(width, height));
        harness.run();
        wait_for_label(&mut harness, "2 to move");
        wait_for_label(&mut harness, "Burst 1 of 2");
        // What a text says about the photo, whichever photo that is.
        let kinds = [
            "in ",
            "Burst ",
            "duplicate",
            "marked to move",
            "Photo ",
            "2 to",
        ];
        let mut seen: Vec<(&str, f32)> = Vec::new();
        for _ in 0..harness.state().rows().len() {
            for (text, rect) in status_texts(&harness) {
                let left = rect.left();
                assert!(rect.width() >= LEAST_NOTE, "{text:?} at {width}: {rect}");
                let kind = kinds.into_iter().find(|kind| text.starts_with(kind));
                let kind = kind.unwrap_or_else(|| panic!("{text:?} at {width}"));
                match seen.iter().find(|(other, _)| *other == kind) {
                    Some((_, before)) => assert_eq!(left, *before, "{text:?} at {width}"),
                    None => seen.push((kind, left)),
                }
            }
            press(&mut harness, egui::Key::D);
        }
        assert_eq!(seen.len(), kinds.len(), "{seen:?} at {width}");
    }
}

/// The least width of a note that still says something when it's cut short.
const LEAST_NOTE: f32 = 20.0;

#[test]
fn a_subfolder_with_no_note_after_it_has_the_whole_line() {
    let subfolder = "2026-12-14 a trip to the coast";
    let tmp = shoot(&[(&format!("{subfolder}/a.jpg"), 1)]);
    let gone = cerno_core::Mark::Delete;
    mark(&tmp.path().join(subfolder).join("a.jpg"), gone);
    let mut harness = open_to_mark(tmp.path(), with_targets(&["./a", "./b"]));
    let note = format!("in {subfolder}");
    wait_for_label(&mut harness, "1 to delete");
    let whole = harness.get_by_label(&note).rect().width();
    let mut is_cut = false;
    for width in (360..=1200).step_by(20).map(|width| width as f32) {
        harness.set_size(egui::vec2(width, 480.0));
        harness.run();
        let Some(shown) = harness.query_by_label(&note).map(|note| note.rect()) else {
            continue;
        };
        let end = harness.get_by_label("1 to delete").rect().left();
        // A cut text ends within a letter or two of its room.
        let has_line = (shown.width() - whole).abs() < 0.5 || end - shown.right() < 30.0;
        assert!(has_line, "at {width}: {shown}, up to {end}");
        is_cut |= shown.width() < whole - 0.5;
    }
    assert!(is_cut, "it's never cut short");
}

#[test]
fn keys_without_names_leave_room_for_the_photos_notes() {
    let tmp = tempfile::tempdir().unwrap();
    let day = tmp.path().join("day1");
    fs::create_dir(&day).unwrap();
    for i in 0..300 {
        fs::write(day.join(format!("p{i:04}.jpg")), []).unwrap();
    }
    for name in ["z.jpeg", "z.jpg"] {
        fs::write(day.join(name), []).unwrap();
    }
    mark(&day.join("p0000.jpg"), cerno_core::Mark::Delete);
    mark(&day.join("p0001.jpg"), cerno_core::Mark::Move("./1".into()));
    let nine = [
        "./1", "./2", "./3", "./4", "./5", "./6", "./7", "./8", "./9",
    ];
    let mut harness = open_to_mark(tmp.path(), with_targets(&nine));
    wait_for_label(&mut harness, "1 to delete · 1 to move");
    press(&mut harness, egui::Key::End);
    let [narrowest, height] = cerno_app::app::MIN_SIZE;
    for width in [narrowest, 760.0, 800.0, 840.0, 880.0, 1000.0] {
        harness.set_size(egui::vec2(width, height));
        harness.run();
        assert!(place(&harness).is_some(), "at {width}");
        let texts = status_texts(&harness);
        for (note, (text, rect)) in ["in day1", "duplicate name"].into_iter().zip(&texts) {
            assert!(text.starts_with(note), "{texts:?} at {width}");
            assert!(rect.width() >= LEAST_NOTE, "{text:?} at {width}: {rect}");
        }
    }
}

#[test]
fn a_long_subfolder_leaves_room_for_the_note_after_it() {
    let picture = || jpeg(60, 40, [90; 3]);
    let folder = "a trip with a very long name ".repeat(5);
    let folder = folder.trim_end();
    let [first, other, marked] =
        ["a.jpeg", "a.jpg", "b.jpg"].map(|name| format!("{folder}/{name}"));
    let tmp = in_order(&[
        (first.as_str(), picture()),
        (other.as_str(), picture()),
        (marked.as_str(), picture()),
    ]);
    let gone = cerno_core::Mark::Move("./gone".into());
    mark(&tmp.path().join(&marked), gone);
    let nine = [
        "./1", "./2", "./3", "./4", "./5", "./6", "./7", "./8", "./9",
    ];
    let [narrowest, height] = cerno_app::app::MIN_SIZE;
    for width in [1200.0, narrowest] {
        let mut harness = open_to_mark(tmp.path(), with_targets(&nine));
        harness.set_size(egui::vec2(width, height));
        harness.run();
        wait_for_label(&mut harness, "1 to move");
        let mut seen = [false; 2];
        for _ in 0..harness.state().rows().len() {
            let texts = status_texts(&harness);
            assert!(texts[0].0.starts_with("in a trip"), "{texts:?} at {width}");
            for (text, rect) in &texts[..2] {
                assert!(rect.width() >= LEAST_NOTE, "{text:?} at {width}: {rect}");
            }
            for (seen, note) in seen.iter_mut().zip(["duplicate", "marked to move"]) {
                *seen |= texts[1].0.starts_with(note);
            }
            press(&mut harness, egui::Key::D);
        }
        assert_eq!(seen, [true; 2], "at {width}");
    }
}

/// A small JPEG whose EXIF has this exposure: the shutter speed, the aperture in tenths and the ISO.
fn exposed_jpeg(shutter: (u32, u32), tenths: u32, iso: u16) -> Vec<u8> {
    let rational = |num, denom| Value::Rational(vec![Rational { num, denom }]);
    let fields = vec![
        (Tag::ExposureTime, rational(shutter.0, shutter.1)),
        (Tag::FNumber, rational(tenths, 10)),
        (Tag::PhotographicSensitivity, Value::Short(vec![iso])),
        (Tag::FocalLength, rational(23, 1)),
    ];
    with_exif(&jpeg(60, 40, [90; 3]), fields)
}

/// `jpeg` with an EXIF block holding these fields.
fn with_exif(jpeg: &[u8], fields: Vec<(Tag, Value)>) -> Vec<u8> {
    let field = |(tag, value)| Field {
        tag,
        ifd_num: In::PRIMARY,
        value,
    };
    let fields: Vec<Field> = fields.into_iter().map(field).collect();
    let mut writer = Writer::new();
    for field in &fields {
        writer.push_field(field);
    }
    let mut tiff = std::io::Cursor::new(Vec::new());
    writer.write(&mut tiff, false).unwrap();
    let segment = [b"Exif\0\0".as_slice(), tiff.get_ref()].concat();
    let length = (segment.len() as u16 + 2).to_be_bytes();
    [&jpeg[..2], &[0xFF, 0xE1], &length, &segment, &jpeg[2..]].concat()
}

#[test]
fn the_status_bar_has_no_name_or_exposure_and_i_leaves_the_name_to_screen_readers() {
    let tmp = exposed_then_plain();
    for grid in [false, true] {
        let mut harness = open(tmp.path());
        if grid {
            press(&mut harness, egui::Key::G);
        }
        wait_for_overlay(&mut harness, "a, 1/250 s, f/2.8, ISO 400");
        for name in ["a", "b"] {
            let place = place(&harness).unwrap();
            let texts = status_texts(&harness).into_iter().map(|(text, _)| text);
            assert_eq!(texts.collect::<Vec<_>>(), [format!("Photo {place}")]);
            press(&mut harness, egui::Key::I);
            assert!(!overlay_shows(&harness));
            assert!(harness.query_by_label_contains("ISO").is_none());
            // The picture and the thumbnail still say which photo is current.
            assert_eq!(pictured(&harness), name);
            let cell = format!("{name}  ·  JPG only");
            let current = harness.get_by_label(&cell).accesskit_node().toggled();
            assert_eq!(current, Some(egui::accesskit::Toggled::True), "{name}");
            press(&mut harness, egui::Key::I);
            press(&mut harness, egui::Key::D);
        }
    }
}

#[test]
fn a_long_status_is_cut_short_before_the_counts() {
    let subfolder = "a folder with quite a long name";
    let tmp = shoot(&[(&format!("{subfolder}/a.jpg"), 1)]);
    mark(
        &tmp.path().join(subfolder).join("a.jpg"),
        cerno_core::Mark::Delete,
    );
    let mut harness = open(tmp.path());
    let status = format!("in {subfolder}");
    wait_for_label(&mut harness, &status);
    let whole = harness.get_by_label(&status).rect().width();
    wait_for_label(&mut harness, "1 to delete");
    harness.set_size(egui::vec2(320.0, 300.0));
    harness.run();
    let (photo, counts) = (
        harness.get_by_label(&status).rect(),
        harness.get_by_label("1 to delete").rect(),
    );
    assert!(photo.width() < whole, "it isn't cut short");
    assert!(photo.right() <= counts.left(), "{photo:?} meets {counts:?}");
    assert!(counts.right() <= 320.0, "{counts:?}");
}

#[test]
fn the_picked_folders_name_is_bold() {
    let tmp = shoot(&[("a.jpg", 1), ("morning/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    let width = |harness: &Harness<'_, App>| harness.get_by_label("morning").rect().width();
    let regular = width(&harness);
    harness.get_by_label("morning").click();
    harness.run();
    assert!(width(&harness) > regular + 1.0);
}

#[test]
fn the_counts_cover_only_the_photos_in_view() {
    let tmp = shoot(&[("a.jpg", 1), ("x/b.jpg", 2), ("x/c.jpg", 3)]);
    mark(&tmp.path().join("a.jpg"), cerno_core::Mark::Delete);
    mark(&tmp.path().join("x/b.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "2 to delete");
    harness.get_by_label("x").click();
    harness.run();
    wait_for_label(&mut harness, "1 to delete");
}

#[test]
fn a_photo_marked_for_delete_shows_dimmed_with_a_red_dot() {
    let tmp = tempfile::tempdir().unwrap();
    for (name, minute, w, h) in [
        ("keep.jpg", 1u64, 300, 200),
        ("drop.jpg", 2, 300, 200),
        ("tall.jpg", 3, 200, 300),
    ] {
        let path = tmp.path().join(name);
        fs::write(&path, jpeg(w, h, [220, 0, 0])).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * minute);
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    mark(&tmp.path().join("drop.jpg"), cerno_core::Mark::Delete);
    mark(&tmp.path().join("tall.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "drop  ·  JPG only  ·  marked for delete");
    wait_for_label(&mut harness, "tall  ·  JPG only  ·  marked for delete");
    let [keep, drop, tall] =
        ["keep  ·", "drop  ·", "tall  ·"].map(|label| thumbnail(&harness, label));
    // The dot sits in the box's top right corner, so the left of the box is photo.
    let at = |rect: egui::Rect, x: f32, y: f32| (rect.min.x + x, rect.min.y + y);
    let checks = [
        (at(keep, 20.0, 60.0), [220, 0, 0]),
        // 220 × 100 / 255 ≈ 86.
        (at(drop, 20.0, 60.0), [86, 0, 0]),
    ];
    wait_for_pixels(&mut harness, &checks, |near| {
        // The dot is drawn on the marked photo only, in its own colour, on the photo's own
        // corner. The portrait photo is about 61 wide in the middle of its box, so its corner
        // is about 100 in.
        !near(at(drop, 126.0, 12.0), [86, 0, 0])
            && near(at(keep, 126.0, 12.0), [220, 0, 0])
            // Its white ring, 9 to 10.5 points under its middle.
            && [20.0, 20.5, 21.0].iter().any(|&y| near(at(drop, 127.0, y), [255, 255, 255]))
            && !near(at(tall, 88.0, 12.0), [86, 0, 0])
            && near(at(tall, 69.0, 60.0), [86, 0, 0])
    });
}

#[test]
fn the_current_photo_has_a_blue_outline_with_a_gap_around_the_photo() {
    let tmp = in_order(&[
        ("a.jpg", jpeg(200, 300, RED)),
        ("b.jpg", jpeg(200, 300, RED)),
    ]);
    let mut harness = open(tmp.path());
    let (blue, film) = (rgb(look::HERE), rgb(look::FILM));
    for (key, on, off) in [
        (egui::Key::Home, "a  ·", "b  ·"),
        (egui::Key::End, "b  ·", "a  ·"),
    ] {
        harness.key_press(key);
        harness.run();
        let middle = |label: &str| thumbnail(&harness, label).center();
        let (on, off) = (middle(on), middle(off));
        // The portrait photo is 92 high and 61.3 wide, in the middle of its box. The gap is 1
        // point across and the outline 3.
        let checks = [
            ((on.x, on.y - 43.0), RED),
            ((on.x, on.y - 48.5), blue),
            ((on.x, on.y + 48.5), blue),
            ((on.x - 33.0, on.y), blue),
            ((on.x + 33.0, on.y), blue),
            ((on.x, on.y - 46.5), film),
            ((off.x - 33.0, off.y), film),
        ];
        wait_for_pixels(&mut harness, &checks, |_| true);
    }
}

#[test]
fn a_selected_photo_has_a_white_outline_and_the_current_one_shows_both() {
    let tmp = in_order(&[
        ("a.jpg", jpeg(300, 200, RED)),
        ("b.jpg", jpeg(300, 200, RED)),
        ("c.jpg", jpeg(300, 200, RED)),
    ]);
    let mut harness = open(tmp.path());
    for label in ["a  ·", "b  ·"] {
        harness
            .get_by_label_contains(label)
            .click_modifiers(egui::Modifiers::COMMAND);
        harness.run();
    }
    let (blue, white, film) = (rgb(look::HERE), [255, 255, 255], rgb(look::FILM));
    // In the strip, then the grid.
    for _ in 0..2 {
        // The landscape photo fills its box. The gap is 1 point across. The current photo's blue is
        // 2 points across with 1 point of white outside it, and a selected photo's white is 2
        // points across.
        let photo = |label: &str| thumbnail(&harness, label);
        let (both, selected, neither) = (photo("a  ·"), photo("b  ·"), photo("c  ·"));
        let at = |photo: egui::Rect, out: f32| [photo.right() + out, photo.left() - out];
        let mut checks = vec![((both.right() + 0.5, both.center().y), film)];
        for (photo, out, colour) in [
            (both, 2.5, blue),
            (both, 3.5, white),
            (selected, 2.5, white),
            (selected, 3.5, film),
            (neither, 2.5, film),
        ] {
            checks.extend(at(photo, out).map(|x| ((x, photo.center().y), colour)));
        }
        wait_for_pixels(&mut harness, &checks, |_| true);
        // Screen readers say which photos are selected.
        let label = |name: &str| {
            let label = format!("{name}  ·");
            let node = harness.get_by_label_contains(&label);
            node.accesskit_node().label().unwrap_or_default()
        };
        assert!(label("a").ends_with("  ·  Selected"));
        assert!(label("b").ends_with("  ·  Selected"));
        assert!(!label("c").contains("Selected"));
        press(&mut harness, egui::Key::G);
    }
}

/// The box in the strip or the grid that holds the thumbnail of the photo with `label`.
fn thumbnail(harness: &Harness<'_, App>, label: &str) -> egui::Rect {
    let cell = harness.get_by_label_contains(label).rect();
    // Without the line under it. Its shape is 3:2.
    let width = cell.width() - 8.0;
    let size = egui::vec2(width, width / 1.5);
    egui::Rect::from_min_size(cell.min + egui::vec2(4.0, 4.0), size)
}

/// The line under the thumbnail of the photo with `label`.
fn line_under(harness: &Harness<'_, App>, label: &str) -> egui::Rect {
    let cell = harness.get_by_label_contains(label).rect();
    let line = cell.shrink(4.0).with_max_y(cell.bottom() - 8.0);
    line.with_min_y(line.bottom() - 14.0)
}

#[test]
fn the_line_under_a_thumbnail_has_the_names_end_and_a_badge_for_one_file() {
    let tmp = shoot(&[
        ("DSCF0001.jpg", 1),
        ("DSCF0001.raf", 1),
        ("DSCF0002.jpg", 2),
        ("DSCF0003.raf", 3),
    ]);
    let mut harness = open(tmp.path());
    let visuals = harness.ctx.style_of(egui::Theme::Dark).visuals.clone();
    let (text, weak) = (rgb(visuals.text_color()), rgb(visuals.weak_text_color()));
    for layout in ["strip", "grid"] {
        // The digits take about 30 points, and then comes the badge.
        let parts = |harness: &mut Harness<'_, App>, label: &str| {
            let line = line_under(harness, label);
            let middle = line.left() + 32.0;
            let number = line.with_max_x(middle);
            let badge = line.with_min_x(middle).with_max_x(middle + 40.0);
            [(number, text), (number, weak), (badge, weak)]
                .map(|(part, colour)| count_pixels(harness, part, colour) > 10)
        };
        // The current photo's number is brighter. The edges of its digits are as dim as the
        // others' numbers.
        let [bright, _, badge] = parts(&mut harness, "DSCF0001  ·");
        assert_eq!([bright, badge], [true, false], "{layout}");
        for one_file in ["DSCF0002  ·", "DSCF0003  ·"] {
            let one = parts(&mut harness, one_file);
            assert_eq!(one, [false, true, true], "{one_file} in the {layout}");
        }
        harness.key_press(egui::Key::G);
        harness.run();
    }
}

#[test]
fn a_move_mark_is_a_yellow_tag_under_the_photo() {
    let tmp = in_order(&[
        ("a.jpg", jpeg(300, 200, RED)),
        ("b.jpg", jpeg(300, 200, RED)),
    ]);
    let long = "/mnt/photos/2026/a very long folder/picks";
    for (name, target) in [("a.jpg", "./picks"), ("b.jpg", long)] {
        mark(
            &tmp.path().join(name),
            cerno_core::Mark::Move(target.into()),
        );
    }
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "a  ·  JPG only  ·  marked to move to ./picks");
    wait_for_label(
        &mut harness,
        &format!("b  ·  JPG only  ·  marked to move to {long}"),
    );
    for label in ["a  ·", "b  ·"] {
        let photo = thumbnail(&harness, label);
        let line = line_under(&harness, label);
        // In the space at the tag's right end, which holds no text.
        let tag = (line.right() - 2.5, line.center().y);
        let corner = (photo.right() - 11.0, photo.top() + 5.0);
        let checks = [(tag, rgb(look::MOVE)), (corner, RED)];
        wait_for_pixels(&mut harness, &checks, |_| true);
        assert!(count_pixels(&mut harness, line, rgb(look::ON_MOVE)) > 10);
        assert_eq!(count_pixels(&mut harness, photo, rgb(look::MOVE)), 0);
    }
}

#[test]
fn a_tag_leaves_the_badge_alone_and_the_outline_leaves_the_tag_alone() {
    let tmp = in_order(&[("0000.jpg", jpeg(300, 200, RED))]);
    let long = "/mnt/photos/2026/a very long folder name for picks";
    mark(
        &tmp.path().join("0000.jpg"),
        cerno_core::Mark::Move(long.into()),
    );
    let mut harness = open(tmp.path());
    let label = format!("0000  ·  JPG only  ·  marked to move to {long}");
    wait_for_label(&mut harness, &label);
    let line = line_under(&harness, &label);
    let right_end = (line.right() - 2.5, line.center().y);
    let above = |up: f32| (line.center().x + 20.0, line.top() - 1.0 - up);
    let checks = [
        (right_end, rgb(look::MOVE)),
        (above(0.0), rgb(look::FILM)),
        (above(3.0), rgb(look::HERE)),
    ];
    wait_for_pixels(&mut harness, &checks, |_| true);
    // The name's end takes about 33 points and the badge 22 more, after a gap.
    let before = line.with_max_x(line.left() + 58.0);
    assert_eq!(count_pixels(&mut harness, before, rgb(look::MOVE)), 0);
}

#[test]
fn a_move_mark_shows_in_a_cell_with_no_room_for_its_text() {
    let tmp = in_order(&[("0000.jpg", jpeg(300, 200, RED))]);
    mark(
        &tmp.path().join("0000.jpg"),
        cerno_core::Mark::Move("./picks".into()),
    );
    let mut with_target = cerno_core::Settings::default();
    with_target.targets[1].name = "Family".to_owned();
    with_target.targets[1].folder = "./picks".to_owned();
    for settings in [cerno_core::Settings::default(), with_target] {
        let has_key = !settings.targets[1].is_empty();
        let mut harness = open_with(tmp.path(), move |app| {
            app.with_settings(None, settings, None)
        });
        let label = "0000  ·  JPG only  ·  marked to move to ./picks";
        wait_for_label(&mut harness, label);
        harness.key_press(egui::Key::G);
        harness.set_size(egui::vec2(310.0, 300.0));
        harness.run();
        let line = line_under(&harness, label);
        assert!(line.width() < 90.0, "{line:?} has room for the text");
        assert!(count_pixels(&mut harness, line, rgb(look::MOVE)) > 50);
        // A target's key still fits. This part is all yellow on a tag with no text, but for
        // its round corners.
        let inside = line
            .with_min_x(line.right() - 9.0)
            .with_max_x(line.right() - 6.0);
        let yellow = count_pixels(&mut harness, inside, rgb(look::MOVE));
        assert_eq!(yellow < 35, has_key, "{yellow} yellow pixels");
        // Narrower still, the name is cut off before it reaches the tag.
        harness.set_size(egui::vec2(260.0, 300.0));
        harness.run();
        let line = line_under(&harness, label);
        assert!(line.width() < 40.0, "{line:?} has room for the name");
        let tag = line.with_min_x(line.right() - 10.0);
        let gap = line
            .with_min_x(tag.left() - 5.0)
            .with_max_x(tag.left() - 1.0);
        assert!(count_pixels(&mut harness, tag, rgb(look::MOVE)) > 50);
        let film = count_pixels(&mut harness, gap, rgb(look::FILM));
        assert_eq!(film, 4 * 14, "the name runs into the tag");
    }
}

/// The pixels of the line under a photo marked to move to `folder`, in the strip and then in the
/// grid, with `settings` in use. `change` acts on the window first.
fn tags(
    folder: &str,
    settings: cerno_core::Settings,
    file: Option<PathBuf>,
    change: impl FnOnce(&mut Harness<'_, App>),
) -> [Vec<[u8; 4]>; 2] {
    let tmp = in_order(&[("0000.jpg", jpeg(300, 200, RED))]);
    mark(
        &tmp.path().join("0000.jpg"),
        cerno_core::Mark::Move(folder.into()),
    );
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(file, settings, None)
    });
    let label = format!("0000  ·  JPG only  ·  marked to move to {folder}");
    wait_for_label(&mut harness, &label);
    change(&mut harness);
    [false, true].map(|grid| {
        if grid {
            press(&mut harness, egui::Key::G);
        }
        let line = line_under(&harness, &label);
        pixels(&mut harness, line)
    })
}

/// Whether two tags look the same, in the strip and in the grid. Letters drawn from another place in
/// the font's texture may round differently.
fn same(a: &[Vec<[u8; 4]>; 2], b: &[Vec<[u8; 4]>; 2]) -> [bool; 2] {
    [0, 1].map(|view| {
        let (a, b) = (a[view].iter().flatten(), b[view].iter().flatten());
        a.zip(b).all(|(a, b)| a.abs_diff(*b) < 8)
    })
}

#[test]
fn a_tag_has_the_targets_key_from_the_start_and_after_a_save() {
    let none = cerno_core::Settings::default;
    // With no targets, a tag shows the folder, whatever it says.
    let key = tags("2", none(), None, |_| {});
    let folder = tags("./f", none(), None, |_| {});
    assert_eq!(same(&key, &folder), [false; 2]);

    let mut settings = none();
    settings.targets[1].name = "Family".to_owned();
    settings.targets[1].folder = "./f".to_owned();
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("settings.toml");
    settings.save(&file).unwrap();
    let from_start = tags("./f", settings, None, |_| {});
    assert_eq!(
        same(&from_start, &key),
        [true; 2],
        "the tag isn't the target's"
    );

    // The file got the target after Cerno started. Saving puts it to use.
    let saved = tags("./f", none(), Some(file), |harness| {
        press(harness, egui::Key::Comma);
        save_settings(harness);
    });
    assert_eq!(
        same(&saved, &key),
        [true; 2],
        "the save didn't reach the tag"
    );
}

/// Clicks Save in the open Settings, and waits until it has closed.
fn save_settings(harness: &mut Harness<'_, App>) {
    harness.get_by_label("Save").click();
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.query_by_label("Save").is_some() {
        assert!(Instant::now() < deadline, "the save never ended");
        harness.step();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn picking_another_delete_mark_changes_the_thumbnails_at_once() {
    let tmp = in_order(&[
        ("land.jpg", jpeg(300, 200, [200; 3])),
        ("tall.jpg", jpeg(200, 300, [200; 3])),
        ("pano.jpg", jpeg(600, 60, [200; 3])),
        ("keep.jpg", jpeg(300, 200, [200; 3])),
    ]);
    let marked = ["land", "tall", "pano"];
    for name in marked {
        let photo = tmp.path().join(format!("{name}.jpg"));
        mark(&photo, cerno_core::Mark::Delete);
    }
    let file = tmp.path().join("settings.toml");
    let mut harness = open_with(tmp.path(), move |app| {
        let settings = cerno_core::Settings::default();
        app.with_settings(Some(file), settings, None)
    });
    wait_for_label(&mut harness, "3 to delete");
    // Dimmed, once they are loaded.
    let dimmed = marked.map(|name| {
        let middle = thumbnail(&harness, &format!("{name}  ·")).center();
        ((middle.x, middle.y), [78; 3])
    });
    wait_for_pixels(&mut harness, &dimmed, |_| true);
    // How many pixels of a photo's thumbnail are the dot's red, and how many the cross's.
    let reds = |harness: &mut Harness<'_, App>, name: &str| {
        let photo = thumbnail(harness, &format!("{name}  ·"));
        [look::DELETE, look::DELETE_CROSS].map(|red| count_pixels(harness, photo, rgb(red)))
    };
    for (choice, cross) in [
        ("A red cross over the photo", true),
        ("A red dot in its corner", false),
    ] {
        press(&mut harness, egui::Key::Comma);
        harness.get_by_label(choice).click();
        harness.run();
        save_settings(&mut harness);
        // In the strip and the grid, whichever is open first.
        for _ in 0..2 {
            for name in marked {
                let [dot_red, cross_red] = reds(&mut harness, name);
                // Where the cross's red blends with its edge, it's near the dot's.
                let (more, less) = match cross {
                    true => (cross_red, dot_red),
                    false => (dot_red, cross_red),
                };
                assert!(
                    more > 10 && more > 2 * less,
                    "{name} {choice}: {more}, {less}"
                );
            }
            assert_eq!(reds(&mut harness, "keep"), [0; 2]);
            press(&mut harness, egui::Key::G);
        }
    }
}

#[test]
fn a_tag_shows_the_end_of_a_long_folder_name() {
    // The same photo in the same place, so only the folder's end can make the tags differ.
    let [one, two] = ["one", "two"].map(|end| {
        let folder = format!("/mnt/the same long folder name {end}");
        tags(&folder, cerno_core::Settings::default(), None, |_| {})
    });
    assert_eq!(same(&one, &two), [false; 2], "both tags read the same");
}

/// Whether each part of the pixel's colour is less than `within` from that of `colour`.
fn is_near(px: &[u8; 4], colour: [u8; 3], within: u8) -> bool {
    (0..3).all(|i| px[i].abs_diff(colour[i]) < within)
}

/// How many of the pixels in `rect` have `colour`, about.
fn count_pixels(harness: &mut Harness<'_, App>, rect: egui::Rect, colour: [u8; 3]) -> usize {
    pixels(harness, rect)
        .iter()
        .filter(|px| is_near(px, colour, 30))
        .count()
}

/// The pixels in `rect`, line by line.
fn pixels(harness: &mut Harness<'_, App>, rect: egui::Rect) -> Vec<[u8; 4]> {
    let image = harness.render().unwrap();
    let (xs, ys) = (rect.x_range(), rect.y_range());
    (ys.min as u32..ys.max as u32)
        .flat_map(|y| (xs.min as u32..xs.max as u32).map(move |x| (x, y)))
        .map(|(x, y)| image.get_pixel(x, y).0)
        .collect()
}

#[test]
fn a_warning_starts_with_its_triangle_however_small_the_window() {
    let tmp = tempfile::tempdir().unwrap();
    let mut harness = open(&tmp.path().join("gone-".repeat(40)));
    for size in [egui::vec2(1000.0, 700.0), egui::vec2(330.0, 110.0)] {
        harness.set_size(size);
        harness.run();
        let label = harness.get_by_label_contains("Can't open").rect();
        // The triangle is as tall as a line of text, and solid at its foot.
        let foot =
            egui::Rect::from_min_size(label.min + egui::vec2(1.0, 11.0), egui::vec2(11.0, 2.0));
        let orange = count_pixels(&mut harness, foot, rgb(look::WARNING));
        assert!(
            orange >= 12,
            "{orange} orange pixels at {size:?}, {label:?}"
        );
    }
}

#[test]
fn a_photo_that_cant_be_read_has_a_warning_sign_for_its_thumbnail() {
    let tmp = in_order(&[
        ("a.jpg", jpeg(300, 200, RED)),
        ("b.jpg", b"broken".to_vec()),
    ]);
    let mut harness = open(tmp.path());
    for layout in ["strip", "grid"] {
        let cell = harness.get_by_label("b  ·  JPG only").rect();
        let middle = thumbnail(&harness, "b  ·  JPG only").center();
        // Under the middle and left of the exclamation mark, the triangle is solid.
        let solid = (middle.x - 6.0, middle.y + 10.0);
        wait_for_pixels(&mut harness, &[(solid, rgb(look::WARNING))], |_| true);
        harness.key_press(egui::Key::G);
        harness.run();
        assert!(layout == "grid" || harness.get_by_label("b  ·  JPG only").rect() != cell);
    }
}

#[test]
fn tab_shows_which_folder_arrow_has_the_focus_and_skips_the_photos() {
    let tmp = shoot(&[("a.jpg", 1), ("b.jpg", 2), ("x/c.jpg", 3)]);
    let mut harness = open(tmp.path());
    let name = tmp
        .path()
        .file_name()
        .unwrap()
        .to_string_lossy()
        .into_owned();
    let top = harness.get_by_label(&name).rect();
    let arrow = egui::Rect::from_min_max(egui::pos2(4.0, top.top()), top.left_bottom());
    let (mut seen, mut photos) = (false, 0);
    // Past the top bar's buttons.
    for _ in 0..12 {
        harness.key_press(egui::Key::Tab);
        harness.run();
        seen |= count_pixels(&mut harness, arrow, rgb(look::HERE)) > 20;
        photos += harness
            .get_all_by_label_contains("  ·  ")
            .filter(|n| n.is_focused())
            .count();
    }
    assert!(seen, "no Tab lit the top folder's arrow");
    assert_eq!(photos, 0);
}

#[test]
fn the_picked_folder_has_a_blue_bar_on_its_left() {
    let tmp = shoot(&[("x/a.jpg", 1), ("y/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("x").click();
    harness.run();
    let x = harness.get_by_label("x").rect().center().y;
    let y = harness.get_by_label("y").rect().center().y;
    let image = harness.render().unwrap();
    let at = |across: u32, down: f32| {
        let [r, g, b, _] = image.get_pixel(across, down as u32).0;
        [r, g, b]
    };
    assert_eq!(at(1, x), rgb(look::HERE));
    assert_eq!(at(6, x), rgb(look::ROW));
    assert_eq!(at(1, y), at(6, y));
    assert_ne!(at(1, y), rgb(look::HERE));
}

#[test]
fn the_delete_mark_shrinks_to_stay_on_a_thin_panorama() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("pano.jpg");
    fs::write(&path, jpeg(600, 20, [220, 0, 0])).unwrap();
    mark(&path, cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "pano  ·  JPG only  ·  marked for delete");
    let photo = thumbnail(&harness, "pano  ·");
    let dot = rgb(look::DELETE);
    // The 30:1 photo fits its 138 × 92 box at 138 × 4.6, from 43.7 to 48.3 down the box.
    let at = |x: f32, y: f32| (photo.min.x + x, photo.min.y + y);
    wait_for_pixels(&mut harness, &[(at(20.0, 46.0), [86, 0, 0])], |near| {
        // Just under the photo's top right corner, where a dot too big for it would reach.
        !near(at(132.0, 51.5), dot)
    });
}

/// Opens `folder` in a window whose settings show a cross on a photo marked for delete.
fn open_with_crosses(folder: &Path) -> Harness<'static, App> {
    open_with(folder, |app| {
        let settings = cerno_core::Settings {
            delete_mark: cerno_core::DeleteMark::Cross,
            ..Default::default()
        };
        app.with_settings(None, settings, None)
    })
}

#[test]
fn the_cross_can_be_seen_on_a_thin_panorama() {
    let tmp = in_order(&[("pano.jpg", jpeg(600, 20, [200; 3]))]);
    mark(&tmp.path().join("pano.jpg"), cerno_core::Mark::Delete);
    let mut harness = open_with_crosses(tmp.path());
    wait_for_label(&mut harness, "pano  ·  JPG only  ·  marked for delete");
    let photo = thumbnail(&harness, "pano  ·");
    // Above where the strokes meet, once the photo is loaded.
    let grey = (photo.center().x, photo.center().y - 2.0);
    wait_for_pixels(&mut harness, &[(grey, [78; 3])], |_| true);
    let pixels = pixels(&mut harness, photo);
    let red = pixels.iter().filter(|px| px[0] > px[1].saturating_add(60));
    let red = red.count();
    assert!(red > 100, "{red} red pixels");
}

#[test]
fn the_cross_has_a_dark_edge_on_a_white_photo() {
    let tmp = in_order(&[("snow.jpg", jpeg(300, 200, WHITE))]);
    mark(&tmp.path().join("snow.jpg"), cerno_core::Mark::Delete);
    let mut harness = open_with_crosses(tmp.path());
    wait_for_label(&mut harness, "snow  ·  JPG only  ·  marked for delete");
    let photo = thumbnail(&harness, "snow  ·");
    let above = (photo.center().x, photo.top() + 10.0);
    wait_for_pixels(&mut harness, &[(above, rgb(look::DIMMED))], |_| true);
    // Straight down through both strokes. Each is red between two edges.
    let x = photo.left() + photo.width() * 0.25;
    let down = egui::Rect::from_x_y_ranges(x..=x + 1.0, photo.y_range().shrink(1.0));
    let colours = [look::DELETE_CROSS, look::CROSS_EDGE, look::DIMMED].map(rgb);
    // Where two of them blend, it may be none.
    let part = |px: &_| (colours.iter()).position(|colour| is_near(px, *colour, 50));
    let mut seen: Vec<_> = pixels(&mut harness, down).iter().filter_map(part).collect();
    seen.dedup();
    let expected = [2, 1, 0, 1, 2, 1, 0, 1, 2];
    assert_eq!(seen, expected, "0 is red, 1 the edge, 2 the photo");
}

#[test]
fn the_cross_goes_behind_the_warning_sign_of_a_photo_that_cant_be_read() {
    let tmp = in_order(&[("b.jpg", b"broken".to_vec())]);
    mark(&tmp.path().join("b.jpg"), cerno_core::Mark::Delete);
    let mut harness = open_with_crosses(tmp.path());
    wait_for_label(&mut harness, "b  ·  JPG only  ·  marked for delete");
    let middle = thumbnail(&harness, "b  ·").center();
    // The strokes meet at the exclamation mark, and the triangle is solid left of it.
    let mark = ((middle.x, middle.y), rgb(look::ON_MOVE));
    let triangle = ((middle.x - 5.0, middle.y + 3.0), rgb(look::WARNING));
    wait_for_pixels(&mut harness, &[mark, triangle], |_| true);
}

#[test]
fn the_folder_trees_arrows_are_dimmer_than_its_names() {
    let tmp = shoot(&[("morning/a.jpg", 1), ("evening/early/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    let brightest = |harness: &mut Harness<'_, App>, rect: egui::Rect| {
        let pixels = pixels(harness, rect);
        pixels.iter().map(|px| px[0]).max().unwrap()
    };
    let name = harness.get_by_label("evening").rect();
    // Left of the name, without its own edge.
    let arrow = name
        .with_max_x(name.left() - 2.0)
        .with_min_x(name.left() - 20.0);
    let arrow = brightest(&mut harness, arrow);
    let name = brightest(&mut harness, name);
    assert!((0x98..0xc4).contains(&arrow), "{arrow}");
    assert!(name > 0xd8, "{name}");
}

#[test]
fn the_last_of_3000_photos_scrolls_to_the_bottom_of_the_grid() {
    // 3,001, so the last row has one photo in it.
    let tmp = numbered(3001);
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    scroll_to_the_end(&mut harness, "p0000  ·");

    let last = harness.get_by_label("p3000  ·  JPG only").rect();
    let status = mark_keys(&harness)[0].rect;
    let gap = status.top() - last.bottom();
    assert!(
        (0.0..last.height()).contains(&gap),
        "the last cell ends {gap} px above the status bar"
    );
}

#[test]
fn a_folder_picked_in_the_grid_opens_at_its_top() {
    let files: Vec<_> = (0..100)
        .flat_map(|i| [format!("x/x{i:03}.jpg"), format!("z/z{i:03}.jpg")])
        .collect();
    let tmp = shoot(&files.iter().map(|f| (f.as_str(), 0)).collect::<Vec<_>>());
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    harness.get_by_label("x").click();
    harness.run();
    let first = harness.get_by_label("x000  ·  JPG only").rect();
    scroll_to_the_end(&mut harness, "x000  ·");
    harness.get_by_label("x099  ·  JPG only");
    assert!(harness.query_by_label("x000  ·  JPG only").is_none());

    harness.get_by_label("z").click();
    harness.run();
    let first_in_z = harness.get_by_label("z000  ·  JPG only").rect();
    assert_eq!(first_in_z.top(), first.top());
}

#[test]
fn clicking_a_grid_cell_makes_it_current() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    assert_eq!(pictured(&harness), "01-red");
    harness.get_by_label("02-blue  ·  JPG only").click();
    harness.run();
    assert_eq!(pictured(&harness), "02-blue");
    wait_for_label(&mut harness, "Picture of 02-blue");
}

#[test]
fn a_narrow_grid_has_one_column() {
    let tmp = numbered(4);
    let mut harness = open(tmp.path());
    harness.set_size(egui::vec2(420.0, 700.0));
    harness.key_press(egui::Key::G);
    harness.run();
    assert_eq!(pictured(&harness), "p0000");
    let first = harness.get_by_label("p0000  ·  JPG only").rect();
    let second = harness.get_by_label("p0001  ·  JPG only").rect();
    assert_eq!(second.left(), first.left());
    assert!(second.top() >= first.bottom());

    harness.key_press(egui::Key::ArrowDown);
    harness.run();
    assert_eq!(pictured(&harness), "p0001");
}

fn red_and_blue() -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (minute, (name, rgb)) in [("01-red.jpg", [220, 0, 0]), ("02-blue.jpg", [0, 0, 220])]
        .into_iter()
        .enumerate()
    {
        let path = tmp.path().join(name);
        fs::write(&path, jpeg(300, 200, rgb)).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * (minute as u64 + 1));
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    tmp
}

#[test]
fn the_preview_under_the_tree_shows_the_current_photo() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    harness.key_press(egui::Key::G);
    harness.run();
    wait_for_label(&mut harness, "Picture of 01-red");
    let tree = harness
        .get_by_label(&tmp.path().file_name().unwrap().to_string_lossy())
        .rect();
    let grid = harness.get_by_label("01-red  ·  JPG only").rect();
    let preview = harness.get_by_label("Picture of 01-red").rect();
    assert!(preview.top() > tree.bottom() && preview.right() < grid.left());
    let center = preview.center();
    wait_for_pixels(&mut harness, &[((center.x, center.y), [220, 0, 0])], |_| {
        true
    });

    harness.key_press(egui::Key::ArrowRight);
    wait_for_label(&mut harness, "Picture of 02-blue");
    wait_for_pixels(&mut harness, &[((center.x, center.y), [0, 0, 220])], |_| {
        true
    });
}

const RED: [u8; 3] = [220, 0, 0];
const BLUE: [u8; 3] = [0, 0, 220];

fn enter_full_view(harness: &mut Harness<'_, App>) {
    harness.key_press(egui::Key::Enter);
    harness.run();
}

/// One photo in full view, with its shot details off, since they'd cover the bottom of it.
fn open_full_photo(bytes: Vec<u8>) -> (tempfile::TempDir, Harness<'static, App>) {
    let tmp = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("photo.jpg"), bytes).unwrap();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    press(&mut harness, egui::Key::I);
    wait_for_label(&mut harness, "Picture of photo");
    (tmp, harness)
}

#[test]
fn enter_shows_the_photo_alone_and_esc_goes_back() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    harness.get_by_label("Open folder");
    assert_eq!(pictured(&harness), "01-red");
    enter_full_view(&mut harness);

    assert!(harness.query_by_label("Open folder").is_none());
    assert!(harness.query_by_label_contains("01-red  ·").is_none());
    let folder = tmp.path().file_name().unwrap().to_string_lossy();
    assert!(harness.query_by_label(&folder).is_none());
    wait_for_label(&mut harness, "Picture of 01-red");
    let picture = the_picture(&harness);
    assert_eq!(
        picture.rect(),
        egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))
    );

    harness.key_press(egui::Key::Escape);
    harness.run();
    harness.get_by_label("Open folder");
    assert_eq!(pictured(&harness), "01-red");
}

fn wait_for_split_photo_at_fit(harness: &mut Harness<'_, App>) {
    wait_for_pixels(
        harness,
        &[
            ((2.0, 350.0), RED),
            ((997.0, 350.0), BLUE),
            ((500.0, 80.0), rgb(look::VIEW)),
        ],
        |_| true,
    );
}

#[test]
fn z_zooms_to_100_percent_about_the_mouse_and_esc_fits_again() {
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);

    harness.event(egui::Event::PointerMoved(egui::pos2(250.0, 350.0)));
    harness.key_press(egui::Key::Z);
    wait_for_pixels(
        &mut harness,
        &[
            ((2.0, 80.0), RED),
            ((997.0, 80.0), RED),
            ((2.0, 697.0), RED),
            ((997.0, 697.0), RED),
        ],
        |_| true,
    );

    // At 100%, the seam 100 points from the pointer at fit is 400 points away.
    harness.key_press(egui::Key::Z);
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    harness.key_press(egui::Key::Z);
    wait_for_pixels(
        &mut harness,
        &[((794.0, 350.0), RED), ((806.0, 350.0), BLUE)],
        |_| true,
    );

    harness.key_press(egui::Key::Escape);
    wait_for_split_photo_at_fit(&mut harness);
    assert!(harness.query_by_label("Open folder").is_none());
}

fn bordered_photo_at_100_percent() -> (tempfile::TempDir, Harness<'static, App>) {
    let border = BLUE.repeat(1400);
    let mut inside = BLUE.repeat(64);
    inside.extend(RED.repeat(1400 - 128));
    inside.extend(BLUE.repeat(64));
    let mut pixels = border.repeat(64);
    pixels.extend(inside.repeat(1100 - 128));
    pixels.extend(border.repeat(64));
    let (tmp, mut harness) = open_full_photo(encode_jpeg(1400, 1100, &pixels));
    harness.key_press(egui::Key::Z);
    wait_for_pixels(
        &mut harness,
        &[
            ((2.0, 350.0), RED),
            ((997.0, 350.0), RED),
            ((500.0, 2.0), RED),
            ((500.0, 697.0), RED),
        ],
        |_| true,
    );
    (tmp, harness)
}

fn pointer_button(pos: egui::Pos2, button: egui::PointerButton, pressed: bool) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: egui::Modifiers::NONE,
    }
}

fn drag(
    harness: &mut Harness<'_, App>,
    button: egui::PointerButton,
    from: egui::Pos2,
    to: egui::Pos2,
) {
    harness.event(egui::Event::PointerMoved(from));
    harness.event(pointer_button(from, button, true));
    for t in [0.25, 0.5, 0.75, 1.0] {
        harness.event(egui::Event::PointerMoved(from.lerp(to, t)));
    }
    harness.event(pointer_button(to, button, false));
}

#[test]
fn panning_stops_at_the_photos_edges() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    for (from, to, edge, into) in [
        ((80.0, 350.0), (920.0, 350.0), (0.0, 350.0), (1.0, 0.0)),
        ((920.0, 350.0), (80.0, 350.0), (999.0, 350.0), (-1.0, 0.0)),
        ((500.0, 80.0), (500.0, 620.0), (500.0, 0.0), (0.0, 1.0)),
        ((500.0, 620.0), (500.0, 80.0), (500.0, 699.0), (0.0, -1.0)),
    ] {
        drag(
            &mut harness,
            egui::PointerButton::Primary,
            from.into(),
            to.into(),
        );
        let at = |d: f32| (edge.0 + d * into.0, edge.1 + d * into.1);
        wait_for_pixels(
            &mut harness,
            &[(at(2.0), BLUE), (at(58.0), BLUE), (at(70.0), RED)],
            |_| true,
        );
    }
}

#[test]
fn a_middle_drag_pans_too() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    drag(
        &mut harness,
        egui::PointerButton::Middle,
        egui::pos2(80.0, 350.0),
        egui::pos2(920.0, 350.0),
    );
    wait_for_pixels(&mut harness, &[((2.0, 350.0), BLUE)], |_| true);
}

/// A scroll by `delta` points, without any key held.
fn scroll(source: egui::MouseWheelSource, delta: egui::Vec2) -> egui::Event {
    egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta,
        phase: egui::TouchPhase::Move,
        source,
        modifiers: egui::Modifiers::NONE,
    }
}

/// Waits for the split photo to stop at 4 times fit, zoomed about (400, 350). The seam 100 points
/// from there at fit is then 400 points away.
fn wait_for_split_photo_at_4_times_fit(harness: &mut Harness<'_, App>) {
    // egui spreads a scroll over several frames, which could pass 4 times on the way to more.
    let_pass(harness, 1.0);
    wait_for_pixels(
        harness,
        &[
            ((400.0, 80.0), RED),
            ((794.0, 350.0), RED),
            ((806.0, 350.0), BLUE),
        ],
        |_| true,
    );
}

#[test]
fn scrolling_zooms_in_and_out_no_further_than_fit() {
    // A Mac says that a wheel is a wheel, and Linux says nothing.
    for source in [
        egui::MouseWheelSource::Unknown,
        egui::MouseWheelSource::Wheel,
    ] {
        let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
        wait_for_split_photo_at_fit(&mut harness);
        harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
        harness.event(scroll(source, egui::vec2(0.0, 400.0)));
        wait_for_split_photo_at_4_times_fit(&mut harness);
        harness.event(scroll(source, egui::vec2(0.0, -1600.0)));
        let_pass(&mut harness, 1.0);
        wait_for_split_photo_at_fit(&mut harness);
    }
}

#[test]
fn scrolling_with_cmd_held_zooms_even_on_a_trackpad() {
    for source in [
        egui::MouseWheelSource::Unknown,
        egui::MouseWheelSource::Wheel,
        egui::MouseWheelSource::Trackpad,
    ] {
        let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
        wait_for_split_photo_at_fit(&mut harness);
        harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
        // egui zooms by e for each 200 points.
        let delta = egui::vec2(0.0, 200.0 * 4f32.ln());
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta,
            phase: egui::TouchPhase::Move,
            source,
            modifiers: egui::Modifiers::COMMAND,
        });
        wait_for_split_photo_at_4_times_fit(&mut harness);
    }
}

#[test]
fn a_pinch_zooms_about_the_pointer_and_back_to_fit() {
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    // A trackpad sends a pinch as many small steps, here 4 times in all.
    for _ in 0..4 {
        harness.event(egui::Event::Zoom(2f32.sqrt()));
    }
    wait_for_split_photo_at_4_times_fit(&mut harness);
    harness.event(egui::Event::Zoom(0.01));
    wait_for_split_photo_at_fit(&mut harness);
}

/// How far in full view says it's zoomed, such as "100%".
fn zoom_level(harness: &Harness<'_, App>) -> Option<String> {
    text_after(harness, "Zoomed to ")
}

#[test]
fn full_view_shows_how_far_its_zoomed_with_z_the_wheel_and_a_pinch() {
    // It fits at 25%.
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    assert_eq!(zoom_level(&harness), None);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    assert_eq!(zoom_level(&harness).as_deref(), Some("100%"));
    let level = harness.get_by_label("Zoomed to 100%").rect();
    assert!(level.top() < 20.0 && level.right() > 980.0 && level.right() <= 1000.0);
    // It lines up with the button in the other corner.
    let exit = harness.get_by_label("Exit full view").rect();
    assert_eq!((level.top(), level.bottom()), (exit.top(), exit.bottom()));
    press(&mut harness, egui::Key::Z);
    assert_eq!(zoom_level(&harness), None);
    // 200 points of the wheel double it, also with the pointer on the zoom level.
    harness.event(egui::Event::PointerMoved(level.center()));
    let wheel = egui::MouseWheelSource::Unknown;
    for (points, expected) in [(200.0, Some("50%")), (200.0, Some("100%")), (-800.0, None)] {
        harness.event(scroll(wheel, egui::vec2(0.0, points)));
        let_pass(&mut harness, 1.0);
        assert_eq!(zoom_level(&harness).as_deref(), expected);
    }
    for (factor, expected) in [(3.0, Some("75%")), (100.0, Some("800%")), (0.01, None)] {
        harness.event(egui::Event::Zoom(factor));
        harness.run();
        assert_eq!(zoom_level(&harness).as_deref(), expected);
    }
    // 100% is one screen pixel to a photo pixel on a high-density screen too.
    harness.set_pixels_per_point(2.0);
    press(&mut harness, egui::Key::Z);
    assert_eq!(zoom_level(&harness).as_deref(), Some("100%"));
    // The browser view is never zoomed.
    press(&mut harness, egui::Key::Enter);
    harness.get_by_label("Open folder");
    assert_eq!(zoom_level(&harness), None);
}

#[test]
fn the_zoom_level_stays_while_stepping_and_a_drag_from_it_pans() {
    let photo = split_jpeg(RED, BLUE);
    let tmp = in_order(&[("a.jpg", photo.clone()), ("b.jpg", photo)]);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    // Both are loaded once b has shown.
    for (key, picture) in [
        (egui::Key::Home, "Picture of a"),
        (egui::Key::D, "Picture of b"),
        (egui::Key::A, "Picture of a"),
    ] {
        press(&mut harness, key);
        wait_for_label(&mut harness, picture);
    }
    press(&mut harness, egui::Key::Z);
    let level = harness.get_by_label("Zoomed to 100%").rect();
    harness.key_press(egui::Key::D);
    until(&mut harness, "Picture of b", |h| {
        assert_eq!(zoom_level(h).as_deref(), Some("100%"));
        h.query_by_label("Picture of b").is_some()
    });
    // The seam goes left with the drag, from 800 points to 300.
    let from = level.center();
    let to = from - egui::vec2(500.0, 0.0);
    drag(&mut harness, egui::PointerButton::Primary, from, to);
    wait_for_pixels(
        &mut harness,
        &[((294.0, 200.0), RED), ((306.0, 200.0), BLUE)],
        |_| true,
    );
}

#[test]
fn a_photo_that_cant_show_has_no_zoom_level() {
    let photo = split_jpeg(RED, BLUE);
    let tmp = in_order(&[("p0.jpg", photo), ("p1.jpg", b"not a photo".to_vec())]);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    wait_for_label(&mut harness, "Picture of p0");
    press(&mut harness, egui::Key::Z);
    assert_eq!(zoom_level(&harness).as_deref(), Some("100%"));
    press(&mut harness, egui::Key::D);
    wait_for_label(&mut harness, "Can't show p1");
    assert_eq!(zoom_level(&harness), None);
}

#[test]
fn a_two_finger_swipe_does_nothing_at_fit() {
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    for source in [
        egui::MouseWheelSource::Trackpad,
        egui::MouseWheelSource::Momentum,
    ] {
        harness.event(scroll(source, egui::vec2(0.0, 400.0)));
        let_pass(&mut harness, 1.0);
        wait_for_split_photo_at_fit(&mut harness);
    }
}

#[test]
fn a_two_finger_swipe_pans_when_zoomed_up_to_the_edges() {
    for source in [
        egui::MouseWheelSource::Trackpad,
        egui::MouseWheelSource::Momentum,
    ] {
        let (_tmp, mut harness) = bordered_photo_at_100_percent();
        harness.event(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
        // The photo moves with the fingers, right and down, so its top left corner shows. The
        // border is 64 points wide, and the view doesn't go past it.
        harness.event(scroll(source, egui::vec2(840.0, 840.0)));
        wait_for_pixels(
            &mut harness,
            &[
                ((2.0, 350.0), BLUE),
                ((58.0, 350.0), BLUE),
                ((70.0, 350.0), RED),
                ((500.0, 2.0), BLUE),
                ((500.0, 58.0), BLUE),
                ((500.0, 70.0), RED),
            ],
            |_| true,
        );
    }
}

#[test]
fn clicks_on_the_quarters_step_through_the_photos() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    wait_for_label(&mut harness, "Picture of 01-red");
    for (x, name) in [(875.0, "02-blue"), (125.0, "01-red"), (500.0, "01-red")] {
        let pos = egui::pos2(x, 350.0);
        harness.event(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            harness.event(pointer_button(pos, egui::PointerButton::Primary, pressed));
        }
        harness.run();
        wait_for_label(&mut harness, &format!("Picture of {name}"));
        assert!(harness.query_by_label("Open folder").is_none());
    }
}

#[test]
fn a_double_click_in_the_middle_leaves_full_view() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    let center = the_picture(&harness).rect().center();
    harness.event(egui::Event::PointerMoved(center));
    harness.step();
    // The two releases must fall within egui's 0.3-second double-click window.
    for click in 0..2 {
        harness.input_mut().events.extend(
            [true, false]
                .map(|pressed| pointer_button(center, egui::PointerButton::Primary, pressed)),
        );
        harness.step();
        if click == 0 {
            assert!(harness.query_by_label("Open folder").is_none());
        }
    }
    harness.get_by_label("Open folder");
    assert_eq!(pictured(&harness), "01-red");
}

#[test]
fn the_exit_button_hides_after_two_seconds_and_comes_back() {
    let tmp = red_and_blue();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    harness.get_by_label("Exit full view");
    let_pass(&mut harness, 3.0);
    assert!(harness.query_by_label("Exit full view").is_none());
    assert_eq!(
        harness.output().platform_output.cursor_icon,
        egui::CursorIcon::None
    );

    // A pinch brings it back, and so does the mouse.
    harness.event(egui::Event::Zoom(1.2));
    harness.run_steps(2);
    harness.get_by_label("Exit full view");
    let_pass(&mut harness, 3.0);
    assert!(harness.query_by_label("Exit full view").is_none());

    harness.event(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    harness.run();
    assert_ne!(
        harness.output().platform_output.cursor_icon,
        egui::CursorIcon::None
    );
    harness.get_by_label("Exit full view").click();
    harness.run();
    harness.get_by_label("Open folder");
}

#[test]
fn full_view_keys_step_and_ignore_g_and_up_down() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    let browser_picture = the_picture(&harness).rect();
    assert!(harness.query_by_label_contains("p0039  ·").is_none());
    enter_full_view(&mut harness);

    for (key, name) in [
        (egui::Key::ArrowRight, "p0001"),
        (egui::Key::D, "p0002"),
        (egui::Key::G, "p0002"),
        (egui::Key::ArrowDown, "p0002"),
        (egui::Key::ArrowUp, "p0002"),
        (egui::Key::ArrowLeft, "p0001"),
        (egui::Key::A, "p0000"),
        (egui::Key::End, "p0039"),
        (egui::Key::Home, "p0000"),
        (egui::Key::End, "p0039"),
    ] {
        harness.key_press(key);
        harness.run();
        let picture = the_picture(&harness);
        let label = picture.accesskit_node().label().unwrap();
        assert_eq!(label.split_whitespace().last(), Some(name), "after {key:?}");
        assert!(harness.query_by_label("Open folder").is_none());
    }

    harness.key_press(egui::Key::Enter);
    let_pass(&mut harness, 1.0);
    assert_eq!(pictured(&harness), "p0039");
    harness.get_by_label_contains("p0039  ·");
    assert!(harness.query_by_label_contains("p0000  ·").is_none());
    assert_eq!(the_picture(&harness).rect(), browser_picture);
}

/// A folder with these photos, in this order by time.
fn in_order(photos: &[(&str, Vec<u8>)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (minute, (name, bytes)) in photos.iter().enumerate() {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, bytes).unwrap();
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * (minute as u64 + 1));
        File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(when)
            .unwrap();
    }
    tmp
}

fn key_down(key: egui::Key, repeat: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn the_exit_button_shows_over_the_photo() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    harness.event(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    harness.run();
    let button = harness.get_by_label("Exit full view").rect();
    // The photo fills the window, the button's corner too, so red there means it's covered.
    wait_for_pixels(&mut harness, &[], |near| {
        !near((button.left() + 3.0, button.center().y), RED)
    });
}

#[test]
fn a_double_click_while_zoomed_stays_in_full_view() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    let center = egui::pos2(500.0, 350.0);
    harness.event(egui::Event::PointerMoved(center));
    harness.step();
    for _ in 0..2 {
        harness.input_mut().events.extend(
            [true, false]
                .map(|pressed| pointer_button(center, egui::PointerButton::Primary, pressed)),
        );
        harness.step();
    }
    harness.run();
    assert!(harness.query_by_label("Open folder").is_none());
    harness.get_by_label("Picture of photo");
}

#[test]
fn enter_with_a_folder_focused_opens_full_view_and_leaves_the_folder() {
    let tmp = shoot(&[("a.jpg", 1), ("x/b.jpg", 2)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("x").focus();
    harness.run();
    enter_full_view(&mut harness);
    assert!(harness.query_by_label("Open folder").is_none());
    // Still the whole folder's first photo, not x's. Its file isn't a real JPEG.
    let picture = the_picture(&harness);
    assert_eq!(
        picture.accesskit_node().label().as_deref(),
        Some("Can't show a")
    );
}

#[test]
fn esc_held_while_zoomed_goes_back_to_fit_and_stays_in_full_view() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    harness.input_mut().events.extend([
        key_down(egui::Key::Escape, false),
        key_down(egui::Key::Escape, true),
    ]);
    harness.run();
    assert!(harness.query_by_label("Open folder").is_none());
    // At fit, the photo's blue border shows at its left edge.
    wait_for_pixels(&mut harness, &[], |near| near((300.0, 350.0), RED));
    harness.get_by_label("Picture of photo");
}

#[test]
fn esc_after_enter_twice_while_zoomed_leaves_full_view() {
    let (_tmp, mut harness) = bordered_photo_at_100_percent();
    let enter = |pressed| egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    // Out of full view and back in, which fits the photo, so Esc leaves.
    harness.input_mut().events.extend([
        enter(true),
        enter(false),
        enter(true),
        enter(false),
        key_down(egui::Key::Escape, false),
    ]);
    harness.run();
    harness.get_by_label("Open folder");
}

#[test]
fn z_on_a_photo_that_cant_show_doesnt_zoom_the_next() {
    let tmp = in_order(&[
        ("01-junk.jpg", b"not a jpeg".to_vec()),
        ("02-split.jpg", split_jpeg(RED, BLUE)),
    ]);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    // It's the picture's label, and the text shown in its place.
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness
        .query_all_by_label("Can't show 01-junk")
        .next()
        .is_none()
    {
        assert!(Instant::now() < deadline, "the failure never showed");
        harness.step();
        std::thread::sleep(Duration::from_millis(10));
    }
    harness.event(egui::Event::PointerMoved(egui::pos2(250.0, 350.0)));
    harness.key_press(egui::Key::Z);
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    wait_for_label(&mut harness, "Picture of 02-split");
    wait_for_split_photo_at_fit(&mut harness);
}

#[test]
fn full_view_with_no_photo_still_has_its_exit_button() {
    let tmp = tempfile::tempdir().unwrap();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    harness.get_by_label("No photo to show.");
    harness.get_by_label("Exit full view").click();
    harness.run();
    harness.get_by_label("Open folder");
}

fn press(harness: &mut Harness<'_, App>, key: egui::Key) {
    harness.key_press(key);
    harness.run();
}

#[test]
fn comma_opens_settings_and_the_photo_keys_wait_until_it_closes() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    for full_view in [false, true] {
        if full_view {
            enter_full_view(&mut harness);
        }
        press(&mut harness, egui::Key::Comma);
        harness.get_by_label("Go to the next photo");
        for key in [
            egui::Key::ArrowRight,
            egui::Key::D,
            egui::Key::End,
            egui::Key::G,
            egui::Key::Z,
            egui::Key::Comma,
        ] {
            press(&mut harness, key);
            harness.get_by_label("Go to the next photo");
            let picture = the_picture(&harness);
            let label = picture.accesskit_node().label().unwrap();
            assert!(label.ends_with("p0000"), "after {key:?}: {label}");
        }
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label("Go to the next photo").is_none());
        // Esc closed the dialog alone, so the view behind it is still the same one.
        assert_eq!(harness.query_by_label("Open folder").is_none(), full_view);
        press(&mut harness, egui::Key::ArrowRight);
        let picture = the_picture(&harness);
        assert!(picture.accesskit_node().label().unwrap().ends_with("p0001"));
        press(&mut harness, egui::Key::ArrowLeft);
    }
}

#[test]
fn enter_on_a_settings_button_clicks_it_and_leaves_the_view() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Cancel").focus();
    harness.run();
    press(&mut harness, egui::Key::Enter);
    assert!(harness.query_by_label("Cancel").is_none());
    harness.get_by_label("Open folder");
}

/// Each key that opens a dialog, with a label that only its dialog has.
const DIALOGS: [(egui::Key, &str); 2] = [
    (egui::Key::Comma, "Go to the next photo"),
    (egui::Key::Questionmark, "Moving around"),
];

fn key(key: egui::Key, pressed: bool, modifiers: egui::Modifiers) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers,
    }
}

#[test]
fn a_key_pressed_right_after_one_that_opens_a_dialog_leaves_the_photo_alone() {
    for (opens, label) in DIALOGS {
        let tmp = numbered(3);
        let mut harness = open(tmp.path());
        // Both in one frame.
        let keys = [opens, egui::Key::End].map(|k| key(k, true, egui::Modifiers::NONE));
        harness.input_mut().events.extend(keys);
        harness.run();
        harness.get_by_label(label);
        assert_eq!(pictured(&harness), "p0000");
    }
}

/// The window on three photos with the fades that Cerno has. egui_kittest turns them off.
fn open_with_fades(folder: &Path) -> Harness<'static, App> {
    let harness = open(folder);
    look::apply(&harness.ctx);
    harness
}

/// Presses and releases a key in one frame, since `Harness::key_press` takes a few.
fn tap(harness: &mut Harness<'_, App>, k: egui::Key, modifiers: egui::Modifiers) {
    let events = [true, false].map(|pressed| key(k, pressed, modifiers));
    harness.input_mut().events.extend(events);
    harness.step();
}

fn clock(harness: &Harness<'_, App>) -> f64 {
    harness.ctx.input(|input| input.time)
}

#[test]
fn a_dialog_fades_in_within_a_tenth_of_a_second() {
    let tmp = numbered(3);
    let mut harness = open_with_fades(tmp.path());
    for (modifiers, opens) in [
        (egui::Modifiers::NONE, egui::Key::Comma),
        (egui::Modifiers::NONE, egui::Key::Questionmark),
        (egui::Modifiers::NONE, egui::Key::E),
        (egui::Modifiers::COMMAND, egui::Key::Enter),
    ] {
        assert_eq!(shade(&harness), 0.0);
        tap(&mut harness, opens, modifiers);
        let opened = clock(&harness);
        let mut before = 0.0;
        while shade(&harness) < 1.0 {
            assert!(shade(&harness) > before, "{opens:?} doesn't fade in");
            before = shade(&harness);
            harness.step();
        }
        let took = clock(&harness) - opened;
        // The fade is full within half a frame of its end.
        assert!((0.08..=0.101).contains(&took), "{opens:?} took {took} s");
        press(&mut harness, egui::Key::Escape);
    }
}

#[test]
fn a_dialog_takes_a_key_or_a_click_before_it_has_faded_in() {
    let tmp = numbered(3);
    let by_key = |harness: &mut Harness<'_, App>| harness.key_press(egui::Key::Escape);
    let by_click = |harness: &mut Harness<'_, App>| harness.get_by_label("Cancel").click();
    for close in [by_key, by_click] {
        let mut harness = open_with_fades(tmp.path());
        tap(&mut harness, egui::Key::Comma, egui::Modifiers::NONE);
        let opened = clock(&harness);
        assert!((0.01..0.9).contains(&shade(&harness)));
        close(&mut harness);
        harness.step();
        assert!(clock(&harness) - opened < 0.1, "the fade was over");
        harness.step();
        assert!(harness.query_by_label("Cancel").is_none());
    }
}

#[test]
fn a_click_outside_a_dialog_closes_it_and_doesnt_step_the_photo() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    // On the right quarter, where a click in full view goes to the next photo.
    let edge = egui::pos2(995.0, 350.0);
    for (opens, label) in DIALOGS {
        press(&mut harness, opens);
        harness.get_by_label(label);
        harness.hover_at(edge);
        harness.run();
        for pressed in [true, false] {
            harness.event(pointer_button(edge, egui::PointerButton::Primary, pressed));
            harness.run();
        }
        assert!(harness.query_by_label(label).is_none());
        let picture = the_picture(&harness);
        assert!(picture.accesskit_node().label().unwrap().ends_with("p0000"));
    }
}

#[test]
fn the_pointer_shows_over_a_dialog_in_full_view() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    let cursor = |harness: &Harness<'_, App>| harness.output().platform_output.cursor_icon;
    for (opens, _) in DIALOGS {
        // Long enough for full view to hide the pointer.
        let_pass(&mut harness, 3.0);
        assert_eq!(cursor(&harness), egui::CursorIcon::None);
        press(&mut harness, opens);
        let_pass(&mut harness, 3.0);
        assert_ne!(cursor(&harness), egui::CursorIcon::None);
        press(&mut harness, egui::Key::Escape);
    }
}

#[test]
fn h_i_f_and_opening_a_dialog_leave_a_scrolled_strip_where_it_is() {
    let tmp = numbered(3000);
    let mut harness = open(tmp.path());
    scroll_to_the_end(&mut harness, "p0000  ·");
    for key in [egui::Key::H, egui::Key::I, egui::Key::F] {
        press(&mut harness, key);
        assert!(harness.query_by_label_contains("p0000  ·").is_none());
    }
    for (opens, _) in DIALOGS {
        press(&mut harness, opens);
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label_contains("p0000  ·").is_none());
    }
}

/// Presses ? as most keyboards type it, with Shift held.
fn press_question_mark(harness: &mut Harness<'_, App>) {
    harness.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Questionmark);
    harness.run();
}

#[test]
fn a_question_mark_opens_the_key_list_and_the_photo_keys_wait_until_it_closes() {
    let tmp = numbered(40);
    let mut harness = open(tmp.path());
    let picture = |harness: &Harness<'_, App>| {
        let picture = the_picture(harness);
        picture.accesskit_node().label().unwrap()
    };
    for full_view in [false, true] {
        if full_view {
            enter_full_view(&mut harness);
        }
        press_question_mark(&mut harness);
        harness.get_by_label("Moving around");
        for key in [
            egui::Key::ArrowRight,
            egui::Key::End,
            egui::Key::G,
            egui::Key::Z,
            egui::Key::Comma,
        ] {
            press(&mut harness, key);
            harness.get_by_label("Moving around");
            assert!(harness.query_by_label("Go to the next photo").is_none());
            assert!(picture(&harness).ends_with("p0000"), "after {key:?}");
        }
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label("Moving around").is_none());
        // Esc closed the list alone, so the view behind it is still the same one.
        assert_eq!(harness.query_by_label("Open folder").is_none(), full_view);
    }
}

#[test]
fn a_question_mark_typed_without_shift_opens_the_key_list_but_not_with_ctrl() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    let ctrl_shift = egui::Modifiers::CTRL | egui::Modifiers::SHIFT;
    harness.key_press_modifiers(ctrl_shift, egui::Key::Questionmark);
    harness.run();
    assert!(harness.query_by_label("Moving around").is_none());
    press(&mut harness, egui::Key::Questionmark);
    harness.get_by_label("Moving around");
}

#[test]
fn a_question_mark_works_again_after_shift_was_let_go_first() {
    let tmp = numbered(3);
    let mut harness = open(tmp.path());
    for time in ["first", "second"] {
        harness.event(key(egui::Key::Questionmark, true, egui::Modifiers::SHIFT));
        harness.run();
        assert!(
            harness.query_by_label("Moving around").is_some(),
            "the {time} time"
        );
        // Without Shift, the same key comes up as a /.
        harness.event(key(egui::Key::Slash, false, egui::Modifiers::NONE));
        press(&mut harness, egui::Key::Escape);
        assert!(harness.query_by_label("Moving around").is_none());
    }
}

/// Two folders, x and z, of 100 empty photos each. Sorted by time, those in z come first and each
/// folder's names run backwards, so every photo moves as the scan reads the times.
fn two_folders() -> tempfile::TempDir {
    let files: Vec<_> = (0..200)
        .map(|i| {
            let folder = if i < 100 { "x" } else { "z" };
            (format!("{folder}/p{i:03}.jpg"), 1000 - i)
        })
        .collect();
    shoot(
        &files
            .iter()
            .map(|(f, m)| (f.as_str(), *m))
            .collect::<Vec<_>>(),
    )
}

/// Checks that `name` is the current photo, and that its thumbnail is all on screen.
fn assert_current(harness: &Harness<'_, App>, name: &str) {
    assert_eq!(pictured(harness), name);
    let cell = harness
        .get_by_label_contains(&format!("{name}  ·  JPG only"))
        .rect();
    let window = harness.ctx.content_rect();
    assert!(window.contains_rect(cell), "{name} is at {cell}");
}

fn click_folder(harness: &mut Harness<'_, App>, folder: &str) {
    harness.get_by_label(folder).click();
    harness.run();
}

#[test]
fn a_folder_picked_again_returns_to_the_photo_last_viewed_in_it() {
    let tmp = two_folders();
    for layout in [None, Some(egui::Key::G)] {
        let mut harness = open(tmp.path());
        if let Some(key) = layout {
            press(&mut harness, key);
        }
        click_folder(&mut harness, "x");
        assert_current(&harness, "p000");
        press(&mut harness, egui::Key::End);
        for _ in 0..40 {
            press(&mut harness, egui::Key::ArrowLeft);
        }
        assert_current(&harness, "p059");
        click_folder(&mut harness, "z");
        assert_current(&harness, "p100");
        press(&mut harness, egui::Key::End);
        click_folder(&mut harness, "x");
        assert_current(&harness, "p059");
        click_folder(&mut harness, "z");
        assert_current(&harness, "p199");
        // Back at the first photo, the folder starts there.
        press(&mut harness, egui::Key::Home);
        click_folder(&mut harness, "x");
        click_folder(&mut harness, "z");
        assert_current(&harness, "p100");
    }
}

#[test]
fn each_folder_returns_to_its_last_photo_after_a_restart() {
    let tmp = two_folders();
    let cache = tempfile::tempdir().unwrap();
    let mut harness = open_cached(tmp.path(), cache.path());
    // The first by time.
    assert_current(&harness, "p199");
    for _ in 0..70 {
        press(&mut harness, egui::Key::ArrowRight);
    }
    assert_current(&harness, "p129");
    click_folder(&mut harness, "x");
    harness.get_by_label_contains("p002  ·  JPG only").click();
    harness.run();
    drop(harness);

    // The photo is far from where it was until the scan has read the times.
    let mut harness = open_cached(tmp.path(), cache.path());
    assert_current(&harness, "p129");
    click_folder(&mut harness, "x");
    assert_current(&harness, "p002");
    drop(harness);

    // A photo that's gone leaves its folder at the first one.
    fs::remove_file(tmp.path().join("x/p002.jpg")).unwrap();
    let mut harness = open_cached(tmp.path(), cache.path());
    click_folder(&mut harness, "x");
    assert_current(&harness, "p000");
}

#[test]
fn emptying_the_cache_starts_each_folder_at_its_first_photo() {
    let tmp = two_folders();
    let cache = tempfile::tempdir().unwrap();
    let mut harness = open_cached(tmp.path(), cache.path());
    for folder in ["x", "z"] {
        click_folder(&mut harness, folder);
        press(&mut harness, egui::Key::End);
    }
    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Cache").click();
    harness.run();
    // The button is off while the cache is counted, and until it's empty.
    let ready = |harness: &mut Harness<'_, App>| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            // Not `run`, since the spinner asks for frames until the cache is empty.
            harness.step();
            let button = harness.get_by_label("Empty the cache");
            if !button.accesskit_node().is_disabled() {
                return;
            }
            assert!(Instant::now() < deadline, "the cache stayed busy");
            std::thread::sleep(Duration::from_millis(1));
        }
    };
    ready(&mut harness);
    harness.get_by_label("Empty the cache").click();
    harness.step();
    ready(&mut harness);
    press(&mut harness, egui::Key::Escape);
    // The folder in view stays where it is. The others start over, and so does it once left.
    assert_current(&harness, "p199");
    click_folder(&mut harness, "x");
    assert_current(&harness, "p000");
    click_folder(&mut harness, "z");
    assert_current(&harness, "p100");
    drop(harness);
    let mut harness = open_cached(tmp.path(), cache.path());
    for (folder, first) in [("x", "p000"), ("z", "p100")] {
        click_folder(&mut harness, folder);
        assert_current(&harness, first);
    }
}

const WHITE: [u8; 3] = [255; 3];
const GREY: [u8; 3] = [90; 3];
const CLIPPED: [u8; 3] = rgb(look::CLIPPED);

/// A photo blown out on its left half and grey on its right, then one that is all grey.
fn blown_then_grey() -> tempfile::TempDir {
    in_order(&[
        ("01-blown.jpg", split_jpeg(WHITE, GREY)),
        ("02-grey.jpg", jpeg(4000, 1000, GREY)),
    ])
}

/// Waits until the picture named `name` shows, with these colours a quarter of the way in from its
/// left and its right.
fn wait_for_halves(harness: &mut Harness<'_, App>, name: &str, left: [u8; 3], right: [u8; 3]) {
    let label = format!("Picture of {name}");
    wait_for_label(harness, &label);
    let rect = harness.get_by_label(&label).rect();
    let at = |part: f32| (rect.left() + part * rect.width(), rect.center().y);
    wait_for_pixels(harness, &[(at(0.25), left), (at(0.75), right)], |_| true);
}

#[test]
fn h_shows_clipped_highlights_in_red_while_stepping_until_pressed_again() {
    let tmp = blown_then_grey();
    let mut harness = open(tmp.path());
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        wait_for_halves(&mut harness, "01-blown", WHITE, GREY);
        press(&mut harness, egui::Key::H);
        wait_for_halves(&mut harness, "01-blown", CLIPPED, GREY);
        // A photo with none shows no red.
        press(&mut harness, egui::Key::ArrowRight);
        wait_for_halves(&mut harness, "02-grey", GREY, GREY);
        let picture = harness.get_by_label("Picture of 02-grey").rect();
        assert_eq!(count_pixels(&mut harness, picture, CLIPPED), 0, "{view}");
        press(&mut harness, egui::Key::ArrowLeft);
        wait_for_halves(&mut harness, "01-blown", CLIPPED, GREY);
        press(&mut harness, egui::Key::H);
        wait_for_halves(&mut harness, "01-blown", WHITE, GREY);
    }
}

#[test]
fn clipped_highlights_stay_on_through_zoom_and_full_view() {
    let tmp = blown_then_grey();
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::H);
    enter_full_view(&mut harness);
    wait_for_halves(&mut harness, "01-blown", CLIPPED, GREY);
    // At 100%, about the seam between the halves.
    harness.event(egui::Event::PointerMoved(egui::pos2(500.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    wait_for_pixels(
        &mut harness,
        &[((494.0, 80.0), CLIPPED), ((506.0, 80.0), GREY)],
        |_| true,
    );
    press(&mut harness, egui::Key::H);
    wait_for_pixels(&mut harness, &[((494.0, 80.0), WHITE)], |_| true);
    press(&mut harness, egui::Key::H);
    press(&mut harness, egui::Key::Enter);
    wait_for_halves(&mut harness, "01-blown", CLIPPED, GREY);
}

#[test]
fn h_held_down_acts_once_and_h_with_a_modifier_or_in_a_dialog_doesnt() {
    let tmp = blown_then_grey();
    let mut harness = open(tmp.path());
    // Checked after each one, since two wrong switches would cancel out.
    for modifiers in [
        egui::Modifiers::SHIFT,
        egui::Modifiers::CTRL,
        egui::Modifiers::ALT,
        egui::Modifiers::COMMAND,
    ] {
        harness.key_press_modifiers(modifiers, egui::Key::H);
        harness.run();
        wait_for_halves(&mut harness, "01-blown", WHITE, GREY);
    }
    press(&mut harness, egui::Key::Comma);
    press(&mut harness, egui::Key::H);
    press(&mut harness, egui::Key::Escape);
    wait_for_halves(&mut harness, "01-blown", WHITE, GREY);
    for _ in 0..4 {
        // egui takes a press with no release before it for a repeat.
        harness.event(key(egui::Key::H, true, egui::Modifiers::NONE));
        harness.run();
        wait_for_halves(&mut harness, "01-blown", CLIPPED, GREY);
    }
}

fn overlay_shows(harness: &Harness<'_, App>) -> bool {
    (harness.query_by_label_contains("Shot details: ")).is_some()
}

fn wait_for_overlay(harness: &mut Harness<'_, App>, texts: &str) {
    wait_for_label(harness, &format!("Shot details: {texts}"));
}

/// Two photos, the first with an exposure and the second with no EXIF.
fn exposed_then_plain() -> tempfile::TempDir {
    in_order(&[
        ("a.jpg", exposed_jpeg((1, 250), 28, 400)),
        ("b.jpg", jpeg(60, 40, WHITE)),
    ])
}

#[test]
fn i_hides_and_shows_the_shot_details_in_every_view() {
    let tmp = exposed_then_plain();
    let mut harness = open(tmp.path());
    let details = "a, 1/250 s, f/2.8, ISO 400";
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        wait_for_overlay(&mut harness, details);
        press(&mut harness, egui::Key::I);
        assert!(!overlay_shows(&harness), "{view}");
        // It stays off while stepping.
        press(&mut harness, egui::Key::D);
        assert!(!overlay_shows(&harness), "{view}");
        press(&mut harness, egui::Key::I);
        // With no EXIF, there's the name and no error.
        wait_for_overlay(&mut harness, "b");
        press(&mut harness, egui::Key::A);
    }
}

#[test]
fn the_overlay_has_the_details_picked_in_settings_and_follows_a_save() {
    let tmp = exposed_then_plain();
    let file = tmp.path().join("settings.toml");
    let settings = cerno_core::Settings {
        overlay: cerno_core::Detail::ALL.into(),
        ..Default::default()
    };
    settings.save(&file).unwrap();
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(Some(file), settings, None)
    });
    // The photo has no lens, film simulation or capture time.
    wait_for_overlay(&mut harness, "a, JPG only, 1/250 s, f/2.8, ISO 400, 23 mm");
    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Viewing").click();
    harness.run();
    for detail in ["File name", "Shutter, aperture and ISO", "Focal length"] {
        harness.get_by_label(detail).click();
        harness.run();
    }
    harness.get_by_label("Save").click();
    wait_for_overlay(&mut harness, "JPG only");
}

/// A small JPEG from a Fujifilm camera, whose film simulation has this number in the maker notes.
fn film_jpeg(film: u16) -> Vec<u8> {
    with_exif(
        &jpeg(60, 40, WHITE),
        vec![maker_notes(0x1401, 1, [film, 0])],
    )
}

#[test]
fn a_saved_recipes_name_shows_on_every_photo_with_its_settings_and_on_no_other() {
    let (chrome, velvia) = (0x600, 0x200);
    let tmp = in_order(&[
        ("a.jpg", film_jpeg(chrome)),
        ("b.jpg", film_jpeg(velvia)),
        // From another camera.
        ("c.jpg", exposed_jpeg((1, 250), 28, 400)),
        ("d.jpg", film_jpeg(chrome)),
    ]);
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("settings.toml");
    let settings = cerno_core::Settings {
        overlay: [cerno_core::Detail::FileName, cerno_core::Detail::RecipeName].into(),
        ..Default::default()
    };
    settings.save(&file).unwrap();
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(Some(file), settings, None)
    });
    // A name that hasn't loaded yet would look like a photo that matches no recipe.
    until(&mut harness, "the details", |h| h.state().has_all_details());
    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Recipes").click();
    harness.run();
    wait_for_label(&mut harness, "a: Classic Chrome.");
    let field = "Name for the current photo's recipe";
    harness.get_by_label(field).focus();
    harness.run();
    harness.get_by_label(field).type_text("Street");
    harness.run();
    harness.get_by_label("Save this photo's recipe").click();
    harness.run();
    save_settings(&mut harness);
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        for (i, shown) in ["a, Street", "b", "c", "d, Street"].into_iter().enumerate() {
            if i > 0 {
                press(&mut harness, egui::Key::D);
            }
            wait_for_overlay(&mut harness, shown);
        }
        for _ in 0..3 {
            press(&mut harness, egui::Key::A);
        }
    }
}

#[test]
fn a_save_of_another_shutter_unit_changes_the_shot_details_in_every_view_at_once() {
    let tmp = in_order(&[
        ("a.jpg", exposed_jpeg((1, 5), 28, 400)),
        ("b.jpg", exposed_jpeg((5, 2), 28, 400)),
    ]);
    let file = tmp.path().join("settings.toml");
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(Some(file), cerno_core::Settings::default(), None)
    });
    wait_for_overlay(&mut harness, "a, 1/5 s, f/2.8, ISO 400");
    for (view, choice, fast, slow) in [
        ("strip", "1/250 sec and 2.5 sec", "1/5 sec", "2.5 sec"),
        ("grid", "1/250 and 2.5\"", "1/5", "2.5\""),
        ("full view", "1/250 s and 2.5 s", "1/5 s", "2.5 s"),
    ] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        press(&mut harness, egui::Key::Comma);
        harness.get_by_label("Viewing").click();
        harness.run();
        harness.get_by_label(choice).click();
        harness.run();
        save_settings(&mut harness);
        let shown = |shutter: &str| format!("{shutter}, f/2.8, ISO 400");
        harness.get_by_label(&format!("Shot details: a, {}", shown(fast)));
        press(&mut harness, egui::Key::D);
        wait_for_overlay(&mut harness, &format!("b, {}", shown(slow)));
        press(&mut harness, egui::Key::A);
    }
}

#[test]
fn with_no_detail_picked_only_the_place_in_full_view_covers_the_picture() {
    let tmp = exposed_then_plain();
    let settings = cerno_core::Settings {
        overlay: Default::default(),
        ..Default::default()
    };
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(None, settings, None)
    });
    until(&mut harness, "the details", |h| h.state().has_all_details());
    assert!(!overlay_shows(&harness));
    // Full view has no status bar, so the place shows there.
    enter_full_view(&mut harness);
    assert!(!overlay_shows(&harness));
    assert_eq!(place(&harness).as_deref(), Some("1 of 2"));
}

#[test]
fn the_mouse_acts_on_the_picture_under_the_overlay() {
    let tmp = exposed_then_plain();
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    wait_for_overlay(&mut harness, "a, 1/250 s, f/2.8, ISO 400");
    let text = harness.get_by_label_contains("Shot details: ").rect();
    // On the right quarter, where a click goes to the next photo.
    let at = egui::pos2(990.0, text.center().y);
    harness.hover_at(at);
    harness.run();
    for pressed in [true, false] {
        harness.event(pointer_button(at, egui::PointerButton::Primary, pressed));
    }
    harness.run();
    wait_for_overlay(&mut harness, "b");
}

#[test]
fn the_overlay_reads_on_a_white_photo_and_has_the_photos_mark() {
    let tmp = in_order(&[("a.jpg", jpeg(3000, 2100, WHITE))]);
    mark(&tmp.path().join("a.jpg"), cerno_core::Mark::Delete);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    wait_for_overlay(&mut harness, "a, Delete");
    wait_for_label(&mut harness, "Picture of a");
    harness.run();
    let block = harness.get_by_label_contains("Shot details: ").rect();
    // The details' text has 4.5 to 1 on a grey up to 105 (D-120).
    let at = block.center().round();
    let behind = pixels(&mut harness, egui::Rect::from_min_size(at, egui::Vec2::ONE))[0];
    assert!(behind[..3].iter().all(|&c| c <= 105), "{behind:?}");
    // The mark is at the right end, before the place.
    let place = harness.get_by_label("Photo 1 of 1").rect();
    let right = egui::Rect::from_x_y_ranges(place.left() - 80.0..=place.left(), block.y_range());
    let red = count_pixels(&mut harness, right, rgb(look::DELETE));
    assert!(red > 300, "{red} red pixels");
    press(&mut harness, egui::Key::I);
    assert_eq!(count_pixels(&mut harness, right, rgb(look::DELETE)), 0);
}

#[test]
fn a_folder_too_long_for_the_overlay_shows_its_end() {
    let tmp = exposed_then_plain();
    let folder = format!(
        "{}/picks",
        "a long folder name/".repeat(5).trim_end_matches('/')
    );
    mark(&tmp.path().join("a.jpg"), cerno_core::Mark::Move(folder));
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    harness.set_size(egui::vec2(500.0, 700.0));
    wait_for_overlay(&mut harness, "a, 1/250 s, f/2.8, ISO 400, …/picks");
}

#[test]
fn the_overlay_has_the_mark_only_in_full_view() {
    for name in ["Delete", "1 Family"] {
        let tmp = in_order(&[("a.jpg", exposed_jpeg((1, 250), 28, 400))]);
        let made = match name {
            "Delete" => cerno_core::Mark::Delete,
            _ => cerno_core::Mark::Move("./f".into()),
        };
        mark(&tmp.path().join("a.jpg"), made);
        let mut settings = with_targets(&["./f"]);
        settings.targets[0].name = "Family".into();
        let mut harness = open_to_mark(tmp.path(), settings);
        wait_for_text(&mut harness, "  ·  marked");
        // The status bar's lit key names it in the strip and the grid.
        for _ in 0..2 {
            wait_for_overlay(&mut harness, "a, 1/250 s, f/2.8, ISO 400");
            press(&mut harness, egui::Key::G);
        }
        enter_full_view(&mut harness);
        wait_for_overlay(&mut harness, &format!("a, 1/250 s, f/2.8, ISO 400, {name}"));
    }
}

#[test]
fn hovering_over_a_thumbnail_names_its_move_target() {
    let tmp = in_order(&[("a.jpg", jpeg(300, 200, RED))]);
    let mut settings = with_targets(&["./f"]);
    settings.targets[0].name = "Family".into();
    let mut harness = open_to_mark(tmp.path(), settings);
    let photo = thumbnail(&harness, "a  ·");
    harness.hover_at(photo.center());
    wait_for_label(&mut harness, "a");
    let line = harness.get_by_label("a").rect().height();
    // The name comes while the text shows, and still fits on one line.
    press(&mut harness, egui::Key::Num1);
    wait_for_label(&mut harness, "a  ·  1 Family");
    let text = harness.get_by_label("a  ·  1 Family").rect();
    assert_eq!(text.height(), line, "the name wraps");
    let photo = harness.get_by_label_contains("a  ·  JPG only");
    let described = photo.accesskit_node().description();
    assert_eq!(described.as_deref(), Some("a  ·  1 Family"));
}

#[test]
fn the_overlay_shows_what_fits_on_a_small_picture() {
    let tmp = in_order(&[("a.jpg", exposed_jpeg((1, 250), 28, 400))]);
    mark(&tmp.path().join("a.jpg"), cerno_core::Mark::Delete);
    let settings = cerno_core::Settings {
        overlay: cerno_core::Detail::ALL.into(),
        ..Default::default()
    };
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(None, settings, None)
    });
    enter_full_view(&mut harness);
    let all = "a, JPG only, 1/250 s, f/2.8, ISO 400, 23 mm, Delete";
    wait_for_overlay(&mut harness, all);
    // A picture too narrow for the word still has the mark's colour.
    harness.set_size(egui::vec2(95.0, 700.0));
    harness.run();
    let overlay = harness.get_by_label_contains("Shot details: a, JPG only");
    let text = overlay.accesskit_node().value().unwrap_or_default();
    assert!(!text.contains("Delete"), "{text}");
    let block = overlay.rect();
    let red = count_pixels(&mut harness, block, rgb(look::DELETE));
    assert!(red > 50, "{red} red pixels");
    // Too low for the second line, which has the mark.
    harness.set_size(egui::vec2(270.0, 30.0));
    harness.run();
    let overlay = harness.get_by_label_contains("Shot details: a, JPG only");
    let text = overlay.accesskit_node().value().unwrap_or_default();
    assert!(!text.is_empty() && !text.contains("Delete"), "{text}");
}

#[test]
fn the_overlays_shade_goes_down_to_the_edge_of_the_grids_preview() {
    // A tall photo leaves room beside it.
    let tmp = in_order(&[("a.jpg", jpeg(40, 90, WHITE))]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::G);
    wait_for_overlay(&mut harness, "a");
    let block = harness.get_by_label_contains("Shot details: ").rect();
    let edge = egui::Rect::from_min_size(
        block.left_bottom() + egui::vec2(2.0, -2.0),
        [1.0, 3.0].into(),
    );
    let column = pixels(&mut harness, edge);
    assert!(column.iter().all(|pixel| *pixel == column[0]), "{column:?}");
}

/// `jpeg`, stored `width` × `height`, as a Fujifilm camera would write it: focused at this pixel, and
/// turned by this EXIF orientation.
fn focused(jpeg: &[u8], [width, height]: [u16; 2], [x, y]: [u16; 2], orientation: u16) -> Vec<u8> {
    let fields = vec![
        (Tag::Orientation, Value::Short(vec![orientation])),
        // `FocusPixel`.
        maker_notes(0x1023, 2, [x, y]),
        (Tag::PixelXDimension, Value::Short(vec![width])),
        (Tag::PixelYDimension, Value::Short(vec![height])),
    ];
    with_exif(jpeg, fields)
}

/// Fujifilm maker notes with one entry, of this many shorts.
fn maker_notes(tag: u16, count: u16, [a, b]: [u16; 2]) -> (Tag, Value) {
    let mut notes = b"FUJIFILM".to_vec();
    notes.extend(12u32.to_le_bytes());
    for short in [1, tag, 3, count, 0, a, b] {
        notes.extend(u16::to_le_bytes(short));
    }
    (Tag::MakerNote, Value::Undefined(notes, 0))
}

const FOCUS: &str = "Focus point";

/// Whether the focus point's square shows with its middle at `at`, give or take 2 points.
fn focus_at(harness: &Harness<'_, App>, at: egui::Pos2) -> bool {
    (harness.query_by_label(FOCUS)).is_some_and(|n| n.rect().center().distance(at) < 2.0)
}

/// Where a photo this size is, fitted in the picture named `name`.
fn fitted(harness: &Harness<'_, App>, name: &str, width: f32, height: f32) -> egui::Rect {
    let space = harness.get_by_label(&format!("Picture of {name}")).rect();
    let scale = (space.width() / width).min(space.height() / height);
    egui::Rect::from_center_size(space.center(), egui::vec2(width, height) * scale)
}

#[test]
fn a_square_marks_the_focus_point_in_every_view() {
    let tmp = in_order(&[
        (
            "a.jpg",
            focused(&jpeg(600, 400, WHITE), [600, 400], [150, 100], 1),
        ),
        // Stored lying on its side, and turned 90° to the left to stand upright.
        (
            "b.jpg",
            focused(&jpeg(600, 400, WHITE), [600, 400], [150, 100], 8),
        ),
        ("c.jpg", exposed_jpeg((1, 250), 28, 400)),
    ]);
    let mut harness = open(tmp.path());
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        wait_for_label(&mut harness, "Picture of a");
        wait_for_label(&mut harness, FOCUS);
        let at = fitted(&harness, "a", 600.0, 400.0).lerp_inside(egui::vec2(0.25, 0.25));
        assert!(focus_at(&harness, at), "{view}");
        // The square isn't taken for the picture.
        assert_eq!(pictured(&harness), "a", "{view}");
        // Smaller on the grid's narrow preview.
        let side = if view == "grid" { 16.0 } else { 28.0 };
        let width = harness.get_by_label(FOCUS).rect().width();
        assert!((width - side).abs() < 0.1, "{view}: {width}");
        // Its line reads on a white photo.
        let square = harness.get_by_label(FOCUS).rect();
        let row = square
            .with_max_y(square.top() + 1.0)
            .expand2(egui::vec2(3.0, 0.0));
        let shades = pixels(&mut harness, row);
        assert!(shades.iter().any(|px| px[0] < 0x90), "{view}: {shades:?}");

        press(&mut harness, egui::Key::D);
        wait_for_label(&mut harness, "Picture of b");
        wait_for_label(&mut harness, FOCUS);
        let at = fitted(&harness, "b", 400.0, 600.0).lerp_inside(egui::vec2(0.25, 0.75));
        assert!(focus_at(&harness, at), "{view}");

        // A photo with no focus point has no square.
        press(&mut harness, egui::Key::D);
        wait_for_label(&mut harness, "Picture of c");
        wait_for_overlay(&mut harness, "c, 1/250 s, f/2.8, ISO 400");
        assert!(harness.query_by_label(FOCUS).is_none(), "{view}");
        press(&mut harness, egui::Key::Home);
    }
}

/// Saves the crop `edges` of the stored photo in the sidecar of the JPEG `name` in `folder`.
fn save_crop(folder: &Path, name: &str, edges: [f64; 4]) {
    let photo = cerno_core::pair([folder.join(name)]).remove(0);
    cerno_core::write_crop(&photo, cerno_core::Crop::new(edges)).unwrap();
}

#[test]
fn a_saved_crop_has_an_outline_with_the_shot_details_and_a_badge() {
    const CROP: &str = "Saved crop";
    let turned = |orientation| {
        let orientation = (Tag::Orientation, Value::Short(vec![orientation]));
        with_exif(&jpeg(600, 400, WHITE), vec![orientation])
    };
    let tmp = in_order(&[
        ("a.jpg", turned(1)),
        // Stored lying on its side, and turned 90° to the left to stand upright.
        ("b.jpg", turned(8)),
        ("c.jpg", turned(1)),
        ("d.jpg", turned(1)),
    ]);
    for name in ["a.jpg", "b.jpg", "d.jpg"] {
        save_crop(tmp.path(), name, [0.0, 0.25, 0.5, 1.0]);
    }
    let tilted = tmp.path().join("d.xmp");
    let text = fs::read_to_string(&tilted).unwrap();
    let text = text.replace(r#"crs:CropAngle="0""#, r#"crs:CropAngle="3""#);
    fs::write(&tilted, text).unwrap();
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "a  ·  JPG only  ·  Cropped");
    wait_for_label(&mut harness, "b  ·  JPG only  ·  Cropped");
    wait_for_label(&mut harness, "c  ·  JPG only");
    // Cerno doesn't apply a tilted crop.
    wait_for_label(&mut harness, "d  ·  JPG only");
    let outline = |harness: &Harness<'_, App>| {
        let node = harness.query_by_label(CROP)?;
        Some(node.rect())
    };
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        for (name, (width, height), [left, top, right, bottom]) in [
            ("a", (600.0, 400.0), [0.0, 0.25, 0.5, 1.0]),
            ("b", (400.0, 600.0), [0.25, 0.5, 1.0, 1.0]),
        ] {
            wait_for_label(&mut harness, &format!("Picture of {name}"));
            let picture = fitted(&harness, name, width, height);
            let kept = egui::Rect::from_min_max(
                picture.lerp_inside(egui::vec2(left, top)),
                picture.lerp_inside(egui::vec2(right, bottom)),
            );
            let shown = outline(&harness).expect("the crop's outline");
            let off = (shown.min - kept.min).length() + (shown.max - kept.max).length();
            assert!(off < 4.0, "{view}, {name}: {shown:?} for {kept:?}");
            // I hides it with the shot details.
            press(&mut harness, egui::Key::I);
            assert_eq!(outline(&harness), None, "{view}");
            press(&mut harness, egui::Key::I);
            assert!(outline(&harness).is_some(), "{view}");
            press(&mut harness, egui::Key::D);
        }
        for name in ["c", "d"] {
            wait_for_label(&mut harness, &format!("Picture of {name}"));
            assert_eq!(outline(&harness), None, "{view}, {name}");
            press(&mut harness, egui::Key::D);
        }
        press(&mut harness, egui::Key::Home);
    }
}

/// Two photos with a focus point, with the details of both loaded and the picture of the first.
fn open_two_focused(
    set_up: impl FnOnce(App) -> App + 'static,
) -> (tempfile::TempDir, Harness<'static, App>) {
    let photo = focused(&jpeg(600, 400, WHITE), [600, 400], [150, 100], 1);
    let tmp = in_order(&[("a.jpg", photo.clone()), ("b.jpg", photo)]);
    let mut harness = open_with(tmp.path(), set_up);
    wait_for_label(&mut harness, "Picture of a");
    until(&mut harness, "the shot details", |harness| {
        harness.state().has_all_details()
    });
    (tmp, harness)
}

fn square_shows(harness: &Harness<'_, App>) -> bool {
    harness.query_by_label(FOCUS).is_some()
}

#[test]
fn f_and_i_each_hide_only_their_own_part_in_every_view() {
    let (_tmp, mut harness) = open_two_focused(|app| app);
    for view in ["strip", "grid", "full view"] {
        match view {
            "grid" => press(&mut harness, egui::Key::G),
            "full view" => enter_full_view(&mut harness),
            _ => {}
        }
        wait_for_label(&mut harness, "Picture of a");
        wait_for_label(&mut harness, FOCUS);
        press(&mut harness, egui::Key::F);
        assert!(!square_shows(&harness) && overlay_shows(&harness), "{view}");
        // It stays off while stepping.
        press(&mut harness, egui::Key::D);
        wait_for_label(&mut harness, "Picture of b");
        assert!(!square_shows(&harness), "{view}");
        press(&mut harness, egui::Key::F);
        assert!(square_shows(&harness), "{view}");
        press(&mut harness, egui::Key::I);
        assert!(square_shows(&harness) && !overlay_shows(&harness), "{view}");
        press(&mut harness, egui::Key::I);
        press(&mut harness, egui::Key::A);
    }
}

#[test]
fn i_and_f_held_down_act_once_and_not_at_all_while_a_dialog_is_open() {
    let (_tmp, mut harness) = open_two_focused(|app| app);
    type Shows = fn(&Harness<'_, App>) -> bool;
    let parts: [(_, Shows); 2] = [(egui::Key::I, overlay_shows), (egui::Key::F, square_shows)];
    for (pressed, shows) in parts {
        for repeat in [false, true, true] {
            harness.event(key_down(pressed, repeat));
            harness.run();
            assert!(!shows(&harness), "{pressed:?}");
        }
        harness.event(key(pressed, false, egui::Modifiers::NONE));
        press(&mut harness, pressed);
        for (opens, _) in DIALOGS {
            press(&mut harness, opens);
            press(&mut harness, pressed);
            press(&mut harness, egui::Key::Escape);
            assert!(shows(&harness), "{pressed:?}");
        }
    }
}

#[test]
fn settings_says_whether_the_square_shows_at_the_start_and_a_save_of_it_acts_at_once() {
    const SWITCH: &str = "Show the focus point";
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("settings.toml");
    let settings = cerno_core::Settings {
        show_focus_point: false,
        ..cerno_core::Settings::default()
    };
    settings.save(&file).unwrap();
    let (_tmp, mut harness) =
        open_two_focused(move |app| app.with_settings(Some(file), settings, None));
    assert!(!square_shows(&harness));
    press(&mut harness, egui::Key::F);
    assert!(square_shows(&harness));

    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Viewing").click();
    harness.run();
    // A save of another switch leaves what F did.
    let mut save_with = |switch| {
        harness.get_by_label(switch).scroll_to_me();
        harness.run();
        harness.get_by_label(switch).click();
        harness.run();
        save_settings(&mut harness);
        let shows = square_shows(&harness);
        press(&mut harness, egui::Key::Comma);
        shows
    };
    assert!(save_with("Sharpen developed raws"));
    assert!(save_with(SWITCH));
    assert!(!save_with(SWITCH));
    assert!(save_with(SWITCH));
}

#[test]
fn a_save_that_turns_the_square_on_shows_it_also_when_the_file_changed_since_the_start() {
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("settings.toml");
    let kept = file.clone();
    let (_tmp, mut harness) = open_two_focused(move |app| {
        app.with_settings(Some(kept), cerno_core::Settings::default(), None)
    });
    press(&mut harness, egui::Key::F);
    assert!(!square_shows(&harness));
    fs::write(&file, "[viewing]\nshow_focus_point = false\n").unwrap();
    press(&mut harness, egui::Key::Comma);
    harness.get_by_label("Viewing").click();
    harness.run();
    harness.get_by_label("Show the focus point").click();
    harness.run();
    save_settings(&mut harness);
    assert!(square_shows(&harness));
}

/// Waits until macOS has told of the photos written a moment before the folder opened, which then load
/// again. It's for the tests that press Shift+Z in one frame with other keys, which `press_shift_z`
/// can't do.
fn let_late_news_pass(harness: &mut Harness<'_, App>) {
    let opened = Instant::now();
    while cfg!(target_os = "macos") && opened.elapsed() < Duration::from_secs(3) {
        harness.step();
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// Draws frames until the photo has loaded since it last turned or changed. Shift+Z does nothing
/// before that.
fn wait_until_up_to_date(harness: &mut Harness<'_, App>) {
    // Takes in the news since the last frame, which can be a while ago.
    harness.step();
    until(harness, "the photo as it is now", |harness| {
        !harness.state().is_outdated()
    });
}

/// Shift+Z, pressed with the mouse at `mouse`, once the photo is up to date. News of its file can come
/// at any time, so the key is pressed again when that came in the key's own frame.
fn press_shift_z(harness: &mut Harness<'_, App>, mouse: egui::Pos2) {
    harness.event(egui::Event::PointerMoved(mouse));
    for _ in 0..10 {
        wait_until_up_to_date(harness);
        press_in_one_frame(harness, &[SHIFT_Z]);
        // The frame gets one pass, since a second one could take in news after the key had worked.
        let one = NonZeroUsize::MIN;
        let passes = (harness.ctx).options_mut(|o| std::mem::replace(&mut o.max_passes, one));
        harness.step();
        (harness.ctx).options_mut(|o| o.max_passes = passes);
        if !harness.state().is_outdated() {
            harness.run();
            return;
        }
    }
    panic!("news of the photo kept coming");
}

#[test]
fn shift_z_zooms_to_the_focus_point_from_fit_and_from_any_zoom() {
    let tmp = in_order(&[
        (
            "a.jpg",
            focused(&split_jpeg(RED, BLUE), [4000, 1000], [1999, 500], 1),
        ),
        (
            "b.jpg",
            focused(&split_jpeg(RED, BLUE), [4000, 1000], [2999, 500], 8),
        ),
    ]);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    // b first, at fit, so its details are there when it's stepped to while zoomed.
    for (key, picture) in [
        (egui::Key::D, "Picture of b"),
        (egui::Key::A, "Picture of a"),
    ] {
        press(&mut harness, key);
        wait_for_label(&mut harness, picture);
        wait_for_label(&mut harness, FOCUS);
    }
    let middle = egui::pos2(500.0, 350.0);
    let seam = [((494.0, 80.0), RED), ((506.0, 80.0), BLUE)];
    // From fit, wherever the mouse is.
    press_shift_z(&mut harness, egui::pos2(100.0, 350.0));
    assert!(focus_at(&harness, middle));
    wait_for_pixels(&mut harness, &seam, |_| true);
    // From where Z zoomed to, away from the point, and once more from there.
    press(&mut harness, egui::Key::Z);
    press(&mut harness, egui::Key::Z);
    wait_for_pixels(&mut harness, &[((997.0, 80.0), RED)], |_| true);
    for _ in 0..2 {
        press_shift_z(&mut harness, egui::pos2(100.0, 350.0));
        assert!(focus_at(&harness, middle));
        wait_for_pixels(&mut harness, &seam, |_| true);
    }
    // The next photo opens at the same place, and goes to its own point.
    press(&mut harness, egui::Key::D);
    wait_for_label(&mut harness, "Picture of b");
    // With the square hidden, which stays hidden.
    press(&mut harness, egui::Key::F);
    press_shift_z(&mut harness, egui::pos2(100.0, 350.0));
    assert!(!square_shows(&harness));
    press(&mut harness, egui::Key::F);
    assert!(focus_at(&harness, middle));
    // Esc goes back to fit, then to the browser view.
    press(&mut harness, egui::Key::Escape);
    assert!(harness.query_by_label("Open folder").is_none());
    press(&mut harness, egui::Key::Escape);
    harness.get_by_label("Open folder");
}

#[test]
fn shift_z_with_no_focus_point_zooms_like_z() {
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    // At 100%, the seam 100 points from the pointer at fit is 400 points away.
    press_shift_z(&mut harness, egui::pos2(400.0, 350.0));
    wait_for_pixels(
        &mut harness,
        &[((794.0, 350.0), RED), ((806.0, 350.0), BLUE)],
        |_| true,
    );
    press_shift_z(&mut harness, egui::pos2(400.0, 350.0));
    wait_for_split_photo_at_fit(&mut harness);
}

#[test]
fn zoom_keys_pressed_in_one_frame_act_in_order() {
    let photo = focused(&split_jpeg(RED, BLUE), [4000, 1000], [1999, 500], 1);
    let (_tmp, mut harness) = open_full_photo(photo);
    let_late_news_pass(&mut harness);
    wait_for_label(&mut harness, FOCUS);
    let press_all = |harness: &mut Harness<'_, App>, keys: &[Pressed]| {
        wait_until_up_to_date(harness);
        press_in_one_frame(harness, keys);
        harness.run();
    };
    let [z, esc] = [egui::Key::Z, egui::Key::Escape].map(|key| (key, egui::Modifiers::NONE));
    // Zoomed already, Shift+Z stays zoomed, so Esc goes back to fit rather than leave full view.
    press_all(&mut harness, &[z, SHIFT_Z, esc]);
    wait_for_split_photo_at_fit(&mut harness);
    assert!(harness.query_by_label("Open folder").is_none());
    // Shift+Z then Z is back at fit, and another Z goes to the mouse.
    press_all(&mut harness, &[SHIFT_Z, z]);
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 350.0)));
    press_all(&mut harness, &[SHIFT_Z, z, z]);
    let seam = [((794.0, 350.0), RED), ((806.0, 350.0), BLUE)];
    wait_for_pixels(&mut harness, &seam, |_| true);
    press(&mut harness, egui::Key::Escape);
    press_all(&mut harness, &[z, SHIFT_Z]);
    assert!(focus_at(&harness, egui::pos2(500.0, 350.0)));
}

#[test]
fn a_photo_that_wont_load_doesnt_zoom_so_esc_leaves_full_view() {
    let photo = focused(&split_jpeg(RED, BLUE), [4000, 1000], [1999, 500], 1);
    let tmp = in_order(&[("a.jpg", photo), ("b.jpg", b"not a photo".to_vec())]);
    let mut harness = open(tmp.path());
    let plain = |key| (key, egui::Modifiers::NONE);
    let (z, esc) = (plain(egui::Key::Z), plain(egui::Key::Escape));
    for keys in [
        &[z, esc][..],
        &[SHIFT_Z, esc],
        &[plain(egui::Key::A), z, D, esc],
    ] {
        press(&mut harness, egui::Key::Home);
        enter_full_view(&mut harness);
        wait_for_label(&mut harness, "Picture of a");
        press(&mut harness, egui::Key::D);
        wait_for_label(&mut harness, "Can't show b");
        press_in_one_frame(&mut harness, keys);
        harness.run();
        assert!(harness.query_by_label("Open folder").is_some(), "{keys:?}");
    }
    // Nor does it leave a zoom for the next photo.
    enter_full_view(&mut harness);
    wait_for_label(&mut harness, "Can't show b");
    press_in_one_frame(&mut harness, &[z, plain(egui::Key::A)]);
    wait_for_label(&mut harness, FOCUS);
    wait_for_split_photo_at_fit(&mut harness);
}

#[test]
fn esc_after_a_step_and_shift_z_in_one_frame_goes_back_to_fit() {
    // The first photo has no focus point, and the next one has.
    let photo = focused(&split_jpeg(RED, BLUE), [4000, 1000], [1999, 500], 1);
    let tmp = in_order(&[("a.jpg", split_jpeg(RED, BLUE)), ("b.jpg", photo)]);
    let mut harness = open(tmp.path());
    enter_full_view(&mut harness);
    press(&mut harness, egui::Key::D);
    wait_for_label(&mut harness, "Picture of b");
    wait_for_label(&mut harness, FOCUS);
    press(&mut harness, egui::Key::A);
    press(&mut harness, egui::Key::Z);
    let none = egui::Modifiers::NONE;
    harness.input_mut().events.extend([
        key(egui::Key::D, true, none),
        key(egui::Key::Z, true, egui::Modifiers::SHIFT),
        key(egui::Key::Escape, true, none),
    ]);
    harness.run();
    wait_for_label(&mut harness, "Picture of b");
    wait_for_label(&mut harness, FOCUS);
    assert!(harness.query_by_label("Open folder").is_none());
    let at = fitted(&harness, "b", 4000.0, 1000.0).center();
    assert!(focus_at(&harness, at), "it's still zoomed");
}

#[test]
fn g_after_shift_z_and_esc_in_one_frame_switches_the_layout_when_they_left_full_view() {
    let tmp = in_order(&[("a.jpg", exposed_jpeg((1, 250), 28, 400))]);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "Picture of a");
    let strip = harness.get_by_label("Picture of a").rect();
    enter_full_view(&mut harness);
    let_late_news_pass(&mut harness);
    wait_for_label(&mut harness, "Picture of a");
    // Its details have loaded, and they have no focus point.
    wait_for_overlay(&mut harness, "a, 1/250 s, f/2.8, ISO 400");
    press(&mut harness, egui::Key::Z);
    wait_until_up_to_date(&mut harness);
    let none = egui::Modifiers::NONE;
    harness.input_mut().events.extend([
        // Out to fit, as Z does, then out of full view, then to the grid.
        key(egui::Key::Z, true, egui::Modifiers::SHIFT),
        key(egui::Key::Escape, true, none),
        key(egui::Key::G, true, none),
    ]);
    harness.run();
    harness.get_by_label("Open folder");
    wait_for_label(&mut harness, "Picture of a");
    let grid = harness.get_by_label("Picture of a").rect();
    assert!(grid.width() < strip.width(), "it stayed in the strip");
}

const LEFT: Pressed = (egui::Key::OpenBracket, egui::Modifiers::NONE);
const RIGHT: Pressed = (egui::Key::CloseBracket, egui::Modifiers::NONE);

/// Waits until full view shows `split_jpeg(RED, BLUE)` upright, with these colours at its top and
/// bottom.
fn wait_for_upright(harness: &mut Harness<'_, App>, top: [u8; 3], bottom: [u8; 3]) {
    let film = rgb(look::VIEW);
    let checks = [
        ((500.0, 100.0), top),
        ((500.0, 600.0), bottom),
        ((300.0, 350.0), film),
    ];
    wait_for_pixels(harness, &checks, |_| true);
}

/// Waits until the current photo, a `split_jpeg` of red and blue, shows turned right in the picture and
/// in the thumbnail, whose cell has `label`.
fn wait_for_both_upright(harness: &mut Harness<'_, App>, label: &str) {
    let picture = the_picture(harness).rect();
    let checks = [picture, thumbnail(harness, label)].map(|space| {
        let (at, by) = (space.center(), space.height() * 0.3);
        [((at.x, at.y - by), RED), ((at.x, at.y + by), BLUE)]
    });
    wait_for_pixels(harness, checks.as_flattened(), |_| true);
}

#[test]
fn the_bracket_keys_turn_the_photo_in_full_view_and_four_turns_bring_it_back() {
    let bytes = split_jpeg(RED, BLUE);
    let (tmp, mut harness) = open_full_photo(bytes.clone());
    wait_for_split_photo_at_fit(&mut harness);
    press_in_one_frame(&mut harness, &[RIGHT]);
    wait_for_upright(&mut harness, RED, BLUE);
    wait_for_orientation(&tmp.path().join("photo.jpg"), Some(6));
    press_in_one_frame(&mut harness, &[LEFT]);
    wait_for_split_photo_at_fit(&mut harness);
    assert!(sidecars(tmp.path()).is_empty());
    press_in_one_frame(&mut harness, &[LEFT]);
    wait_for_upright(&mut harness, BLUE, RED);
    press_in_one_frame(&mut harness, &[LEFT, LEFT, LEFT]);
    wait_for_split_photo_at_fit(&mut harness);
    assert!(sidecars(tmp.path()).is_empty());
    assert_eq!(fs::read(tmp.path().join("photo.jpg")).unwrap(), bytes);
}

#[test]
fn a_turn_shows_on_the_picture_and_the_thumbnail_and_stays_after_a_restart() {
    let bytes = split_jpeg(RED, BLUE);
    let tmp = tempfile::tempdir().unwrap();
    let cache = tempfile::tempdir().unwrap();
    fs::write(tmp.path().join("photo.jpg"), &bytes).unwrap();
    let mut harness = open_cached(tmp.path(), cache.path());
    let thumb = thumbnail(&harness, "photo  ·").center();
    // The thumbnail is in the cache as the camera shot it.
    let before = [
        ((thumb.x - 40.0, thumb.y), RED),
        ((thumb.x + 40.0, thumb.y), BLUE),
    ];
    wait_for_pixels(&mut harness, &before, |_| true);
    press_in_one_frame(&mut harness, &[RIGHT]);
    wait_for_both_upright(&mut harness, "photo  ·");
    // Turned and marked in one moment, and the window closed right after, it keeps both.
    press_in_one_frame(&mut harness, &[LEFT, X, RIGHT]);
    harness.step();
    drop(harness);
    wait_for_orientation(&tmp.path().join("photo.jpg"), Some(6));
    wait_for_mark(
        &tmp.path().join("photo.jpg"),
        Some(cerno_core::Mark::Delete),
    );
    let mut harness = open_cached(tmp.path(), cache.path());
    // The mark dims the thumbnail.
    press_in_one_frame(&mut harness, &[(egui::Key::Num0, egui::Modifiers::NONE)]);
    wait_for_both_upright(&mut harness, "photo  ·");
    assert_eq!(fs::read(tmp.path().join("photo.jpg")).unwrap(), bytes);
}

#[test]
fn a_turn_key_held_down_turns_once_and_not_at_all_with_a_modifier_or_in_a_dialog() {
    let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    for modifiers in [egui::Modifiers::COMMAND, egui::Modifiers::SHIFT] {
        harness.key_press_modifiers(modifiers, egui::Key::CloseBracket);
        harness.run();
    }
    press(&mut harness, egui::Key::Comma);
    press(&mut harness, egui::Key::CloseBracket);
    press(&mut harness, egui::Key::Escape);
    for repeat in [false, true, true] {
        harness.event(key_down(egui::Key::CloseBracket, repeat));
        harness.step();
    }
    wait_for_upright(&mut harness, RED, BLUE);
    drop(harness);
    wait_for_orientation(&tmp.path().join("photo.jpg"), Some(6));
}

#[test]
fn a_bracket_let_go_after_alt_gr_turns_the_photo_the_next_time() {
    use egui::Key::{CloseBracket, Minus, Plus};
    // On a Spanish keyboard and on a French one: where ] sits, and what's on that key without AltGr.
    for (sits, plain) in [(CloseBracket, Plus), (Minus, Minus)] {
        let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
        for orientation in [6, 3] {
            harness.event(typed(CloseBracket, sits, true, false));
            harness.run();
            harness.event(typed(plain, sits, false, false));
            harness.run();
            wait_for_orientation(&tmp.path().join("photo.jpg"), Some(orientation));
        }
    }
}

#[test]
fn option_types_a_bracket_only_on_a_mac() {
    let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    let shift_option = egui::Modifiers::ALT | egui::Modifiers::SHIFT;
    for modifiers in [egui::Modifiers::ALT, shift_option] {
        harness.key_press_modifiers(modifiers, egui::Key::CloseBracket);
        harness.run();
    }
    drop(harness);
    let turned = cfg!(target_os = "macos").then_some(3);
    wait_for_orientation(&tmp.path().join("photo.jpg"), turned);
}

#[test]
fn the_focus_square_and_shift_z_follow_a_turned_photo() {
    // Focused a quarter of the way in from the left.
    let photo = focused(&split_jpeg(RED, BLUE), [4000, 1000], [999, 500], 1);
    let (_tmp, mut harness) = open_full_photo(photo);
    let turns: [(&[Pressed], _, _, _); 2] = [
        (&[RIGHT], RED, BLUE, 0.25),
        (&[LEFT, LEFT], BLUE, RED, 0.75),
    ];
    for (keys, top, bottom, down) in turns {
        press_in_one_frame(&mut harness, keys);
        wait_for_upright(&mut harness, top, bottom);
        wait_for_label(&mut harness, FOCUS);
        let photo = fitted(&harness, "photo", 1000.0, 4000.0);
        assert!(focus_at(&harness, photo.lerp_inside(egui::vec2(0.5, down))));
        press_shift_z(&mut harness, egui::pos2(100.0, 100.0));
        assert!(focus_at(&harness, egui::pos2(500.0, 350.0)));
        wait_for_pixels(&mut harness, &[((300.0, 350.0), RED)], |_| true);
    }
}

#[test]
fn shift_z_right_after_a_turn_waits_for_the_turned_picture_unless_theres_no_point() {
    let photo = focused(&split_jpeg(RED, BLUE), [4000, 1000], [999, 500], 1);
    let esc = (egui::Key::Escape, egui::Modifiers::NONE);
    let plain = exposed_jpeg((1, 250), 28, 400);
    for (photo, loaded, zooms) in [
        (photo, FOCUS, false),
        (plain, "Shot details: photo, 1/250 s, f/2.8, ISO 400", true),
    ] {
        let (_tmp, mut harness) = open_full_photo(photo);
        let_late_news_pass(&mut harness);
        press(&mut harness, egui::Key::I);
        wait_for_label(&mut harness, loaded);
        wait_until_up_to_date(&mut harness);
        // Esc leaves full view when Shift+Z did nothing, and goes back to fit when it zoomed.
        press_in_one_frame(&mut harness, &[RIGHT, SHIFT_Z, esc]);
        harness.run();
        let left = harness.query_by_label("Open folder").is_some();
        assert_eq!(left, !zooms);
    }
}

#[test]
fn a_zoomed_photo_turns_back_to_fit() {
    let (_tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    wait_for_split_photo_at_fit(&mut harness);
    harness.event(egui::Event::PointerMoved(egui::pos2(900.0, 350.0)));
    press(&mut harness, egui::Key::Z);
    wait_for_pixels(&mut harness, &[((100.0, 350.0), BLUE)], |_| true);
    press_in_one_frame(&mut harness, &[RIGHT]);
    wait_for_upright(&mut harness, RED, BLUE);
}

#[test]
fn a_photo_that_cant_be_turned_says_why_and_shows_as_it_was() {
    let (tmp, mut harness) = open_full_photo(split_jpeg(RED, BLUE));
    // Not a sidecar that Cerno can edit.
    fs::write(tmp.path().join("photo.xmp"), b"\xff\xfe").unwrap();
    press_in_one_frame(&mut harness, &[RIGHT]);
    wait_for_label(
        &mut harness,
        "Can't turn photo: the sidecar isn't UTF-8 text",
    );
    wait_for_split_photo_at_fit(&mut harness);
    let sidecar = fs::read(tmp.path().join("photo.xmp")).unwrap();
    assert_eq!(sidecar, b"\xff\xfe");
}

#[test]
fn a_duplicate_says_why_it_cant_be_turned() {
    let tmp = shoot(&[("a.jpeg", 1), ("a.jpg", 2)]);
    let mut harness = open(tmp.path());
    press(&mut harness, egui::Key::D);
    press(&mut harness, egui::Key::CloseBracket);
    harness.get_by_label_contains("a.jpg can't be turned.");
    assert!(sidecars(tmp.path()).is_empty());
}

/// A small JPEG with this number in a burst, as a Fujifilm camera would write it. A single shot has a 0.
fn frame(number: u16) -> Vec<u8> {
    // `SequenceNumber`.
    let fields = vec![maker_notes(0x1101, 1, [number, 0])];
    with_exif(&jpeg(60, 40, [90; 3]), fields)
}

/// A folder of photos p0 and on with these numbers in a burst.
fn numbered_frames(numbers: &[u16]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for (i, number) in numbers.iter().enumerate() {
        fs::write(tmp.path().join(format!("p{i}.jpg")), frame(*number)).unwrap();
    }
    tmp
}

/// Where the line of a burst runs under the photo with `label`: how far it is from each side of the
/// cell, or None when there's no line.
fn burst_line(harness: &mut Harness<'_, App>, label: &str) -> Option<[usize; 2]> {
    let cell = harness.get_by_label_contains(label).rect();
    let across = cell.with_min_y(cell.bottom() - 4.0);
    let across = across.with_max_y(cell.bottom() - 3.0);
    let line = pixels(harness, across);
    let [r, ..] = rgb(look::BURST);
    // The strip's content fades toward its ends, which dims a line there a little.
    let on = |px: &[u8; 4]| px[..3].iter().all(|c| c.abs_diff(r) < 25);
    let (first, last) = (line.iter().position(on)?, line.iter().rposition(on)?);
    assert!(line[first..=last].iter().all(on), "a gap in the line");
    Some([first, line.len() - 1 - last])
}

#[test]
fn the_frames_of_a_burst_share_a_line_and_the_status_bar_gives_their_place() {
    // More frames than those near the current photo. The grid has five photos to a row.
    let tmp = numbered_frames(&[0, 1, 2, 3, 4, 5, 6, 0, 1]);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "p6  ·  JPG only  ·  Burst 6 of 6");
    for grid in [false, true] {
        if grid {
            press(&mut harness, egui::Key::G);
        }
        press(&mut harness, egui::Key::Home);
        assert_eq!(pictured(&harness), "p0");
        assert_eq!(burst_line(&mut harness, "p0  ·"), None);
        assert_eq!(burst_line(&mut harness, "p1  ·"), Some([4, 0]));
        for middle in ["p2  ·", "p3  ·", "p4  ·"] {
            assert_eq!(burst_line(&mut harness, middle), Some([0, 0]), "{middle}");
        }
        press(&mut harness, egui::Key::D);
        assert_eq!(pictured(&harness), "p1");
        harness.get_by_label("Burst 1 of 6");
        for _ in 0..5 {
            press(&mut harness, egui::Key::D);
        }
        assert_eq!(pictured(&harness), "p6");
        harness.get_by_label("Burst 6 of 6");
        assert_eq!(burst_line(&mut harness, "p6  ·"), Some([0, 4]));
        // A frame on its own isn't a burst.
        press(&mut harness, egui::Key::End);
        assert_eq!(pictured(&harness), "p8");
        assert_eq!(text_after(&harness, "Burst "), None);
        assert_eq!(burst_line(&mut harness, "p8  ·"), None);
    }
}

#[test]
fn the_frames_left_of_a_burst_stay_one_when_its_first_goes() {
    let tmp = numbered_frames(&[1, 2, 3, 0]);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "p2  ·  JPG only  ·  Burst 3 of 3");
    fs::remove_file(tmp.path().join("p0.jpg")).unwrap();
    wait_for_label(&mut harness, "Burst 1 of 2");
    assert_eq!(pictured(&harness), "p1");
    assert_eq!(burst_line(&mut harness, "p1  ·"), Some([4, 0]));
    assert_eq!(burst_line(&mut harness, "p2  ·"), Some([0, 4]));
    fs::remove_file(tmp.path().join("p1.jpg")).unwrap();
    wait_for_label(&mut harness, "p2  ·  JPG only");
    assert_eq!(pictured(&harness), "p2");
    assert_eq!(text_after(&harness, "Burst "), None);
    assert_eq!(burst_line(&mut harness, "p2  ·"), None);
}

#[test]
fn a_save_of_the_setting_puts_edited_copies_in_their_burst_and_takes_them_out() {
    let tmp = numbered_frames(&[1, 2, 3]);
    let copy = jpeg(60, 40, [90; 3]);
    fs::write(tmp.path().join("p1-edit.jpg"), copy).unwrap();
    let config = tempfile::tempdir().unwrap();
    let file = config.path().join("settings.toml");
    let mut harness = open_with(tmp.path(), move |app| {
        app.with_settings(Some(file), cerno_core::Settings::default(), None)
    });
    let (whole, start, end, none) = (Some([0, 0]), Some([4, 0]), Some([0, 4]), None);
    // Each photo's place as its cell gives it, and its line.
    let off = [
        ("  ·  Burst 1 of 3", start),
        ("  ·  Burst 2 of 3", end),
        ("", none),
        ("  ·  Burst 3 of 3", Some([4, 4])),
    ];
    let on = [
        ("  ·  Burst 1 of 4", start),
        ("  ·  Burst 2 of 4", whole),
        ("  ·  Burst 3 of 4", whole),
        ("  ·  Burst 4 of 4", end),
    ];
    for (n, expected) in [off, on, off].into_iter().enumerate() {
        if n > 0 {
            press(&mut harness, egui::Key::Comma);
            harness.get_by_label("Viewing").click();
            harness.run();
            let copies = "Show edited copies as part of a burst";
            // It's below the edge of the dialog until it's scrolled into view.
            harness.get_by_label(copies).scroll_to_me();
            harness.run();
            harness.get_by_label(copies).click();
            harness.run();
            save_settings(&mut harness);
        }
        press(&mut harness, egui::Key::Home);
        for (name, (place, line)) in ["p0", "p1", "p1-edit", "p2"].iter().zip(expected) {
            let cell = format!("{name}  ·  JPG only{place}");
            wait_for_label(&mut harness, &cell);
            assert_eq!(pictured(&harness), *name);
            let shown = text_after(&harness, "Burst ").map(|place| format!("  ·  Burst {place}"));
            assert_eq!(shown.unwrap_or_default(), place, "{name}");
            assert_eq!(burst_line(&mut harness, &cell), line, "{name}");
            press(&mut harness, egui::Key::D);
        }
    }
}

#[test]
fn a_burst_place_stays_put_as_it_gains_a_digit() {
    let tmp = tempfile::tempdir().unwrap();
    let frames = numbered_frames(&[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]);
    fs::rename(frames.path(), tmp.path().join("sub")).unwrap();
    let last = tmp.path().join("sub/p9.jpg");
    for photo in [tmp.path().join("sub/p0.jpg"), last] {
        mark(&photo, cerno_core::Mark::Move("./gone".into()));
    }
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "Burst 1 of 10");
    wait_for_label(&mut harness, "marked to move to ./gone");
    let lefts = |harness: &Harness<'_, App>, place: &str| {
        ["in sub", place, "marked to move to ./gone"]
            .map(|note| harness.get_by_label(note).rect().left())
    };
    let first = lefts(&harness, "Burst 1 of 10");
    press(&mut harness, egui::Key::End);
    assert_eq!(lefts(&harness, "Burst 10 of 10"), first);
}

#[test]
fn a_folder_opened_again_shows_no_burst_from_before() {
    let tmp = numbered_frames(&[1, 2, 3]);
    let mut harness = open(tmp.path());
    wait_for_label(&mut harness, "Burst 1 of 3");
    let single_shots = numbered_frames(&[0, 0, 0]);
    for name in ["p0.jpg", "p1.jpg", "p2.jpg"] {
        fs::copy(single_shots.path().join(name), tmp.path().join(name)).unwrap();
    }
    harness.state_mut().open(tmp.path().to_path_buf());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !harness.state().has_all_details() || query_picture(&harness).is_none() {
        assert!(Instant::now() < deadline, "the folder never opened again");
        harness.step();
        assert_eq!(harness.query_all_by_label_contains("Burst").count(), 0);
    }
}

#[test]
fn a_burst_keeps_its_places_when_the_filter_hides_some_frames() {
    let tmp = numbered_frames(&[1, 2, 3, 4, 0]);
    for i in [1, 2, 4] {
        let photo = tmp.path().join(format!("p{i}.jpg"));
        mark(&photo, cerno_core::Mark::Delete);
    }
    let mut harness = open(tmp.path());
    pick_filter(&mut harness, "Show Unmarked, 2 photos");
    wait_for_label(&mut harness, "p3  ·  JPG only  ·  Burst 4 of 4");
    assert_eq!(cells(&harness), ["p0", "p3"]);
    // The two are side by side now.
    assert_eq!(burst_line(&mut harness, "p0  ·"), Some([4, 0]));
    assert_eq!(burst_line(&mut harness, "p3  ·"), Some([0, 4]));
    press(&mut harness, egui::Key::D);
    assert_eq!(pictured(&harness), "p3");
    harness.get_by_label("Burst 4 of 4");
}
