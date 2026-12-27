//! The Apply marks dialog and the run it starts.

use super::*;

#[test]
fn a_photo_whose_mark_isnt_read_may_be_one_for_the_plan() {
    let tmp = shoot(&["a.jpg", "day1/b.jpg", "day2/c.jpg"]);
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
    settle(&mut app);
    let scan = app.scan.as_ref().unwrap();
    let tree = scan.scanned().tree().unwrap();
    let rows = list::rows(scan.scanned(), tmp.path());
    let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
    let mut marks = Marks::new(&ctx);
    let none = &ExportFolder::None;
    let more = |selected: &Path, marks: &Marks| may_have_more(tree, (selected, none), marks);
    // Nothing is read, wherever the photo is.
    assert!(more(tmp.path(), &marks) && more(&day1, &marks));
    cerno_core::write_mark(&rows.last().unwrap().photo, Some(&Mark::Delete)).unwrap();
    for row in &rows {
        assert!(more(tmp.path(), &marks));
        marks.read_now(row);
    }
    // Only the one in day2 has a mark, which counts when that folder isn't the one shown.
    assert!(!more(tmp.path(), &marks));
    assert!(more(&day1, &marks));
    assert!(!more(&day2, &marks));
}

#[test]
fn a_marked_copy_in_the_export_folder_may_be_one_for_the_plan_from_the_folders_above() {
    let tmp = shoot(&["a.jpg", "export/a_share.jpg"]);
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
    settle(&mut app);
    let scan = app.scan.as_ref().unwrap();
    let tree = scan.scanned().tree().unwrap();
    let rows = list::rows(scan.scanned(), tmp.path());
    let mut marks = Marks::new(&ctx);
    let copy = rows.iter().find(|row| row.name == "a_share").unwrap();
    cerno_core::write_mark(&copy.photo, Some(&Mark::Delete)).unwrap();
    for row in &rows {
        marks.read_now(row);
    }
    let export = ExportFolder::new("./export", None);
    let in_export = tmp.path().join("export");
    // The view of the top folder leaves the copy out, so its mark is one in another folder.
    assert!(may_have_more(tree, (tmp.path(), &export), &marks));
    assert!(!may_have_more(
        tree,
        (tmp.path(), &ExportFolder::None),
        &marks
    ));
    // In the export folder's own view, it shows.
    assert!(!may_have_more(tree, (&in_export, &export), &marks));
}

#[test]
fn photos_and_marks_that_come_to_another_folder_are_read_after_the_plan_was_open() {
    let tmp = shoot(&["day1/b.jpg", "day2/c.jpg"]);
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
    settle(&mut app);
    app.select_folder(tmp.path().join("day1"));
    app.refresh();
    // As the plan does when it opens.
    let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path());
    for row in &rows {
        app.marks.read_now(row);
    }
    app.all_marks = true;
    assert!(!app.more_marked());
    let wait = |app: &mut App, what: &str, done: &dyn Fn(&mut App) -> bool| {
        waits::until_true(what, || {
            if done(app) {
                return true;
            }
            app.refresh();
            app.marks.poll();
            false
        });
    };
    let new = tmp.path().join("day2/d.jpg");
    std::fs::copy(tmp.path().join("day2/c.jpg"), &new).unwrap();
    let folders = vec![tmp.path().join("day2")];
    app.scan.as_ref().unwrap().read_again(folders);
    wait(&mut app, "the new photo", &|app| app.marks.is_known(&new));
    assert!(!app.more_marked());
    cerno_core::write_mark(&rows[1].photo, Some(&Mark::Delete)).unwrap();
    wait(&mut app, "the new mark", &App::more_marked);
}

