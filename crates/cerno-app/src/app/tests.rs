use super::*;
use eframe::Storage;
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use std::fs::{self, File};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use cerno_core::system_info::{Details, Latest};

use crate::installing::State;
use crate::other_apps::Action;
use crate::waits;

fn shoot(files: &[&str]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    for rel in files {
        let path = tmp.path().join(rel);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        File::create(path).unwrap();
    }
    tmp
}

/// Refreshes the app until its scan ends, as frames would.
#[track_caller]
pub(super) fn settle(app: &mut App) {
    waits::until_true("the scan's end", || {
        let is_done = app.scan.as_ref().unwrap().scanned().is_done();
        app.refresh();
        is_done
    });
}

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

fn names(app: &App) -> Vec<&str> {
    app.rows.iter().map(|r| r.name.as_str()).collect()
}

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
fn a_change_seen_just_before_a_folder_is_opened_again_still_goes_past_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("open");
    std::fs::create_dir(&root).unwrap();
    // Both have the same size and time.
    let mut jpegs = [(30, 20), (20, 30)].map(|(w, h)| crate::thumbs::tests::jpeg(w, h));
    let len = jpegs[0].len().max(jpegs[1].len());
    let key = root.join("a.jpg");
    let mut put = |i: usize| {
        jpegs[i].resize(len, 0);
        std::fs::write(&key, &jpegs[i]).unwrap();
        let file = std::fs::File::options().write(true).open(&key).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
    };
    put(0);
    let cache = Arc::new(Cache::new(
        &tmp.path().join("cache"),
        cerno_core::DEFAULT_LIMIT,
    ));
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, Some(root.clone()), Some(cache));
    let shape = |app: &mut App| {
        settle(app);
        let mut shape = None;
        waits::until_true("the thumbnail", || {
            app.thumbs.poll();
            let photos = app.rows.iter().map(|row| (row.key.as_path(), &row.photo));
            app.thumbs.want(photos);
            if let Thumb::Ready(texture) = app.thumbs.get(&key) {
                shape = Some(texture.resolution());
            }
            shape.is_some()
        });
        shape.unwrap()
    };
    assert_eq!(shape(&mut app), [30, 20]);
    put(1);
    app.changed.insert(key.clone());
    app.open(root);
    assert_eq!(shape(&mut app), [20, 30]);
}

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
fn a_photo_stays_zoomed_when_its_jpeg_takes_a_duplicates_name() {
    let tmp = shoot(&["a.raf"]);
    let root = tmp.path().to_path_buf();
    let [jpeg, duplicate] = ["a.jpeg", "a.jpg"].map(|name| root.join(name));
    fs::write(&jpeg, crate::thumbs::tests::jpeg(400, 300)).unwrap();
    fs::write(&duplicate, crate::thumbs::tests::jpeg(200, 100)).unwrap();
    let mut app = App::new(&egui::Context::default(), Some(root), None);
    settle(&mut app);
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
    let load = |app: &mut App, keys: &[&PathBuf]| {
        waits::until_true("the pictures", || {
            app.poll_picture();
            app.want_near(space, 1.0);
            keys.iter()
                .all(|key| app.picture.full(key).is_some() && !app.picture.is_outdated(key))
        });
    };
    // The duplicate's picture is loaded beforehand, as its neighbour.
    load(&mut app, &[&jpeg, &duplicate]);
    assert_eq!(app.current.key(), Some(&*jpeg));
    let size = egui::vec2(400.0, 300.0);
    app.zoom.toggle(size, space, 1.0, space.center());
    fs::rename(&jpeg, &duplicate).unwrap();
    waits::until_true("the new JPEG", || {
        app.refresh();
        app.current.key() == Some(&*duplicate)
    });
    assert!(app.picture.is_outdated(&duplicate));
    app.poll_picture();
    assert!(!app.zoom.is_fit());
    load(&mut app, &[&duplicate]);
    assert_eq!(app.picture.full(&duplicate), Some((400, 300)));
    assert!(!app.zoom.is_fit());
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

/// The window's app on photos a to f, of which b, c and e are marked for delete. Target 1 is
/// `./picks`. The filter is on Delete.
fn deletes_shown() -> (tempfile::TempDir, App) {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg"]);
    mark_deletes(tmp.path(), &["b", "c", "e"]);
    let mut app = with_picks(tmp.path());
    app.pick_filter(Filter::Delete);
    read_marks(&mut app);
    (tmp, app)
}

/// Marks these JPEGs of `folder` for delete, before the window opens it.
fn mark_deletes(folder: &Path, names: &[&str]) {
    for name in names {
        let photo = cerno_core::pair([folder.join(format!("{name}.jpg"))]).remove(0);
        cerno_core::write_mark(&photo, Some(&Mark::Delete)).unwrap();
    }
}

/// The window's app on `folder`, with `./picks` as target 1.
fn with_picks(folder: &Path) -> App {
    let mut settings = Settings::default();
    settings.targets[0].folder = "./picks".into();
    let app = App::new(&egui::Context::default(), Some(folder.to_path_buf()), None);
    let mut app = app.with_settings(None, settings, None);
    settle(&mut app);
    app
}

/// Gives the photo a sidecar with no mark that can't be written to.
fn make_read_only(row: &Row) {
    crate::marks::tests::write_other_sidecar(row);
    let sidecar = row.key.with_extension("xmp");
    let mut permissions = fs::metadata(&sidecar).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&sidecar, permissions).unwrap();
}

/// Takes in marks, as frames would, until `done`.
#[track_caller]
fn poll_marks_until(app: &mut App, done: impl Fn(&App) -> bool) {
    waits::until_true("the marks", || {
        if done(app) {
            return true;
        }
        app.poll_marks();
        app.update_rows();
        false
    });
}

#[track_caller]
pub(super) fn read_marks(app: &mut App) {
    poll_marks_until(app, |app| !app.show.is_reading());
}

/// The names of the photos shown, with the current one's in capitals.
pub(super) fn shown(app: &App) -> String {
    let current = app.current.index();
    let names = names(app).into_iter().enumerate();
    let name = |(i, name): (usize, &str)| match current == Some(i) {
        true => name.to_uppercase(),
        false => name.to_owned(),
    };
    names.map(name).collect()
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

/// The window with the plan open, once its button says `apply`.
fn plan_open(app: App, apply: &str) -> Harness<'static, App> {
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    step_until(&mut harness, apply, |harness| {
        harness.query_by_label(apply).is_some()
    });
    harness
}

#[track_caller]
fn step_until(
    harness: &mut Harness<'_, App>,
    what: &str,
    done: impl Fn(&Harness<'_, App>) -> bool,
) {
    waits::until(harness, what, |harness| done(harness));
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

/// A window on three photos, all selected, that exports them with each photo held at a gate
/// (`ExportRun::start_gated`). It gives the window once the export has started, and then the
/// gate's other end. Taken in that order, the gate's end is dropped first, so a failed test lets
/// the export end.
fn held_export() -> (
    tempfile::TempDir,
    Harness<'static, App>,
    mpsc::SyncSender<()>,
) {
    let tmp = tempfile::tempdir().unwrap();
    for name in ["a", "b", "c"] {
        let jpeg = crate::thumbs::tests::jpeg(48, 32);
        fs::write(tmp.path().join(format!("{name}.jpg")), jpeg).unwrap();
    }
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    select_all(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 800.0])
        .build_eframe(|cc| styled(cc, app));
    let (word, gate) = mpsc::sync_channel(0);
    harness.state_mut().export.gate = Some(gate);
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Export 3 photos", |h| {
        h.query_by_label("Export 3 photos").is_some()
    });
    // Once it has come to rest, as a click on a button that moves misses it.
    harness.run();
    harness.get_by_label("Export 3 photos").click();
    step_until(&mut harness, "Exporting 0 of 3", |h| {
        h.query_by_label("Exporting 0 of 3").is_some()
    });
    (tmp, harness, word)
}

/// Presses Stop while the first photo is at the gate, and lets it go on. Stop finishes it.
fn stop_at_the_first(harness: &mut Harness<'_, App>, word: &mpsc::SyncSender<()>) {
    // The first photo has come to the gate, so it's past the point where Stop would keep it.
    word.send(()).unwrap();
    harness.get_by_label("Stop").click();
    step_until(harness, "Stopping…", |h| {
        h.query_by_label("Stopping…").is_some()
    });
    let stopping = harness.get_by_label("Stopping…");
    assert!(stopping.accesskit_node().is_disabled());
    word.send(()).unwrap();
    let done = "Stopped. Exported 1 of 3 photos to ./export.";
    step_until(harness, done, |h| h.query_by_label(done).is_some());
    assert!(harness.query_by_label_contains("Exporting").is_none());
}

/// The export runs behind the window, with its progress and a Stop button in the status bar.
#[test]
fn the_status_bar_shows_the_exports_progress_and_stop_finishes_the_photo_its_at() {
    let (tmp, mut harness, word) = held_export();
    stop_at_the_first(&mut harness, &word);
    let exported = fs::read_dir(tmp.path().join("export")).unwrap().count();
    assert_eq!(exported, 1);
}

