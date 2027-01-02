//! Folders and photos asked for from outside: a later start, or a drop on the window.

use super::*;

#[test]
fn a_folder_from_a_later_start_opens_at_once_and_closes_a_dialog_without_changes() {
    let (first, second) = (shoot(&["a.jpg"]), shoot(&["b.jpg", "c.jpg"]));
    let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    let (mailbox, mut harness) = taking_requests(app);
    harness.state_mut().key_list.open();
    harness.state_mut().full_view = true;
    harness.run_steps(4);
    mailbox.put(Request::Open(second.path().into()));
    harness.step();
    assert!(sent(&harness, &egui::ViewportCommand::Focus));
    assert!(is_open_on(&harness, second.path()));
    assert!(!harness.state().key_list.is_open());
    assert!(!harness.state().full_view);
    step_until(&mut harness, "the photos b and c", |h| {
        names(h.state()) == ["b", "c"]
    });
}

/// The drive of a link can stop answering, so a photo's link to another drive counts as a file
/// without asking that drive (#623). The fake drive can't hold up the system's own calls, so a link
/// with no file at its end stands for one whose drive says nothing.
#[test]
fn a_photos_link_to_another_drive_opens_its_folder_without_looking_at_the_file() {
    let (shoot, away) = (shoot(&["a.jpg"]), tempfile::tempdir().unwrap());
    let _drive = cerno_core::test_drives::Drive::at(away.path());
    let folder = shoot.path().canonicalize().unwrap();
    let away = away.path().canonicalize().unwrap();
    let link = folder.join("b.jpg");
    std::os::unix::fs::symlink(away.join("b.jpg"), &link).unwrap();
    // Through a linked folder, whose name gives way to the folder's own.
    let other = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(&folder, other.path().join("alias")).unwrap();
    let opened = crate::app::requests::folder_and_photo(other.path().join("alias/b.jpg"));
    assert_eq!(opened, (folder, Some(link)));
}

/// Where the window doesn't get the focus, as on Wayland, it asks for attention (D-153).
#[test]
fn a_window_that_doesnt_come_to_the_front_asks_for_attention() {
    let app = App::new(&egui::Context::default(), None, None);
    let (mailbox, mut harness) = taking_requests(app);
    let attention =
        egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
    let asked = |harness: &mut Harness<'_, App>| {
        mailbox.put(Request::Front);
        harness.step();
        assert!(sent(harness, &egui::ViewportCommand::Focus));
        (0..60).any(|_| {
            #[expect(
                clippy::disallowed_methods,
                reason = "the window asks only after a while, and one with the focus never does"
            )]
            std::thread::sleep(Duration::from_millis(10));
            harness.step();
            sent(harness, &attention)
        })
    };
    assert!(!asked(&mut harness));
    harness.input_mut().focused = false;
    assert!(asked(&mut harness));
    assert!(harness.state().root.is_none());
}

/// The plan for deleting b, c and e, open in a window that takes what later starts ask from the
/// mailbox it gives.
fn plan_taking_requests() -> (tempfile::TempDir, Mailbox, Harness<'static, App>) {
    let (tmp, app) = deletes_shown();
    let app = app.with_places(Places {
        trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
        home: None,
    });
    let mailbox = Mailbox::default();
    let harness = plan_open(app.with_requests(mailbox.clone()), "Apply 3 marks");
    (tmp, mailbox, harness)
}

/// Sends a request to open `folder`, and checks that it waits with the message that ends `until`.
fn opens_later(harness: &mut Harness<'_, App>, mailbox: &Mailbox, folder: &Path, until: &str) {
    let before = harness.state().root.clone();
    mailbox.put(Request::Open(folder.into()));
    harness.step();
    harness.step();
    assert_eq!(harness.state().root, before);
    let name = display_name(folder);
    harness.get_by_label(&format!("{name} opens once {until}."));
}

#[test]
fn a_folder_from_a_later_start_waits_for_the_marks_to_be_applied() {
    let (_tmp, mailbox, mut harness) = plan_taking_requests();
    let second = shoot(&["z.jpg"]);
    let (tell, written) = mpsc::channel();
    let ctx = harness.ctx.clone();
    let _ = harness.state_mut().apply.start_once(&ctx, written);
    harness.step();
    opens_later(
        &mut harness,
        &mailbox,
        second.path(),
        "the marks are applied",
    );
    assert!(harness.state().apply.is_open());
    tell.send(()).unwrap();
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
    assert!(!harness.state().apply.is_open());
}

