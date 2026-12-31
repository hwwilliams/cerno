//! Compares pictures of the window with the saved ones in `tests/snapshots/` (#236). The window
//! tests check labels, so a panel that moves or a colour that changes passes them. These catch it.
//! The photos are made here, so no picture holds anything from the sample photos (D-20).

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use cerno_app::app::App;
use cerno_app::look;
use eframe::egui;
use egui_kittest::kittest::Queryable;
use egui_kittest::{Harness, SnapshotOptions};

mod one_device;
mod waits;

/// The window's size. A set, modest size keeps the saved pictures small, since they stay in git.
const SIZE: [f32; 2] = [800.0, 520.0];

/// A photo of the shoot: its file name, its subfolder, its picture's colour, whether it's portrait and
/// has a RAF, and its mark.
struct Photo {
    name: &'static str,
    subfolder: &'static str,
    rgb: [u8; 3],
    portrait: bool,
    raf: bool,
    mark: Option<cerno_core::Mark>,
    cropped: bool,
}

const fn photo(name: &'static str, rgb: [u8; 3]) -> Photo {
    Photo {
        name,
        subfolder: "",
        rgb,
        portrait: false,
        raf: false,
        mark: None,
        cropped: false,
    }
}

/// The photos the views show, in time order. Two have marks, so the marks' colours show, and two have
/// a crop.
fn photos() -> Vec<Photo> {
    vec![
        Photo {
            cropped: true,
            ..photo("DSCF0001", [196, 92, 60])
        },
        Photo {
            portrait: true,
            mark: Some(cerno_core::Mark::Delete),
            ..photo("DSCF0002", [70, 130, 180])
        },
        Photo {
            raf: true,
            ..photo("DSCF0003", [110, 160, 90])
        },
        Photo {
            mark: Some(cerno_core::Mark::Move("./picks".into())),
            cropped: true,
            ..photo("DSCF0004", [200, 170, 70])
        },
        photo("DSCF0005", [140, 100, 170]),
        Photo {
            subfolder: "morning",
            ..photo("DSCF0006", [90, 90, 90])
        },
    ]
}

/// The picture of `photo`, 300 × 200 or 200 × 300, with a white band across its middle for the clipped
/// highlights.
fn picture(photo: &Photo) -> Vec<u8> {
    let (width, height) = if photo.portrait {
        (200, 300)
    } else {
        (300, 200)
    };
    let band = height / 2 - 10..height / 2 + 10;
    let pixels: Vec<u8> = (0..height)
        .flat_map(|y| {
            let colour = if band.contains(&y) {
                [255; 3]
            } else {
                photo.rgb
            };
            colour.repeat(width)
        })
        .collect();
    cerno_test_files::upright_camera_jpeg(width, height, &pixels)
}

/// Writes `photos` into `{view}/shoot`, a minute apart, and gives that path. The top bar shows
/// it, so it's relative to a folder that's the same in every run, and names no user.
fn shoot(view: &str, photos: &[Photo]) -> PathBuf {
    work_in_target();
    let folder = Path::new(view).join("shoot");
    fs::remove_dir_all(&folder).ok();
    for (minute, photo) in (1..).zip(photos) {
        let folder = folder.join(photo.subfolder);
        fs::create_dir_all(&folder).unwrap();
        let path = folder.join(format!("{}.jpg", photo.name));
        fs::write(&path, picture(photo)).unwrap();
        if photo.raf {
            fs::write(path.with_extension("raf"), "").unwrap();
        }
        let when = std::time::UNIX_EPOCH + Duration::from_secs(60 * minute);
        let file = File::options().write(true).open(&path).unwrap();
        file.set_modified(when).unwrap();
        let paired = cerno_core::pair([path]).remove(0);
        if let Some(mark) = &photo.mark {
            cerno_core::write_mark(&paired, Some(mark)).unwrap();
        }
        if photo.cropped {
            let crop = cerno_core::Crop::new([0.1, 0.1, 0.7, 1.0]);
            cerno_core::write_crop(&paired, crop).unwrap();
        }
    }
    folder
}

