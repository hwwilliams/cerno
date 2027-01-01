//! Selecting photos, and marking the ones selected.

use super::*;

/// Clicks photo `name` in the strip or the grid, with `modifiers` held down.
fn click_photo(harness: &mut Harness<'_, App>, name: &str, modifiers: egui::Modifiers) {
    let label = format!("{name}  ·");
    let at = harness.get_by_label_contains(&label).rect().center();
    click_holding(harness, at, egui::PointerButton::Primary, modifiers);
}

#[test]
fn ctrl_or_cmd_click_selects_photos_in_both_layouts_and_a_plain_click_selects_none() {
    let (_tmp, mut harness, _) = with_menu(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"], false);
    let command = egui::Modifiers::COMMAND;
    for name in ["b", "d", "c", "c"] {
        click_photo(&mut harness, name, command);
    }
    assert_eq!(selected(harness.state()), ["b", "d"]);
    assert_eq!(harness.state().current.index(), Some(0));
    harness.key_press(egui::Key::G);
    harness.run();
    assert_eq!(harness.state().layout, Layout::Grid);
    assert_eq!(selected(harness.state()), ["b", "d"]);
    click_photo(&mut harness, "b", command);
    // Shift doesn't take Ctrl or Cmd's place.
    click_photo(&mut harness, "a", command | egui::Modifiers::SHIFT);
    assert_eq!(selected(harness.state()), ["a", "d"]);
    assert_eq!(harness.state().current.index(), Some(0));
    click_photo(&mut harness, "c", egui::Modifiers::NONE);
    assert!(harness.state().selection.is_empty());
    assert_eq!(harness.state().current.index(), Some(2));
}

#[test]
fn esc_selects_no_photo_before_it_leaves_full_view() {
    let (_tmp, mut harness, _) = with_menu(&["a.jpg", "b.jpg"], false);
    click_photo(&mut harness, "b", egui::Modifiers::COMMAND);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().selection.is_empty());
    click_photo(&mut harness, "b", egui::Modifiers::COMMAND);
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(harness.state().full_view);
    (harness.state_mut().zoom).centre_on(egui::pos2(0.5, 0.5));
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().zoom.is_fit());
    assert_eq!(selected(harness.state()), ["b"]);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(harness.state().selection.is_empty());
    assert!(harness.state().full_view);
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!harness.state().full_view);
}

#[test]
fn esc_that_selects_no_photo_leaves_the_view_where_it_is() {
    let (_tmp, mut app) = open_jpegs(2);
    app.selection.toggle(&app.rows[1].key.clone());
    app.act(Act::Deselect, &egui::Context::default());
    assert!(app.selection.is_empty());
    assert!(!app.reveal);
}

#[test]
fn another_folder_or_filter_selects_no_photo_and_one_that_goes_leaves_the_selection() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "x/d.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    select_all(&mut app);
    app.pick_filter(Filter::Delete);
    assert!(app.selection.is_empty());
    app.pick_filter(Filter::All);
    select_all(&mut app);
    app.select_folder(tmp.path().join("x"));
    assert!(app.selection.is_empty());
    app.select_folder(tmp.path().to_path_buf());
    app.refresh();
    assert_eq!(names(&app), ["a", "b", "c", "d"]);
    select_all(&mut app);
    fs::remove_file(tmp.path().join("b.jpg")).unwrap();
    waits::until_true("the list without b.jpg", || {
        app.refresh();
        app.update_rows();
        names(&app) == ["a", "c", "d"]
    });
    assert_eq!(selected(&app), ["a", "c", "d"]);
    assert_eq!(app.selection.len(), 3);
}

/// Three JPEGs with every mark read, where a mark goes to the next photo when `go_to_next` says so.
fn three_to_mark(go_to_next: bool) -> (tempfile::TempDir, App) {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg"]);
    let settings = Settings {
        go_to_next,
        ..Settings::default()
    };
    let folder = Some(tmp.path().to_path_buf());
    let app = App::new(&egui::Context::default(), folder, None);
    let mut app = app.with_settings(None, settings, None);
    settle(&mut app);
    read_marks(&mut app);
    (tmp, app)
}

/// Which of the photos from `three_to_mark` have a sidecar, once every mark is written.
fn have_sidecars(tmp: &tempfile::TempDir, app: &App) -> [bool; 3] {
    wait_until_written(app);
    ["a.xmp", "b.xmp", "c.xmp"].map(|name| tmp.path().join(name).exists())
}

#[test]
fn a_mark_with_photos_selected_goes_to_them_and_leaves_the_current_photo_out() {
    for go_to_next in [false, true] {
        let (tmp, mut app) = three_to_mark(go_to_next);
        let keys = [0, 1].map(|i| app.rows[i].key.clone());
        keys.iter().for_each(|key| app.selection.toggle(key));
        app.current.pick(&app.rows, 2);
        app.mark(MarkKey::Delete);
        assert_eq!(have_sidecars(&tmp, &app), [true, true, false]);
        // The photo after the last one selected is the current one here either way.
        assert_eq!(app.current.index(), Some(2));
        assert_eq!(app.selection.len(), if go_to_next { 0 } else { 2 });
    }
}

#[test]
fn a_mark_in_full_view_goes_to_the_photo_shown_and_keeps_the_selection() {
    let (tmp, mut app) = three_to_mark(true);
    select_all(&mut app);
    app.full_view = true;
    app.mark(MarkKey::Delete);
    assert_eq!(have_sidecars(&tmp, &app), [true, false, false]);
    assert_eq!(app.current.index(), Some(1));
    assert_eq!(app.selection.len(), 3);
}