/// Full view has no status bar, so a bar of its own shows the export, under the picture (D-158).
#[test]
fn full_view_shows_the_exports_progress_and_stop_while_it_runs() {
    let (_tmp, mut harness, word) = held_export();
    let open_folder = |h: &Harness<'_, App>| h.query_by_label("Open folder").is_some();
    assert!(open_folder(&harness));
    harness.key_press(egui::Key::Enter);
    step_until(&mut harness, "full view with no folder list", |h| {
        h.state().full_view && !open_folder(h)
    });
    let bar = harness.get_by_label("Exporting 0 of 3").rect();
    let window = harness.ctx.content_rect();
    assert!(
        bar.bottom() <= window.bottom() && bar.top() > window.bottom() - 60.0,
        "{bar:?}"
    );
    let picture = harness.get_by_role(egui::accesskit::Role::Image).rect();
    assert!(picture.bottom() <= bar.top(), "{picture:?} {bar:?}");
    let place = harness.get_by_label("Photo 1 of 3").rect();
    assert!(place.bottom() <= bar.top(), "{place:?} {bar:?}");
    // The pointer hides when it rests on the picture, but not on Stop (D-62).
    let rests = |harness: &mut Harness<'_, App>| {
        let frames = ((HIDE_AFTER + 0.5) / harness.ctx.input(|i| i.stable_dt) as f64) as usize;
        harness.run_steps(frames);
        harness.output().platform_output.cursor_icon != egui::CursorIcon::None
    };
    harness.get_by_label("Stop").hover();
    assert!(rests(&mut harness), "the pointer hid on Stop");
    harness.get_by_role(egui::accesskit::Role::Image).hover();
    assert!(!rests(&mut harness), "the pointer stayed on the picture");
    stop_at_the_first(&mut harness, &word);
    assert!(harness.state().full_view);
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

/// Hears what the menu's entries ask for. No other app opens.
fn hear_menu(app: &mut App) -> mpsc::Receiver<(Action, PathBuf)> {
    let (send, asked) = mpsc::channel();
    app.other_apps = OtherApps::with_run(move |action, file| {
        send.send((action, file.to_path_buf())).unwrap();
        Ok(())
    });
    asked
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

/// Lets go of the mark of `a.jpg`, as when the system says that something happened to the photo.
/// Until `read_afresh`, it isn't read.
fn let_go_of_a(tmp: &Path, harness: &mut Harness<'_, App>) {
    harness.state_mut().marks.forget(&[tmp.join("a.jpg")]);
    // A few more, since egui centres a dialog by its size in the frame before.
    harness.run_steps(4);
    assert!(!harness.state().marks.is_known(&tmp.join("a.jpg")));
}

/// Has the marks let go of read again.
fn read_afresh(harness: &mut Harness<'_, App>) {
    rebuild_next(harness);
    // "Reading marks…" shows from the next frame on.
    harness.step();
    step_until(harness, "the marks", |harness| {
        harness.query_by_label("Reading marks…").is_none()
    });
    harness.run();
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

/// Presses the mouse at `at`, has the mark of `a.jpg` read again, and lets go. In between, the
/// dialog says that it's reading.
fn press_as_a_mark_is_read_again(tmp: &Path, harness: &mut Harness<'_, App>, at: egui::Pos2) {
    let mouse = |harness: &mut Harness<'_, App>, pressed| {
        harness.input_mut().events.push(egui::Event::PointerButton {
            pos: at,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        harness.step();
    };
    harness.hover_at(at);
    harness.step();
    mouse(harness, true);
    let a = tmp.join("a.jpg");
    harness.state_mut().marks.forget([&a]);
    harness.step();
    assert!(harness.query_by_label("Reading marks…").is_some());
    let app = harness.state_mut();
    let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp);
    let row = rows.iter().find(|row| row.key == a).unwrap();
    app.marks.read_now(row);
    // The button is on again, and the mouse is let go on it.
    mouse(harness, false);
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

/// Whether the keyboard focus is on the button that says `label`.
fn has_keyboard(harness: &Harness<'_, App>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_focused()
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

/// The window on `a.jpg` and `b.jpg`, both marked for delete, once `open` has opened a dialog. The
/// mark of `a.jpg` isn't read yet, and stays so until `read_afresh`.
fn opened_before_a_is_read(open: impl Fn(&mut App)) -> (tempfile::TempDir, Harness<'static, App>) {
    let tmp = shoot(&["a.jpg", "b.jpg"]);
    mark_deletes(tmp.path(), &["a", "b"]);
    let mut app = with_picks(tmp.path());
    read_marks(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.run();
    let a = tmp.path().join("a.jpg");
    harness.state_mut().marks.forget([&a]);
    open(harness.state_mut());
    harness.step();
    let_go_of_a(tmp.path(), &mut harness);
    assert!(harness.query_by_label("Reading marks…").is_some());
    (tmp, harness)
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

/// Whether the window sent `command` in its last frame.
fn sent(harness: &Harness<'_, App>, command: &egui::ViewportCommand) -> bool {
    let viewports = harness.output().viewport_output.values();
    viewports.flat_map(|v| &v.commands).any(|c| c == command)
}

/// `app` in a window that takes what later starts ask from the mailbox it gives. The folder's
/// scan ends first, since its spinner keeps the window drawing and `run` would give up.
fn taking_requests(mut app: App) -> (Mailbox, Harness<'static, App>) {
    if app.scan.is_some() {
        settle(&mut app);
    }
    let mailbox = Mailbox::default();
    let app = app.with_requests(mailbox.clone());
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 800.0])
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    (mailbox, harness)
}

/// Whether the window is open on `folder`, by its real path. The Mac's temporary folders are
/// under a link, which a folder from a later start or a drop resolves.
fn is_open_on(harness: &Harness<'_, App>, folder: &Path) -> bool {
    let real = |path: &Path| fs::canonicalize(path).ok();
    harness.state().root.as_deref().and_then(real) == real(folder)
}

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
    harness.get_by_label("A red cross over the photo").click();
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
    // A newer folder takes its place, and says so.
    opens_later(&mut harness, &mailbox, third.path(), "this dialog closes");
    harness.get_by_label("Cancel").click();
    step_until(&mut harness, &format!("{:?} open", third.path()), |h| {
        is_open_on(h, third.path())
    });
    // The message went with the wait.
    assert!(harness.query_by_label_contains("opens once").is_none());
}

/// A file dropped on the window in a test.
#[derive(Debug)]
struct Dropped(PathBuf);

impl egui::DroppedFile for Dropped {
    fn path(&self) -> &Path {
        &self.0
    }

    fn bytes(&self) -> Result<Vec<u8>, String> {
        Err("a test's drop isn't read".to_owned())
    }
}

/// Drops `paths` on the window together.
fn drop_on(harness: &mut Harness<'_, App>, paths: &[&Path]) {
    harness.input_mut().dropped_files = (paths.iter())
        .map(|path| Arc::new(Dropped(path.to_path_buf())) as egui::DroppedFileHandle)
        .collect();
    harness.step();
}

/// Whether the window shows `photo`, by its real path, as `is_open_on` goes by.
fn shows(harness: &Harness<'_, App>, photo: &Path) -> bool {
    let real = fs::canonicalize(photo).ok();
    let row = harness.state().current_row();
    row.is_some_and(|row| row.photo.jpg().map(Path::to_path_buf) == real)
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
fn a_folder_dropped_on_the_window_waits_for_a_dialog_with_changes_to_close() {
    let (_tmp, _mailbox, mut harness) = plan_taking_requests();
    let second = shoot(&["z.jpg"]);
    harness.get_by_label("c").click();
    harness.run();
    let before = harness.state().root.clone();
    drop_on(&mut harness, &[second.path()]);
    harness.run_steps(2);
    assert_eq!(harness.state().root, before);
    let name = display_name(second.path());
    harness.get_by_label(&format!("{name} opens once this dialog closes."));
    harness.get_by_label("Back").click();
    step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
        is_open_on(h, second.path())
    });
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
fn a_border_badge_follows_the_crop_badge_in_the_strip_and_grid() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    for name in ["a", "b"] {
        let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
        cerno_core::write_border(&photo, Some(cerno_core::Border::default())).unwrap();
    }
    for name in ["a", "c"] {
        let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
        cerno_core::write_crop(&photo, cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0])).unwrap();
    }
    let mut app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    settle(&mut app);
    read_marks(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 800.0])
        .build_eframe(|cc| styled(cc, app));
    for layout in [Layout::Strip, Layout::Grid] {
        if layout == Layout::Grid {
            harness.key_press(egui::Key::G);
        }
        for (name, edits, cropped, bordered) in [
            ("a", "  ·  Cropped  ·  With a border", true, true),
            ("b", "  ·  With a border", false, true),
            ("c", "  ·  Cropped", true, false),
            ("d", "", false, false),
        ] {
            let label = format!("{name}  ·  JPG only{edits}");
            step_until(&mut harness, &label, |h| {
                h.state().layout == layout && h.query_by_label(&label).is_some()
            });
            let node = harness.get_by_label(&label);
            let cell = node.rect();
            let area = cell.with_min_y(cell.bottom() - LINE_BELOW - 16.0);
            let (mut crop_right, mut border_left) = (None, None);
            for clipped in &harness.output().shapes {
                match &clipped.shape {
                    egui::Shape::Path(path)
                        if path.stroke.width == 1.25
                            && path.points.iter().all(|&at| area.contains(at)) =>
                    {
                        let right = path.visual_bounding_rect().right();
                        crop_right = Some(crop_right.map_or(right, |edge: f32| edge.max(right)));
                    }
                    egui::Shape::Rect(rect)
                        if rect.stroke.width == 2.0
                            && (rect.rect.size() - egui::Vec2::splat(10.0)).length() < 0.01
                            && area.contains_rect(rect.rect) =>
                    {
                        border_left = Some(rect.rect.left());
                    }
                    _ => {}
                }
            }
            assert_eq!(crop_right.is_some(), cropped, "{label}");
            assert_eq!(border_left.is_some(), bordered, "{label}");
            if let (Some(crop_right), Some(border_left)) = (crop_right, border_left) {
                assert!(crop_right < border_left);
            }
            node.hover();
            let tip = format!("{name}{edits}");
            step_until(&mut harness, &tip, |h| h.query_by_label(&tip).is_some());
        }
    }
}