/// The window waits for its other threads as it closes, and no photo may go meanwhile.
#[test]
fn closing_the_window_keeps_the_photos_that_are_left() {
    let (tmp, app) = deletes_shown();
    let app = app.with_places(Places {
        trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
        home: None,
    });
    let files = || {
        let files = fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().path());
        let mut files: Vec<_> = files.map(|f| (fs::read(&f).unwrap(), f)).collect();
        files.sort();
        files
    };
    let before = files();
    let mut harness = plan_open(app, "Apply 3 marks");
    let (tell, written) = mpsc::channel();
    let (say, stopped_first) = mpsc::channel();
    let ctx = harness.ctx.clone();
    let app = harness.state_mut();
    let stopping = app.apply.start_once(&ctx, written);
    // It lasts until the run is told to stop, and only then may the first photo go.
    app.details.keep_busy(move || {
        say.send(waits::comes(&stopping)).unwrap();
        tell.send(()).unwrap();
    });
    drop(harness);
    assert!(stopped_first.recv().unwrap());
    // The sidecars hold the marks.
    assert_eq!(files(), before);
}

#[test]
fn stop_keeps_the_photos_that_are_left_and_nothing_else_closes_the_dialog() {
    let (tmp, app) = deletes_shown();
    let app = app.with_places(Places {
        trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
        home: None,
    });
    let mut harness = plan_open(app, "Apply 3 marks");
    let (tell, written) = std::sync::mpsc::channel();
    let ctx = harness.ctx.clone();
    let _ = harness.state_mut().apply.start_once(&ctx, written);
    harness.step();
    harness.get_by_label("0 of 3");
    // A second Enter doesn't press Stop.
    for key in [egui::Key::Enter, egui::Key::Escape] {
        harness.key_press(key);
        harness.step();
        harness.step();
        assert!(harness.state().apply.is_open());
    }
    let is_on =
        |harness: &Harness<'_, App>| !(harness.get_by_label("Stop").accesskit_node()).is_disabled();
    assert!(is_on(&harness));
    harness.get_by_label("Stop").click();
    harness.step();
    harness.step();
    assert!(!is_on(&harness));
    tell.send(()).unwrap();
    step_until(&mut harness, "the end of the plan", |harness| {
        !harness.state().apply.is_open()
    });
    assert!(!tmp.path().join("Trash").exists());
    step_until(&mut harness, "Stopped. No marks were applied.", |harness| {
        let said = harness.query_by_label("Stopped. No marks were applied.");
        said.is_some()
    });
    step_until(&mut harness, "the photos Bce", |harness| {
        shown(harness.state()) == "Bce"
    });
}

/// The window with the plan open on the folder `x`, which has one photo to trash. The top folder
/// has `a.jpg`, which is marked too and isn't in the plan.
fn plan_open_beside_a_mark() -> (tempfile::TempDir, Harness<'static, App>) {
    let tmp = shoot(&["a.jpg", "x/b.jpg"]);
    mark_deletes(tmp.path(), &["a", "x/b"]);
    let mut app = with_picks(tmp.path()).with_places(Places {
        trash: Some(cerno_core::Trash::in_folder(tmp.path().join(".trash"))),
        home: None,
    });
    app.select_folder(tmp.path().join("x"));
    let mut harness = plan_open(app, "Include marks in other folders (1)");
    step_until(&mut harness, "Apply 1 mark", |harness| {
        is_apply_on(harness, "Apply 1 mark")
    });
    (tmp, harness)
}

/// Applies the marks, and does `meanwhile` before they're written. Gives what the window then says.
fn done_after(
    harness: &mut Harness<'_, App>,
    meanwhile: impl FnOnce(&mut Harness<'_, App>),
) -> String {
    let (tell, written) = mpsc::channel();
    let ctx = harness.ctx.clone();
    let _ = harness.state_mut().apply.start_once(&ctx, written);
    meanwhile(harness);
    tell.send(()).unwrap();
    step_until(harness, "Done: ", |harness| {
        harness.query_by_label_contains("Done: ").is_some()
    });
    let done = harness.get_by_label_contains("Done: ");
    done.accesskit_node().value().unwrap()
}

#[test]
fn a_mark_read_again_as_the_marks_are_applied_still_counts_as_left() {
    let (tmp, mut harness) = plan_open_beside_a_mark();
    // As when the system says that something happened to it.
    let done = done_after(&mut harness, |harness| {
        let a = tmp.path().join("a.jpg");
        harness.state_mut().marks.forget(&[a]);
    });
    assert_eq!(done, "Done: 1 to the trash (1 file). 1 still marked.");
}

#[test]
fn a_mark_taken_off_as_the_marks_are_applied_doesnt_count_as_left() {
    let (tmp, mut harness) = plan_open_beside_a_mark();
    let done = done_after(&mut harness, |harness| {
        let app = harness.state_mut();
        let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path());
        let a = rows.iter().find(|row| row.name == "a").unwrap();
        app.marks.set(a, None);
        harness.step();
        // Its mark is read again, and isn't known when Apply ends.
        harness.state_mut().marks.forget([&a.key]);
    });
    assert_eq!(done, "Done: 1 to the trash (1 file).");
}