#[test]
fn the_strip_stays_where_its_scrolled_to_when_one_of_a_pair_leaves() {
    // The first one shows the strip.
    let (_tmp, mut harness) = found(200).next().unwrap();
    let app = harness.state_mut();
    app.current.pick(&app.rows, 0);
    app.reveal = true;
    assert!(on_screen(&mut harness));
    harness.state_mut().compare_key();
    harness.run_steps(5);
    // The strip is still at the start.
    harness.state_mut().go_to(199);
    assert!(!on_screen(&mut harness));
    harness.state_mut().stop_comparing();
    assert!(!on_screen(&mut harness));
}

#[test]
fn the_grid_comes_back_at_the_current_photo_when_one_of_a_pair_leaves() {
    // The second one shows the grid.
    let (_tmp, mut harness) = found(200).nth(1).unwrap();
    let app = harness.state_mut();
    app.current.pick(&app.rows, 0);
    app.reveal = true;
    assert!(on_screen(&mut harness));
    harness.state_mut().compare_key();
    harness.run_steps(5);
    let app = harness.state_mut();
    app.go_to(199);
    app.reveal = true;
    assert!(on_screen(&mut harness));
    // As when the other side's photo has left the list.
    harness.state_mut().stop_comparing();
    assert!(on_screen(&mut harness));
}

/// Two JPEGs that both have `mark`, open in the window with `./picks` as target 1. No mark has been read.
fn two_marked(mark: &Mark) -> (tempfile::TempDir, App) {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    for name in ["a.jpg", "b.jpg"] {
        let photo = cerno_core::pair([tmp.path().join(name)]).remove(0);
        cerno_core::write_mark(&photo, Some(mark)).unwrap();
    }
    let mut app = with_picks(tmp.path());
    app.update_rows();
    (tmp, app)
}

/// The marks that the sidecars of `a.jpg` and `b.jpg` hold, once every mark is written.
fn marks_of_two(tmp: &tempfile::TempDir, app: &App) -> [Option<Mark>; 2] {
    wait_until_written(app);
    ["a.jpg", "b.jpg"].map(|name| {
        let photo = cerno_core::pair([tmp.path().join(name)]).remove(0);
        cerno_core::read_mark(&photo).unwrap()
    })
}

/// A mark for delete and one for a move, each with its key.
fn marks_and_keys() -> [(Mark, MarkKey); 2] {
    let picks = Mark::Move("./picks".into());
    [(Mark::Delete, MarkKey::Delete), (picks, MarkKey::Target(0))]
}

#[test]
fn a_mark_key_clears_the_mark_all_selected_have_with_no_time_to_read() {
    for (mark, key) in marks_and_keys() {
        let (tmp, mut app) = two_marked(&mark);
        read_marks(&mut app);
        app.marks_read_for = Duration::ZERO;
        select_all(&mut app);
        app.mark(key);
        assert_eq!(marks_of_two(&tmp, &app), [None, None], "{key:?}");
    }
}

#[test]
fn a_mark_key_after_0_and_undo_clears_the_mark_the_selected_photos_have_again() {
    for (mark, key) in marks_and_keys() {
        let (tmp, mut app) = two_marked(&mark);
        app.marks_read_for = waits::PATIENCE;
        select_all(&mut app);
        app.mark(MarkKey::Clear);
        app.undo();
        app.mark(key);
        assert_eq!(marks_of_two(&tmp, &app), [None, None], "{key:?}");
    }
}

#[test]
fn a_mark_key_after_0_and_undo_clears_the_mark_of_the_current_photo() {
    for (mark, key) in marks_and_keys() {
        let (tmp, mut app) = two_marked(&mark);
        app.marks_read_for = waits::PATIENCE;
        app.selection.toggle(&app.rows[0].key.clone());
        app.mark(MarkKey::Clear);
        app.undo();
        app.selection.clear();
        app.current.pick(&app.rows, 0);
        app.mark(key);
        assert_eq!(marks_of_two(&tmp, &app), [None, Some(mark)], "{key:?}");
    }
}

#[test]
fn the_0_key_clears_marks_that_undo_is_still_putting_back() {
    let (tmp, mut app) = two_marked(&Mark::Delete);
    app.marks_read_for = Duration::ZERO;
    select_all(&mut app);
    app.mark(MarkKey::Clear);
    app.undo();
    app.mark(MarkKey::Clear);
    assert_eq!(marks_of_two(&tmp, &app), [None, None]);
}

#[test]
fn the_0_key_clears_the_current_photo_while_undo_is_still_putting_its_mark_back() {
    let (tmp, mut app) = two_marked(&Mark::Delete);
    app.marks_read_for = Duration::ZERO;
    let writes = crate::marks::tests::hold_writes(&app.marks, &app.rows[0]);
    select_all(&mut app);
    app.mark(MarkKey::Clear);
    app.undo();
    app.selection.clear();
    app.current.pick(&app.rows, 0);
    assert!(app.marks.is_guessed(&app.rows[0].key));
    app.mark(MarkKey::Clear);
    drop(writes);
    assert_eq!(marks_of_two(&tmp, &app), [None, Some(Mark::Delete)]);
}

#[test]
fn a_write_that_fails_while_a_mark_key_waits_is_still_reported() {
    let (_tmp, mut app) = two_marked(&Mark::Delete);
    app.marks_read_for = waits::PATIENCE;
    crate::marks::tests::set_read_only(&app.rows[0], true);
    select_all(&mut app);
    app.mark(MarkKey::Clear);
    app.undo();
    app.mark(MarkKey::Delete);
    // The last key clears the marks, which fails once more. A failure lost in its wait leaves only that one.
    wait_until_written(&app);
    assert_eq!(app.marks.poll().len(), 2);
}