#[test]
fn export_sizes_follow_the_border_checkbox_and_sidecar() {
    let tmp = shoot(&["a.jpg"]);
    let path = tmp.path().join("a.jpg");
    fs::write(&path, crate::thumbs::tests::jpeg(600, 400)).unwrap();
    let photo = cerno_core::pair([path]).remove(0);
    let mut border = cerno_core::Border::default();
    border.shape = cerno_core::BorderShape::Square;
    cerno_core::write_border(&photo, Some(border)).unwrap();
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 900.0])
        .build_eframe(|cc| styled(cc, app));
    step_until(&mut harness, "a  ·  JPG only  ·  With a border", |h| {
        h.query_by_label("a  ·  JPG only  ·  With a border")
            .is_some()
    });
    harness.key_press(egui::Key::E);
    let borders = "Add borders";
    let square = "24 MP: 648 × 648 px (0.4 MP), quality 90";
    let bare = "24 MP: 600 × 400 px (0.2 MP), quality 90";
    let wait_for_size = |h: &mut Harness<'_, App>, size| {
        step_until(h, size, |h| h.query_by_label(size).is_some());
    };
    wait_for_size(&mut harness, square);
    harness.run();
    let buttons = |h: &Harness<'_, App>| {
        ["Cancel", "Export 1 photo"].map(|label| h.get_by_label(label).rect())
    };
    for size in [bare, square] {
        let before = buttons(&harness);
        harness.get_by_label(borders).click();
        wait_for_size(&mut harness, size);
        assert_eq!(buttons(&harness), before);
    }
    border.shape = cerno_core::BorderShape::FourByFive;
    cerno_core::write_border(&photo, Some(border)).unwrap();
    wait_for_size(&mut harness, "24 MP: 648 × 810 px (0.5 MP), quality 90");
}

#[test]
fn tab_shows_each_choice_it_moves_to_in_the_export_dialog() {
    let tmp = shoot(&["a.jpg"]);
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "Export 1 photo", |h| {
        h.query_by_label("Export 1 photo").is_some()
    });
    // It adds the fields for a size of the user's own.
    harness.get_by_label_contains("Custom: ").click_accesskit();
    step_until(&mut harness, "Quality", |h| {
        h.query_all_by_label("Quality").next().is_some()
    });
    harness.get_by_label("Apply crops").focus();
    step_until(&mut harness, "Apply crops", |h| {
        has_keyboard(h, "Apply crops")
    });
    harness.key_press(egui::Key::Tab);
    step_until(&mut harness, "Add borders", |h| {
        has_keyboard(h, "Add borders")
    });
    dialog::tab_shows_each_control(&mut harness, 16);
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

