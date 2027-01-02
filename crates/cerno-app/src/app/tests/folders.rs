//! Opening folders, and where the list stands as photos come and go.

use super::*;

#[test]
fn the_photo_last_viewed_is_kept_by_its_new_name_when_its_jpeg_changes() {
    let tmp = shoot(&["a.jpg", "b.jpg", "b.raf"]);
    let root = tmp.path().to_path_buf();
    let mut app = App::new(&egui::Context::default(), Some(root.clone()), None);
    settle(&mut app);
    app.current.pick(&app.rows, 1);
    app.keep_viewed();
    assert_eq!(app.last_photos.get(&root), Some(&*root.join("b.jpg")));
    let jpeg = root.join("b.jpeg");
    std::fs::rename(root.join("b.jpg"), &jpeg).unwrap();
    waits::until_true("the new JPEG", || {
        app.refresh();
        app.current.key() == Some(&jpeg)
    });
    assert_eq!(app.last_photos.get(&root), Some(&*jpeg));
}

#[test]
fn the_export_folder_set_in_settings_is_left_out_of_the_folders_above_it() {
    let tmp = shoot(&[
        "a.jpg",
        "export/a_share.jpg",
        "x/b.jpg",
        "x/export/b_share.jpg",
    ]);
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().to_path_buf()),
        None,
    );
    settle(&mut app);
    let mut shown = names(&app);
    shown.sort_unstable();
    assert_eq!(shown, ["a", "b"]);
    // Another export folder in Settings shows the copies in the old one.
    app.settings.in_use.export_folder = "./x".into();
    app.refresh();
    let mut shown = names(&app);
    shown.sort_unstable();
    assert_eq!(shown, ["a", "a_share"]);
    app.select_folder(tmp.path().join("x"));
    app.refresh();
    let mut shown = names(&app);
    shown.sort_unstable();
    assert_eq!(shown, ["b", "b_share"]);
}

#[test]
fn a_key_pressed_as_a_folder_is_picked_keeps_no_photo_of_the_last_folder() {
    let tmp = shoot(&["a.jpg", "x/b.jpg", "x/c.jpg"]);
    let top = tmp.path().to_path_buf();
    let mut app = App::new(&egui::Context::default(), Some(top.clone()), None);
    settle(&mut app);
    let x = top.join("x");
    app.last_photos.set(&x, &x.join("c.jpg"));
    app.select_folder(x);
    // The new folder's rows come in the next pass.
    app.current.go(&app.rows, Move::Next, 1, None);
    app.keep_viewed();
    app.refresh();
    assert_eq!(app.current_row().unwrap().name, "c");
}

#[test]
fn the_view_stays_with_the_current_photo_as_rows_move_unless_scrolled_away() {
    for scrolled_away in [false, true] {
        for (_tmp, mut harness) in found(200) {
            // The rows in another order, as before the scan has read the times.
            let app = harness.state_mut();
            app.rows.reverse();
            app.current.pick(&app.rows, 40);
            app.reveal = true;
            assert!(on_screen(&mut harness));
            if scrolled_away {
                let at = harness.ctx.content_rect().right_bottom() - egui::vec2(100.0, 80.0);
                harness.hover_at(at);
                harness.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 1.0e7),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                });
                assert!(!on_screen(&mut harness));
            }
            rebuild_next(&mut harness);
            assert_eq!(on_screen(&mut harness), !scrolled_away);
            assert_eq!(harness.state().current.index(), Some(159));
        }
    }
}

#[test]
fn the_view_stays_with_a_photo_clicked_after_the_current_one_was_scrolled_away() {
    for (_tmp, mut harness) in found(200) {
        let app = harness.state_mut();
        app.rows.reverse();
        app.current.pick(&app.rows, 150);
        harness.run_steps(5);
        // Scrolled away from, since nothing brought it into view.
        harness.state_mut().in_view = false;
        let name = harness.state().rows[1].name.clone();
        harness.get_by_label_contains(&format!("{name}  ·")).click();
        // Until the click counts, and no further.
        while harness.state().current.index() != Some(1) {
            harness.step();
        }
        rebuild_next(&mut harness);
        assert!(on_screen(&mut harness));
        assert_eq!(harness.state().current.index(), Some(198));
    }
}

