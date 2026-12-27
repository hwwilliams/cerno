//! The photo menu.

use super::*;

#[test]
fn a_pairs_menu_opens_and_shows_each_of_its_files() {
    let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b #1.JPG", "b #1.RAF"], false);
    for (entry, action, file) in [
        ("Open with the default app", Action::Open, "b #1.RAF"),
        ("Open with the default app", Action::Open, "b #1.JPG"),
        ("Show in folder", Action::ShowInFolder, "b #1.RAF"),
        ("Show in folder", Action::ShowInFolder, "b #1.JPG"),
    ] {
        harness.get_by_label("b #1  ·  RAF+JPG").click_secondary();
        harness.run();
        let top = |label: &str| harness.get_by_label(label).rect().top();
        let copy = |file: &str| top(&format!("Copy image: {file}"));
        assert!(top("RAF") < copy("b #1.RAF") && copy("b #1.RAF") < top("JPG"));
        assert!(top("JPG") < copy("b #1.JPG"));
        assert!(harness.query_by_label(file).is_none());
        harness.get_by_label(&format!("{entry}: {file}")).click();
        harness.run();
        assert_eq!(picked(&asked), (action, tmp.path().join(file)));
        assert!(!harness.state().menu.is_open());
    }
    // The current photo stays as it was.
    assert_eq!(harness.state().current_row().unwrap().name, "a");
    assert!(asked.try_recv().is_err());
}

/// Clicks an entry in the menu of the only photo in the strip.
fn pick_in_menu(harness: &mut Harness<'_, App>, entry: &str) {
    harness.get_by_label_contains("a  ·  ").click_secondary();
    harness.run_steps(3);
    harness.get_by_label(entry).click();
    harness.step();
}

#[test]
fn copy_image_copies_the_file_it_stands_under() {
    let (tmp, mut harness, _asked) = with_menu(&["a.jpg", "a.raf"], false);
    fs::write(
        tmp.path().join("a.jpg"),
        cerno_test_files::solid_jpeg(48, 32, [200, 0, 0]),
    )
    .unwrap();
    let (send, copied) = mpsc::channel();
    harness.state_mut().copy_image = CopyImage::with_put(move |rgb| {
        send.send((rgb.width, rgb.height)).unwrap();
        Ok(())
    });
    pick_in_menu(&mut harness, "Copy image: a.jpg");
    step_until(&mut harness, "Copied a.jpg.", |h| {
        h.query_by_label("Copied a.jpg.").is_some()
    });
    assert_eq!(copied.try_recv(), Ok((48, 32)));
    // The RAF is empty, and its JPEG doesn't stand in for it.
    pick_in_menu(&mut harness, "Copy image: a.raf");
    step_until(&mut harness, "Can't copy a.raf: ", |h| {
        h.query_by_label_contains("Can't copy a.raf: ").is_some()
    });
    assert!(harness.query_by_label("Copying a.raf…").is_none());
    assert!(copied.try_recv().is_err());
}

/// With Cerno as the default app, the system sends back what the menu gave it (D-176).
#[test]
fn a_photo_that_comes_back_from_the_system_leaves_the_window_as_it_is() {
    let (tmp, mut harness, asked) = with_menu(&["day1/a.jpg"], true);
    let mailbox = Mailbox::default();
    harness.state_mut().requests = mailbox.clone();
    let image = egui::accesskit::Role::Image;
    harness.get_by_role(image).click_secondary();
    harness.run_steps(2);
    let entry = "Open with the default app: a.jpg";
    harness.get_by_label(entry).click();
    harness.step();
    let photo = picked(&asked).1;
    mailbox.put(Request::Open(fs::canonicalize(&photo).unwrap()));
    harness.run_steps(3);
    harness.get_by_label("Cerno is the default app for a.jpg, so no other app opened it.");
    assert!(is_open_on(&harness, tmp.path()));
    assert!(harness.state().full_view);
    // The same photo opened from outside Cerno later on opens.
    mailbox.put(Request::Open(photo.clone()));
    step_until(&mut harness, &format!("{photo:?}"), |h| {
        is_open_on(h, photo.parent().unwrap()) && shows(h, &photo)
    });
    // So does the log's folder come back, for a Cerno that opens folders.
    let logs = tmp.path().to_path_buf();
    harness.state_mut().settings.log_folder = Some(logs.clone());
    harness.state_mut().settings.logs_asked = true;
    harness.step();
    assert_eq!(picked(&asked), (Action::OpenFolder, logs.clone()));
    mailbox.put(Request::Open(logs));
    harness.run_steps(3);
    harness.get_by_label_contains("Cerno is the default app for folders");
    assert!(is_open_on(&harness, photo.parent().unwrap()));
}