/// Waits until the marks set or cleared so far are in their sidecars.
fn wait_until_written(app: &App) {
    let written = app.marks.when_written();
    written.recv_timeout(waits::PATIENCE).unwrap();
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

/// A folder of `count` JPEGs, 400 × 300, open in the window.
fn open_jpegs(count: usize) -> (tempfile::TempDir, App) {
    open_shapes(&vec![[400, 300]; count])
}

/// A folder with a JPEG of each width and height, open in the window.
fn open_shapes(shapes: &[[usize; 2]]) -> (tempfile::TempDir, App) {
    let files: Vec<String> = (0..shapes.len()).map(|i| format!("{i}.jpg")).collect();
    let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
    for (file, &[width, height]) in files.iter().zip(shapes) {
        let image = turbojpeg::Image {
            pixels: vec![200; width * height * 3],
            width,
            pitch: width * 3,
            height,
            format: turbojpeg::PixelFormat::RGB,
        };
        let jpeg = turbojpeg::compress(image.as_deref(), 90, turbojpeg::Subsamp::Sub2x2);
        fs::write(tmp.path().join(file), &*jpeg.unwrap()).unwrap();
    }
    let folder = Some(tmp.path().to_path_buf());
    let mut app = App::new(&egui::Context::default(), folder, None);
    settle(&mut app);
    (tmp, app)
}

#[test]
fn neighbours_of_any_shape_load_once_at_the_size_theyre_shown() {
    let shapes = [[400, 300], [300, 400], [900, 600], [200, 800], [640, 640]];
    let (_tmp, mut app) = open_shapes(&shapes);
    // More than twice as wide as it's high.
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
    // Waits until each photo has its picture and none is loading, and gives the sizes they came
    // in.
    let load = |app: &mut App| {
        let mut came = vec![Vec::new(); shapes.len()];
        waits::until_true("a picture of each photo", || {
            app.picture.poll();
            app.want_near(space, 1.0);
            for (row, came) in app.rows.iter().zip(&mut came) {
                if let Shown::Ready(texture) = app.picture.get(&row.key)
                    && came.last() != Some(&texture.resolution())
                {
                    came.push(texture.resolution());
                }
            }
            came.iter().all(|sizes| !sizes.is_empty()) && app.picture.is_idle()
        });
        came
    };
    app.current.pick(&app.rows, 1);
    let fit = [[267, 200], [150, 200], [300, 200], [50, 200], [200, 200]];
    assert_eq!(load(&mut app), fit.map(|size| vec![size]));
    // Zoomed, from one photo to a pair of others that haven't loaded.
    let size = egui::vec2(300.0, 400.0);
    app.zoom.toggle(size, space, 1.0, space.center());
    app.picture.clear();
    let mut whole = fit.map(|size| vec![size]);
    whole[0] = vec![shapes[0]];
    whole[2] = vec![shapes[2]];
    // The current photo loads at fit first, which shows soonest.
    whole[1] = vec![fit[1], shapes[1]];
    assert_eq!(load(&mut app), whole);
}

#[test]
fn full_view_loads_the_neighbours_and_the_nearest_at_the_same_zoom() {
    let (_tmp, mut app) = open_jpegs(6);
    app.current.pick(&app.rows, 1);
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
    let size = egui::vec2(400.0, 300.0);
    // The long side of each photo's picture, once they've all come to `expected`.
    let wait = |app: &mut App, expected: [Option<usize>; 6]| {
        waits::until_equal("the sizes of the pictures", &expected, || {
            app.want_near(space, 1.0);
            app.picture.poll();
            app.rows
                .iter()
                .map(|row| match app.picture.get(&row.key) {
                    Shown::Ready(texture) => texture.resolution().into_iter().max(),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
    };
    let fit = Some(100);
    wait(&mut app, [fit, fit, fit, fit, fit, None]);
    app.zoom.toggle(size, space, 1.0, space.center());
    let whole = Some(400);
    wait(&mut app, [whole, whole, whole, fit, fit, None]);
    // Going back, the photos before the current one matter more.
    app.current.pick(&app.rows, 5);
    app.current.go(&app.rows, Move::Previous, 1, None);
    wait(&mut app, [None, fit, fit, whole, whole, whole]);
}

/// `app` for a harness, which draws it with a context of its own. That needs the look too.
fn styled(cc: &eframe::CreationContext<'_>, app: App) -> App {
    look::apply(&cc.egui_ctx);
    app
}

/// Holds → for one frame, for `repeats` more presses, and gives the current photo after it.
/// egui counts the first press since the key was let go as a press, and the rest as repeats.
fn hold(harness: &mut Harness<'_, App>, repeats: usize) -> usize {
    // Into the input itself, since the harness draws a frame for each event it's given.
    let events = std::iter::repeat_n(right(true), repeats);
    harness.input_mut().events.extend(events);
    harness.step();
    harness.state().current.index().unwrap()
}

fn right(pressed: bool) -> egui::Event {
    key_event(egui::Key::ArrowRight, pressed)
}

fn key_down(key: egui::Key) -> egui::Event {
    key_event(key, true)
}

fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }
}

#[test]
fn shift_z_does_nothing_until_it_can_tell_where_the_focus_point_is() {
    let (_tmp, app) = open_jpegs(1);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let wait_for_details = |harness: &mut Harness<'_, App>| {
        waits::until(harness, "the details", |harness| {
            let app = harness.state();
            app.details.get(&app.rows[0].key).is_some()
        });
    };
    let shift_z = |harness: &mut Harness<'_, App>| {
        let events = [true, false].map(|pressed| egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        harness.input_mut().events.extend(events);
        harness.step();
    };
    let app = harness.state_mut();
    app.full_view = true;
    app.zoom.centre_on(egui::pos2(0.5, 0.5));
    app.details.clear();
    shift_z(&mut harness);
    assert!(harness.state().zoomed());
    wait_for_details(&mut harness);
    let app = harness.state_mut();
    let key = app.rows[0].key.clone();
    app.details.set_focus(&key, [0.5, 0.5]);
    // Its turned picture is still to come.
    app.fit();
    waits::until(&mut harness, "the picture", |harness| {
        harness.state().picture.orientation(&key).is_some()
    });
    harness.state_mut().picture.renew(&key);
    shift_z(&mut harness);
    assert!(!harness.state().zoomed());
    waits::until(&mut harness, "the turned picture", |harness| {
        !harness.state().picture.is_outdated(&key)
    });
    // Another app changed it, and its new details are still to come.
    harness.state_mut().details.renew(&key);
    shift_z(&mut harness);
    assert!(!harness.state().zoomed());
    waits::until(&mut harness, "the new details", |harness| {
        harness.state().details.is_done(&key)
    });
    let app = harness.state_mut();
    app.details.set_focus(&key, [0.5, 0.5]);
    // Another change was seen, and nothing has been asked for again yet.
    app.changed.insert(key.clone());
    shift_z(&mut harness);
    assert!(!harness.state().zoomed());
    let app = harness.state_mut();
    app.changed.clear();
    app.zoom.centre_on(egui::pos2(0.5, 0.5));
    // Its picture isn't there to say how it's turned.
    app.picture = Picture::with_workers(&app.ctx, Vec::new());
    shift_z(&mut harness);
    assert!(harness.state().zoomed());
    // The photo turns out to have none, so the key does what Z does.
    harness.state_mut().details.clear();
    harness.step();
    wait_for_details(&mut harness);
    shift_z(&mut harness);
    assert!(!harness.state().zoomed());
    // Unless it changed, and may have one now.
    let app = harness.state_mut();
    app.changed.insert(key);
    app.zoom.centre_on(egui::pos2(0.5, 0.5));
    shift_z(&mut harness);
    assert!(harness.state().zoomed());
}

#[test]
fn the_recipe_of_a_photo_that_changed_is_read_again() {
    let (_tmp, app) = open_jpegs(1);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    waits::until(&mut harness, "the details", |harness| {
        harness.state().has_all_details()
    });
    let app = harness.state_mut();
    let recipe = |app: &App| app.photo_recipe().unwrap().recipe;
    // These photos have no maker notes.
    assert_eq!(recipe(app), PhotoRecipe::None);
    // The change was seen, and nothing has been asked for again yet.
    let key = app.rows[0].key.clone();
    app.changed.insert(key.clone());
    assert_eq!(recipe(app), PhotoRecipe::Loading);
    app.changed.clear();
    app.details.renew(&key);
    assert_eq!(recipe(app), PhotoRecipe::Loading);
}

#[test]
fn the_details_of_photos_far_from_the_current_one_load_too() {
    let (_tmp, app) = open_jpegs(9);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    waits::until(&mut harness, "the details", |harness| {
        harness.state().has_all_details()
    });
}

#[test]
fn a_held_key_steps_once_a_frame_and_waits_for_the_picture() {
    for full_view in [false, true] {
        let (_tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        // The harness has drawn a frame already, which may have shown the picture.
        app.drawn = None;
        harness.step();
        // With a picture that doesn't come, a press steps, and holding the key doesn't.
        assert_eq!(hold(&mut harness, 3), 1);
        assert_eq!(hold(&mut harness, 3), 1);
        harness.input_mut().events.push(right(false));
        assert_eq!(hold(&mut harness, 1), 2);
        // Once they come, each photo is on screen for a frame, however fast the key repeats.
        let app = harness.state_mut();
        app.picture = Picture::new(&app.ctx);
        let mut at = 2;
        waits::until_equal("how many photos were stepped to", &8, || {
            let before = harness.state().drawn.clone();
            let now = hold(&mut harness, 3);
            let rows = &harness.state().rows;
            assert!(now <= at + 1, "stepped past a photo");
            if now > at {
                assert_eq!(before.as_ref(), Some(&rows[at].key), "not shown yet");
            }
            at = now;
            at
        });
    }
}

#[test]
fn a_photo_shown_at_fit_as_it_loads_has_no_zoom_level() {
    let (_tmp, mut app) = open_jpegs(9);
    app.full_view = true;
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let shows = |harness: &Harness<'_, App>, label: &str| {
        harness.query_all_by_label_contains(label).next().is_some()
    };
    step_until(&mut harness, "Picture of 0", |h| shows(h, "Picture of 0"));
    harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
    harness.step();
    assert!(shows(&harness, "Zoomed to 100%"));
    // A key draws the frame twice, and the picture of a photo this small can load in between. So it
    // comes only once the test lets it.
    let app = harness.state_mut();
    app.picture = Picture::with_workers(&app.ctx, Vec::new());
    harness.key_press(egui::Key::End);
    harness.step();
    assert!(shows(&harness, "Loading the picture of 8"));
    assert!(!shows(&harness, "Zoomed to"));
    let app = harness.state_mut();
    app.picture = Picture::new(&app.ctx);
    step_until(&mut harness, "Picture of 8", |h| shows(h, "Picture of 8"));
    assert!(shows(&harness, "Zoomed to 100%"));
}

#[test]
fn u_held_down_waits_for_the_picture_too() {
    for full_view in [false, true] {
        let (_tmp, app) = open_jpegs(5);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        app.drawn = None;
        harness.step();
        for _ in 0..2 {
            let presses = std::iter::repeat_n(key_down(egui::Key::U), 3);
            harness.input_mut().events.extend(presses);
            harness.step();
            assert_eq!(harness.state().current.index(), Some(1));
        }
    }
}

#[test]
fn a_held_key_waits_for_a_photo_whose_picture_was_let_go() {
    for full_view in [false, true] {
        let (tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        let first = app.rows[0].key.clone();
        // Its picture was on screen, and is gone when the photo comes back.
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        app.drawn = Some(first.clone());
        assert_eq!(hold(&mut harness, 1), 1);
        let app = harness.state_mut();
        app.current.pick(&app.rows, 0);
        assert_eq!(hold(&mut harness, 1), 0);
        // Gone too when its folder is opened again.
        let app = harness.state_mut();
        app.drawn = Some(first.clone());
        app.open(tmp.path().to_path_buf());
        settle(app);
        assert_eq!(hold(&mut harness, 1), 0);
        // Or picked again in the tree.
        let app = harness.state_mut();
        app.selected = Some(tmp.path().join("other"));
        app.drawn = Some(first);
        app.select_folder(tmp.path().to_path_buf());
        assert_eq!(hold(&mut harness, 1), 0);
    }
}

#[test]
fn a_held_key_goes_past_a_photo_that_wont_load() {
    for full_view in [false, true] {
        let (tmp, app) = open_jpegs(5);
        for file in ["1.jpg", "2.jpg"] {
            fs::write(tmp.path().join(file), b"not a jpeg").unwrap();
        }
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        app.picture = Picture::new(&app.ctx);
        waits::until_true("the last photo", || hold(&mut harness, 1) >= 4);
    }
}

#[test]
fn a_held_key_doesnt_wait_in_the_grid_or_with_no_room_for_a_picture() {
    for (layout, full_view, size) in [
        (Layout::Grid, false, egui::vec2(600.0, 400.0)),
        (Layout::Strip, false, egui::vec2(600.0, 60.0)),
        (Layout::Strip, true, egui::vec2(600.0, 0.5)),
        (Layout::Strip, true, egui::vec2(0.5, 400.0)),
    ] {
        let (_tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size(size)
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.layout = layout;
        app.full_view = full_view;
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        harness.step();
        for at in 1..6 {
            assert_eq!(hold(&mut harness, 1), at, "{layout:?}, {size:?}");
        }
    }
}

/// A folder of 200 empty photos in the window, in each layout. The rows are cut to the first
/// `found`, as when the scan has found only some.
fn found(found: usize) -> impl Iterator<Item = (tempfile::TempDir, Harness<'static, App>)> {
    [Layout::Strip, Layout::Grid]
        .into_iter()
        .map(move |layout| {
            let files: Vec<_> = (0..200).map(|i| format!("{i:03}.jpg")).collect();
            let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
            let folder = Some(tmp.path().to_path_buf());
            let mut app = App::new(&egui::Context::default(), folder, None);
            settle(&mut app);
            app.layout = layout;
            app.rows.truncate(found);
            let harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            (tmp, harness)
        })
}

/// Whether the current photo's thumbnail is on screen, once every scroll has ended.
fn on_screen(harness: &mut Harness<'_, App>) -> bool {
    harness.run_steps(60);
    let name = harness.state().current_row().unwrap().name.clone();
    let window = harness.ctx.content_rect();
    harness
        .query_by_label_contains(&format!("{name}  ·"))
        .is_some_and(|cell| window.contains_rect(cell.rect()))
}

/// Has the next frame rebuild the rows from the scan. Otherwise the rebuild waits its turn after
/// the last one, and a test's frames can all be drawn before that.
fn rebuild_next(harness: &mut Harness<'_, App>) {
    let app = harness.state_mut();
    (app.stale, app.rebuild_after) = (true, Duration::ZERO);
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

/// How many scroll positions egui keeps, and how much it keeps by an id in all.
fn kept(harness: &Harness<'_, App>) -> (usize, usize) {
    let ctx = &harness.ctx;
    ctx.data(|data| (data.count::<egui::scroll_area::State>(), data.len()))
}

/// The window with no folder open.
fn empty_window(size: [f32; 2]) -> Harness<'static, App> {
    let app = App::new(&egui::Context::default(), None, None);
    crate::one_device::builder()
        .with_size(size)
        .build_eframe(|cc| styled(cc, app))
}

/// Opens `folder`, and draws frames until its tree shows `row`.
fn open_in(harness: &mut Harness<'_, App>, folder: &Path, row: &str) {
    harness.state_mut().open(folder.into());
    step_until(harness, row, |h| h.query_by_label(row).is_some());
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

/// Two folders whose trees and photos are too long for the window, each with the name of the first
/// folder in it.
fn long_folders() -> [(tempfile::TempDir, String); 2] {
    ["d", "e"].map(|name| {
        let files: Vec<_> = (0..60)
            .map(|i| format!("{name}{i:02}/{i:02}.jpg"))
            .collect();
        let files: Vec<_> = files.iter().map(String::as_str).collect();
        (shoot(&files), format!("{name}00"))
    })
}

/// Turns the mouse wheel down at `at`, and draws frames until the scroll has ended.
fn scroll_down(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    harness.hover_at(at);
    harness.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -300.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    harness.run_steps(30);
}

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

/// Settings with the switch for the last folder on or off.
fn last_folder(is_on: bool) -> Settings {
    Settings {
        open_last_folder: is_on,
        ..Settings::default()
    }
}

/// Storage with `folder` as the last one, and how far down its tree was.
fn saved(folder: &Path, tree_at: &str) -> Memory {
    let mut storage = Memory::default();
    storage.set_string(LAST_FOLDER, folder.to_str().unwrap().into());
    storage.set_string(TREE_AT, tree_at.into());
    storage
}

/// What eframe has in its file once Cerno closes: what the window saves, and egui's own memory.
fn closed(harness: &mut Harness<'_, App>) -> Memory {
    let mut storage = Memory::default();
    eframe::App::save(harness.state_mut(), &mut storage);
    (harness.ctx).memory(|memory| eframe::set_value(&mut storage, "egui", memory));
    storage
}

/// A window that starts on `folder`, or on none given, with what's in `storage`.
fn started(storage: &Memory, settings: &Settings, folder: Option<&Path>) -> Harness<'static, App> {
    let (storage, settings) = (storage.clone(), settings.clone());
    let folder = folder.map(Path::to_path_buf);
    crate::one_device::builder()
        .with_size([900.0, 700.0])
        .build_eframe(move |cc| {
            if let Some(memory) = eframe::get_value(&storage, "egui") {
                cc.egui_ctx.memory_mut(|now| *now = memory);
            }
            App::new(&cc.egui_ctx, folder, None)
                .with_settings(None, settings, Some(&storage))
                .with_last_folder(Some(&storage))
        })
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
fn a_photo_opened_in_full_view_stays_when_the_scan_finds_the_last_one() {
    for (tmp, mut harness) in found(30) {
        let app = harness.state_mut();
        app.current.start_at(Some(tmp.path().join("180.jpg")));
        app.current.find(&app.rows);
        harness.input_mut().events.push(key_down(egui::Key::Enter));
        harness.step();
        // Long enough after the last rebuild for another.
        harness.state_mut().built_at = None;
        harness.state_mut().stale = true;
        harness.step();
        let app = harness.state();
        assert!(app.full_view && app.rows.len() == 200);
        assert_eq!(app.current.index(), Some(0));
    }
}

#[test]
fn a_folder_with_no_photos_lets_go_of_the_last_ones_pictures() {
    let tmp = shoot(&["a.jpg", "x/notes.txt"]);
    let folder = Some(tmp.path().to_path_buf());
    let mut app = App::new(&egui::Context::default(), folder, None);
    settle(&mut app);
    let row = app.current_row().unwrap();
    let (key, photo) = (row.key.clone(), row.photo.clone());
    app.picture.want(
        &[Wanted {
            key: &key,
            photo: &photo,
            size: Size::long_side(100),
        }],
        1,
    );
    // An empty file has no picture to load.
    waits::until_true("the failed picture", || {
        app.picture.poll();
        matches!(app.picture.get(&key), Shown::Failed)
    });
    app.select_folder(tmp.path().join("x"));
    app.refresh();
    assert!(app.rows.is_empty());
    assert!(matches!(app.picture.get(&key), Shown::Loading));
}

#[test]
fn a_moved_or_emptied_cache_fills_with_the_thumbnails_on_screen() {
    let tmp = tempfile::tempdir().unwrap();
    let (shoot, new) = (tmp.path().join("shoot"), tmp.path().join("new"));
    fs::create_dir(&shoot).unwrap();
    fs::write(shoot.join("a.jpg"), crate::thumbs::tests::jpeg(64, 48)).unwrap();
    let cache = Arc::new(Cache::new(&tmp.path().join("cache"), 1_000_000_000));
    let file = tmp.path().join("settings.toml");
    let mut harness = {
        let (cache, new) = (cache.clone(), new.clone());
        crate::one_device::builder().build_eframe(move |cc| {
            let app = App::new(&cc.egui_ctx, Some(shoot), Some(cache));
            let mut app = app.with_settings(Some(file), Settings::default(), None);
            app.settings.default_folder = None;
            app.settings.pick_folder = Box::new(move |_| Some(new.clone()));
            app.settings.section = Section::Cache;
            app
        })
    };
    let wait = |harness: &mut Harness<'_, App>, what: &str, done: &dyn Fn(&App) -> bool| {
        waits::until(harness, what, |harness| done(harness.state()));
    };
    let filled = |_: &App| cache.size().unwrap() > 0;
    wait(&mut harness, "the first thumbnail", &filled);
    harness.key_press(egui::Key::Comma);
    harness.run_ok();
    harness.get_by_label("Browse…").click();
    harness.run_ok();
    harness.get_by_label("Save").click();
    wait(&mut harness, "the end of the move", &|app| {
        !app.settings.is_open()
    });
    assert!(new.join("cerno-cache.db").exists());
    wait(&mut harness, "the thumbnail after the move", &filled);

    // One more thumbnail, not on screen, so it stays gone once the cache is emptied.
    let jpeg = crate::thumbs::tests::jpeg(64, 48);
    let other = crate::thumbs::tests::photo(tmp.path(), "other", &jpeg);
    cache.thumbnail(&other).unwrap();
    harness.key_press(egui::Key::Comma);
    wait(&mut harness, "Settings", &|app| app.settings.is_open());
    // The button is off until the first count ends.
    waits::until_true("the empty cache", || {
        harness.get_by_label("Empty the cache").click();
        harness.run_ok();
        cache.get(&other).unwrap().is_none()
    });
    wait(&mut harness, "the thumbnail after emptying", &filled);
}

/// The window on empty photo files with these names, and what its photo menus were asked to do.
/// No other app opens.
fn with_menu(
    files: &[&str],
    full_view: bool,
) -> (
    tempfile::TempDir,
    Harness<'static, App>,
    mpsc::Receiver<(Action, PathBuf)>,
) {
    let tmp = shoot(files);
    let folder = Some(tmp.path().to_path_buf());
    let mut app = App::new(&egui::Context::default(), folder, None);
    settle(&mut app);
    app.full_view = full_view;
    let asked = hear_menu(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    (tmp, harness, asked)
}

/// Clicks in one frame, since the harness draws a frame for each event it's given.
fn click_with(harness: &mut Harness<'_, App>, at: egui::Pos2, button: egui::PointerButton) {
    click_holding(harness, at, button, egui::Modifiers::NONE);
}

/// Right-clicks, and draws until nothing moves.
fn right_click(harness: &mut Harness<'_, App>, at: egui::Pos2) {
    click_with(harness, at, egui::PointerButton::Secondary);
    harness.run();
}

/// Clicks in one frame with `modifiers` held down.
fn click_holding(
    harness: &mut Harness<'_, App>,
    at: egui::Pos2,
    button: egui::PointerButton,
    modifiers: egui::Modifiers,
) {
    let click = [true, false].map(|pressed| egui::Event::PointerButton {
        pos: at,
        button,
        pressed,
        modifiers,
    });
    let events = &mut harness.input_mut().events;
    events.push(egui::Event::ModifiersChanged(modifiers));
    events.push(egui::Event::PointerMoved(at));
    events.extend(click);
    // Let go of in the same frame, as a quick click can be.
    events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
    harness.step();
}

fn picked(asked: &mpsc::Receiver<(Action, PathBuf)>) -> (Action, PathBuf) {
    asked.recv_timeout(waits::PATIENCE).unwrap()
}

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
fn show_logs_in_settings_opens_the_log_folder_and_says_when_it_cant() {
    let logs = PathBuf::from("/state/cerno/logs");
    let (_tmp, mut harness, asked) = with_menu(&["a.jpg"], false);
    harness.state_mut().settings.log_folder = Some(logs.clone());
    harness.state_mut().settings.section = Section::About;
    harness.key_press(egui::Key::Comma);
    harness.run();
    harness.get_by_label("Show logs").click();
    harness.run();
    assert_eq!(picked(&asked), (Action::OpenFolder, logs));

    harness.state_mut().other_apps = OtherApps::with_run(|_, _| Err(std::io::Error::other("why")));
    harness.get_by_label("Show logs").click();
    let message = "Can't open the folder /state/cerno/logs: why";
    waits::until(&mut harness, "the message", |harness| {
        harness.query_by_label(message).is_some()
    });
}

#[test]
fn copy_system_info_copies_the_details_with_the_cache_counted_and_says_so() {
    let tmp = shoot(&["a.jpg"]);
    let limit = 300 * cerno_core::settings::MB;
    let cache = Arc::new(Cache::new(&tmp.path().join("cache"), limit));
    let mut app = App::new(
        &egui::Context::default(),
        Some(tmp.path().into()),
        Some(cache),
    );
    settle(&mut app);
    app.settings.in_use.cache_limit_mb = 300;
    app.settings.section = Section::About;
    let details = Latest::new(Details::gather(Some("1a2b3c4d5e6f"), Some(limit)));
    let app = app.with_details(details.clone());
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    assert!(
        details
            .text()
            .ends_with("\nCache: size not known, limit 300 MB")
    );
    harness.key_press(egui::Key::Comma);
    harness.run();
    harness.get_by_label("Copy system info").click();
    let mut copied: Option<String> = None;
    waits::until(&mut harness, "the message", |harness| {
        let commands = &harness.output().platform_output.commands;
        let text = commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
        copied = copied.take().or(text);
        harness.query_by_label("Copied the system info.").is_some()
    });
    let copied = copied.expect("nothing was copied");
    assert_eq!(copied, details.text());
    assert!(copied.starts_with("Cerno ") && copied.contains(", commit 1a2b3c4d5e6f\n"));
    // Counted at the copy, and shared with the crash reports and the log.
    assert!(copied.ends_with(" MB of 300 MB"), "{copied}");
    let folder = tmp.path().to_string_lossy();
    assert!(!copied.contains(folder.as_ref()), "{copied}");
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

#[test]
fn closing_the_window_as_the_cache_empties_or_moves_forgets_the_photo_viewed_meanwhile() {
    for button in ["Empty the cache", "Save"] {
        let tmp = shoot(&["shoot/a.jpg", "shoot/b.jpg"]);
        let [shoot, old, new] = ["shoot", "old", "new"].map(|name| tmp.path().join(name));
        let cache = Arc::new(Cache::new(&old, 1_000_000_000));
        cache.set_last_photo(&shoot, &shoot.join("a.jpg")).unwrap();
        let file = tmp.path().join("settings.toml");
        let mut harness = {
            let (cache, new) = (cache.clone(), new.clone());
            crate::one_device::builder().build_eframe(move |cc| {
                let app = App::new(&cc.egui_ctx, Some(shoot), Some(cache));
                let mut app = app.with_settings(Some(file), Settings::default(), None);
                app.settings.default_folder = None;
                app.settings.pick_folder = Box::new(move |_| Some(new.clone()));
                app.settings.section = Section::Cache;
                app
            })
        };
        waits::until(&mut harness, "the list of photos", |harness| {
            harness.state().rows.len() == 2
        });
        harness.key_press(egui::Key::Comma);
        harness.run_ok();
        harness.get_by_label("Browse…").click();
        harness.run_ok();
        // Emptying waits for the first count.
        waits::until(&mut harness, &format!("{button} turned on"), |harness| {
            !harness.get_by_label(button).accesskit_node().is_disabled()
        });
        harness.get_by_label(button).click();
        harness.step();
        // No frame from here on.
        waits::until_true(&format!("the end of {button}"), || {
            cache.last_photos().unwrap().is_empty()
        });
        let app = harness.state_mut();
        app.current.go(&app.rows, Move::Last, 1, None);
        app.keep_viewed();
        drop(harness);
        assert_eq!(cache.folder(), if button == "Save" { new } else { old });
        assert!(cache.last_photos().unwrap().is_empty(), "after {button}");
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

/// Storage held in memory, standing in for eframe's file.
#[derive(Clone, Default)]
struct Memory(std::collections::HashMap<String, String>);

impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {
        self.set_string("flushes", (self.flushes() + 1).to_string());
    }
}

impl Memory {
    /// How many times it was written to the disk.
    fn flushes(&self) -> usize {
        let count = self.get_string("flushes");
        count.map_or(0, |count| count.parse().unwrap())
    }
}

#[test]
fn a_picture_in_a_border_loads_in_steps_up_to_the_raws_preview() {
    assert_eq!(stepped(1.0, None), 1.0);
    for scale in [0.3, 0.52, 0.57, 0.6, 0.9] {
        let step = stepped(scale, None);
        assert!(step >= scale && step < scale * 1.2501, "{scale}: {step}");
        assert_eq!(stepped(step * 0.99, None), step);
    }
    // An X100VI's preview is 4416 of the 7728 pixels.
    let preview = 4416.0 / 7728.0;
    assert_eq!(stepped(0.52, Some(preview)), preview);
    assert_eq!(stepped(0.3, Some(preview)), stepped(0.3, None));
    assert_eq!(stepped(0.6, Some(preview)), stepped(0.6, None));
    let size = Size {
        within: [u32::MAX; 2],
        scale: preview,
    };
    assert_eq!(size.long((7728, 5152)), 4416);
}

#[test]
fn a_border_that_no_sidecar_got_is_gone_after_a_restart() {
    let tmp = shoot(&["a.jpg"]);
    let sidecar = tmp.path().join("a.xmp");
    std::fs::write(&sidecar, crate::marks::tests::RATED_BETWEEN).unwrap();
    let read_only = |is_on| {
        let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(is_on);
        std::fs::set_permissions(&sidecar, permissions).unwrap();
    };
    let mut harness = started(&Memory::default(), &Settings::default(), Some(tmp.path()));
    step_until(&mut harness, "a current photo", |h| {
        h.state().current_row().is_some()
    });
    settle(harness.state_mut());
    for (is_read_only, kept) in [(true, None), (false, Some(Border::default().to_line()))] {
        read_only(is_read_only);
        let app = harness.state_mut();
        let rows = app.rows.clone();
        app.last_border = Some(Border::default());
        app.marks.set_borders(&rows, app.last_border, 0);
        (app.marks.when_written())
            .recv_timeout(waits::PATIENCE)
            .unwrap();
        harness.run_steps(2);
        assert_eq!(closed(&mut harness).get_string(LAST_BORDER), kept);
    }
}

#[test]
fn a_new_border_starts_from_the_last_one_saved_also_after_a_restart() {
    let tmp = shoot(&["a.jpg"]);
    let line = "#336699 0.02 1:1 columns camera date";
    let next = |storage: &Memory| {
        let mut harness = started(storage, &Settings::default(), Some(tmp.path()));
        let last = harness.state().last_border.map(|border| border.to_line());
        (last, closed(&mut harness).get_string(LAST_BORDER))
    };
    let mut storage = Memory::default();
    assert_eq!(next(&storage), (None, None));
    storage.set_string(LAST_BORDER, line.into());
    let same = Some(line.to_owned());
    assert_eq!(next(&storage), (same.clone(), same));
    // A line that isn't a border counts as none saved.
    storage.set_string(LAST_BORDER, "#336699 wide".into());
    assert_eq!(next(&storage), (None, None));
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
fn raws_are_sharpened_as_settings_say_from_the_start_and_after_a_save() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("settings.toml");
    let settings = Settings {
        sharpen_raws: false,
        ..Settings::default()
    };
    settings.save(&file).unwrap();
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let app = App::new(&cc.egui_ctx, None, None);
        let mut app = app.with_settings(Some(file), settings, None);
        app.settings.section = Section::Viewing;
        app
    });
    harness.run_ok();
    assert!(!harness.state().picture.sharpens_raws());
    harness.key_press(egui::Key::Comma);
    harness.run_ok();
    // It's below the edge of this window until it's scrolled into view.
    harness
        .get_by_label("Sharpen developed raws")
        .scroll_to_me();
    harness.run_ok();
    harness.get_by_label("Sharpen developed raws").click();
    harness.run_ok();
    assert!(!harness.state().picture.sharpens_raws(), "not saved yet");
    harness.get_by_label("Save").click();
    waits::until(&mut harness, "the save", |harness| {
        harness.state().picture.sharpens_raws()
    });
}

#[test]
fn the_window_checks_for_updates_at_start_only_with_the_switch_on() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    for on in [false, true] {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let checker: Checker = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(cerno_update::Checked::UpToDate)
        });
        let settings = Settings {
            check_for_updates: on,
            ..Settings::default()
        };
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let app = App::new(&cc.egui_ctx, None, None).with_settings(None, settings, None);
            let mut app = app.with_checker(checker);
            app.updates.start_after = Duration::ZERO;
            app
        });
        for _ in 0..20 {
            harness.step();
        }
        if on {
            step_until(&mut harness, "a check for updates", |_| {
                asked.load(Ordering::Relaxed) > 0
            });
        }
        assert_eq!(asked.load(Ordering::Relaxed), usize::from(on));
    }
}