#[test]
fn the_view_stays_at_a_last_photo_far_past_the_rows_found_before_it() {
    for (tmp, mut harness) in found(30) {
        let app = harness.state_mut();
        app.current.start_at(Some(tmp.path().join("180.jpg")));
        app.current.find(&app.rows);
        // The rest is on its way.
        app.stale = true;
        (app.built_at, app.rebuild_after) = (Some(Instant::now()), Duration::MAX);
        assert!(on_screen(&mut harness));
        assert_eq!(harness.state().rows.len(), 30, "the rest waits its turn");
        harness.state_mut().rebuild_after = Duration::ZERO;
        assert!(on_screen(&mut harness));
        assert_eq!(harness.state().current.index(), Some(180));
    }
}

#[test]
fn the_view_follows_a_photo_that_moves_while_it_scrolls_there() {
    // After one frame the scroll has hardly begun. After five the photo may be partly in view.
    for frames in [1, 5] {
        for (_tmp, mut harness) in found(200) {
            let app = harness.state_mut();
            app.rows.reverse();
            app.current.pick(&app.rows, 0);
            assert!(on_screen(&mut harness));
            harness.input_mut().events.push(key_down(egui::Key::End));
            harness.run_steps(frames);
            rebuild_next(&mut harness);
            assert!(on_screen(&mut harness), "after {frames}");
            assert_eq!(harness.state().current.index(), Some(0));
        }
    }
}

#[test]
fn tab_shows_each_folder_it_moves_to_in_the_tree() {
    let (folder, row) = &long_folders()[0];
    let mut harness = empty_window([900.0, 700.0]);
    open_in(&mut harness, folder.path(), row);
    settle(harness.state_mut());
    harness.key_press(egui::Key::Tab);
    harness.run();
    dialog::tab_shows_each_control(&mut harness, 60);
}

#[test]
fn each_folder_opened_starts_at_the_top_of_its_tree() {
    let folders = long_folders();
    let mut harness = empty_window([900.0, 700.0]);
    let mut top = None;
    for (folder, row) in folders.iter().cycle().take(4) {
        open_in(&mut harness, folder.path(), row);
        let at = harness.get_by_label(row).rect();
        assert_eq!(*top.get_or_insert(at.top()), at.top(), "{row}");
        // All of the tree is there to scroll.
        settle(harness.state_mut());
        scroll_down(&mut harness, at.center());
        let scrolled = harness.query_by_label(row);
        assert!(scrolled.is_none_or(|row| row.rect().top() < at.top()));
    }
}

#[test]
fn the_window_title_names_the_picked_folder() {
    let tmp = shoot(&["a.jpg", "x/b.jpg"]);
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, None, None);
    app.update_window_title(&ctx);
    assert_eq!(app.window_title, "Cerno");
    app.open(tmp.path().to_path_buf());
    settle(&mut app);
    app.select_folder(tmp.path().join("x"));
    app.update_window_title(&ctx);
    assert_eq!(app.window_title, "x – Cerno");
}

#[test]
fn a_folder_with_no_name_shows_its_path() {
    assert_eq!(display_name(Path::new("/")), "/");
    assert_eq!(display_name(Path::new("/shoots/a")), "a");
}