/// The current photo's picture. The logo and the focus point are images too (D-98), so it's
/// found by its label.
fn the_picture<'a>(harness: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
    let starts = ["Picture of ", "Loading the picture of ", "Can't show "];
    harness.get_by(move |node| {
        let is_picture = |label: String| starts.iter().any(|start| label.starts_with(start));
        node.role() == egui::accesskit::Role::Image && node.label().is_some_and(is_picture)
    })
}

#[test]
fn a_file_that_cant_be_opened_says_why_in_the_window() {
    for full_view in [false, true] {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], full_view);
        harness.state_mut().other_apps =
            OtherApps::with_run(|_, _| Err(std::io::Error::other("why")));
        for (entry, message) in [
            ("Open with the default app", "Can't open a.jpg: why"),
            ("Show in folder", "Can't show a.jpg in its folder: why"),
        ] {
            the_picture(&harness).click_secondary();
            harness.step();
            harness.step();
            harness.get_by_label(&format!("{entry}: a.jpg")).click();
            waits::until(&mut harness, "the message", |harness| {
                harness.query_by_label(message).is_some()
            });
        }
    }
}

#[test]
fn a_photo_with_one_file_lists_that_one() {
    for (file, label) in [("a.jpg", "a  ·  JPG only"), ("a.raf", "a  ·  RAF only")] {
        for layout in [Layout::Strip, Layout::Grid] {
            let (_tmp, mut harness, _asked) = with_menu(&[file], false);
            harness.state_mut().layout = layout;
            harness.run();
            harness.get_by_label(label).click_secondary();
            harness.run();
            // Neither its name nor its type stands over the entries.
            for heading in [file, "RAF", "JPG"] {
                assert!(harness.query_by_label(heading).is_none(), "{heading}");
            }
            for entry in [
                "Copy image: ",
                "Open with the default app: ",
                "Show in folder: ",
            ] {
                let found = harness.get_all_by_label_contains(entry);
                assert_eq!(found.count(), 1, "{file}, {layout:?}");
            }
        }
    }
}

#[test]
fn the_picture_has_the_current_photos_menu() {
    for full_view in [false, true] {
        let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b.jpg"], full_view);
        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        the_picture(&harness).click_secondary();
        harness.run();
        harness.get_by_label("Show in folder: b.jpg").click();
        harness.run();
        let expected = (Action::ShowInFolder, tmp.path().join("b.jpg"));
        assert_eq!(picked(&asked), expected);
        assert_eq!(harness.state().full_view, full_view);
    }
}

#[test]
fn a_right_click_on_the_shot_details_opens_the_photos_menu() {
    for full_view in [false, true] {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], full_view);
        let details = harness.get_by_label_contains("Shot details: ").rect();
        click_with(
            &mut harness,
            details.center(),
            egui::PointerButton::Secondary,
        );
        harness.run();
        assert!(harness.state().menu.is_open(), "full view: {full_view}");
    }
}