#[test]
fn the_window_keeps_when_it_last_checked_so_the_next_start_waits_a_day() {
    use crate::update::CHECKED_AT;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    let checker: Checker = Arc::new(move || {
        count.fetch_add(1, Ordering::Relaxed);
        Ok(cerno_update::Checked::UpToDate)
    });
    let an_hour_ago = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        - 3600;
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let mut storage = Memory::default();
        storage.set_string(CHECKED_AT, an_hour_ago.to_string());
        let app = App::new(&cc.egui_ctx, None, None);
        let app = app.with_settings(None, Settings::default(), Some(&storage));
        let mut app = app.with_checker(checker);
        app.updates.start_after = Duration::ZERO;
        app
    });
    for _ in 0..20 {
        harness.step();
    }
    assert_eq!(asked.load(Ordering::Relaxed), 0);
    let mut saved = Memory::default();
    eframe::App::save(harness.state_mut(), &mut saved);
    assert_eq!(saved.get_string(CHECKED_AT), Some(an_hour_ago.to_string()));
}

#[test]
fn a_newer_version_is_installed_from_the_status_bar_and_restarts_on_the_folder() {
    use crate::installing::Installer;
    use crate::update::FOUND;
    let tmp = shoot(&["a.jpg"]);
    let folder = tmp.path().to_path_buf();
    let release = cerno_update::Release {
        version: cerno_update::Version::parse("99.0.0").unwrap(),
        page: "https://example.com/v99.0.0".into(),
        changes: String::new(),
        files: Vec::new(),
    };
    let json = cerno_update::Newer::from(release).to_json();
    let installer: Installer = Arc::new(|_, _, _| Ok(()));
    let restart = Restart::default();
    let asked = restart.clone();
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let mut storage = Memory::default();
        storage.set_string(FOUND, json);
        let app = App::new(&cc.egui_ctx, Some(folder), None);
        let app = app.with_settings(None, Settings::default(), Some(&storage));
        app.with_install(Offer::Install(installer), asked)
    });
    harness.run_ok();
    harness.get_by_label("Update to 99.0.0").click();
    harness.run_ok();
    harness.get_by_label(crate::update_dialog::INSTALL).click();
    step_until(&mut harness, RESTART, |harness| {
        harness.query_by_label(RESTART).is_some()
    });
    assert!(!harness.state().update_dialog.is_open());
    assert_eq!(restart.take(), None, "not before the click");
    harness.get_by_label(RESTART).click();
    harness.run_ok();
    assert_eq!(restart.take(), Some(Some(tmp.path().to_path_buf())));
}