#[test]
fn a_folder_from_a_later_start_waits_for_a_dialog_with_changes_to_close() {
    let (tmp, mailbox, mut harness) = plan_taking_requests();
    let second = shoot(&["z.jpg"]);
    harness.get_by_label("c").click();
    harness.run();
    opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
    assert!(harness.state().apply.is_open());
    harness.get_by_label("Back").click();
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
    // Nothing was applied.
    assert!(tmp.path().join("b.jpg").exists());
}

#[test]
fn a_folder_from_a_later_start_waits_for_settings_with_changes_or_a_problem() {
    let (first, second) = (shoot(&["a.jpg"]), shoot(&["z.jpg"]));
    let file = first.path().join("settings.toml");
    let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    let app = app.with_settings(Some(file), Settings::default(), None);
    let (mailbox, mut harness) = taking_requests(app);
    harness.key_press(egui::Key::Comma);
    harness.run_steps(4);
    // Unchanged, it closes.
    mailbox.put(Request::Open(second.path().into()));
    harness.step();
    assert!(is_open_on(&harness, second.path()));
    assert!(!harness.state().settings.is_open());

    harness.key_press(egui::Key::Comma);
    harness.run_steps(4);
    harness.get_by_label("Go to the next photo").click();
    harness.run_steps(4);
    opens_later(&mut harness, &mailbox, first.path(), "this dialog closes");
    harness.get_by_label("Cancel").click();
    step_until(&mut harness, &format!("{:?} open", first.path()), |h| {
        is_open_on(h, first.path())
    });

    // A problem the dialog shows keeps it open too, here that there's no file to save to.
    harness.state_mut().settings.file = None;
    harness.key_press(egui::Key::Comma);
    harness.run_steps(4);
    opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
    harness.get_by_label("Cancel").click();
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
}

#[test]
fn a_folder_from_a_later_start_waits_for_export_choices_and_the_last_one_opens() {
    let tmp = tempfile::tempdir().unwrap();
    let jpeg = crate::thumbs::tests::jpeg(48, 32);
    fs::write(tmp.path().join("a.jpg"), jpeg).unwrap();
    let (second, third) = (shoot(&["y.jpg"]), shoot(&["z.jpg"]));
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let app = app.with_settings(None, Settings::default(), None);
    let (mailbox, mut harness) = taking_requests(app);
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Custom", |h| {
        h.query_by_label_contains("Custom").is_some()
    });
    harness.run();
    harness.get_by_label_contains("Custom").click();
    harness.run_steps(4);
    assert!(harness.state().export.has_changes());
    opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
    // A folder dropped on the window then takes its place, and says so.
    drop_on(&mut harness, &[third.path()]);
    harness.run_steps(2);
    let name = display_name(third.path());
    harness.get_by_label(&format!("{name} opens once this dialog closes."));
    harness.get_by_label("Cancel").click();
    step_until(&mut harness, &format!("{:?} open", third.path()), |h| {
        is_open_on(h, third.path())
    });
    // The message went with the wait.
    assert!(harness.query_by_label_contains("opens once").is_none());
}

#[test]
fn a_dropped_file_stands_for_its_folder_and_only_a_photo_is_shown() {
    let tmp = shoot(&["a.jpg", "a.RAF", "notes.txt", "day1/b.jpg"]);
    // The temporary folder may itself be under a link, as on the Mac.
    let here = &fs::canonicalize(tmp.path()).unwrap();
    let photo = |name: &str| folder_and_photo(here.join(name));
    assert_eq!(photo("day1"), (here.join("day1"), None));
    assert_eq!(photo("a.jpg"), (here.into(), Some(here.join("a.jpg"))));
    // A photo goes by its JPEG.
    assert_eq!(photo("a.RAF"), (here.into(), Some(here.join("a.jpg"))));
    assert_eq!(photo("notes.txt"), (here.into(), None));
    // One that isn't there is left for the folder's own message.
    assert_eq!(photo("gone.jpg"), (here.join("gone.jpg"), None));
    // A link goes by the real name.
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(here.join("day1"), here.join("today")).unwrap();
        assert_eq!(photo("today"), (here.join("day1"), None));
        let b = here.join("day1/b.jpg");
        assert_eq!(photo("today/b.jpg"), (here.join("day1"), Some(b)));
        // A link to a photo is a photo of the folder that holds it (D-75).
        let pick = here.join("pick.jpg");
        std::os::unix::fs::symlink(here.join("day1/b.jpg"), &pick).unwrap();
        assert_eq!(photo("pick.jpg"), (here.into(), Some(pick)));
    }
}