#[test]
fn the_burst_lines_stay_as_they_were_until_every_photo_is_read() {
    let tmp = shoot(&["a.jpg", "b.jpg", "d.jpg", "x/e.jpg"]);
    let key = |name: &str| tmp.path().join(format!("{name}.jpg"));
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().to_path_buf()),
        None,
    );
    // Only the scan keeps it waiting here.
    app.picked_folder = false;
    assert!(!app.has_all_details());
    settle(&mut app);
    // A photo that's read again loses the number it was given here, so each one gets its own again.
    let read = |app: &mut App| {
        waits::until_true("the details", || {
            app.details.poll();
            app.details.want([]);
            app.has_all_details()
        });
        for (name, number) in ["a", "b", "c", "d"].into_iter().zip(1..) {
            if app.rows.iter().any(|row| row.key == key(name)) {
                app.details.loaded_mut(&key(name)).frame = Some(cerno_core::Frame {
                    number,
                    image_count: None,
                });
            }
        }
    };
    let places = |app: &mut App| {
        app.update_bursts();
        let place = |name| app.bursts.place(&key(name)).map(|place| place.label());
        ["a", "b", "c", "d"].map(|name| place(name).unwrap_or_default())
    };
    assert_eq!(places(&mut app), [""; 4]);
    read(&mut app);
    let before = ["Burst 1 of 3", "Burst 2 of 3", "", "Burst 3 of 3"];
    assert_eq!(places(&mut app), before);
    // The scan has found another frame, and the list doesn't have it yet.
    app.rebuild_after = Duration::from_secs(3600);
    fs::write(key("c"), b"").unwrap();
    waits::until_true("the new photo", || {
        app.refresh();
        app.stale
    });
    app.bursts_found = None;
    assert_eq!(places(&mut app), before);
    // The list has it, and its number hasn't been read. Another photo is read again with it, as happens
    // when macOS reports the files made just before the scan.
    app.changed.insert(key("b"));
    app.rebuild_after = Duration::ZERO;
    waits::until_true("the new row", || {
        app.refresh();
        app.rows.len() == 5
    });
    assert_eq!(places(&mut app), before);
    read(&mut app);
    let after = [1, 2, 3, 4].map(|frame| format!("Burst {frame} of 4"));
    assert_eq!(places(&mut app), after);
    // One photo leaves while another is read again.
    app.details.renew(&key("a"));
    assert!(!app.has_all_details());
    fs::remove_file(key("d")).unwrap();
    waits::until_true("the row to go", || {
        app.refresh();
        app.rows.len() == 4
    });
    assert_eq!(places(&mut app), after);
    read(&mut app);
    let left = ["Burst 1 of 3", "Burst 2 of 3", "Burst 3 of 3", ""];
    assert_eq!(places(&mut app), left);
    // A folder that's picked starts with no lines, and its photos aren't in view yet.
    app.select_folder(tmp.path().join("x"));
    assert!(!app.has_all_details());
    assert_eq!(places(&mut app), [""; 4]);
}

#[test]
fn a_changed_sidecar_has_its_photos_links_looked_at_again() {
    let tmp = tempfile::tempdir().unwrap();
    let jpg = tmp.path().join("a.jpg");
    fs::write(&jpg, cerno_test_files::solid_jpeg(60, 40, [200, 0, 0])).unwrap();
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    // macOS may still tell of the JPEG, just made, and the app then loads it again, which looks at its
    // links too. So that news has to be in before anything is planted, and it is once a later photo is
    // listed. The mark is read first, or the news would load the photo once more in the first frame.
    poll_marks_until(&mut app, |app| app.marks.is_read(&jpg));
    fs::write(tmp.path().join("b.jpg"), b"").unwrap();
    waits::until_true("the later photo", || {
        app.refresh();
        app.rows.len() == 2
    });
    // As if a worker had found that their links lead to a drive. Only looking again takes that away,
    // so the test can't miss it, however soon a worker looks (#638).
    let nas = Path::new("/nas");
    app.thumbs.with_routes(|routes| routes.plant(&jpg, nas));
    app.picture.with_routes(|routes| routes.plant(&jpg, nas));
    let leads_there = |app: &App| {
        [
            app.thumbs.with_routes(|routes| routes.of(&jpg) == [nas]),
            app.picture.with_routes(|routes| routes.of(&jpg) == [nas]),
        ]
    };
    assert_eq!(leads_there(&app), [true, true]);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 900.0])
        .build_eframe(|cc| styled(cc, app));
    // Another app adds a sidecar, which may be a link to another drive.
    let photo = cerno_core::pair([jpg.clone()]).remove(0);
    cerno_core::write_mark(&photo, Some(&Mark::Delete)).unwrap();
    waits::until(&mut harness, "the links to be looked at again", |h| {
        leads_there(h.state()) == [false, false]
    });
}
