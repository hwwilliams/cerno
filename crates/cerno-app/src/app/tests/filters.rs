//! The Show filters, and what a mark or a scan does to the photos shown.

use super::*;

#[test]
fn u_reads_the_marks_that_havent_come_in_yet() {
    let (_tmp, mut app) = open_jpegs(4);
    for row in &app.rows[1..3] {
        cerno_core::write_mark(&row.photo, Some(&Mark::Delete)).unwrap();
    }
    // Nothing asks for them again until the rows are rebuilt.
    app.marks.clear();
    app.go_to_unmarked(false);
    assert_eq!(app.current.index(), Some(3));
    app.marks.clear();
    app.go_to_unmarked(true);
    assert_eq!(app.current.index(), Some(0));
}

#[test]
fn u_says_that_the_unmarked_filter_may_still_let_a_photo_in() {
    for (filter, text) in [
        (Filter::All, "No unmarked photo after this one."),
        (
            Filter::Unmarked,
            "No unmarked photo after this one yet. Cerno is still reading the folder.",
        ),
    ] {
        let (_tmp, mut app) = open_jpegs(1);
        read_marks(&mut app);
        app.pick_filter(filter);
        // Nothing asks for them again until the rows are rebuilt.
        app.marks.clear();
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        harness.input_mut().events.push(key_down(egui::Key::U));
        harness.run_steps(2);
        harness.get_by_label(text);
    }
}

#[test]
fn u_goes_through_the_photos_the_filter_shows() {
    let (_tmp, mut app) = deletes_shown();
    app.go_to_unmarked(false);
    assert_eq!(shown(&app), "Bce", "d and f are hidden");
    // One whose mark changed stays in view.
    app.current.pick(&app.rows, 2);
    app.mark(MarkKey::Clear);
    app.current.pick(&app.rows, 0);
    app.go_to_unmarked(false);
    assert_eq!(shown(&app), "bcE");
}

#[test]
fn u_says_that_a_scan_may_still_find_an_unmarked_photo() {
    let (tmp, app) = open_jpegs(1);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let app = harness.state_mut();
    // It has ended only once a frame has taken in what it sent.
    app.scan = Some(Scan::start(tmp.path().to_path_buf(), || {}));
    app.go_to_unmarked(false);
    // A message shows from the frame after its first.
    harness.run_steps(2);
    harness
        .get_by_label("No unmarked photo after this one yet. Cerno is still reading the folder.");
}

#[test]
fn with_a_filter_on_a_marked_photo_stays_and_the_next_one_is_the_next_shown() {
    let (_tmp, mut app) = deletes_shown();
    assert_eq!(shown(&app), "Bce");
    for (key, expected) in [
        (MarkKey::Target(0), "bCe"),
        (MarkKey::Clear, "bCe"),
        (MarkKey::Delete, "bcE"),
        (MarkKey::Clear, "bcE"),
    ] {
        app.mark(key);
        app.update_rows();
        assert_eq!(shown(&app), expected, "after {key:?}");
    }
    app.pick_filter(Filter::Target("./picks".into()));
    assert_eq!(shown(&app), "B");
    // The photo on screen stays on screen.
    app.pick_filter(Filter::All);
    assert_eq!(shown(&app), "aBcdef");
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "Adef");
}

#[test]
fn with_a_filter_on_the_plan_covers_only_the_photos_shown() {
    let (_tmp, mut app) = deletes_shown();
    app.pick_filter(Filter::Unmarked);
    app.mark(MarkKey::Target(0));
    app.update_rows();
    let harness = plan_open(app, "Apply 1 mark");
    harness.get_by_label("The filter is on, so the plan covers only the photos shown (Unmarked).");
}