#[test]
fn the_first_folder_dropped_on_the_window_opens_and_the_window_stays_where_it_is() {
    let (first, second, third) = (shoot(&["a.jpg"]), shoot(&["b.jpg"]), shoot(&["c.jpg"]));
    let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    let (_mailbox, mut harness) = taking_requests(app);
    drop_on(&mut harness, &[second.path(), third.path()]);
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
    assert!(harness.state().asked_front.is_none());
    // A drop the next frames see no more doesn't open it again.
    let opens = harness.state().opens;
    harness.run_steps(4);
    assert_eq!(harness.state().opens, opens);
}

#[test]
fn a_dropped_photo_or_one_the_system_sends_opens_its_folder_at_that_photo() {
    let (first, second) = (shoot(&["a.jpg"]), shoot(&["x.jpg", "y.jpg", "z.jpg"]));
    let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    let (mailbox, mut harness) = taking_requests(app);
    let y = second.path().join("y.jpg");
    drop_on(&mut harness, &[&y]);
    step_until(&mut harness, &format!("{y:?}"), |h| shows(h, &y));
    assert!(is_open_on(&harness, second.path()));

    // Whatever its mark, while a filter would leave it out.
    harness.state_mut().pick_filter(Filter::Delete);
    let x = second.path().join("x.jpg");
    drop_on(&mut harness, &[&x]);
    step_until(&mut harness, &format!("{x:?}"), |h| shows(h, &x));
    harness.state_mut().pick_filter(Filter::All);

    // As the Mac sends a photo given to `open -a Cerno` (D-160).
    let a = first.path().join("a.jpg");
    mailbox.put(Request::Open(a.clone()));
    step_until(&mut harness, &format!("{a:?}"), |h| shows(h, &a));
}

/// As when a photo is opened from the file manager while Cerno is closed (D-176).
#[test]
fn a_start_on_a_photo_opens_its_folder_at_that_photo_in_the_browser_view() {
    let tmp = shoot(&["a.jpg", "Été #1 100%.jpg", "z.jpg", "z.raf"]);
    let other = shoot(&["b.jpg"]);
    // The last folder doesn't open in its place (D-77).
    let storage = saved(other.path(), "0");
    for (given, shown) in [("Été #1 100%.jpg", "Été #1 100%.jpg"), ("z.raf", "z.jpg")] {
        let given = tmp.path().join(given);
        let mut harness = started(&storage, &last_folder(true), Some(&given));
        let shown = tmp.path().join(shown);
        step_until(&mut harness, &format!("{shown:?}"), |h| shows(h, &shown));
        assert!(is_open_on(&harness, tmp.path()));
        assert!(!harness.state().full_view);
    }
}

#[test]
fn a_hint_names_the_folder_a_drop_would_open() {
    let (first, second) = (shoot(&["a.jpg"]), shoot(&["z.jpg"]));
    let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    let (_mailbox, mut harness) = taking_requests(app);
    let hint = format!("Drop to open {}", display_name(second.path()));
    let photo = second.path().join("z.jpg");
    harness.input_mut().hovered_files = vec![egui::HoveredFile {
        path: Some(photo),
        ..Default::default()
    }];
    // A new area shows from its second frame.
    harness.run_steps(2);
    let one_line = harness.get_by_label(&hint).rect().height();
    // A longer name than before gets the room it needs.
    let long = tempfile::Builder::new()
        .prefix("Wedding 2026-06 Hollis and Park, ")
        .tempdir()
        .unwrap();
    harness.input_mut().hovered_files[0].path = Some(long.path().into());
    harness.run_steps(2);
    let hint = format!("Drop to open {}", display_name(long.path()));
    assert_eq!(harness.get_by_label(&hint).rect().height(), one_line);
    // egui keeps nothing more for each name (#296).
    let layers = |h: &Harness<'_, App>| h.ctx.memory(|memory| memory.layer_ids().len());
    let before = layers(&harness);
    for name in ["Another", "And another"] {
        harness.input_mut().hovered_files[0].path = Some(long.path().join(name));
        harness.run_steps(2);
    }
    assert_eq!(layers(&harness), before);
    harness.get_by_label("Drop to open And another");
    // It goes when the drag leaves the window.
    harness.input_mut().hovered_files.clear();
    harness.run_steps(2);
    assert!(harness.query_by_label_contains("Drop to open").is_none());
}