#[test]
fn a_marked_photo_that_goes_as_the_marks_are_applied_doesnt_count_as_left() {
    let (tmp, mut harness) = plan_open_beside_a_mark();
    let done = done_after(&mut harness, |harness| {
        fs::remove_file(tmp.path().join("a.jpg")).unwrap();
        step_until(harness, "a list of one photo", |harness| {
            let scan = harness.state().scan.as_ref().unwrap();
            list::rows(scan.scanned(), tmp.path()).len() == 1
        });
    });
    assert_eq!(done, "Done: 1 to the trash (1 file).");
}

/// The window with the plan open on `x/b.jpg` and, from another folder, `a.jpg`. Both go to the
/// trash.
fn plan_open_with_others() -> (tempfile::TempDir, Harness<'static, App>) {
    let (tmp, mut harness) = plan_open_beside_a_mark();
    harness.run();
    (harness.get_by_label("Include marks in other folders (1)")).click();
    step_until(&mut harness, "Apply 2 marks", |harness| {
        is_apply_on(harness, "Apply 2 marks")
    });
    harness.run();
    (tmp, harness)
}

fn is_apply_on(harness: &Harness<'_, App>, apply: &str) -> bool {
    let button = harness.query_by_label(apply);
    button.is_some_and(|button| !button.accesskit_node().is_disabled())
}

/// Where the Apply marks dialog and its Apply button are.
fn plan_and_apply(harness: &Harness<'_, App>) -> (egui::Rect, egui::Rect) {
    let dialog = crate::dialog::rect(&harness.ctx, "apply marks");
    (dialog, harness.get_by_label("Apply 2 marks").rect())
}

/// The plan with `a.jpg` and `b.jpg` beside each other in it, both to delete.
fn plan_open_with_two() -> (tempfile::TempDir, Harness<'static, App>) {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a", "b"]);
    let mut harness = plan_open(with_picks(tmp.path()), "Apply 2 marks");
    step_until(&mut harness, "Apply 2 marks", |harness| {
        is_apply_on(harness, "Apply 2 marks")
    });
    harness.run();
    (tmp, harness)
}

#[test]
fn a_photo_in_the_plan_has_its_menu_and_the_plan_stays_as_it_was() {
    let (tmp, mut harness) = plan_open_with_two();
    let asked = hear_menu(harness.state_mut());
    assert!(has_keyboard(&harness, "Apply 2 marks"));
    let is_as_before = |harness: &Harness<'_, App>| {
        assert!(!harness.state().menu.is_open());
        assert!(harness.state().apply.is_open() && !harness.state().apply.is_running());
        assert!(!harness.state().apply.has_changes());
        assert!(has_keyboard(harness, "Apply 2 marks"));
    };
    // More than once, since egui remembers which of its layers was on top.
    for _ in 0..3 {
        let photo = harness.get_by_label("b").rect().center();
        right_click(&mut harness, photo);
        harness.get_by_label("Show in folder: b.jpg").click();
        harness.run();
        let expected = (Action::ShowInFolder, tmp.path().join("b.jpg"));
        assert_eq!(picked(&asked), expected);
        is_as_before(&harness);

        // Enter picks an entry, and never presses Apply.
        click_with(&mut harness, photo, egui::PointerButton::Secondary);
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(harness.state().menu.is_open());
        assert!(!harness.state().apply.is_running());
        for _ in 0..2 {
            harness.key_press(egui::Key::ArrowDown);
            harness.run();
        }
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(picked(&asked).0, Action::Open);
        is_as_before(&harness);

        // Esc closes the menu alone, and so does a click on another photo or outside the plan.
        right_click(&mut harness, photo);
        harness.key_press(egui::Key::Escape);
        harness.run();
        is_as_before(&harness);
        let other = harness.get_by_label("a").rect().center();
        for at in [other, egui::pos2(3.0, 3.0)] {
            right_click(&mut harness, photo);
            assert!(harness.state().menu.is_open());
            click_with(&mut harness, at, egui::PointerButton::Primary);
            harness.run();
            is_as_before(&harness);
        }
    }
    assert!(asked.try_recv().is_err());
    assert!(tmp.path().join("a.jpg").exists());
}

