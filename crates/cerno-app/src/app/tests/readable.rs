//! What's read again once a file's permissions are put right (#513, #514, #515).

use std::os::unix::fs::PermissionsExt;

use cerno_core::{Border, Crop, SavedCrop, Turn};
use cerno_test_files::{camera_jpeg, raf, solid_jpeg};

use super::*;

fn allow(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

/// Writes a file that was saved this long after 1970 began: long enough ago that Cerno doesn't keep
/// an eye on it.
fn put(path: &Path, bytes: &[u8], saved: Duration) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    let file = File::options().write(true).open(path).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + saved).unwrap();
}

/// Whether taking the rights away from `path` keeps it from being read. Root can read any file.
fn lock(path: &Path) -> bool {
    allow(path, 0o000);
    fs::read(path).is_err()
}

/// The window on `folder`, drawing frames.
fn window(folder: &Path) -> Harness<'static, App> {
    let app = App::new(&egui::Context::default(), Some(folder.into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    crate::one_device::builder()
        .with_size([1000.0, 900.0])
        .build_eframe(|cc| styled(cc, app))
}

#[test]
fn a_sidecar_that_couldnt_be_read_is_read_once_it_can() {
    let tmp = tempfile::tempdir().unwrap();
    let [jpg, xmp] = ["a.jpg", "a.xmp"].map(|name| tmp.path().join(name));
    put(&jpg, &solid_jpeg(600, 400, [200, 0, 0]), Duration::ZERO);
    let photo = || cerno_core::pair([jpg.clone(), xmp.clone()]).remove(0);
    let (crop, border) = (Crop::new([0.0, 0.0, 0.5, 1.0]), Border::default());
    cerno_core::write_mark(&photo(), Some(&Mark::Delete)).unwrap();
    cerno_core::turn_photo(&photo(), Turn::Right).unwrap();
    cerno_core::write_crop(&photo(), crop).unwrap();
    cerno_core::write_border(&photo(), Some(border)).unwrap();
    if !lock(&xmp) {
        return;
    }
    let mut harness = window(tmp.path());
    waits::until(&mut harness, "the unread sidecar and the picture", |h| {
        let app = h.state_mut();
        app.marks.known(&jpg).is_some_and(|known| known.is_err())
            && app.picture.full(&jpg) == Some((600, 400))
    });

    allow(&xmp, 0o600);
    waits::until(&mut harness, "the mark, turn, crop and border", |h| {
        let app = h.state_mut();
        app.marks.get(&jpg) == Some(&Mark::Delete)
            && app.marks.orientation(&jpg) == Some(6)
            && app.marks.crop(&jpg) == crop.map(SavedCrop::Straight)
            && app.marks.border(&jpg) == Some(border)
            // Turned a quarter, so the picture is upright the other way.
            && app.picture.full(&jpg) == Some((400, 600))
    });
}

#[test]
fn a_pair_shows_in_full_once_its_other_file_can_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let [a_jpg, a_raf, b_jpg, b_raf] =
        ["a.jpg", "a.raf", "b.jpg", "b.raf"].map(|name| tmp.path().join(name));
    // The camera JPEG of `a` is bigger than its RAF's preview.
    let preview = raf(&solid_jpeg(300, 200, [200, 0, 0]), None);
    put(&a_raf, &preview, Duration::ZERO);
    put(&a_jpg, &solid_jpeg(600, 400, [0, 0, 200]), Duration::ZERO);
    // That of `b` is smaller, so its size tells which of the two shows.
    put(&b_raf, &preview, Duration::ZERO);
    put(&b_jpg, &solid_jpeg(150, 100, [0, 0, 200]), Duration::ZERO);
    if !lock(&a_jpg) {
        return;
    }
    allow(&b_raf, 0o000);
    let mut harness = window(tmp.path());
    let full = |h: &mut Harness<'_, App>| {
        let picture = &h.state_mut().picture;
        [picture.full(&a_jpg), picture.full(&b_jpg)]
    };
    waits::until(&mut harness, "what can be read of the two", |h| {
        full(h) == [Some((300, 200)), Some((150, 100))]
    });

    allow(&a_jpg, 0o600);
    allow(&b_raf, 0o600);
    waits::until(&mut harness, "both files of the two", |h| {
        full(h) == [Some((600, 400)), Some((300, 200))]
    });
}

#[test]
fn a_photo_goes_to_the_place_of_its_own_time_once_its_file_can_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let a = tmp.path().join("a.jpg");
    // Taken on 2026-12-20, and saved ten days later.
    let day = |n: u64| Duration::from_secs(n * 86_400);
    let dec_30 = day(20_817);
    put(&a, &camera_jpeg(), dec_30);
    // Saved between the two.
    let b = tmp.path().join("sub/b.jpg");
    put(&b, &solid_jpeg(60, 40, [200, 0, 0]), dec_30 - day(5));
    if !lock(&a) {
        return;
    }
    let mut harness = window(tmp.path());
    let order = |h: &mut Harness<'_, App>| names(h.state_mut()).join(" ");
    waits::until(&mut harness, "a by the time it was saved", |h| {
        order(h) == "b a"
    });

    // b's time was read in full, so its new one isn't looked for. Were it, b would go first again.
    // macOS may tell of this as a write, which is a reason to look.
    if cfg!(target_os = "linux") {
        // As a backup tool does it. A new saved time alone counts as a write, and so does closing a
        // file that was opened to write.
        let time = std::time::UNIX_EPOCH + dec_30 - day(15);
        let times = fs::FileTimes::new().set_accessed(time).set_modified(time);
        File::open(&b).unwrap().set_times(times).unwrap();
    }
    allow(&a, 0o600);
    waits::until(&mut harness, "a by the time it was taken", |h| {
        order(h) == "a b"
    });
    // Each time comes by itself, so one that was read again may be a moment behind.
    let soon = std::time::Instant::now() + Duration::from_millis(200);
    waits::until(&mut harness, "a moment more", |_| {
        std::time::Instant::now() > soon
    });
    assert_eq!(order(&mut harness), "a b");
}

#[test]
fn a_pairs_thumbnail_turns_upright_once_its_raf_can_be_read() {
    let tmp = tempfile::tempdir().unwrap();
    let [jpg, raw] = ["a.jpg", "a.raf"].map(|name| tmp.path().join(name));
    // The JPEG has no orientation, so the camera's turn is the RAF's.
    put(&jpg, &solid_jpeg(600, 400, [200, 0, 0]), Duration::ZERO);
    put(&raw, &raf(&camera_jpeg(), None), Duration::ZERO);
    if !lock(&raw) {
        return;
    }
    let mut harness = window(tmp.path());
    let size = |h: &mut Harness<'static, App>| match h.state_mut().thumbs.get(&jpg) {
        Thumb::Ready(texture) => Some(texture.resolution()),
        _ => None,
    };
    waits::until(&mut harness, "the thumbnail on its side", |h| {
        size(h).is_some_and(|[width, height]| width > height)
    });

    allow(&raw, 0o600);
    waits::until(&mut harness, "the thumbnail turned upright", |h| {
        size(h).is_some_and(|[width, height]| height > width)
    });
}