/// The process may take a while to end after the window, and a later start waits for it (D-141).
#[test]
fn a_closed_window_takes_no_more_requests() {
    let mailbox = Mailbox::default();
    let app = App::new(&egui::Context::default(), None, None).with_requests(mailbox.clone());
    drop(app);
    assert!(!mailbox.put(Request::Front));
}

/// A folder picked with Open folder comes after the one that waits, so it stays.
#[test]
fn a_folder_picked_while_one_from_a_later_start_waits_takes_its_place() {
    let (_tmp, mailbox, mut harness) = plan_taking_requests();
    let (second, picked) = (shoot(&["y.jpg"]), shoot(&["z.jpg"]));
    harness.get_by_label("c").click();
    harness.run();
    opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
    harness.get_by_label("Back").click();
    harness.state_mut().open_picked(picked.path().into());
    harness.run_steps(4);
    assert!(is_open_on(&harness, picked.path()));
    assert!(harness.query_by_label_contains("opens once").is_none());
}

#[test]
fn a_folder_from_a_later_start_waits_for_the_export_to_end() {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["a", "b"] {
        let jpeg = crate::thumbs::tests::jpeg(48, 32);
        fs::write(tmp.path().join(format!("{name}.jpg")), jpeg).unwrap();
    }
    let second = shoot(&["z.jpg"]);
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    select_all(&mut app);
    let (mailbox, mut harness) = taking_requests(app);
    // After the window, so that it's dropped first and a failed test lets the export end.
    let (word, gate) = mpsc::sync_channel(0);
    harness.state_mut().export.gate = Some(gate);
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Export 2 photos", |h| {
        h.query_by_label("Export 2 photos").is_some()
    });
    harness.run();
    harness.get_by_label("Export 2 photos").click();
    step_until(&mut harness, "the start of the export", |h| {
        h.state().export.is_running()
    });
    opens_later(&mut harness, &mailbox, second.path(), "the export ends");
    // Each photo goes past the gate once it's closed.
    drop(word);
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
    let exported = fs::read_dir(tmp.path().join("export")).unwrap().count();
    assert_eq!(exported, 2);
}

/// The sender has quit by the time a folder waits, so closing the window has to keep it (#491).
#[test]
fn closing_the_window_keeps_a_folder_that_waits_to_open() {
    let (_tmp, mailbox, mut harness) = plan_taking_requests();
    let second = shoot(&["z.jpg"]);
    harness.get_by_label("c").click();
    harness.run();
    opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
    drop(harness);
    let left_over = mailbox
        .left_over()
        .map(|path| fs::canonicalize(path).unwrap());
    assert_eq!(left_over, Some(fs::canonicalize(second.path()).unwrap()));
}

#[test]
fn closing_the_window_keeps_a_folder_it_hasnt_taken() {
    let app = App::new(&egui::Context::default(), None, None);
    let (mailbox, harness) = taking_requests(app);
    let second = shoot(&["z.jpg"]);
    mailbox.put(Request::Open(second.path().into()));
    drop(harness);
    assert_eq!(mailbox.left_over(), Some(second.path().into()));
}

/// The window still runs one frame after it's asked to close, and nothing it opens then is shown.
#[test]
fn a_folder_that_arrives_as_the_window_closes_is_kept() {
    let app = App::new(&egui::Context::default(), None, None);
    let (mailbox, mut harness) = taking_requests(app);
    let second = shoot(&["z.jpg"]);
    mailbox.put(Request::Open(second.path().into()));
    let viewports = &mut harness.input_mut().viewports;
    let root = viewports.entry(egui::ViewportId::ROOT).or_default();
    root.events.push(egui::ViewportEvent::Close);
    harness.step();
    drop(harness);
    assert_eq!(mailbox.left_over(), Some(second.path().into()));
}