#[test]
fn a_key_right_after_the_right_click_never_reaches_the_plan() {
    for key in [egui::Key::Enter, egui::Key::Space, egui::Key::Escape] {
        for (before, on_photo) in [(0, false), (1, false), (2, false), (0, true), (1, true)] {
            let (_tmp, mut harness) = plan_open_with_two();
            if on_photo {
                harness.get_by_label("b").focus();
                harness.run();
                assert!(has_keyboard(&harness, "b"));
            }
            let at = harness.get_by_label("b").rect().center();
            harness.event(egui::Event::PointerMoved(at));
            harness.step();
            // A frame for each, as with a real mouse. The press puts the plan above the menu's cover.
            for pressed in [true, false] {
                harness.input_mut().events.push(egui::Event::PointerButton {
                    pos: at,
                    button: egui::PointerButton::Secondary,
                    pressed,
                    modifiers: egui::Modifiers::NONE,
                });
                harness.step();
            }
            for _ in 0..before {
                harness.step();
            }
            harness.key_press(key);
            harness.step();
            harness.run();
            let app = harness.state();
            let case = format!("{key:?} after {before} more frames, {on_photo}");
            assert!(app.apply.is_open() && !app.apply.is_running(), "{case}");
            assert!(!app.apply.has_changes(), "{case}");
            // Esc closes the menu, and the photo that had the keyboard gets it back.
            assert_eq!(app.menu.is_open(), key != egui::Key::Escape, "{case}");
            harness.key_press(egui::Key::Escape);
            if key != egui::Key::Escape {
                harness.run();
                let focused = if on_photo { "b" } else { "Apply 2 marks" };
                assert!(has_keyboard(&harness, focused), "{case}");
            }
        }
    }
}

#[test]
fn a_right_click_beside_the_plan_doesnt_move_its_menu_to_a_photo_behind() {
    let (_tmp, mut harness) = plan_open_with_two();
    let photo = harness.get_by_label("b").rect().center();
    right_click(&mut harness, photo);
    // The strip is behind the plan, and under the menu's cover.
    let strip = harness.get_by_label_contains("b  ·  JPG only").rect();
    let behind = strip.left_bottom() + egui::vec2(4.0, -4.0);
    let (plan, _) = plan_and_apply(&harness);
    assert!(!plan.contains(behind), "{plan:?} covers {behind:?}");
    right_click(&mut harness, behind);
    assert!(!harness.state().menu.is_open());
    assert!(harness.state().apply.is_open());
    // Another photo in the plan does take it.
    for name in ["b", "a"] {
        let photo = harness.get_by_label(name).rect().center();
        right_click(&mut harness, photo);
        harness.get_by_label(&format!("Show in folder: {name}.jpg"));
    }
}

#[test]
fn apply_stays_in_its_place_while_a_mark_is_read_again() {
    let (tmp, mut harness) = plan_open_with_others();
    let before = plan_and_apply(&harness);
    let_go_of_a(tmp.path(), &mut harness);
    // A click where Apply was does nothing.
    click_with(
        &mut harness,
        before.1.center(),
        egui::PointerButton::Primary,
    );
    harness.run_steps(4);
    assert!(harness.state().apply.is_open());
    assert!(!harness.state().apply.is_running());
    assert!(!is_apply_on(&harness, "Apply 2 marks"));
    assert_eq!(plan_and_apply(&harness), before);
    assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("x/b.jpg").exists());

    read_afresh(&mut harness);
    assert_eq!(plan_and_apply(&harness), before);
    click_with(
        &mut harness,
        before.1.center(),
        egui::PointerButton::Primary,
    );
    step_until(&mut harness, "Done: 2 to the trash (2 files).", |harness| {
        let done = harness.query_by_label("Done: 2 to the trash (2 files).");
        done.is_some()
    });
}

