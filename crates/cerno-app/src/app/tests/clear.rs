//! The Clear marks dialog.

use super::*;

#[test]
fn a_click_in_clear_marks_leaves_the_keyboard_on_cancel() {
    let (tmp, mut harness) = clear_open_on_two(false);
    harness.get_by_label("Cancel").focus();
    harness.run();
    for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
        harness
            .get_by_label(&clears("2 marks"))
            .click_button(button);
        harness.run();
        assert!(has_keyboard(&harness, "Cancel"), "{button:?}");
    }
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert!(!harness.state().clear.is_open());
    assert!(tmp.path().join("a.xmp").exists() && tmp.path().join("b.xmp").exists());
}

#[test]
fn enter_leaves_clear_marks_open_until_the_marks_are_read() {
    let (tmp, mut harness) = opened_before_a_is_read(|app| app.clear.open());
    for again in [false, true] {
        if again {
            let_go_of_a(tmp.path(), &mut harness);
        }
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(harness.state().clear.is_open(), "{again}");
        read_afresh(&mut harness);
        assert!(is_clear_on(&harness) && clear_button(&harness).accesskit_node().is_focused());
    }
    assert!(tmp.path().join("a.xmp").exists() && tmp.path().join("b.xmp").exists());
}

#[test]
fn enter_goes_neither_to_cancel_nor_to_the_button_that_opened_clear_marks() {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a", "b"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.run();
    harness.get_by_label("Clear all").focus();
    harness.run();
    let a = tmp.path().join("a.jpg");
    harness.state_mut().marks.forget([&a]);
    harness.key_press(egui::Key::Space);
    harness.run_steps(2);
    let_go_of_a(tmp.path(), &mut harness);
    assert!(harness.state().clear.is_open());
    // The button behind the dialog doesn't have the keyboard any more.
    assert_eq!(harness.ctx.memory(egui::Memory::focused), None);
    harness.key_press(egui::Key::Enter);
    harness.run_steps(4);
    assert!(harness.state().clear.is_open());
}

/// The window with the Clear marks dialog open, once it says `text`.
fn clear_open(app: App, text: &str) -> Harness<'static, App> {
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.state_mut().clear.open();
    step_until(&mut harness, text, |harness| {
        harness.query_by_label(text).is_some()
    });
    harness
}

/// What the Clear marks dialog says it clears.
fn clears(what: &str) -> String {
    format!("This clears {what}. Crops stay. {COMMAND_Z} brings the marks back.")
}

/// The button that clears the marks. The dialog's heading has the same words.
fn clear_button<'a>(harness: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
    harness.get_by_role_and_label(egui::accesskit::Role::Button, "Clear marks")
}

#[test]
fn clear_takes_off_the_marks_shown_and_they_stay_in_view() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    mark_deletes(tmp.path(), &["b", "c"]);
    let d = cerno_core::pair([tmp.path().join("d.jpg")]).remove(0);
    cerno_core::write_mark(&d, Some(&Mark::Move("./picks".into()))).unwrap();
    let mut app = with_picks(tmp.path());
    app.pick_filter(Filter::Delete);
    read_marks(&mut app);
    assert_eq!(shown(&app), "Bc");
    let mut harness = clear_open(app, &clears("2 marks on the photos shown (Delete)"));
    // Clear marks has the keyboard once it's on.
    harness.key_press(egui::Key::Enter);
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    let said = format!("2 marks cleared. {COMMAND_Z} brings them back.");
    step_until(&mut harness, &said, |harness| {
        harness.query_by_label(&said).is_some()
    });
    let app = harness.state_mut();
    assert_eq!(shown(app), "Bc");
    app.marks
        .when_written()
        .recv_timeout(waits::PATIENCE)
        .unwrap();
    // Cerno made those sidecars, so they go (D-42). The photo the filter hides keeps its mark.
    assert!(!tmp.path().join("b.xmp").exists() && !tmp.path().join("c.xmp").exists());
    assert_eq!(
        cerno_core::read_mark(&d).unwrap(),
        Some(Mark::Move("./picks".into()))
    );
}

