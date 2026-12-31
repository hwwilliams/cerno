//! The start screen, and what one start keeps for the next.

use super::*;

/// The button in the middle of a window with no folder, rather than the one in the top bar.
fn middle_button<'a>(harness: &'a Harness<'_, App>) -> Option<egui_kittest::Node<'a>> {
    let mut buttons = harness.query_all_by_label(OPEN_FOLDER);
    buttons.find(|button| button.rect().top() > 100.0)
}

#[test]
fn the_button_in_the_middle_opens_a_folder_with_the_mouse_and_the_keyboard() {
    let tmp = shoot(&["a.jpg"]);
    for key in [None, Some(egui::Key::Enter), Some(egui::Key::Space)] {
        let mut harness = empty_window([900.0, 700.0]);
        harness.run();
        assert!(
            harness
                .query_by_label("No photos in this folder.")
                .is_none()
        );
        let at = middle_button(&harness).unwrap().rect().center();
        assert!((at.x - 450.0).abs() < 1.0, "{at}");
        // The picker is closed without a folder first.
        for picked in [None, Some(tmp.path().to_path_buf())] {
            let folder = picked.clone();
            harness.state_mut().settings.pick_folder = Box::new(move |_| folder.clone());
            match key {
                None => middle_button(&harness).unwrap().click(),
                Some(key) => {
                    // Tab reaches it last.
                    for _ in 0..20 {
                        if middle_button(&harness).unwrap().is_focused() {
                            break;
                        }
                        harness.key_press(egui::Key::Tab);
                        harness.run();
                    }
                    assert!(middle_button(&harness).unwrap().is_focused());
                    harness.key_press(key);
                }
            }
            harness.step();
            assert!(!harness.state().full_view);
            assert_eq!(harness.state().root, picked);
            assert_eq!(middle_button(&harness).is_some(), picked.is_none());
        }
        step_until(&mut harness, "a  ·", |h| {
            h.query_by_label_contains("a  ·").is_some()
        });
    }
}

#[test]
fn enter_on_the_top_bars_button_opens_the_folder_and_not_full_view() {
    let tmp = shoot(&["a.jpg"]);
    let folder = tmp.path().to_path_buf();
    let mut harness = empty_window([900.0, 700.0]);
    harness.state_mut().settings.pick_folder = Box::new(move |_| Some(folder.clone()));
    harness.run();
    // Tab reaches it first.
    harness.key_press(egui::Key::Tab);
    harness.run();
    harness.key_press(egui::Key::Enter);
    harness.step();
    assert_eq!(harness.state().root.as_deref(), Some(tmp.path()));
    assert!(!harness.state().full_view);
}

#[test]
fn a_window_with_no_folder_offers_a_drop_only_where_it_takes_one() {
    for takes_drops in [true, false] {
        let app = App::new(&egui::Context::default(), None, None).with_drops(takes_drops);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.run();
        assert_eq!(harness.query_by_label(DROP_LINE).is_some(), takes_drops);
    }
}

#[test]
fn with_no_folder_the_keys_for_photos_do_nothing() {
    let mut harness = empty_window([900.0, 700.0]);
    harness.run();
    for key in [
        egui::Key::Enter,
        egui::Key::E,
        egui::Key::X,
        egui::Key::Num1,
        egui::Key::U,
        egui::Key::Z,
        egui::Key::OpenBracket,
        egui::Key::ArrowRight,
        egui::Key::ArrowDown,
        egui::Key::End,
        egui::Key::Escape,
    ] {
        harness.key_press(key);
        harness.run();
        let app = harness.state();
        assert!(!app.full_view && !app.dialog_open(), "{key:?}");
        assert!(middle_button(&harness).is_some(), "{key:?}");
    }
}