#[test]
fn a_press_on_apply_doesnt_apply_a_plan_that_was_read_again_before_its_let_go() {
    let (tmp, mut harness) = plan_open_with_others();
    let at = plan_and_apply(&harness).1.center();
    press_as_a_mark_is_read_again(tmp.path(), &mut harness, at);
    assert!(is_apply_on(&harness, "Apply 2 marks"));
    assert!(!harness.state().apply.is_running());
    // A click of its own applies the plan.
    click_with(&mut harness, at, egui::PointerButton::Primary);
    assert!(harness.state().apply.is_running());
}

#[test]
fn a_click_outside_closes_the_plan_while_a_mark_is_read_again() {
    for left_out in [false, true] {
        let (tmp, mut harness) = plan_open_with_others();
        if left_out {
            harness.get_by_label("a").click();
            harness.run();
        }
        let_go_of_a(tmp.path(), &mut harness);
        let outside = egui::pos2(5.0, 300.0);
        click_with(&mut harness, outside, egui::PointerButton::Primary);
        harness.run_steps(4);
        assert_eq!(harness.state().apply.is_open(), left_out);
    }
}

#[test]
fn enter_leaves_the_plan_open_while_a_mark_is_read_again() {
    // `a` is left out, or both are. Apply is off then, so Back has the keyboard from before. `b` is
    // further down than the list shows, so its group is unticked.
    let group = "Move to the trash, x, 1 photo, 1 file";
    for (left_out, apply) in [(&["a"][..], "Apply 1 mark"), (&["a", group], "Apply")] {
        let (tmp, mut harness) = plan_open_with_others();
        for name in left_out {
            harness.get_by_label(name).click();
            harness.run();
        }
        let on = left_out.len() == 1;
        let has_it = if on { apply } else { "Back" };
        assert!(has_keyboard(&harness, has_it));
        // Enter comes in the frame that lets go of the mark, and again later.
        harness
            .state_mut()
            .marks
            .forget(&[tmp.path().join("a.jpg")]);
        for _ in 0..2 {
            let enter = [true, false].map(|pressed| key_event(egui::Key::Enter, pressed));
            harness.input_mut().events.extend(enter);
            harness.run_steps(4);
            assert!(harness.state().apply.is_open());
            assert!(!harness.state().apply.is_running());
        }

        read_afresh(&mut harness);
        assert!(harness.state().apply.has_changes());
        assert_eq!(is_apply_on(&harness, apply), on);
        assert!(has_keyboard(&harness, has_it));
        harness.key_press(egui::Key::Enter);
        harness.step();
        step_until(&mut harness, "the end of the plan", |harness| {
            !harness.state().apply.is_open()
        });
        // What was left out stays.
        assert!(tmp.path().join("a.jpg").exists());
        assert_eq!(tmp.path().join("x/b.jpg").exists(), !on);
    }
}

#[test]
fn enter_leaves_the_plan_open_while_an_unmarked_photo_is_read_again() {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["b"]);
    let mut harness = plan_open(with_picks(tmp.path()), "Apply 1 mark");
    step_until(&mut harness, "Apply 1 mark", |harness| {
        is_apply_on(harness, "Apply 1 mark")
    });
    let_go_of_a(tmp.path(), &mut harness);
    assert!(!is_apply_on(&harness, "Apply 1 mark"));
    harness.key_press(egui::Key::Enter);
    harness.run_steps(4);
    assert!(harness.state().apply.is_open());
    assert!(!harness.state().apply.is_running());
}

