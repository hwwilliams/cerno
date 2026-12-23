//! What the photo fuzz tests do with a photo: everything Cerno reads from a photo's files. Errors are
//! fine, since a damaged file should give one. A panic, a hang or a picture whose size doesn't
//! match its pixels is a bug.

use cerno_core::{
    MOST_PIXELS, Photo, Picture, Rgb, Size, THUMBNAIL_SIZE, capture_time, develop_picture,
    load_picture, make_thumbnail, shot_details, sort_time,
};

/// The long side of a picture at 100% in a big window.
const ZOOMED: u32 = 3000;

/// Reads the photo's capture time, shot details, thumbnail and picture, as the browser does.
pub fn everything(photo: &Photo) {
    let _ = capture_time(photo);
    let _ = sort_time(photo);
    let _ = shot_details(photo);
    if let Ok(thumbnail) = make_thumbnail(photo) {
        let long = thumbnail.width.max(thumbnail.height);
        assert!(
            long <= THUMBNAIL_SIZE,
            "a thumbnail is at most {THUMBNAIL_SIZE} px"
        );
        assert!(
            thumbnail.width.min(thumbnail.height) > 0,
            "a thumbnail isn't empty"
        );
        // Cerno made the thumbnail's JPEG itself, so it always decodes.
        let rgb = (thumbnail.rgb(THUMBNAIL_SIZE / 2)).expect("the thumbnail decodes");
        check(&rgb, THUMBNAIL_SIZE / 2);
    }
    // A picture for the browser's space, and one at 100% in a big window.
    for long in [300, ZOOMED] {
        if let Ok(picture) = load_picture(photo, Size::long_side(long)) {
            check_picture(&picture, long);
        }
    }
}

/// Develops the photo's raw, as a zoom past its preview does.
pub fn develop(photo: &Photo) {
    if let Ok(picture) = develop_picture(photo, Size::long_side(ZOOMED), true) {
        check_picture(&picture, ZOOMED);
    }
}

fn check_picture(picture: &Picture, long: u32) {
    check(&picture.rgb, long);
    assert!(
        (1..=8).contains(&picture.orientation),
        "the orientation is an EXIF one, from 1 to 8, not {}",
        picture.orientation
    );
}

/// Checks that `rgb` holds a pixel for each place in its width and height, and is at most `long`
/// px on its long side.
fn check(rgb: &Rgb, long: u32) {
    let (w, h) = (rgb.width as usize, rgb.height as usize);
    assert!(w > 0 && h > 0, "the picture isn't empty");
    assert!(w * h <= MOST_PIXELS, "the picture isn't too big");
    assert!(
        rgb.width.max(rgb.height) <= long,
        "the picture is at most {long} px long"
    );
    assert_eq!(
        rgb.pixels.len(),
        w * h * 3,
        "a {w} × {h} picture has 3 bytes per pixel"
    );
}