#[test]
fn after_a_restart_only_the_tree_of_the_last_folder_is_where_it_was_left() {
    let folders = long_folders();
    // Where the tree's top row and the first photo are, when they show.
    let places = |harness: &Harness<'_, App>, folder: &Path| {
        let name = display_name(folder);
        let tree = harness.query_by_label(&name);
        let photo = harness.query_by_label_contains("00  ·");
        [tree, photo].map(|node| node.map(|node| node.rect().left_top()))
    };
    for (layout, is_on) in [
        (Layout::Strip, false),
        (Layout::Strip, true),
        (Layout::Grid, false),
        (Layout::Grid, true),
    ] {
        let settings = last_folder(is_on);
        let settled = |harness: &mut Harness<'_, App>, folder: &Path| {
            step_until(harness, "00  ·", |h| {
                h.query_by_label_contains("00  ·").is_some()
            });
            settle(harness.state_mut());
            if harness.state().layout != layout {
                harness.key_press(egui::Key::G);
            }
            harness.run_steps(30);
            places(harness, folder)
        };
        let first = folders[0].0.path();
        let mut harness = started(&Memory::default(), &settings, Some(first));
        let top = settled(&mut harness, first);
        for at in top.map(Option::unwrap) {
            scroll_down(&mut harness, at + egui::vec2(10.0, 10.0));
        }
        let scrolled = places(&harness, first);
        assert!(scrolled[0] != top[0] && scrolled[1] != top[1]);
        let left_at = harness.state().tree_at;
        assert!(left_at > 0.0);
        let storage = closed(&mut harness);

        // Given, as after an update.
        let mut next = started(&storage, &settings, Some(first));
        let expected = [if is_on { scrolled[0] } else { top[0] }, top[1]];
        assert_eq!(settled(&mut next, first), expected, "{layout:?} {is_on}");
        // Closed again without a scroll.
        let again = closed(&mut next);
        if is_on {
            let mut next = started(&again, &settings, None);
            assert_eq!(settled(&mut next, first), expected, "{layout:?}");
            assert_eq!(next.state().tree_at, left_at);
        }
        // Another folder.
        let other = folders[1].0.path();
        let mut next = started(&storage, &settings, Some(other));
        assert_eq!(settled(&mut next, other), top, "{layout:?} {is_on}");
    }
}

/// A window on the last folder, whose tree was left at 300, with 25 of its 60 folders listed. The
/// scan goes on once the barrier is waited for again.
fn partly_listed(folder: &Path) -> (Harness<'static, App>, Arc<std::sync::Barrier>) {
    let mut harness = started(&saved(folder, "300"), &last_folder(true), None);
    let gate = Arc::new(std::sync::Barrier::new(2));
    let (theirs, sent) = (gate.clone(), std::sync::atomic::AtomicUsize::new(0));
    // Each folder is sent by itself, the top one first.
    let scan = Scan::start(folder.into(), move || {
        if sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 25 {
            theirs.wait();
            theirs.wait();
        }
    });
    let app = harness.state_mut();
    app.open(folder.into());
    app.scan = Some(scan);
    app.tree_left_at = Some(300.0);
    gate.wait();
    harness.run_steps(5);
    let app = harness.state();
    assert!(app.tree_room > 0.0 && app.tree_room < 300.0);
    assert_eq!((app.tree_at, app.tree_left_at), (0.0, Some(300.0)));
    (harness, gate)
}

#[test]
fn a_tree_listed_bit_by_bit_goes_back_once_it_has_room_unless_its_used_first() {
    let (folder, row) = &long_folders()[0];
    for (is_used, expected) in [(false, 300.0), (true, 0.0)] {
        let (mut harness, gate) = partly_listed(folder.path());
        if is_used {
            harness.get_by_label(row).click();
            harness.run_steps(5);
        }
        gate.wait();
        settle(harness.state_mut());
        harness.run_steps(30);
        assert_eq!(harness.state().tree_at, expected);
    }
}

#[test]
fn a_tree_shorter_than_it_was_goes_back_to_its_end() {
    let (folder, _) = &long_folders()[0];
    for (left_at, is_at_end) in [
        ("100000", true),
        ("-5", false),
        ("NaN", false),
        ("x", false),
    ] {
        let storage = saved(folder.path(), left_at);
        let mut harness = started(&storage, &last_folder(true), None);
        settle(harness.state_mut());
        harness.run_steps(5);
        let app = harness.state();
        assert!(app.tree_room > 0.0);
        let expected = if is_at_end { app.tree_room } else { 0.0 };
        assert_eq!(app.tree_at, expected, "{left_at}");
    }
}

