//! Drives the window with egui_kittest: clicks folders and photos by their labels and checks
//! what the bars show. No real window or display is needed.

use std::fs::{self, File};
use std::path::Path;
use std::time::{Duration, Instant};

use cerno_app::app::App;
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
    let mut harness = Harness::builder()
        .with_size([1000.0, 700.0])
        .build_eframe(move |cc| App::new(&cc.egui_ctx, Some(folder)));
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
fn clicking_a_photo_names_it_in_the_status_bar() {
    let tmp = shoot(&[("a.jpg", 3), ("x/y/c.raf", 1)]);
    let mut harness = open(tmp.path());
    harness.get_by_label("No photo selected");
    harness.get_by_label("c  ·  RAF only  ·  x/y").click();
    harness.run();
    harness.get_by_label("c · in x/y · RAF only");
}

#[test]
fn a_missing_folder_says_why() {
    let tmp = tempfile::tempdir().unwrap();
    let harness = open(&tmp.path().join("gone"));
    harness.get_by_label_contains("Can't open");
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