#[test]
fn keys_go_to_the_menu_while_its_open() {
    let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b.jpg"], true);
    let image = egui::accesskit::Role::Image;
    harness.get_by_role(image).click_secondary();
    harness.run();
    harness.key_press(egui::Key::ArrowRight);
    harness.run();
    assert_eq!(harness.state().current_row().unwrap().name, "a");
    // Esc closes the menu, and leaves full view as it is.
    harness.key_press(egui::Key::Escape);
    harness.run();
    assert!(!harness.state().menu.is_open());
    assert!(harness.state().full_view);
    // The arrow keys or Tab, and Enter, pick an entry. "Exit full view" is behind the menu.
    let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
    for (key, modifiers, presses, action) in [
        (egui::Key::ArrowDown, none, 3, Action::ShowInFolder),
        (egui::Key::Tab, none, 2, Action::Open),
        (egui::Key::Tab, none, 5, Action::Open),
        (egui::Key::Tab, shift, 1, Action::ShowInFolder),
    ] {
        harness.get_by_role(image).click_secondary();
        harness.run();
        for _ in 0..presses {
            harness.key_press_modifiers(modifiers, key);
            harness.run();
        }
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(picked(&asked), (action, tmp.path().join("a.jpg")));
        assert!(!harness.state().menu.is_open());
        assert!(harness.state().full_view);
    }
}

#[test]
fn a_click_that_closes_the_menu_does_nothing_else() {
    for layout in [Layout::Strip, Layout::Grid] {
        let files = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "x/e.jpg"];
        let (tmp, mut harness, _asked) = with_menu(&files, false);
        harness.state_mut().layout = layout;
        harness.run();
        // Clicked twice, the first time with the menu open.
        for (label, clicked) in [("d  ·  JPG only", "d"), ("x", "e")] {
            let before = harness.state().current_row().unwrap().name.clone();
            harness.get_by_label("a  ·  JPG only").click_secondary();
            harness.run();
            for name in [before.as_str(), clicked] {
                harness.get_by_label(label).click();
                harness.run();
                assert!(!harness.state().menu.is_open());
                let row = harness.state().current_row().unwrap();
                assert_eq!(row.name, name, "{layout:?}");
            }
        }
        let picked = harness.state().selected.clone();
        assert_eq!(picked, Some(tmp.path().join("x")));
    }
}

#[test]
fn a_click_that_closes_the_menu_leaves_the_folders_arrow_as_it_is() {
    let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "x/y/b.jpg"], false);
    assert!(harness.query_by_label("y").is_none());
    // Clicked twice, the first time with the menu open.
    harness.get_by_label("a  ·  JPG only").click_secondary();
    harness.run();
    for expanded in [false, true] {
        // The arrow is just left of the name.
        let arrow = harness.get_by_label("x").rect().left_center() - egui::vec2(16.0, 0.0);
        click_with(&mut harness, arrow, egui::PointerButton::Primary);
        harness.run();
        assert!(!harness.state().menu.is_open());
        assert_eq!(harness.query_by_label("y").is_some(), expanded);
    }
}

#[test]
fn a_control_behind_the_menu_loses_the_focus() {
    let (tmp, mut harness, asked) = with_menu(&["a.jpg"], false);
    harness.get_by_label("Open folder").focus();
    harness.run();
    harness.get_by_label("a  ·  JPG only").click_secondary();
    harness.run();
    for _ in 0..2 {
        harness.key_press(egui::Key::ArrowDown);
        harness.run();
    }
    harness.key_press(egui::Key::Enter);
    harness.run();
    assert_eq!(picked(&asked), (Action::Open, tmp.path().join("a.jpg")));
}