#[test]
fn clear_opened_with_space_takes_the_keyboard_and_holding_space_doesnt_clear() {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a", "b"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.run();
    harness.get_by_label("Clear all").focus();
    harness.run();
    // Space goes down and stays down. egui takes each press after the first for a repeat.
    harness.input_mut().events.push(key_down(egui::Key::Space));
    step_until(&mut harness, "2 marks", |harness| {
        harness.query_by_label(&clears("2 marks")).is_some()
    });
    for _ in 0..5 {
        harness.input_mut().events.push(key_down(egui::Key::Space));
        harness.step();
    }
    assert!(harness.state().clear.is_open());
    assert!(tmp.path().join("a.xmp").exists());
    // Enter presses Clear marks, not the button behind the dialog.
    harness
        .input_mut()
        .events
        .push(key_event(egui::Key::Space, false));
    harness.key_press(egui::Key::Enter);
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    let app = harness.state_mut();
    app.marks
        .when_written()
        .recv_timeout(waits::PATIENCE)
        .unwrap();
    assert!(!tmp.path().join("a.xmp").exists() && !tmp.path().join("b.xmp").exists());
}

#[test]
fn clear_takes_in_other_folders_once_the_box_is_ticked() {
    let tmp = shoot(&["day1/a.jpg", "day1/b.jpg", "day2/c.jpg"]);
    mark_deletes(&tmp.path().join("day1"), &["a"]);
    mark_deletes(&tmp.path().join("day2"), &["c"]);
    let mut app = with_picks(tmp.path());
    app.select_folder(tmp.path().join("day1"));
    app.refresh();
    read_marks(&mut app);
    let mut harness = clear_open(app, &clears("1 mark"));
    let others = "Include marks in other folders (1)";
    step_until(&mut harness, others, |harness| {
        harness.query_by_label(others).is_some()
    });
    harness.get_by_label(others).click();
    step_until(
        &mut harness,
        "2 marks here and in other folders",
        |harness| {
            let text = clears("2 marks here and in other folders");
            harness.query_by_label(&text).is_some()
        },
    );
    clear_button(&harness).click();
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    let app = harness.state_mut();
    app.marks
        .when_written()
        .recv_timeout(waits::PATIENCE)
        .unwrap();
    assert!(!tmp.path().join("day1/a.xmp").exists());
    assert!(!tmp.path().join("day2/c.xmp").exists());
}

#[test]
fn clear_all_and_undo_leave_every_sidecar_as_it_was() {
    use crate::marks::tests::{RATED_BETWEEN, sidecars};
    let tmp = shoot(&[
        "day1/a.jpg",
        "day1/b.jpg",
        "day1/c.jpg",
        "day2/d.jpg",
        "day2/e.jpg",
    ]);
    let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
    mark_deletes(&day1, &["a"]);
    let mark = |path: PathBuf, mark: &str| {
        let photo = cerno_core::pair([path]).remove(0);
        cerno_core::write_mark(&photo, Some(&Mark::Move(mark.into()))).unwrap();
    };
    mark(day1.join("b.jpg"), "./picks");
    mark(day2.join("d.jpg"), "./picks");
    // Another app's -1, which shows as a delete mark, and another app's rating, which isn't a mark.
    fs::write(day1.join("c.xmp"), RATED_BETWEEN).unwrap();
    fs::write(day2.join("e.xmp"), RATED_BETWEEN.replace("-1", "3")).unwrap();
    let was = sidecars(&[&day1, &day2]);
    let mut app = with_picks(tmp.path());
    app.select_folder(day1.clone());
    app.pick_filter(Filter::Delete);
    app.refresh();
    read_marks(&mut app);
    assert_eq!(shown(&app), "Ac");
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 700.0])
        .build_eframe(|cc| styled(cc, app));
    harness.run_steps(2);
    harness.get_by_label("Clear all").click();
    let others = "Include marks in other folders (1)";
    step_until(&mut harness, others, |harness| {
        harness.query_by_label(others).is_some()
    });
    harness.get_by_label(others).click();
    let text = clears("3 marks on the photos shown (Delete) and in other folders");
    step_until(&mut harness, &text, |harness| {
        harness.query_by_label(&text).is_some()
    });
    clear_button(&harness).click();
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    let wait = |harness: &mut Harness<'_, App>| {
        let marks = &harness.state().marks;
        marks.when_written().recv_timeout(waits::PATIENCE).unwrap();
        harness.run_steps(2);
    };
    wait(&mut harness);
    // b is hidden by the filter (D-38), and the photos cleared stay in view.
    let left = sidecars(&[&day1, &day2]).into_keys();
    let left: Vec<PathBuf> = left.collect();
    assert_eq!(
        left,
        [day1.join("b.xmp"), day1.join("c.xmp"), day2.join("e.xmp")]
    );
    assert_eq!(shown(harness.state()), "Ac");
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    step_until(&mut harness, "Cleared marks restored.", |harness| {
        harness.query_by_label("Cleared marks restored.").is_some()
    });
    wait(&mut harness);
    assert_eq!(sidecars(&[&day1, &day2]), was);
    let app = harness.state();
    assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
    let picks = Mark::Move("./picks".into());
    assert_eq!(app.marks.get(&day2.join("d.jpg")), Some(&picks));
    assert_eq!(app.marks.get(&day1.join("c.jpg")), Some(&Mark::Delete));
}

