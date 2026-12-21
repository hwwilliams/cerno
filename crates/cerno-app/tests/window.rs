//! Drives the window with egui_kittest: clicks folders and photos by their labels and checks
//! what the bars show. No real window or display is needed.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};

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
    let folder = folder.to_path_buf();
    // Thumbnails coming in ask for frames as they load, so the window can take a few more frames
    // than the default 4 to settle on a slow machine.
    let mut harness = Harness::builder()
        .with_size([1000.0, 700.0])
        .with_max_steps(30)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, Some(folder), None));
    let deadline = Instant::now() + Duration::from_secs(10);
    while harness.state().is_scanning() {
        assert!(Instant::now() < deadline, "the scan never ended");
        harness.step();
        std::thread::sleep(Duration::from_millis(1));
    }
    harness.run();
    harness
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
fn the_status_bar_names_the_first_photo_then_the_one_clicked() {
    let tmp = shoot(&[("a.jpg", 3), ("x/y/c.raf", 1)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("c · in x/y · RAF only");
    harness.get_by_label("a  ·  JPG only").click();
    harness.run();
    harness.get_by_label("a · JPG only");
}

#[test]
fn a_missing_folder_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let harness = open(&tmp.path().join("gone"));
    harness.get_by_label_contains("Can't open");
}

/// Scrolls the list under its first row as far as it goes.
fn scroll_to_the_end(harness: &mut Harness<'static, App>, first_row: &str) {
    harness.get_by_label_contains(first_row).hover();
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -1.0e7),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    // The scroll eases into place over a few frames.
    harness.run_steps(30);
}

#[test]
fn the_last_of_3000_rows_scrolls_to_the_bottom_of_the_list() {
    let files: Vec<String> = (0..3000).map(|i| format!("p{i:04}.jpg")).collect();
    let tmp = shoot(&files.iter().map(|f| (f.as_str(), 0)).collect::<Vec<_>>());
    let mut harness = open(tmp.path());
    harness.set_size(egui::vec2(600.0, 400.0));
    harness.run();
    scroll_to_the_end(&mut harness, "p0000  ·");
    let last = harness.get_by_label_contains("p2999  ·").rect();
    let status = harness.get_by_label("p0000 · JPG only").rect();
    // The last row ends at the bottom of the list: neither under the status bar nor above a
    // gap, which would mean the rows aren't where the scroll area expects them.
    let gap = status.top() - last.bottom();
    assert!(
        (0.0..last.height()).contains(&gap),
        "the last row ends {gap} px above the status bar"
    );
}

#[test]
fn long_names_keep_rows_one_line_high() {
    let sub = "2026-12-20 a long walk through the old town at dawn, then the harbour";
    let tmp = shoot(&[
        ("a.jpg", 0),
        (
            &format!("{sub}/b with a long name that runs on and on and on.jpg"),
            0,
        ),
    ]);
    let mut harness = open(tmp.path());
    harness.set_size(egui::vec2(600.0, 400.0));
    harness.run();
    let short = harness.get_by_label("a  ·  JPG only").rect();
    let long = harness.get_by_label_contains("b with a long name").rect();
    assert_eq!(long.height(), short.height());
    // The tree keeps its width, so the list still has room.
    assert!(long.width() > 250.0, "the row is {} wide", long.width());
}

#[test]
fn a_picked_folder_opens_at_the_top_of_its_list() {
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
fn a_folder_picked_again_opens_at_the_top() {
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
    let locked = tmp.path().join("locked");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    // Root reads anything, so the folder isn't unreadable there.
    if fs::read_dir(&locked).is_ok() {
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
        return;
    }
    let mut harness = open(tmp.path());
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    harness.get_by_label("can't read");
    harness.get_by_label("locked").click();
    harness.run();
    harness.get_by_label_contains("Can't read");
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
    let pixels: Vec<u8> = rgb.repeat(width * height);
    turbojpeg::compress(
        turbojpeg::Image {
            pixels: pixels.as_slice(),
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

#[test]
fn each_row_shows_its_thumbnail_fitted_in_its_box() {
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
    let row = |harness: &Harness<'_, App>, label: &str| harness.get_by_label(label).rect();
    let (land, tall) = (
        row(&harness, "land  ·  JPG only"),
        row(&harness, "tall  ·  JPG only"),
    );
    // The thumbnail box is 72 × 48, 4 points in from the row's corner.
    let at = |rect: egui::Rect, x: f32, y: f32| (rect.min.x + 4.0 + x, rect.min.y + 4.0 + y);
    let checks = [
        // The landscape photo fills its box.
        (at(land, 4.0, 24.0), [220, 0, 0]),
        (at(land, 68.0, 24.0), [220, 0, 0]),
        // The portrait one stands in the middle, 32 wide, with nothing either side.
        (at(tall, 36.0, 24.0), [0, 0, 220]),
    ];
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        harness.step();
        let image = harness.render().unwrap();
        let near = |(x, y): (f32, f32), rgb: [u8; 3]| {
            let px = image.get_pixel(x as u32, y as u32).0;
            (0..3).all(|i| px[i].abs_diff(rgb[i]) < 30)
        };
        if checks.iter().all(|&(at_, rgb)| near(at_, rgb)) {
            assert!(!near(at(tall, 4.0, 24.0), [0, 0, 220]));
            assert!(!near(at(tall, 68.0, 24.0), [0, 0, 220]));
            break;
        }
        assert!(Instant::now() < deadline, "the thumbnails never showed");
        std::thread::sleep(Duration::from_millis(10));
    }
}
