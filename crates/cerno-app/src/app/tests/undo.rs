//! Undo of marks and clearings.

use super::*;

#[test]
fn a_mark_that_cant_be_written_leaves_the_photos_shown_as_they_are() {
    let (tmp, mut app) = deletes_shown();
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "Adf");
    for i in [0, 1] {
        make_read_only(&app.rows[i]);
    }
    let wait_for_no_mark = |app: &mut App, name: &str| {
        let key = tmp.path().join(name);
        poll_marks_until(app, |app| app.marks.known(&key) == Some(Ok(None)));
    };
    app.mark(MarkKey::Delete);
    app.update_rows();
    assert_eq!(shown(&app), "aDf");
    app.pick_filter(Filter::Delete);
    assert_eq!(shown(&app), "Abce");
    wait_for_no_mark(&mut app, "a.jpg");
    assert_eq!(shown(&app), "Abce");
    app.pick_filter(Filter::Unmarked);
    app.current.pick(&app.rows, 1);
    app.mark(MarkKey::Delete);
    wait_for_no_mark(&mut app, "d.jpg");
    assert_eq!(shown(&app), "adF");
}

#[test]
fn undo_shows_a_photo_the_filter_hides_that_got_its_jpeg_since() {
    let tmp = shoot(&["a.raf", "b.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.mark(MarkKey::Delete);
    app.pick_filter(Filter::Unmarked);
    File::create(tmp.path().join("a.jpg")).unwrap();
    waits::until_true("the JPEG", || {
        app.poll_marks();
        app.refresh();
        app.update_rows();
        app.show.photos()[0].kind == cerno_core::Kind::RafJpg && !app.show.is_reading()
    });
    assert_eq!(shown(&app), "B");
    app.undo();
    assert_eq!(shown(&app), "Ab");
}

#[test]
fn undo_shows_the_whole_group_the_filter_hides_and_goes_to_its_last_photo() {
    use crate::marks::tests::sidecars;
    let tmp = shoot(&["day1/a.jpg", "day1/b.jpg", "day1/c.jpg", "day2/d.jpg"]);
    let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
    mark_deletes(&day2, &["d"]);
    let was = sidecars(&[&day1, &day2]);
    let mut app = with_picks(tmp.path());
    app.select_folder(day1.clone());
    app.refresh();
    read_marks(&mut app);
    assert_eq!(shown(&app), "Abc");
    let group = app.rows[1..].to_vec();
    let target = Mark::Move("./picks".into());
    app.marks.set_selected(&group, Some(target.clone()), 0);
    wait_until_written(&app);
    app.poll_marks();
    for row in &group {
        assert_eq!(
            cerno_core::read_mark(&row.photo).unwrap(),
            Some(target.clone())
        );
    }
    app.pick_filter(Filter::Unmarked);
    assert_eq!(shown(&app), "A");

    app.undo();
    assert_eq!(shown(&app), "abC");
    assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
    assert_eq!(app.show.filter(), &Filter::Unmarked);
    wait_until_written(&app);
    app.poll_marks();
    app.update_rows();
    assert_eq!(shown(&app), "abC");
    assert_eq!(sidecars(&[&day1, &day2]), was);
}

#[test]
fn undoing_a_group_keeps_the_current_photo_when_it_is_in_the_group() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.current.pick(&app.rows, 1);
    assert_eq!(shown(&app), "aBc");
    app.marks
        .set_selected(&app.rows[1..], Some(Mark::Delete), 0);
    wait_until_written(&app);
    app.poll_marks();

    app.undo();
    assert_eq!(shown(&app), "aBc");
}

#[test]
fn undoing_a_group_with_its_last_photo_gone_goes_to_the_last_one_left() {
    goes_to_the_last_one_left("day1", "Abc");
    // None of the group is in this folder, so undo leaves it.
    goes_to_the_last_one_left("day3", "F");
}

/// Marks b, c and d, takes d away while `folder` is picked and shows `there`, then undoes that.
fn goes_to_the_last_one_left(folder: &str, there: &str) {
    let tmp = shoot(&[
        "day1/a.jpg",
        "day1/b.jpg",
        "day1/c.jpg",
        "day2/d.jpg",
        "day2/e.jpg",
        "day3/f.jpg",
    ]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    assert_eq!(names(&app), ["a", "b", "c", "d", "e", "f"]);
    app.marks
        .set_selected(&app.rows[1..4], Some(Mark::Delete), 0);
    wait_until_written(&app);
    app.poll_marks();

    app.select_folder(tmp.path().join(folder));
    app.refresh();
    read_marks(&mut app);
    let gone = tmp.path().join("day2/d.jpg");
    fs::remove_file(&gone).unwrap();
    waits::until_true("the list without d.jpg", || {
        app.refresh();
        app.update_rows();
        list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path())
            .iter()
            .all(|row| row.key != gone)
    });
    assert_eq!(shown(&app), there);

    app.undo();
    assert_eq!(shown(&app), "abC");
    let day1 = tmp.path().join("day1");
    assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
}

#[test]
fn undo_for_a_photo_that_is_gone_keeps_the_current_photo() {
    // In the folder shown, and in one of its subfolders.
    for gone in ["a.jpg", "card/a.jpg"] {
        let tmp = shoot(&[gone, "b.jpg", "c.jpg", "d.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        let path = tmp.path().join(gone);
        let i = app.rows.iter().position(|row| row.key == path).unwrap();
        app.current.pick(&app.rows, i);
        app.mark(MarkKey::Delete);
        wait_until_written(&app);
        app.poll_marks();
        fs::remove_file(&path).unwrap();
        waits::until_true("the list without the photo", || {
            app.refresh();
            app.update_rows();
            app.rows.iter().all(|row| row.key != path)
        });
        app.current.pick(&app.rows, 1);
        app.undo();
        app.refresh();
        app.update_rows();
        assert_eq!(shown(&app), "bCd", "{gone}");
        assert_eq!(app.selected.as_deref(), Some(tmp.path()), "{gone}");
    }
}

#[cfg(unix)]
#[test]
fn undo_for_a_linked_photo_whose_file_is_gone_keeps_the_current_photo() {
    let tmp = shoot(&["b.jpg", "c.jpg", "d.jpg"]);
    let away = shoot(&["a.jpg"]);
    let (link, file) = (tmp.path().join("a.jpg"), away.path().join("a.jpg"));
    std::os::unix::fs::symlink(&file, &link).unwrap();
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    let i = app.rows.iter().position(|row| row.key == link).unwrap();
    app.current.pick(&app.rows, i);
    app.mark(MarkKey::Delete);
    wait_until_written(&app);
    app.poll_marks();
    // The new sidecar has the folder read again. Nothing else may, once the file is gone.
    let read = Instant::now() + Duration::from_secs(4);
    waits::until_true("the folder read again", || {
        app.refresh();
        app.update_rows();
        Instant::now() > read
    });
    // The link stays, and leads to nothing.
    fs::remove_file(&file).unwrap();
    waits::until_true("the list without the photo", || {
        app.refresh();
        app.update_rows();
        app.rows.iter().all(|row| row.key != link)
    });
    app.current.pick(&app.rows, 1);
    app.undo();
    app.refresh();
    app.update_rows();
    assert_eq!(shown(&app), "bCd");
}

#[test]
fn undo_for_a_group_that_is_all_gone_keeps_the_current_photo() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.marks
        .set_selected(&app.rows[..2], Some(Mark::Delete), 0);
    wait_until_written(&app);
    app.poll_marks();
    for name in ["a.jpg", "b.jpg"] {
        fs::remove_file(tmp.path().join(name)).unwrap();
    }
    waits::until_true("the list without the group", || {
        app.refresh();
        app.update_rows();
        app.rows.len() == 2
    });
    app.current.pick(&app.rows, 1);
    app.undo();
    app.refresh();
    app.update_rows();
    assert_eq!(shown(&app), "cD");
}

#[test]
fn undo_for_a_photo_that_is_gone_from_another_folder_opens_that_folder() {
    let tmp = shoot(&["day1/a.jpg", "day1/b.jpg", "day2/c.jpg"]);
    let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
    let mut app = with_picks(tmp.path());
    app.select_folder(day1.clone());
    app.refresh();
    read_marks(&mut app);
    app.mark(MarkKey::Delete);
    wait_until_written(&app);
    app.select_folder(day2);
    app.refresh();
    let gone = day1.join("a.jpg");
    fs::remove_file(&gone).unwrap();
    waits::until_true("the list without a.jpg", || {
        app.refresh();
        list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path())
            .iter()
            .all(|row| row.key != gone)
    });
    app.undo();
    read_marks(&mut app);
    assert_eq!(app.selected, Some(day1));
    assert_eq!(shown(&app), "B");
}

#[test]
fn undo_for_a_photo_whose_folder_is_gone_keeps_the_view() {
    // The marked photos' folder, the folder open when it's deleted, and how many photos were marked.
    // A subfolder leaves the tree when it's deleted. The top folder stays in it, with an error.
    for (folder, open, marked) in [("day1", "day2", 1), ("day1", "day2", 2), ("", "day2", 1)] {
        let tmp = shoot(&[
            "top/a.jpg",
            "top/day1/b.jpg",
            "top/day1/c.jpg",
            "top/day2/d.jpg",
            "top/day2/e.jpg",
        ]);
        let top = tmp.path().join("top");
        let (folder, open) = (top.join(folder), top.join(open));
        let case = format!("{} with {marked}", folder.display());
        let mut app = with_picks(&top);
        app.select_folder(folder.clone());
        app.refresh();
        read_marks(&mut app);
        if marked == 1 {
            app.mark(MarkKey::Delete);
        } else {
            app.marks.set_selected(&app.rows, Some(Mark::Delete), 0);
        }
        wait_until_written(&app);
        app.poll_marks();
        app.select_folder(open.clone());
        app.refresh();
        read_marks(&mut app);
        app.current.pick(&app.rows, 1);
        fs::remove_dir_all(&folder).unwrap();
        waits::until_true("the tree without the folder", || {
            app.refresh();
            let tree = app.scan.as_ref().unwrap().scanned().tree().unwrap();
            tree.find(&folder)
                .is_none_or(|folder| folder.error().is_some())
        });
        app.update_rows();
        let before = shown(&app);
        app.undo();
        app.refresh();
        app.update_rows();
        assert_eq!(app.selected.as_deref(), Some(open.as_path()), "{case}");
        assert_eq!(shown(&app), before, "{case}");
    }
}

#[test]
fn undo_opens_the_export_folder_of_its_photo_from_the_folder_above() {
    // The folder above leaves the export folder's photos out (D-31), so its photo isn't gone.
    let tmp = shoot(&["a.jpg", "export/b.jpg", "export/c.jpg"]);
    let export = tmp.path().join("export");
    let mut app = with_picks(tmp.path());
    app.select_folder(export.clone());
    app.refresh();
    read_marks(&mut app);
    app.current.pick(&app.rows, 1);
    app.mark(MarkKey::Delete);
    wait_until_written(&app);
    app.select_folder(tmp.path().to_path_buf());
    app.refresh();
    app.update_rows();
    assert_eq!(shown(&app), "A");
    app.undo();
    read_marks(&mut app);
    assert_eq!(app.selected, Some(export));
    assert_eq!(shown(&app), "bC");
}

#[test]
fn undo_of_a_clearing_puts_the_mark_back_on_a_photo_that_got_its_jpeg_since() {
    let tmp = shoot(&["a.raf", "b.jpg"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.mark(MarkKey::Delete);
    let marked: Vec<_> = (app.rows.iter())
        .filter_map(|row| Some((row.clone(), app.marks.get(&row.key)?.clone())))
        .collect();
    app.marks
        .clear_all(marked.iter().map(|(row, mark)| (row, mark)));
    File::create(tmp.path().join("a.jpg")).unwrap();
    waits::until_true("the JPEG", || {
        app.poll_marks();
        app.refresh();
        app.update_rows();
        app.show.photos()[0].kind == cerno_core::Kind::RafJpg && !app.show.is_reading()
    });
    let a = app.show.photos()[0].clone();
    assert_eq!(app.marks.get(&a.key), None);
    app.undo();
    assert_eq!(app.marks.get(&a.key), Some(&Mark::Delete));
}

#[test]
fn undo_in_another_folder_shows_its_photo_with_a_filter_on() {
    let tmp = shoot(&["x/a.jpg", "x/b.jpg", "x/c.jpg", "y/d.jpg"]);
    mark_deletes(tmp.path(), &["x/a", "y/d"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    app.current.pick(&app.rows, 1);
    app.mark(MarkKey::Target(0));
    app.pick_filter(Filter::Delete);
    app.select_folder(tmp.path().join("y"));
    app.refresh();
    assert_eq!(shown(&app), "D");
    app.undo();
    read_marks(&mut app);
    assert_eq!(app.selected, Some(tmp.path().join("x")));
    assert_eq!(app.show.filter(), &Filter::Delete);
    assert_eq!(shown(&app), "aB");
}

#[test]
fn a_photo_marked_or_cleared_stays_current_as_the_scan_goes_on() {
    for key in [MarkKey::Delete, MarkKey::Clear] {
        let tmp = shoot(&["b.jpg"]);
        let folder = Some(tmp.path().to_path_buf());
        let settings = Settings {
            go_to_next: false,
            ..Settings::default()
        };
        let mut app =
            App::new(&egui::Context::default(), folder, None).with_settings(None, settings, None);
        settle(&mut app);
        if key == MarkKey::Clear {
            app.marks.set(&app.rows[0], Some(Mark::Delete));
        }
        app.mark(key);
        let mut first = app.rows[0].clone();
        first.key = tmp.path().join("a.jpg");
        first.photo = cerno_core::pair([first.key.clone()]).remove(0);
        app.rows.insert(0, first);
        app.current.find(&app.rows);
        assert_eq!(app.current.index(), Some(1), "{key:?}");
    }
}
