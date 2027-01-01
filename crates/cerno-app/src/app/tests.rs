//! The window's tests, by feature. What more than one of them needs is here.

mod borders;
mod clear;
mod crashes;
mod export;
mod filters;
mod folders;
mod keys;
mod menu;
mod pictures;
mod plan;
#[cfg(unix)]
mod readable;
mod requests;
mod selection;
mod settings;
mod start;
mod undo;
mod updates;

use super::*;
use crate::dialog;
use crate::key_list::COMMAND_Z;
use crate::list;
use crate::picture::Wanted;
use crate::settings_dialog::recipes::PhotoRecipe;
use crate::thumbs::Thumb;
use cerno_core::instance::Request;
use cerno_core::{Mark, Size};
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

fn names(app: &App) -> Vec<&str> {
    app.rows.iter().map(|r| r.name.as_str()).collect()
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

#[test]
fn the_window_says_when_a_linked_drive_keeps_a_mark_waiting() {
    let (nas, _tmp, rows) = crate::marks::tests::linked();
    let folder = rows[0].key.parent().unwrap().to_path_buf();
    let app = App::new(&egui::Context::default(), Some(folder), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    app.marks = crate::marks::Marks::with_patience(&app.ctx, Duration::from_millis(200));
    settle(&mut app);
    read_marks(&mut app);
    nas.stop();
    app.mark(MarkKey::Delete);
    poll_marks_until(&mut app, |app| {
        let mut texts = app.notice.texts();
        texts.any(|text| text.starts_with("The drive of a doesn't answer."))
    });
}

/// Nothing is known of the photo's sidecar, so the key that clears writes all the same, and crop mode,
/// which would save over what the sidecar holds, stays shut.
#[test]
fn keys_dont_wait_for_a_linked_drive_that_never_answered() {
    let (nas, _tmp, rows) = crate::marks::tests::linked();
    let folder = rows[0].key.parent().unwrap().to_path_buf();
    nas.stop();
    let app = App::new(&egui::Context::default(), Some(folder), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    app.crop_key(&app.ctx.clone());
    assert!(app.crop_mode.is_none());
    let mut texts = app.notice.texts();
    assert!(texts.any(|text| text == "Can't crop a: its drive doesn't answer"));
    drop(texts);
    app.mark(MarkKey::Clear);
    nas.start();
    poll_marks_until(&mut app, |_| {
        cerno_core::read_mark(&rows[0].photo).is_ok_and(|mark| mark.is_none())
    });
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

/// Hears what the menu's entries ask for. No other app opens.
fn hear_menu(app: &mut App) -> mpsc::Receiver<(Action, PathBuf)> {
    let (send, asked) = mpsc::channel();
    app.other_apps = OtherApps::with_run(move |action, file| {
        send.send((action, file.to_path_buf())).unwrap();
        Ok(())
    });
    asked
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

/// Whether the keyboard focus is on the button that says `label`.
fn has_keyboard(harness: &Harness<'_, App>, label: &str) -> bool {
    harness.get_by_label(label).accesskit_node().is_focused()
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

/// Waits until the marks set or cleared so far are in their sidecars.
fn wait_until_written(app: &App) {
    let written = app.marks.when_written();
    written.recv_timeout(waits::PATIENCE).unwrap();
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

/// Storage held in memory, standing in for eframe's file.
#[derive(Clone, Default)]
pub(crate) struct Memory(std::collections::HashMap<String, String>);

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