#[test]
fn a_start_drops_the_layers_that_were_saved() {
    let ctx = egui::Context::default();
    let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("old"));
    ctx.memory_mut(|memory| {
        let state = egui::AreaState::default();
        memory.areas_mut().set_state(layer, state);
    });
    App::new(&ctx, None, None);
    assert_eq!(ctx.memory(|memory| memory.layer_ids().len()), 0);
}

#[test]
fn with_the_switch_off_no_folder_is_kept_and_the_one_before_goes_at_once() {
    let tmp = shoot(&["a.jpg"]);
    let last = saved(tmp.path(), "10");
    let is_kept = |storage: &Memory| {
        let kept = tmp.path().to_str().unwrap();
        storage.get_string(TREE_AT).is_some()
            || storage.0.values().any(|value| value.contains(kept))
    };
    assert!(is_kept(&last));
    for folder in [None, Some(tmp.path())] {
        // The switch is off by default.
        let mut harness = started(&last, &Settings::default(), folder);
        assert_eq!(harness.state().root.as_deref(), folder);
        if folder.is_some() {
            settle(harness.state_mut());
        }
        let mut storage = last.clone();
        for _ in 0..2 {
            harness.state().update_last_folder(&mut storage);
            assert!(!is_kept(&storage));
            assert_eq!(storage.flushes(), 1);
        }
        assert!(!is_kept(&closed(&mut harness)));
    }
}

#[test]
fn with_the_switch_on_the_open_folder_is_kept_until_the_switch_goes_off() {
    let folders = [shoot(&["a.jpg"]), shoot(&["b.jpg"])];
    let mut storage = Memory::default();
    let app = App::new(&egui::Context::default(), None, None);
    let mut app = app.with_settings(None, last_folder(true), None);
    app.update_last_folder(&mut storage);
    assert_eq!(storage.flushes(), 0);
    for (i, folder) in folders.iter().enumerate() {
        app.open(folder.path().into());
        settle(&mut app);
        for _ in 0..2 {
            app.update_last_folder(&mut storage);
            let last = storage.get_string(LAST_FOLDER);
            assert_eq!(last.as_deref(), folder.path().to_str());
            assert_eq!(storage.flushes(), i + 1);
        }
    }
    // One that can't be opened leaves the last one that was.
    app.open("/shoots/typo".into());
    settle(&mut app);
    app.update_last_folder(&mut storage);
    app.save_last_folder(&mut storage);
    let last = folders[1].path();
    assert_eq!(storage.get_string(LAST_FOLDER).as_deref(), last.to_str());

    let mut next = started(&storage, &last_folder(true), None);
    assert_eq!(next.state().root.as_deref(), Some(last));
    settle(next.state_mut());
    next.state().update_last_folder(&mut storage);
    assert_eq!(storage.flushes(), 2);
    next.state_mut().settings.in_use.open_last_folder = false;
    next.state().update_last_folder(&mut storage);
    assert_eq!(storage.flushes(), 3);
    assert_eq!(storage.get_string(LAST_FOLDER), None);
    assert_eq!(storage.get_string(TREE_AT), None);
    assert_eq!(
        started(&storage, &last_folder(true), None).state().root,
        None
    );
}

#[test]
fn settings_that_cant_be_read_leave_the_last_folder_saved_until_a_save() {
    let tmp = shoot(&["a.jpg"]);
    let last = saved(tmp.path(), "10");
    let mut storage = last.clone();
    let app = App::new(&egui::Context::default(), None, None)
        .with_settings(None, Settings::default(), Some(&storage))
        .with_last_folder(Some(&storage))
        .with_unread_settings();
    assert_eq!(app.root, None);
    app.update_last_folder(&mut storage);
    app.save_last_folder(&mut storage);
    assert_eq!(storage.0, last.0);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.state_mut().settings.saved = true;
    harness.step();
    harness.state().update_last_folder(&mut storage);
    assert_eq!(storage.get_string(LAST_FOLDER), None);
}