/// The window with the Clear marks dialog open on `a.jpg` and `b.jpg`, both marked for delete. With
/// `filter`, the dialog names it, which takes a second line.
fn clear_open_on_two(filter: bool) -> (tempfile::TempDir, Harness<'static, App>) {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a", "b"]);
    let mut app = with_picks(tmp.path());
    if filter {
        app.pick_filter(Filter::Delete);
    }
    read_marks(&mut app);
    let what = if filter {
        "2 marks on the photos shown (Delete)"
    } else {
        "2 marks"
    };
    let mut harness = clear_open(app, &clears(what));
    harness.run();
    (tmp, harness)
}

/// Where the Clear marks dialog and its two buttons are.
fn clear_and_buttons(harness: &Harness<'_, App>) -> [egui::Rect; 3] {
    let dialog = crate::dialog::rect(&harness.ctx, "clear marks");
    let cancel = harness.get_by_label("Cancel").rect();
    [dialog, clear_button(harness).rect(), cancel]
}

fn is_clear_on(harness: &Harness<'_, App>) -> bool {
    !clear_button(harness).accesskit_node().is_disabled()
}

#[test]
fn clear_marks_stays_in_its_place_while_a_mark_is_read_again() {
    for filter in [false, true] {
        let (tmp, mut harness) = clear_open_on_two(filter);
        let sidecars = [tmp.path().join("a.xmp"), tmp.path().join("b.xmp")];
        let before = clear_and_buttons(&harness);
        let_go_of_a(tmp.path(), &mut harness);
        assert!(harness.query_by_label("Reading marks…").is_some());
        assert_eq!(clear_and_buttons(&harness), before);
        // A click where Clear marks was does nothing.
        let at = before[1].center();
        click_with(&mut harness, at, egui::PointerButton::Primary);
        harness.run_steps(4);
        assert!(harness.state().clear.is_open() && !is_clear_on(&harness));
        assert!(sidecars.iter().all(|sidecar| sidecar.exists()));

        read_afresh(&mut harness);
        assert_eq!(clear_and_buttons(&harness), before);
        click_with(&mut harness, at, egui::PointerButton::Primary);
        step_until(
            &mut harness,
            "the end of the Clear marks dialog",
            |harness| !harness.state().clear.is_open(),
        );
        wait_until_written(harness.state());
        assert!(!sidecars.iter().any(|sidecar| sidecar.exists()));
    }
}

#[test]
fn clear_marks_goes_by_the_mark_that_was_read_again() {
    let picks = Mark::Move("./picks".into());
    // The filter still shows the photo with its new mark, so that one goes too.
    for (now, marks) in [(None, "1 mark"), (Some(picks), "2 marks")] {
        let (tmp, mut harness) = clear_open_on_two(true);
        let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
        let before = clear_and_buttons(&harness);
        // Another app changes the mark.
        cerno_core::write_mark(&a, now.as_ref()).unwrap();
        let_go_of_a(tmp.path(), &mut harness);
        read_afresh(&mut harness);
        let what = clears(&format!("{marks} on the photos shown (Delete)"));
        assert!(harness.query_by_label(&what).is_some());
        assert_eq!(clear_and_buttons(&harness), before);
        harness.key_press(egui::Key::Enter);
        step_until(
            &mut harness,
            "the end of the Clear marks dialog",
            |harness| !harness.state().clear.is_open(),
        );
        wait_until_written(harness.state());
        assert_eq!(cerno_core::read_mark(&a).unwrap(), None);
        assert!(!tmp.path().join("b.xmp").exists());
        // Undo brings back the mark that was read last, and never the one before it.
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        step_until(&mut harness, "Cleared marks restored.", |harness| {
            harness.query_by_label("Cleared marks restored.").is_some()
        });
        wait_until_written(harness.state());
        assert_eq!(cerno_core::read_mark(&a).unwrap(), now);
    }
}