/// A window that knows of Cerno 99.0.0 and installs it with `installer`, with the update
/// dialog open.
fn offering_an_update(installer: crate::installing::Installer) -> Harness<'static, App> {
    use crate::update::FOUND;
    let release = cerno_update::Release {
        version: cerno_update::Version::parse("99.0.0").unwrap(),
        page: "https://example.com/v99.0.0".into(),
        changes: String::new(),
        files: Vec::new(),
    };
    let json = cerno_update::Newer::from(release).to_json();
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let mut storage = Memory::default();
        storage.set_string(FOUND, json);
        let app = App::new(&cc.egui_ctx, None, None);
        let app = app.with_settings(None, Settings::default(), Some(&storage));
        app.with_install(Offer::Install(installer), Restart::default())
    });
    harness.run_ok();
    harness.get_by_label("Update to 99.0.0").click();
    harness.run_ok();
    harness
}

#[test]
fn the_new_version_starts_on_a_folder_that_cant_be_read_too_and_on_none_with_none_open() {
    let tmp = tempfile::tempdir().unwrap();
    for folder in [None, Some(tmp.path().join("gone"))] {
        let mut harness = offering_an_update(Arc::new(|_, _, _| Ok(())));
        let restart = harness.state().restart.clone();
        harness.get_by_label(crate::update_dialog::INSTALL).click();
        step_until(&mut harness, RESTART, |h| {
            h.query_by_label(RESTART).is_some()
        });
        if let Some(folder) = &folder {
            harness.state_mut().open(folder.clone());
            step_until(&mut harness, "Can't open", |h| {
                h.query_by_label_contains("Can't open").is_some()
            });
        }
        harness.get_by_label(RESTART).click();
        harness.run_ok();
        assert_eq!(restart.take(), Some(folder));
    }
}