/// Makes `pictures` in cargo's temp folder for tests the working folder, once. Every test works
/// there, so none changes it while another runs.
fn work_in_target() {
    static ONCE: OnceLock<()> = OnceLock::new();
    ONCE.get_or_init(|| {
        let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("pictures");
        fs::create_dir_all(&folder).unwrap();
        std::env::set_current_dir(folder).unwrap();
    });
}

/// The window at `SIZE`, on `folder` when there's one.
fn window(
    folder: Option<PathBuf>,
    set_up: impl FnOnce(App) -> App + 'static,
) -> Harness<'static, App> {
    one_device::builder()
        .with_size(SIZE)
        .with_pixels_per_point(1.0)
        .with_max_steps(45)
        // A screen's rate, for the same reason as `FRAME` in `window.rs`: at the harness's own, full
        // view's button hides after eight frames.
        .with_step_dt(1.0 / 60.0)
        .build_eframe(move |cc| set_up(App::new(&cc.egui_ctx, folder, None)))
}

/// The window on `folder`, once its scan has ended.
fn open(folder: &Path, set_up: impl FnOnce(App) -> App + 'static) -> Harness<'static, App> {
    let mut harness = window(Some(folder.to_path_buf()), set_up);
    until(&mut harness, "the end of the scan", |h| {
        !h.state().is_scanning()
    });
    harness
}

/// Draws frames until `done` holds, which shows `what`, then until the window settles.
#[track_caller]
fn until<'a>(
    harness: &mut Harness<'a, App>,
    what: &str,
    mut done: impl FnMut(&mut Harness<'a, App>) -> bool,
) {
    harness.step();
    waits::until(harness, what, |harness| done(harness));
    harness.run();
}

/// Draws frames until every thumbnail in view and the current photo's picture show, and the marks
/// and shot details are read. A photo marked for delete shows dimmed. The first photo is current.
#[track_caller]
fn settle(harness: &mut Harness<'_, App>, photos: &[Photo]) {
    wait_for_colours(harness, "the photos", |harness| {
        harness.query_by_label("1 to delete · 1 to move")?;
        harness.state().has_all_details().then_some(())?;
        let dim = |c: u8| (u16::from(c) * u16::from(look::DIMMED.r()) / 255) as u8;
        let mut points: Vec<_> = photos
            .iter()
            .filter_map(|photo| {
                let label = format!("{}  ·", photo.name);
                let cell = harness.query_by_label_contains(&label)?;
                let rgb = match photo.mark {
                    Some(cerno_core::Mark::Delete) => photo.rgb.map(dim),
                    _ => photo.rgb,
                };
                Some((cell.rect().center_top() + egui::vec2(0.0, 12.0), rgb))
            })
            .collect();
        let current = &photos[0];
        let label = format!("Picture of {}", current.name);
        let picture = harness.query_by_label(&label)?;
        points.push((above_the_band(picture.rect()), current.rgb));
        Some(points)
    });
}

/// A point in the picture of a photo shown in `rect`, halfway up from its white band. A 3:2 photo
/// fills the height of the box it's shown in, when that box is wider than 3:2.
fn above_the_band(rect: egui::Rect) -> egui::Pos2 {
    rect.center_top() + egui::vec2(0.0, rect.height() / 4.0)
}

/// Draws frames until each point that `points` gives shows its colour, give or take 30 in each
/// channel. `points` gives None until the window is ready to look at. A point outside the window
/// passes, since the strip scrolls photos out of it.
#[track_caller]
fn wait_for_colours(
    harness: &mut Harness<'_, App>,
    what: &str,
    points: impl Fn(&Harness<'_, App>) -> Option<Vec<(egui::Pos2, [u8; 3])>>,
) {
    until(harness, what, |harness| {
        let Some(points) = points(harness) else {
            return false;
        };
        let image = harness.render().unwrap();
        points.iter().all(|&(at, rgb)| {
            let pixel = (at.x >= 0.0 && at.y >= 0.0)
                .then(|| image.get_pixel_checked(at.x as u32, at.y as u32))
                .flatten();
            pixel.is_none_or(|pixel| pixel.0.iter().zip(rgb).all(|(&a, b)| a.abs_diff(b) <= 30))
        })
    });
}

/// How far a pixel may differ from the saved picture, on dify's scale. The same pictures pass on
/// Linux with Mesa, on NVIDIA and on a Mac with Metal, and a 2 px move or a changed mark colour
/// still fails (D-169).
const THRESHOLD: f32 = 2.0;

/// Compares the window with its saved picture, `tests/snapshots/{name}.png`. Any pixel past
/// `THRESHOLD` fails it.
fn compare(harness: &mut Harness<'_, App>, name: &str) {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
    let options = SnapshotOptions::new()
        .threshold(THRESHOLD)
        .max_failed_pixels(0)
        .output_path(folder);
    harness.snapshot_options(name, &options);
}

/// Draws frames until a node labelled `label` shows and has stayed in its place for 20 frames. A
/// dialog moves while its content changes.
fn hold(harness: &mut Harness<'_, App>, label: &str) {
    let (mut place, mut still) = (egui::Rect::NOTHING, 0);
    until(harness, label, |harness| {
        let now = harness
            .query_by_label(label)
            .map_or(egui::Rect::NOTHING, |node| node.rect());
        still = if now != egui::Rect::NOTHING && now == place {
            still + 1
        } else {
            0
        };
        place = now;
        still == 20
    });
}

/// The window on the shoot for `view`, with `./picks` as the first target, once every thumbnail
/// shows.
fn open_shoot(view: &str, set_up: impl FnOnce(App) -> App + 'static) -> Harness<'static, App> {
    let photos = photos();
    let folder = shoot(view, &photos);
    let mut settings = cerno_core::Settings::default();
    settings.targets[0].folder = "./picks".into();
    // Settings reads the file each time it opens, and warns when it has nowhere to save.
    let file = Path::new(view).join("settings.toml");
    settings.save(&file).unwrap();
    let places = cerno_app::run::Places {
        trash: Some(cerno_core::Trash::in_folder(Path::new(view).join("Trash"))),
        home: Some(Path::new(view).join("home")),
    };
    // The shoot is in it, so the top bar shows `~/shoot`.
    let home = cerno_core::log_file::Homes::new(&[view.into()]);
    let mut harness = open(&folder, move |app| {
        set_up(
            app.with_settings(Some(file), settings, None)
                .with_places(places)
                .with_homes(home),
        )
    });
    settle(&mut harness, &photos);
    harness
}

#[test]
fn no_folder() {
    let mut harness = window(None, |app| app);
    hold(&mut harness, "You can also drop a folder on this window.");
    compare(&mut harness, "no-folder");
}

#[test]
fn the_strip() {
    let mut harness = open_shoot("strip", |app| app);
    compare(&mut harness, "strip");
}

#[test]
fn the_grid() {
    let mut harness = open_shoot("grid", |app| app);
    harness.key_press(egui::Key::G);
    settle(&mut harness, &photos());
    compare(&mut harness, "grid");
}

#[test]
fn full_view_with_clipped_highlights() {
    let mut harness = open_shoot("full", |app| app);
    harness.key_press(egui::Key::Enter);
    harness.key_press(egui::Key::H);
    // The white band shows red.
    wait_for_colours(&mut harness, "the clipped highlights", |harness| {
        let picture = harness.query_by_label("Picture of DSCF0001")?;
        Some(vec![(picture.rect().center(), [255, 0, 0])])
    });
    compare(&mut harness, "full-view-clipped");
}

#[test]
fn full_view_zoomed_in() {
    let mut harness = open_shoot("zoomed", |app| app);
    harness.key_press(egui::Key::Enter);
    harness.key_press(egui::Key::Z);
    harness.run();
    // 4 times 100%, so the photo is wider than the window.
    harness.event(egui::Event::PointerMoved(egui::pos2(400.0, 260.0)));
    harness.event(egui::Event::Zoom(4.0));
    wait_for_colours(&mut harness, "the zoomed photo", |harness| {
        harness.query_by_label("Zoomed to 400%")?;
        Some(vec![(egui::pos2(400.0, 100.0), [196, 92, 60])])
    });
    // Full view's button hides two seconds after the mouse is gone.
    harness.event(egui::Event::PointerGone);
    harness.run_steps(150);
    assert!(harness.query_by_label("Exit full view").is_none());
    compare(&mut harness, "full-view-zoomed");
}

/// Draws frames until both sides show their photos, near the middle of their sides, over the white band.
#[track_caller]
fn settle_sides(harness: &mut Harness<'_, App>, photos: [&Photo; 2]) {
    wait_for_colours(harness, "both photos", |harness| {
        let above = |photo: &Photo| {
            let label = format!("Picture of {}", photo.name);
            let side = harness.query_by_label(&label)?;
            Some((side.rect().center() - egui::vec2(0.0, 50.0), photo.rgb))
        };
        Some(vec![above(photos[0])?, above(photos[1])?])
    });
}

#[test]
fn two_photos_side_by_side() {
    let photos = photos();
    let mut harness = open_shoot("side-by-side", |app| app);
    // The first photo stays on the left, and the right side steps to the fourth one.
    harness.key_press(egui::Key::S);
    harness.key_press(egui::Key::Tab);
    harness.key_press(egui::Key::D);
    harness.key_press(egui::Key::D);
    settle_sides(&mut harness, [&photos[0], &photos[3]]);
    compare(&mut harness, "side-by-side");
}

#[test]
fn side_by_side_in_full_view() {
    let photos = photos();
    let mut harness = open_shoot("side-by-side-full", |app| app);
    harness.key_press(egui::Key::S);
    harness.key_press(egui::Key::Enter);
    settle_sides(&mut harness, [&photos[0], &photos[1]]);
    compare(&mut harness, "side-by-side-full-view");
}

#[test]
fn crop_mode_on_a_saved_crop() {
    let mut harness = open_shoot("crop", |app| app);
    harness.key_press(egui::Key::C);
    hold(&mut harness, "Crop, 180 × 180 pixels");
    compare(&mut harness, "crop-mode");
}

#[test]
fn border_mode_with_the_colour_picker() {
    let mut harness = open_shoot("border", |app| app);
    harness.key_press(egui::Key::B);
    until(&mut harness, "the border", |harness| {
        (harness.query_by_label_contains("Photo and border, ")).is_some()
    });
    harness.get_by_label("Other colour").click();
    harness.run();
    let field = harness.get_by_role(egui::accesskit::Role::TextInput);
    field.focus();
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    harness.run();
    harness
        .get_by_role(egui::accesskit::Role::TextInput)
        .type_text("#20405f");
    harness.run();
    // Leaves the field and its blinking cursor, and not the mode.
    harness.key_press(egui::Key::Escape);
    harness.run();
    // The border's colour, near its top left corner.
    wait_for_colours(&mut harness, "the new border", |harness| {
        let border = harness.query_by_label_contains("Photo and border, ")?;
        let corner = border.rect().min + egui::vec2(4.0, 4.0);
        Some(vec![(corner, [0x20, 0x40, 0x5f])])
    });
    compare(&mut harness, "border-mode");
}

#[test]
fn the_apply_marks_dialog() {
    let mut harness = open_shoot("apply", |app| app);
    harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
    hold(&mut harness, "Apply 2 marks");
    compare(&mut harness, "apply-marks");
}

#[test]
fn the_export_dialog() {
    let mut harness = open_shoot("export", |app| app);
    harness.key_press(egui::Key::E);
    hold(&mut harness, "Export 1 photo");
    compare(&mut harness, "export");
}

#[test]
fn settings() {
    let mut harness = open_shoot("settings", |app| app);
    harness.key_press(egui::Key::Comma);
    hold(&mut harness, "Save");
    compare(&mut harness, "settings");
}

#[test]
fn the_crash_warning() {
    let ending = cerno_core::crash::Ending::NotClosed;
    let mut harness = open_shoot("crash", move |app| app.with_crashes(Some(ending), None));
    hold(&mut harness, "Close");
    compare(&mut harness, "crash-warning");
}