#[test]
fn clear_marks_and_undo_keep_a_mark_that_cerno_hasnt_read_yet() {
    let (tmp, mut harness) = clear_open_on_two(false);
    let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
    let picks = Some(Mark::Move("./picks".into()));
    // Another app writes it just before the click.
    cerno_core::write_mark(&a, picks.as_ref()).unwrap();
    harness.key_press(egui::Key::Enter);
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    wait_until_written(harness.state());
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
    step_until(&mut harness, "Cleared marks restored.", |harness| {
        harness.query_by_label("Cleared marks restored.").is_some()
    });
    wait_until_written(harness.state());
    assert_eq!(cerno_core::read_mark(&a).unwrap(), picks);
}

#[test]
fn clear_marks_keeps_its_size_when_the_first_or_the_last_mark_is_read_again() {
    let nothing = "Nothing is marked among the photos shown.";
    for marked in [false, true] {
        let (tmp, mut harness) = clear_open_on_two(true);
        let what = clears("2 marks on the photos shown (Delete)");
        let mark = |mark: Option<Mark>, harness: &mut Harness<'_, App>| {
            for name in ["a.jpg", "b.jpg"] {
                let photo = cerno_core::pair([tmp.path().join(name)]).remove(0);
                cerno_core::write_mark(&photo, mark.as_ref()).unwrap();
                harness.state_mut().marks.forget([&tmp.path().join(name)]);
            }
            read_afresh(harness);
        };
        if !marked {
            mark(None, &mut harness);
        }
        let texts = [nothing, &what];
        assert!(harness.query_by_label(texts[usize::from(marked)]).is_some());
        let before = clear_and_buttons(&harness);
        mark((!marked).then_some(Mark::Delete), &mut harness);
        let text = texts[usize::from(!marked)];
        assert!(harness.query_by_label(text).is_some(), "{text}");
        assert_eq!(clear_and_buttons(&harness), before);
        assert_eq!(is_clear_on(&harness), !marked);
    }
}

#[test]
fn a_press_on_clear_marks_doesnt_clear_what_was_read_again_before_its_let_go() {
    let (tmp, mut harness) = clear_open_on_two(false);
    let at = clear_button(&harness).rect().center();
    press_as_a_mark_is_read_again(tmp.path(), &mut harness, at);
    assert!(is_clear_on(&harness));
    assert!(harness.state().clear.is_open());
    // A click of its own clears the marks.
    click_with(&mut harness, at, egui::PointerButton::Primary);
    assert!(!harness.state().clear.is_open());
}

#[test]
fn clear_is_off_with_nothing_marked_and_cancel_and_esc_close_it() {
    let tmp = shoot(&["day1/a.jpg", "day2/b.jpg"]);
    mark_deletes(&tmp.path().join("day2"), &["b"]);
    let mut app = with_picks(tmp.path());
    app.select_folder(tmp.path().join("day1"));
    app.refresh();
    read_marks(&mut app);
    let text = "Nothing is marked in this folder. Tick the box to clear the other folders.";
    let mut harness = clear_open(app, text);
    assert!(clear_button(&harness).accesskit_node().is_disabled());
    harness.get_by_label("Cancel").click();
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    harness.state_mut().clear.open();
    step_until(&mut harness, text, |harness| {
        harness.query_by_label(text).is_some()
    });
    // With the box ticked, every mark it clears is in the other folders.
    harness
        .get_by_label("Include marks in other folders (1)")
        .click();
    step_until(&mut harness, "1 mark in other folders", |harness| {
        harness
            .query_by_label(&clears("1 mark in other folders"))
            .is_some()
    });
    harness.key_press(egui::Key::Escape);
    step_until(
        &mut harness,
        "the end of the Clear marks dialog",
        |harness| !harness.state().clear.is_open(),
    );
    assert!(tmp.path().join("day2/b.xmp").exists());
}
