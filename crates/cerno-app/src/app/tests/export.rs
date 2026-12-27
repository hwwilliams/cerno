//! The Export dialog, and an export that runs.

use super::*;

/// A window on three photos, all selected, that exports them with each photo held at a gate
/// (`ExportRun::start_gated`). It gives the window once the export has started, and then the
/// gate's other end. Taken in that order, the gate's end is dropped first, so a failed test lets
/// the export end.
fn held_export() -> (
    tempfile::TempDir,
    Harness<'static, App>,
    mpsc::SyncSender<()>,
) {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        let jpeg = crate::thumbs::tests::jpeg(48, 32);
        fs::write(tmp.path().join(format!("{name}.jpg")), jpeg).unwrap();
    }
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    select_all(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 800.0])
        .build_eframe(|cc| styled(cc, app));
    let (word, gate) = mpsc::sync_channel(0);
    harness.state_mut().export.gate = Some(gate);
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Export 3 photos", |h| {
        h.query_by_label("Export 3 photos").is_some()
    });
    // Once it has come to rest, as a click on a button that moves misses it.
    harness.run();
    harness.get_by_label("Export 3 photos").click();
    step_until(&mut harness, "Exporting 0 of 3", |h| {
        h.query_by_label("Exporting 0 of 3").is_some()
    });
    (tmp, harness, word)
}

/// Presses Stop while the first photo is at the gate, and lets it go on. Stop finishes it.
fn stop_at_the_first(harness: &mut Harness<'_, App>, word: &mpsc::SyncSender<()>) {
    // The first photo has come to the gate, so it's past the point where Stop would keep it.
    word.send(()).unwrap();
    harness.get_by_label("Stop").click();
    step_until(harness, "Stopping…", |h| {
        h.query_by_label("Stopping…").is_some()
    });
    let stopping = harness.get_by_label("Stopping…");
    assert!(stopping.accesskit_node().is_disabled());
    word.send(()).unwrap();
    let done = "Stopped. Exported 1 of 3 photos to ./export.";
    step_until(harness, done, |h| h.query_by_label(done).is_some());
    assert!(harness.query_by_label_contains("Exporting").is_none());
}

/// The export runs behind the window, with its progress and a Stop button in the status bar.
#[test]
fn the_status_bar_shows_the_exports_progress_and_stop_finishes_the_photo_its_at() {
    let (tmp, mut harness, word) = held_export();
    stop_at_the_first(&mut harness, &word);
    let exported = fs::read_dir(tmp.path().join("export")).unwrap().count();
    assert_eq!(exported, 1);
}

/// Full view has no status bar, so a bar of its own shows the export, under the picture (D-158).
#[test]
fn full_view_shows_the_exports_progress_and_stop_while_it_runs() {
    let (_tmp, mut harness, word) = held_export();
    let open_folder = |h: &Harness<'_, App>| h.query_by_label("Open folder").is_some();
    assert!(open_folder(&harness));
    harness.key_press(egui::Key::Enter);
    step_until(&mut harness, "full view with no folder list", |h| {
        h.state().full_view && !open_folder(h)
    });
    let bar = harness.get_by_label("Exporting 0 of 3").rect();
    let window = harness.ctx.content_rect();
    assert!(
        bar.bottom() <= window.bottom() && bar.top() > window.bottom() - 60.0,
        "{bar:?}"
    );
    let picture = harness.get_by_role(egui::accesskit::Role::Image).rect();
    assert!(picture.bottom() <= bar.top(), "{picture:?} {bar:?}");
    let place = harness.get_by_label("Photo 1 of 3").rect();
    assert!(place.bottom() <= bar.top(), "{place:?} {bar:?}");
    // The pointer hides when it rests on the picture, but not on Stop (D-62).
    let rests = |harness: &mut Harness<'_, App>| {
        let frames = ((HIDE_AFTER + 0.5) / harness.ctx.input(|i| i.stable_dt) as f64) as usize;
        harness.run_steps(frames);
        harness.output().platform_output.cursor_icon != egui::CursorIcon::None
    };
    harness.get_by_label("Stop").hover();
    assert!(rests(&mut harness), "the pointer hid on Stop");
    harness.get_by_role(egui::accesskit::Role::Image).hover();
    assert!(!rests(&mut harness), "the pointer stayed on the picture");
    stop_at_the_first(&mut harness, &word);
    assert!(harness.state().full_view);
}

#[test]
fn export_sizes_follow_the_border_checkbox_and_sidecar() {
    let tmp = shoot(&["a.jpg"]);
    let path = tmp.path().join("a.jpg");
    fs::write(&path, crate::thumbs::tests::jpeg(600, 400)).unwrap();
    let photo = cerno_core::pair([path]).remove(0);
    let mut border = cerno_core::Border::default();
    border.shape = cerno_core::BorderShape::Square;
    cerno_core::write_border(&photo, Some(border)).unwrap();
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 900.0])
        .build_eframe(|cc| styled(cc, app));
    step_until(&mut harness, "a  ·  JPG only  ·  With a border", |h| {
        h.query_by_label("a  ·  JPG only  ·  With a border")
            .is_some()
    });
    harness.key_press(egui::Key::E);
    let borders = "Add borders";
    let square = "24 MP: 648 × 648 px (0.4 MP), quality 90";
    let bare = "24 MP: 600 × 400 px (0.2 MP), quality 90";
    let wait_for_size = |h: &mut Harness<'_, App>, size| {
        step_until(h, size, |h| h.query_by_label(size).is_some());
    };
    wait_for_size(&mut harness, square);
    harness.run();
    let buttons = |h: &Harness<'_, App>| {
        ["Cancel", "Export 1 photo"].map(|label| h.get_by_label(label).rect())
    };
    for size in [bare, square] {
        let before = buttons(&harness);
        harness.get_by_label(borders).click();
        wait_for_size(&mut harness, size);
        assert_eq!(buttons(&harness), before);
    }
    border.shape = cerno_core::BorderShape::FourByFive;
    cerno_core::write_border(&photo, Some(border)).unwrap();
    wait_for_size(&mut harness, "24 MP: 648 × 810 px (0.5 MP), quality 90");
}

#[test]
fn tab_shows_each_choice_it_moves_to_in_the_export_dialog() {
    let tmp = shoot(&["a.jpg"]);
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Export 1 photo", |h| {
        h.query_by_label("Export 1 photo").is_some()
    });
    // It adds the fields for a size of the user's own.
    harness.get_by_label_contains("Custom: ").click_accesskit();
    step_until(&mut harness, "Quality", |h| {
        h.query_all_by_label("Quality").next().is_some()
    });
    harness.get_by_label("Apply crops").focus();
    step_until(&mut harness, "Apply crops", |h| {
        has_keyboard(h, "Apply crops")
    });
    harness.key_press(egui::Key::Tab);
    step_until(&mut harness, "Add borders", |h| {
        has_keyboard(h, "Add borders")
    });
    dialog::tab_shows_each_control(&mut harness, 16);
}