#[test]
fn stop_and_closing_the_window_both_stop_a_download() {
    use crate::installing::{Installer, Step};
    use crate::update_dialog::{INSTALL, STOP};
    use std::sync::atomic::{AtomicBool, Ordering};
    for close in [false, true] {
        let heard = Arc::new(AtomicBool::new(false));
        let told = heard.clone();
        let installer: Installer = Arc::new(move |_, stop, progress| {
            progress(Step::Arrived {
                arrived: 1,
                size: 10,
            })?;
            let is_stopped = waits::comes(|| stop.load(Ordering::Relaxed));
            told.store(is_stopped, Ordering::Relaxed);
            Err(cerno_update::Error::Stopped)
        });
        let mut harness = offering_an_update(installer);
        harness.get_by_label(INSTALL).click();
        step_until(&mut harness, STOP, |harness| {
            harness.query_by_label(STOP).is_some()
        });
        if close {
            drop(harness);
        } else {
            // Away first, since a second click where Install was counts as a double click.
            harness.hover_at(egui::pos2(5.0, 5.0));
            harness.step();
            harness.get_by_label(STOP).click();
            step_until(&mut harness, INSTALL, |harness| {
                harness.query_by_label(INSTALL).is_some()
            });
        }
        waits::until_true(&format!("Stop at the download ({close})"), || {
            heard.load(Ordering::Relaxed)
        });
    }
}

/// Asks the window for `path`, dropped on it or sent by a later start (D-140, D-161). A Mac sends
/// what's dropped on the Dock icon the same way as a later start (D-160).
fn ask_for(harness: &mut Harness<'_, App>, path: &Path, dropped: bool) {
    if dropped {
        drop_on(harness, &[path]);
    } else {
        harness.state().requests.put(Request::Open(path.into()));
    }
}

#[test]
fn a_folder_or_photo_from_outside_closes_the_update_dialog() {
    let tmp = shoot(&["a.jpg"]);
    let photo = tmp.path().join("a.jpg");
    for failed in [false, true] {
        for (path, dropped) in [
            (tmp.path(), false),
            (tmp.path(), true),
            (&photo, false),
            (&photo, true),
        ] {
            let installer: crate::installing::Installer = Arc::new(|_, _, _| {
                Err(cerno_update::Error::Signature(
                    "made with another key".into(),
                ))
            });
            let mut harness = offering_an_update(installer);
            if failed {
                harness.get_by_label(crate::update_dialog::INSTALL).click();
                step_until(&mut harness, "the failed update", |h| {
                    matches!(h.state().installing.state(), State::Failed(_))
                });
            }
            assert!(harness.state().update_dialog.is_open());
            ask_for(&mut harness, path, dropped);
            step_until(&mut harness, &format!("{:?} open", tmp.path()), |h| {
                is_open_on(h, tmp.path())
            });
            let open = harness.state().update_dialog.is_open();
            assert!(!open, "{path:?}, dropped: {dropped}, failed: {failed}");
            harness.get_by_label("Update to 99.0.0");
        }
    }
}

#[test]
fn a_folder_from_outside_opens_under_a_running_update_which_restarts_on_it() {
    use crate::installing::{Installer, Step};
    for dropped in [false, true] {
        let (first, second) = (shoot(&["a.jpg"]), shoot(&["b.jpg"]));
        // The install takes its next step only when it's told to.
        let (tell, told) = mpsc::channel::<()>();
        let told = std::sync::Mutex::new(told);
        let installer: Installer = Arc::new(move |_, stop, progress| {
            let next = || {
                let told = told.lock().unwrap();
                told.recv_timeout(waits::PATIENCE).unwrap();
            };
            progress(Step::Arrived {
                arrived: 1,
                size: 10,
            })?;
            next();
            assert!(!stop.load(std::sync::atomic::Ordering::Relaxed));
            progress(Step::Replacing)?;
            next();
            Ok(())
        });
        let mut harness = offering_an_update(installer);
        let restart = harness.state().restart.clone();
        harness.get_by_label(crate::update_dialog::INSTALL).click();
        step_until(&mut harness, crate::update_dialog::STOP, |h| {
            h.query_by_label(crate::update_dialog::STOP).is_some()
        });
        ask_for(&mut harness, first.path(), dropped);
        step_until(&mut harness, &format!("{:?} open", first.path()), |h| {
            is_open_on(h, first.path())
        });
        harness.step();
        harness.get_by_label(crate::update_dialog::STOP);

        tell.send(()).unwrap();
        step_until(&mut harness, "the file going in place", |h| {
            h.state().installing.state() == State::Replacing
        });
        ask_for(&mut harness, second.path(), dropped);
        step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
            is_open_on(h, second.path())
        });
        harness.step();
        assert!(harness.state().update_dialog.is_open());

        tell.send(()).unwrap();
        step_until(&mut harness, RESTART, |h| {
            h.query_by_label(RESTART).is_some()
        });
        assert!(!harness.state().update_dialog.is_open());
        harness.get_by_label(RESTART).click();
        step_until(&mut harness, "the word to close", |h| {
            sent(h, &egui::ViewportCommand::Close)
        });
        assert!(is_open_on(&harness, second.path()));
        assert_eq!(restart.take(), Some(harness.state().root.clone()));
    }
}

#[test]
fn check_now_in_settings_checks_with_the_switch_off_and_says_how_it_went() {
    let checker: Checker = Arc::new(|| Ok(cerno_update::Checked::UpToDate));
    let settings = Settings {
        check_for_updates: false,
        ..Settings::default()
    };
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let app = App::new(&cc.egui_ctx, None, None).with_settings(None, settings, None);
        let mut app = app.with_checker(checker);
        app.settings.section = Section::About;
        app
    });
    harness.run_ok();
    harness.key_press(egui::Key::Comma);
    harness.run_ok();
    harness.get_by_label("Check now").click();
    step_until(&mut harness, "Cerno is up to date.", |harness| {
        harness.query_by_label("Cerno is up to date.").is_some()
    });
}