#[test]
fn a_short_window_scrolls_the_menu() {
    let (tmp, mut harness, asked) = with_menu(&["a.jpg", "a.raf"], true);
    let height = 120.0;
    harness.set_size(egui::vec2(900.0, height));
    harness.run();
    let at = egui::pos2(450.0, 60.0);
    for wheel in [false, true] {
        click_with(&mut harness, at, egui::PointerButton::Secondary);
        harness.run();
        let last =
            |harness: &Harness<'_, App>| harness.get_by_label("Show in folder: a.jpg").rect();
        assert!(last(&harness).bottom() > height);
        if wheel {
            harness.hover_at(at + egui::vec2(20.0, 0.0));
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -500.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
        } else {
            harness.key_press(egui::Key::ArrowUp);
        }
        harness.run();
        let entry = last(&harness);
        assert!(entry.top() >= 0.0 && entry.bottom() <= height, "{entry:?}");
        if wheel {
            harness.get_by_label("Show in folder: a.jpg").click();
        } else {
            harness.key_press(egui::Key::Enter);
        }
        harness.run();
        let expected = (Action::ShowInFolder, tmp.path().join("a.jpg"));
        assert_eq!(picked(&asked), expected);
    }
}

#[test]
fn the_menu_stays_inside_the_window() {
    let long = "a very long name of a photo from a family trip to the coast, copy.jpg";
    for (size, file) in [
        ([900.0, 600.0], "a.jpg"),
        ([900.0, 600.0], long),
        ([260.0, 600.0], long),
    ] {
        let (_tmp, mut harness, _asked) = with_menu(&[file], true);
        harness.set_size(size.into());
        harness.run();
        // Near the right edge, where it opens to the left.
        let at = egui::pos2(size[0] - 20.0, 300.0);
        click_with(&mut harness, at, egui::PointerButton::Secondary);
        // It's in one place from the first frame it shows.
        let label = format!("Show in folder: {file}");
        let mut rects = Vec::new();
        for _ in 0..6 {
            harness.step();
            rects.extend(harness.query_by_label(&label).map(|entry| entry.rect()));
        }
        let last = *rects.last().expect("the menu shows");
        assert!(rects[1..].iter().all(|rect| *rect == last), "{rects:?}");
        assert!(last.left() >= 0.0 && last.right() <= size[0], "{last:?}");
    }
}

#[test]
fn a_click_that_closes_the_menu_doesnt_step_to_another_photo() {
    let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg"], true);
    let right_edge = egui::pos2(850.0, 100.0);
    let image = egui::accesskit::Role::Image;
    harness.get_by_role(image).click_secondary();
    harness.run();
    for name in ["a", "b"] {
        harness.hover_at(right_edge);
        harness.run();
        harness.drag_at(right_edge);
        harness.drop_at(right_edge);
        harness.run();
        assert!(!harness.state().menu.is_open());
        assert_eq!(harness.state().current_row().unwrap().name, name);
    }
}

#[test]
fn a_left_click_right_after_the_right_one_only_closes_the_menu() {
    let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], true);
    // The second is just off the menu's corner. egui takes the two for a double-click.
    for (at, button) in [
        (egui::pos2(450.0, 300.0), egui::PointerButton::Secondary),
        (egui::pos2(447.0, 297.0), egui::PointerButton::Primary),
    ] {
        click_with(&mut harness, at, button);
    }
    harness.run();
    assert!(!harness.state().menu.is_open());
    assert!(harness.state().full_view);
}

#[test]
fn a_right_click_on_another_photo_moves_the_menu_there() {
    let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"], false);
    // The menu opened on one covers the next two.
    for name in ["a", "d"] {
        let label = format!("{name}  ·  JPG only");
        harness.get_by_label(&label).click_secondary();
        harness.run();
        harness.get_by_label(&format!("Show in folder: {name}.jpg"));
    }
    assert!(harness.query_by_label("Show in folder: a.jpg").is_none());
}

#[test]
fn the_menu_keeps_its_photo_when_the_list_changes() {
    let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg"], false);
    harness.get_by_label("a  ·  JPG only").click_secondary();
    harness.run();
    // As new capture times can, while the scan runs.
    harness.state_mut().rows.reverse();
    harness.run();
    harness.get_by_label("Show in folder: a.jpg");
}