#[test]
fn back_keeps_the_keyboard_that_the_user_gave_it_as_a_mark_is_read_again() {
    for meanwhile in [false, true] {
        let (tmp, mut harness) = plan_open_with_others();
        if !meanwhile {
            harness.get_by_label("Back").focus();
            harness.run();
        }
        let_go_of_a(tmp.path(), &mut harness);
        if meanwhile {
            harness.get_by_label("Back").focus();
            harness.run_steps(4);
        }
        assert!(has_keyboard(&harness, "Back"));
        read_afresh(&mut harness);
        // On Apply, the Enter that was meant for Back would trash the photos.
        assert!(is_apply_on(&harness, "Apply 2 marks"));
        assert!(has_keyboard(&harness, "Back"));
        let_go_of_a(tmp.path(), &mut harness);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(!harness.state().apply.is_open());
    }
}

#[test]
fn a_click_in_the_plan_leaves_the_keyboard_on_back() {
    for reading in [false, true] {
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            let case = format!("{button:?}, reading: {reading}");
            let (tmp, mut harness) = plan_open_with_two();
            if reading {
                let_go_of_a(tmp.path(), &mut harness);
            }
            harness.get_by_label("Back").focus();
            harness.run_steps(4);
            let photo = harness.get_by_label("b").rect().center();
            click_with(&mut harness, photo, button);
            harness.run_steps(4);
            if button == egui::PointerButton::Primary {
                assert!(harness.state().apply.has_changes(), "{case}");
            } else {
                // The keyboard is the menu's until it closes.
                assert!(harness.state().menu.is_open(), "{case}");
                assert!(!has_keyboard(&harness, "Back"), "{case}");
                harness.key_press(egui::Key::Escape);
                harness.run_steps(4);
                assert!(!harness.state().menu.is_open(), "{case}");
            }
            assert!(has_keyboard(&harness, "Back"), "{case}");
            if reading {
                read_afresh(&mut harness);
                assert!(has_keyboard(&harness, "Back"), "{case}");
            }
            harness.key_press(egui::Key::Enter);
            harness.run_steps(4);
            let apply = &harness.state().apply;
            assert!(!apply.is_open() && !apply.is_running(), "{case}");
            assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("b.jpg").exists());
        }
    }
}

#[test]
fn back_and_esc_close_the_plan_while_a_mark_is_read_again() {
    for esc in [false, true] {
        let (tmp, mut harness) = plan_open_with_others();
        harness.get_by_label("a").click();
        harness.run();
        let_go_of_a(tmp.path(), &mut harness);
        if esc {
            harness.key_press(egui::Key::Escape);
        } else {
            let back = harness.get_by_label("Back").rect().center();
            click_with(&mut harness, back, egui::PointerButton::Primary);
        }
        harness.run_steps(4);
        assert!(!harness.state().apply.is_open());
        assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("x/b.jpg").exists());
    }
}

#[test]
fn ticking_the_marks_in_other_folders_moves_neither_the_plan_nor_its_buttons() {
    let others: Vec<String> = (0..24).map(|i| format!("y{}/{i:02}", i % 3)).collect();
    let names = others.iter().map(|name| format!("{name}.jpg"));
    let names: Vec<String> = names
        .chain(["x/b.jpg", "z/c.jpg"].map(str::to_owned))
        .collect();
    let tmp = shoot(&names.iter().map(String::as_str).collect::<Vec<_>>());
    mark_deletes(
        tmp.path(),
        &others.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let b = cerno_core::pair([tmp.path().join("x/b.jpg")]).remove(0);
    cerno_core::write_mark(&b, Some(&Mark::Move("./picks".into()))).unwrap();
    // The longest name of a filter that fits in one line only while the box isn't ticked.
    let name = "Photos to print for the family album";
    for (size, filter, here) in [
        ([1000.0, 800.0], false, true),
        ([1000.0, 800.0], true, true),
        ([1000.0, 800.0], false, false),
        (MIN_SIZE, true, true),
    ] {
        let mut app = with_picks(tmp.path());
        app.settings.in_use.targets[0].name = name.into();
        app.select_folder(tmp.path().join(if here { "x" } else { "z" }));
        if filter {
            app.pick_filter(Filter::Target(list::full("./picks").into_owned()));
        }
        read_marks(&mut app);
        let (tick, before) = match here {
            true => ("Include marks in other folders (24)", "Apply 1 mark"),
            false => ("Include marks in other folders (25)", "Apply"),
        };
        let mut harness = plan_open(app, tick);
        harness.set_size(size.into());
        harness.run();
        let places = |harness: &Harness<'_, App>, apply: &str| {
            let dialog = crate::dialog::rect(&harness.ctx, "apply marks");
            let buttons = ["Back", apply].map(|label| harness.get_by_label(label).rect());
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            assert!(window.contains_rect(dialog), "{dialog:?}");
            assert!(buttons.iter().all(|button| dialog.contains_rect(*button)));
            (dialog, buttons)
        };
        let start = places(&harness, before);
        for apply in ["Apply 25 marks", before] {
            harness.get_by_label(tick).click();
            harness.run();
            assert_eq!(places(&harness, apply), start, "{size:?} {filter} {here}");
        }
    }
}