#[test]
fn saves_the_settings_section_even_with_no_folder_open() {
    let ctx = egui::Context::default();
    let mut storage = Memory::default();
    let mut app =
        App::new(&ctx, None, None).with_settings(None, Settings::default(), Some(&storage));
    assert_eq!(app.settings.section, Section::default());
    eframe::App::save(&mut app, &mut storage);
    let saved = storage.get_string(LAST_SECTION).unwrap();
    assert_eq!(Section::from_key(&saved), app.settings.section);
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

/// Clicks photo `name` in the strip or the grid, with `modifiers` held down.
fn click_photo(harness: &mut Harness<'_, App>, name: &str, modifiers: egui::Modifiers) {
    let label = format!("{name}  ·");
    let at = harness.get_by_label_contains(&label).rect().center();
    click_holding(harness, at, egui::PointerButton::Primary, modifiers);
}

/// The names of the photos selected, in the order shown.
fn selected(app: &App) -> Vec<&str> {
    let rows = app
        .rows
        .iter()
        .filter(|row| app.selection.contains(&row.key));
    rows.map(|row| row.name.as_str()).collect()
}

fn select_all(app: &mut App) {
    for row in &app.rows {
        app.selection.toggle(&row.key);
    }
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

/// Set in a child copy of the test binary, to the temp folder it works in.
const CRASH_CHILD: &str = "CERNO_APP_CRASH_TEST";

/// Runs the test `name` in this module alone, in a child copy of the test binary, with `folder`
/// as its temp folder, so its panic hook reaches no other test. Gives whether it passed and
/// what it wrote to standard error. It starts in the root folder, and fails after three times the shared limit.
fn crash_child(name: &str, folder: &Path) -> (bool, String) {
    let (out, err) = (folder.join(".stdout"), folder.join(".stderr"));
    let test = format!("app::tests::{name}");
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            test.as_str(),
            "--exact",
            "--nocapture",
            "--test-threads",
            "1",
        ])
        .env(CRASH_CHILD, folder)
        .current_dir("/")
        .stdout(File::create(&out).unwrap())
        .stderr(File::create(&err).unwrap())
        .spawn()
        .unwrap();
    // Longer than the child's waits for its scan and its report, so it can say itself what never came.
    let until = Instant::now() + 3 * waits::PATIENCE;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            let stderr = fs::read_to_string(&err).unwrap_or_default();
            panic!("{name} never ended:\n{stderr}");
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "a child that never ends has to be stopped, which the shared wait can't do"
        )]
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = fs::read_to_string(&out).unwrap();
    assert!(stdout.contains("running 1 test"), "{stdout}");
    (status.success(), fs::read_to_string(&err).unwrap())
}

/// In the child: writes reports to `folder`/crashes with a marker there, and gives the window
/// on a photo in `folder`/shoot, with the marker.
fn crashing_window(folder: &Path) -> Harness<'static, App> {
    let crashes = folder.join("crashes");
    let marker = Arc::new(Marker::begin(&crashes).unwrap());
    cerno_core::crash::Reports {
        folder: crashes,
        log_folder: None,
        homes: cerno_core::log_file::Homes::new(&[folder.to_path_buf()]),
        system: Latest::new(Details::gather(None, None)),
        marker: Some(marker.clone()),
    }
    .install();
    let shoot = folder.join("shoot");
    fs::create_dir(&shoot).unwrap();
    File::create(shoot.join("a.jpg")).unwrap();
    let mut app = App::new(&egui::Context::default(), Some(shoot), None);
    settle(&mut app);
    let app = app.with_crashes(None, Some(marker));
    crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app))
}

/// The report in `crashes` and how the next start finds that the last Cerno ended.
fn crash_left(crashes: &Path) -> (String, Ending) {
    let reports = cerno_core::crash::reports(crashes).unwrap();
    assert_eq!(reports.len(), 1, "{reports:?}");
    let text = fs::read_to_string(&reports[0]).unwrap();
    let ending = cerno_core::crash::last_ending(crashes).unwrap();
    assert_eq!(ending.report(), Some(reports[0].as_path()));
    (text, ending)
}

#[test]
fn a_panic_in_a_thumbnail_warns_at_the_next_start_and_shows_its_report() {
    let name = "a_panic_in_a_thumbnail_warns_at_the_next_start_and_shows_its_report";
    if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
        crate::thumbs::PANIC.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut harness = crashing_window(&folder);
        let crashes = folder.join("crashes");
        // The report ends with the log's part, which comes after the marker lists it.
        let written = || {
            let reports = cerno_core::crash::reports(&crashes).unwrap();
            reports
                .first()
                .and_then(|report| fs::read_to_string(report).ok())
                .is_some_and(|text| text.ends_with("There's no log file to add.\n"))
        };
        waits::until(&mut harness, "the whole report", |_| written());
        // The window goes on, and then closes normally.
        harness.run();
        eframe::App::on_exit(harness.state_mut());
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (passed, stderr) = crash_child(name, tmp.path());
    assert!(passed, "{stderr}");
    let (text, ending) = crash_left(&tmp.path().join("crashes"));
    assert!(text.contains("\nError: set off on purpose in a thumbnail by a test\n"));
    assert!(text.contains("\nThread: thumbnails "), "{text}");
    assert!(!text.contains(tmp.path().to_str().unwrap()), "{text}");
    assert!(matches!(ending, Ending::HitError(_)), "{ending:?}");
    let report = ending.report().unwrap().to_path_buf();

    // The next start.
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
    let (send, asked) = mpsc::channel();
    app.other_apps = OtherApps::with_run(move |action, file| {
        send.send((action, file.to_path_buf())).unwrap();
        Ok(())
    });
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    harness.get_by_label("Cerno hit an error last time, and saved a report.");
    harness
        .get_by_label(crate::other_apps::SHOW_IN_FOLDER)
        .click();
    harness.run();
    let picked = asked.recv_timeout(waits::PATIENCE).unwrap();
    assert_eq!(picked, (Action::ShowInFolder, report));
    harness.get_by_label(crate::crash_warning::CLOSE).click();
    harness.run();
    assert!(!harness.state().crash_warning.is_open());
}

#[test]
fn the_first_start_after_an_update_says_so_once_a_crash_warning_is_closed() {
    let ending = Ending::HitError(PathBuf::from("crash.txt"));
    let app = App::new(&egui::Context::default(), None, None)
        .with_crashes(Some(ending), None)
        .after_update();
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    let message = format!("Updated to {}", cerno_update::Version::current());
    assert!(harness.query_by_label(&message).is_none());
    harness.get_by_label(crate::crash_warning::CLOSE).click();
    harness.run();
    harness.get_by_label(&message);
    harness.get_by_label(crate::updated::CLOSE).click();
    harness.run();
    assert!(harness.query_by_label(&message).is_none());
    assert!(!harness.state().updated.is_dialog_open());
}

#[test]
fn whats_new_has_the_keys_until_it_or_a_later_folder_closes_it() {
    let (first, second) = (shoot(&["a.jpg", "b.jpg"]), shoot(&["c.jpg"]));
    let version = cerno_update::Version::current();
    let changelog = format!("## {version} – 2027-01-10\n\n- A change.\n");
    let mut app = App::new(&egui::Context::default(), Some(first.path().into()), None);
    app.updated = Updated::with(&changelog);
    let (mailbox, mut harness) = taking_requests(app);
    assert_eq!(harness.state().current.index(), Some(0));
    harness.get_by_label(crate::updated::WHATS_NEW).click();
    harness.run_steps(4);
    harness.get_by_label("A change.");
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(4);
    assert_eq!(harness.state().current.index(), Some(0));
    harness.key_press(egui::Key::Escape);
    harness.run_steps(4);
    assert!(harness.query_by_label("A change.").is_none());
    harness.key_press(egui::Key::ArrowRight);
    harness.run_steps(4);
    assert_eq!(harness.state().current.index(), Some(1));

    // A folder from a later start closes the dialog, and leaves the message.
    harness.state_mut().updated = Updated::with(&changelog);
    harness.run_steps(4);
    mailbox.put(Request::Open(second.path().into()));
    harness.run_steps(4);
    assert!(is_open_on(&harness, second.path()));
    harness.get_by_label(crate::updated::WHATS_NEW).click();
    harness.run_steps(4);
    assert!(harness.state().updated.is_dialog_open());
    mailbox.put(Request::Open(first.path().into()));
    harness.run_steps(4);
    assert!(is_open_on(&harness, first.path()));
    assert!(!harness.state().updated.is_dialog_open());
}

#[test]
fn a_panic_in_the_window_counts_as_closing_on_an_error() {
    let name = "a_panic_in_the_window_counts_as_closing_on_an_error";
    if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
        let mut harness = crashing_window(&folder);
        harness.run();
        PANIC_IN_WINDOW.store(true, std::sync::atomic::Ordering::Relaxed);
        harness.step();
        unreachable!("the frame panics");
    }
    let tmp = tempfile::tempdir().unwrap();
    let (passed, stderr) = crash_child(name, tmp.path());
    assert!(!passed);
    assert!(
        stderr.contains("set off on purpose in the window"),
        "{stderr}"
    );
    let (text, ending) = crash_left(&tmp.path().join("crashes"));
    assert!(text.contains("\nError: set off on purpose in the window by a test\n"));
    assert!(matches!(ending, Ending::ClosedOnError(_)), "{ending:?}");
}

#[test]
fn messages_go_above_the_crash_warning_until_it_closes() {
    let ending = Ending::HitError(PathBuf::from("crash.txt"));
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
    app.notice.warn("Can't write a.xmp");
    let mut harness = crate::one_device::builder()
        .with_size([900.0, 600.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    let warning = harness
        .get_by_label("Cerno hit an error last time, and saved a report.")
        .rect();
    let message = harness.get_by_label("Can't write a.xmp").rect();
    assert!(
        message.bottom() + crate::notice::BETWEEN < warning.top(),
        "{message:?} {warning:?}"
    );
    harness.get_by_label(crate::crash_warning::CLOSE).click();
    harness.run();
    let message = harness.get_by_label("Can't write a.xmp").rect();
    assert!(message.bottom() > warning.top(), "{message:?} {warning:?}");
}

#[test]
fn a_message_that_doesnt_fit_above_the_crash_warning_waits() {
    let ending = Ending::HitError(PathBuf::from("crash.txt"));
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
    app.notice
        .warn("Can't write a.xmp, because the folder has gone");
    let mut harness = crate::one_device::builder()
        .with_size([240.0, 150.0])
        .with_max_steps(30)
        .build_eframe(|cc| styled(cc, app));
    harness.run();
    assert!(
        harness
            .query_by_label_contains("Can't write a.xmp")
            .is_none()
    );
    harness.get_by_label(crate::crash_warning::CLOSE).click();
    harness.run();
    harness.get_by_label_contains("Can't write a.xmp");
}
