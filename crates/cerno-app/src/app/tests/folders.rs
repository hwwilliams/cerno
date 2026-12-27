//! Opening folders, and where the list stands as photos come and go.

use super::*;
use crate::app::folders::rebuild_now;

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
fn opening_a_folder_lists_it_and_its_subfolders() {
    let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().to_path_buf()),
        None,
    );
    settle(&mut app);
    let mut names = names(&app);
    names.sort_unstable();
    assert_eq!(names, ["a", "b", "c"]);
    assert_eq!(app.selected_folder().unwrap().total_subfolders(), 2);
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
fn picking_a_subfolder_narrows_the_list_and_starts_at_its_first_photo() {
    let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().to_path_buf()),
        None,
    );
    settle(&mut app);
    app.current.pick(&app.rows, 1);
    app.select_folder(tmp.path().join("x/y"));
    app.refresh();
    assert_eq!(names(&app), ["c"]);
    assert_eq!(app.current_row().unwrap().name, "c");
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
fn the_picked_photo_stays_picked_when_the_list_is_rebuilt() {
    let tmp = shoot(&["a.jpg", "x/b.jpg"]);
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().to_path_buf()),
        None,
    );
    settle(&mut app);
    let key = tmp.path().join("x/b.jpg");
    let index = app.rows.iter().position(|r| r.key == key).unwrap();
    app.current.pick(&app.rows, index);
    // Reverse the rows, as new capture times can, so the photo moves.
    app.rows.reverse();
    app.picked_folder = true;
    app.refresh();
    assert_eq!(app.current_row().unwrap().key, key);
}

#[test]
fn opening_another_folder_starts_over() {
    let first = shoot(&["a.jpg"]);
    let second = shoot(&["b.jpg", "c.jpg"]);
    let mut app = App::new(
        &egui::Context::default(),
        Some(first.path().to_path_buf()),
        None,
    );
    settle(&mut app);
    app.current.pick(&app.rows, 0);
    app.open(second.path().to_path_buf());
    assert!(app.current_row().is_none());
    settle(&mut app);
    assert_eq!(names(&app), ["b", "c"]);
    assert_eq!(app.current_row().unwrap().name, "b");
    assert_eq!(app.root.as_deref(), Some(second.path()));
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
fn a_thousand_folders_opened_leave_no_more_kept_than_ten() {
    let folders = [(shoot(&["x/a.jpg"]), "x"), (shoot(&["y/b.jpg"]), "y")];
    let mut harness = empty_window([600.0, 400.0]);
    let mut open = |count: usize| {
        for (folder, row) in folders.iter().cycle().take(count) {
            open_in(&mut harness, folder.path(), row);
        }
        kept(&harness)
    };
    let after_ten = open(10);
    assert_eq!(open(1000), after_ten);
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
fn a_missing_folder_shows_its_error() {
    let tmp = tempfile::tempdir().unwrap();
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().join("gone")),
        None,
    );
    settle(&mut app);
    assert!(app.scan.as_ref().unwrap().scanned().error().is_some());
    assert!(app.rows.is_empty());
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
fn rebuilds_wait_their_turn_unless_a_folder_was_picked_or_the_scan_is_done() {
    let soon = REBUILD_EVERY / 2;
    assert!(!rebuild_now(false, false, soon));
    assert!(rebuild_now(false, false, Duration::ZERO));
    assert!(
        rebuild_now(true, false, soon),
        "a picked folder shows at once"
    );
    assert!(
        rebuild_now(false, true, soon),
        "a finished scan shows at once"
    );
}

#[test]
fn a_folder_with_no_name_shows_its_path() {
    assert_eq!(display_name(Path::new("/")), "/");
    assert_eq!(display_name(Path::new("/shoots/a")), "a");
}