#[test]
fn a_folder_given_or_asked_for_comes_before_the_last_one() {
    let shoots = [shoot(&["a.jpg"]), shoot(&["b.jpg"])];
    // One that's asked for opens by its real path, and on macOS the temp folder is behind a link.
    let [last, given] = shoots
        .each_ref()
        .map(|tmp| tmp.path().canonicalize().unwrap());
    let storage = saved(&last, "10");
    let harness = started(&storage, &last_folder(true), Some(given.as_path()));
    assert_eq!(harness.state().root.as_deref(), Some(given.as_path()));

    // The Mac sends one from the Dock before the window opens.
    for (request, expected) in [
        (Request::Open(given.clone()), &given),
        // The tree of the last folder goes back to where it was, also when the Mac sends it.
        (Request::Open(last.clone()), &last),
        (Request::Front, &last),
    ] {
        let requests = Mailbox::default();
        requests.put(request);
        let mut app = App::new(&egui::Context::default(), None, None)
            .with_settings(None, last_folder(true), Some(&storage))
            .with_requests(requests)
            .with_last_folder(Some(&storage));
        let is_opened = app.root.is_some();
        app.take_requests(&egui::Context::default());
        assert_eq!(app.root.as_ref(), Some(expected));
        assert_eq!(app.tree_left_at, (*expected == last).then_some(10.0));
        // Only one that nobody asked for may be left out when it can't be read.
        assert_eq!(app.opened_last, is_opened);
    }
}

#[test]
fn a_last_folder_thats_gone_or_cant_be_read_shows_the_start_screen_and_stays_saved() {
    let tmp = shoot(&["a.jpg"]);
    for last in [tmp.path().join("gone"), tmp.path().join("a.jpg")] {
        let mut storage = saved(&last, "10");
        let mut harness = started(&storage, &last_folder(true), None);
        step_until(&mut harness, "the middle button", |h| {
            middle_button(h).is_some()
        });
        assert!(harness.query_by_label_contains("Can't").is_none());
        let app = harness.state_mut();
        assert!(app.root.is_none() && app.selected.is_none());
        assert_eq!(app.window_title, "Cerno");
        let before = storage.0.clone();
        app.save_last_folder(&mut storage);
        assert_eq!(storage.0, before);
    }
    // The same folder given by the user says why.
    let gone = tmp.path().join("gone");
    let mut harness = started(&saved(&gone, "10"), &last_folder(true), Some(&gone));
    step_until(&mut harness, "Can't open", |h| {
        h.query_by_label_contains("Can't open").is_some()
    });
}

// macOS file systems refuse names that aren't UTF-8, so only Linux can make this folder.
#[cfg(target_os = "linux")]
#[test]
fn a_top_folder_that_isnt_utf8_forgets_the_older_one() {
    use std::os::unix::ffi::OsStrExt;
    let tmp = tempfile::tempdir().unwrap();
    let odd = tmp.path().join(std::ffi::OsStr::from_bytes(b"shoot\xff"));
    fs::create_dir(&odd).unwrap();
    let mut storage = saved(Path::new("/shoots/older"), "0");
    let mut app = App::new(&egui::Context::default(), Some(odd), None)
        .with_settings(None, last_folder(true), Some(&storage))
        .with_last_folder(Some(&storage));
    settle(&mut app);
    app.save_last_folder(&mut storage);
    assert!(storage.0.is_empty());
    app.update_last_folder(&mut storage);
    assert_eq!(storage.flushes(), 0);
}

#[test]
fn saves_the_settings_section_even_with_no_folder_open() {
    let ctx = egui::Context::default();
    let mut storage = Memory::default();
    let start = |storage: &Memory| {
        App::new(&ctx, None, None).with_settings(None, Settings::default(), Some(storage))
    };
    let mut app = start(&storage);
    assert_eq!(app.settings.section, Section::default());
    app.settings.section = Section::Cache;
    eframe::App::save(&mut app, &mut storage);
    assert_eq!(start(&storage).settings.section, Section::Cache);
}
