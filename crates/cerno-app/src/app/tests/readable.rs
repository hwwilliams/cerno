//! What's read again once a file's permissions are put right (#513).

use std::os::unix::fs::PermissionsExt;

use cerno_core::{Border, Crop, SavedCrop, Turn};
use cerno_test_files::solid_jpeg;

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