#[test]
fn the_plan_gets_as_high_as_its_photos_need_when_the_box_was_ticked_before_they_were_read() {
    let names: Vec<String> = (0..14).map(|i| format!("x/{i:02}")).collect();
    let others: Vec<String> = (0..14).map(|i| format!("w/{i:02}")).collect();
    let all: Vec<&str> = names.iter().chain(&others).map(String::as_str).collect();
    let tmp = shoot(
        &all.iter()
            .map(|n| format!("{n}.jpg"))
            .collect::<Vec<_>>()
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
    );
    mark_deletes(tmp.path(), &all);
    let tick = "Include marks in other folders (14)";
    let heights = [false, true].map(|early| {
        let mut app = with_picks(tmp.path());
        app.select_folder(tmp.path().join("x"));
        read_marks(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.set_size(egui::vec2(1000.0, 800.0));
        harness.run();
        let keys: Vec<_> = names
            .iter()
            .map(|n| tmp.path().join(format!("{n}.jpg")))
            .collect();
        harness.state_mut().marks.forget(&keys);
        harness.state_mut().apply.open();
        harness.step();
        harness.state_mut().marks.forget(&keys);
        harness.run_steps(4);
        if early {
            harness.get_by_label(tick).click();
            harness.run_steps(4);
        }
        read_afresh(&mut harness);
        let before = crate::dialog::rect(&harness.ctx, "apply marks");
        harness.get_by_label(tick).click();
        harness.run();
        assert_eq!(crate::dialog::rect(&harness.ctx, "apply marks"), before);
        // Three rows of photos.
        assert!(before.height() > 3.0 * 88.0, "{early}: {before:?}");
        before
    });
    assert_eq!(heights[0], heights[1]);
}

#[test]
fn the_plan_leaves_no_room_for_other_folders_that_turn_out_to_have_no_marks() {
    let tmp = shoot(&["w/a.jpg", "x/b.jpg"]);
    let mut app = with_picks(tmp.path());
    app.select_folder(tmp.path().join("x"));
    read_marks(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.run();
    let height = |harness: &mut Harness<'_, App>| {
        harness.run_steps(4);
        crate::dialog::rect(&harness.ctx, "apply marks").height()
    };
    harness.state_mut().apply.open();
    let before = height(&mut harness);
    harness.key_press(egui::Key::Escape);
    harness.run();
    let a = tmp.path().join("w/a.jpg");
    harness.state_mut().marks.forget([&a]);
    harness.state_mut().apply.open();
    harness.step();
    harness.state_mut().marks.forget([&a]);
    assert!(height(&mut harness) > before);
    rebuild_next(&mut harness);
    step_until(
        &mut harness,
        "Include marks in other folders (0)",
        |harness| {
            let none = harness.query_by_label("Include marks in other folders (0)");
            none.is_some()
        },
    );
    assert_eq!(height(&mut harness), before);
}

#[test]
fn enter_leaves_the_plan_open_until_the_marks_are_read() {
    let (tmp, mut harness) = opened_before_a_is_read(|app| app.apply.open());
    harness.get_by_label("b").click();
    harness.run_steps(4);
    for _ in 0..2 {
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(harness.state().apply.is_open() && !harness.state().apply.is_running());
        assert!(harness.state().apply.has_changes());
    }
    read_afresh(&mut harness);
    assert!(harness.state().apply.has_changes());
    assert!(has_keyboard(&harness, "Apply 1 mark"));
    assert!(tmp.path().join("a.jpg").exists());
}

#[test]
fn enter_presses_the_button_that_leaves_once_the_user_moved_the_keyboard_there() {
    let (_tmp, mut plan) = opened_before_a_is_read(|app| app.apply.open());
    let (_other, mut clear) = opened_before_a_is_read(|app| app.clear.open());
    for (harness, label) in [(&mut plan, "Back"), (&mut clear, "Cancel")] {
        harness.get_by_label(label).focus();
        harness.run_steps(4);
        assert!(has_keyboard(harness, label));
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(!harness.state().apply.is_open() && !harness.state().clear.is_open());
    }
}

#[test]
fn the_second_click_of_a_double_click_on_apply_doesnt_stop_it() {
    let (tmp, mut harness) = plan_open_with_others();
    // Two frames of a test are half a second apart.
    (harness.ctx).options_mut(|options| options.input_options.max_double_click_delay = 2.0);
    // Stop comes in the same corner.
    let at = plan_and_apply(&harness).1.right_center() - egui::vec2(8.0, 0.0);
    // The first click comes while Apply is off, so that the test says when the marks are written.
    harness
        .state_mut()
        .marks
        .forget(&[tmp.path().join("a.jpg")]);
    click_with(&mut harness, at, egui::PointerButton::Primary);
    assert!(!harness.state().apply.is_running());
    let ctx = harness.ctx.clone();
    let (tell, written) = mpsc::channel();
    let stopping = harness.state_mut().apply.start_once(&ctx, written);
    harness.step();
    assert!(harness.get_by_label("Stop").rect().contains(at));
    click_with(&mut harness, at, egui::PointerButton::Primary);
    assert!(!stopping());
    // A click of its own stops it.
    harness.run_steps(60);
    click_with(&mut harness, at, egui::PointerButton::Primary);
    assert!(stopping());
    drop(tell);
}

#[test]
fn a_mark_another_app_changed_isnt_applied_and_shows_after_that() {
    let tmp = shoot(&["a.jpg"]);
    mark_deletes(tmp.path(), &["a"]);
    let mut app = with_picks(tmp.path()).with_places(Places {
        trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
        home: None,
    });
    read_marks(&mut app);
    let mut harness = plan_open(app, "Apply 1 mark");
    // The plan is made by now, and nothing has gone yet.
    let (tell, written) = std::sync::mpsc::channel();
    let ctx = harness.ctx.clone();
    let _ = harness.state_mut().apply.start_once(&ctx, written);
    let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
    cerno_core::write_mark(&a, Some(&Mark::Move("./picks".into()))).unwrap();
    tell.send(()).unwrap();
    step_until(
        &mut harness,
        "Can't apply the mark of a: its mark has changed",
        |harness| {
            let problem = "Can't apply the mark of a: its mark has changed";
            harness.query_by_label(problem).is_some()
        },
    );
    assert!(tmp.path().join("a.jpg").exists());
    assert!(!tmp.path().join("Trash").exists());
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    step_until(
        &mut harness,
        "Move to Target 1, ./picks, 1 photo, 1 file",
        |harness| {
            let group = "Move to Target 1, ./picks, 1 photo, 1 file";
            harness.query_by_label(group).is_some()
        },
    );
}

#[test]
fn tab_shows_each_checkbox_it_moves_to_in_the_plan() {
    let names: Vec<String> = (0..56)
        .map(|i| format!("day{}/{i:02}", i / 28 + 1))
        .collect();
    let files: Vec<String> = names.iter().map(|name| format!("{name}.jpg")).collect();
    let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
    mark_deletes(
        tmp.path(),
        &names.iter().map(String::as_str).collect::<Vec<_>>(),
    );
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    let mut harness = plan_open(app, "Apply 56 marks");
    // Each photo, and the checkbox over each of the two folders.
    dialog::tab_shows_each_control(&mut harness, 58);
}

/// Right-clicks, and draws until nothing moves.
fn right_click(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    click_with(harness, at, egui::PointerButton::Secondary);
    harness.run();
}