#[test]
fn a_photo_that_comes_while_a_filter_is_on_takes_neither_the_view_nor_its_place() {
    let tmp = shoot(&["b.jpg", "c.jpg", "e.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.mark(MarkKey::Delete);
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "Ce");
    let poll = |app: &mut App| {
        app.poll_marks();
        app.refresh();
        app.update_rows();
    };
    let wait_for = |app: &mut App, expected: &str| {
        waits::until_equal("the photos shown", expected, || {
            poll(app);
            shown(app)
        });
    };
    File::create(tmp.path().join("a.jpg")).unwrap();
    wait_for(&mut app, "aCe");
    // One marked elsewhere stays in view until another filter is picked.
    let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
    cerno_core::write_mark(&a, Some(&Mark::Delete)).unwrap();
    waits::until_true("the mark of a.jpg", || {
        poll(&mut app);
        app.marks.get(&tmp.path().join("a.jpg")) == Some(&Mark::Delete)
    });
    assert_eq!(shown(&app), "aCe");
    // Another photo comes by its name, without a mark.
    for file in ["a.jpg", "a.xmp"] {
        fs::remove_file(tmp.path().join(file)).unwrap();
    }
    wait_for(&mut app, "Ce");
    File::create(tmp.path().join("a.jpg")).unwrap();
    wait_for(&mut app, "aCe");
    // The next one that shows takes the place of one that goes.
    fs::remove_file(tmp.path().join("c.jpg")).unwrap();
    wait_for(&mut app, "aE");
    app.pick_filter(Filter::Delete);
    assert_eq!(shown(&app), "B");
    app.pick_filter(Filter::All);
    assert_eq!(shown(&app), "aBe");
}

#[test]
fn a_photo_that_a_failed_write_gives_its_old_mark_back_shows_when_no_other_does() {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    make_read_only(&app.rows[1]);
    app.current.pick(&app.rows, 1);
    app.mark(MarkKey::Delete);
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "");
    poll_marks_until(&mut app, |app| !app.rows.is_empty());
    assert_eq!(shown(&app), "B");
}

#[test]
fn a_filter_stays_on_in_another_folder_and_goes_with_its_target() {
    let tmp = shoot(&["a.jpg", "x/b.jpg", "x/c.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.mark(MarkKey::Target(0));
    app.current.pick(&app.rows, 2);
    app.mark(MarkKey::Target(0));
    app.pick_filter(Filter::Target("./picks".into()));
    assert_eq!(shown(&app), "aC");
    app.select_folder(tmp.path().join("x"));
    app.refresh();
    assert_eq!(shown(&app), "C");
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    let app = harness.state_mut();
    app.settings.in_use.targets[0].folder = "./other".into();
    harness.step();
    let app = harness.state();
    assert_eq!(app.show.filter(), &Filter::All);
    assert_eq!(shown(app), "bC");
}

#[test]
fn undo_shows_a_photo_the_filter_hides_until_another_filter_is_picked() {
    let (_tmp, mut app) = deletes_shown();
    app.pick_filter(Filter::All);
    app.current.pick(&app.rows, 3);
    app.mark(MarkKey::Target(0));
    app.pick_filter(Filter::Delete);
    assert_eq!(shown(&app), "bcE");
    app.undo();
    assert_eq!(shown(&app), "bcDe");
    app.update_rows();
    assert_eq!(shown(&app), "bcDe");
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "aDf");
    app.pick_filter(Filter::Delete);
    assert_eq!(shown(&app), "Bce");
}

#[test]
fn a_thousand_folders_and_filters_picked_leave_no_more_kept_than_ten() {
    let tmp = shoot(&["x/a.jpg", "y/b.jpg"]);
    let mut harness = empty_window([600.0, 400.0]);
    open_in(&mut harness, tmp.path(), "x");
    let mut pick = |count: usize| {
        for i in 0..count {
            let app = harness.state_mut();
            app.layout = [Layout::Strip, Layout::Grid][i / 2 % 2];
            app.select_folder(tmp.path().join(["x", "y"][i % 2]));
            harness.step();
            harness.state_mut().pick_filter(Filter::Unmarked);
            harness.step();
        }
        kept(&harness)
    };
    let after_ten = pick(10);
    assert_eq!(pick(1000), after_ten);
}

#[test]
fn a_filter_picked_after_scrolling_shows_the_current_photo_in_both_layouts() {
    for (_tmp, mut harness) in found(200) {
        let app = harness.state_mut();
        app.current.pick(&app.rows, 199);
        app.reveal = true;
        assert!(on_screen(&mut harness));
        for filter in [Filter::Unmarked, Filter::All] {
            harness.state_mut().pick_filter(filter);
            assert!(on_screen(&mut harness));
        }
        harness.input_mut().events.push(key_down(egui::Key::G));
        assert!(on_screen(&mut harness));
    }
}

#[test]
fn a_filter_picked_in_one_layout_starts_the_other_afresh() {
    // As G does.
    let switch = |h: &mut Harness<'_, App>| {
        let app = h.state_mut();
        (app.layout, app.reveal) = (app.layout.toggled(), true);
        h.step();
    };
    for (_tmp, mut harness) in found(200) {
        let app = harness.state_mut();
        app.current.pick(&app.rows, 199);
        app.reveal = true;
        assert!(on_screen(&mut harness));
        switch(&mut harness);
        harness.state_mut().pick_filter(Filter::Unmarked);
        harness.run_steps(5);
        // The first layout was left at its end. It comes back at its start, and scrolls from there.
        switch(&mut harness);
        harness.get_by_label_contains("000  ·");
        assert!(on_screen(&mut harness));
    }
}
