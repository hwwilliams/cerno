//! What Cerno's fuzz tests share: the small files they start from, the folder they write files to,
//! and the rule for which panics count as crashes (#156).

use std::path::{Path, PathBuf};
use std::sync::{Once, OnceLock};

use cerno_core::{Photo, pair};
use cerno_test_files::{
    bmp, camera_jpeg, camera_raf, developable_raf, gif, ico, lossy_webp, png, private_jpeg,
    private_raf, raf, solid_jpeg, webp,
};

pub mod export;
pub mod read;
pub mod settings;
pub mod sidecar;

/// The folder this process writes its files to, under the crate's own `target`. Cerno's readers
/// take paths, so each input goes to a file first. The folder is on disk, since `/tmp` may be
/// memory that other programs need.
pub fn scratch() -> &'static Path {
    static SCRATCH: OnceLock<PathBuf> = OnceLock::new();
    SCRATCH.get_or_init(|| {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target/scratch")
            .join(std::process::id().to_string());
        std::fs::create_dir_all(&dir).expect("the scratch folder can be made");
        dir
    })
}

/// The photo made of `files`, each a name and its bytes, written to the folder `dir` in the
/// scratch folder.
pub fn photo(dir: &str, files: &[(&str, &[u8])]) -> Photo {
    let dir = scratch().join(dir);
    std::fs::create_dir_all(&dir).expect("the folder can be made");
    for (name, bytes) in files {
        std::fs::write(dir.join(name), bytes).expect("the file can be written");
    }
    let mut photos = pair(files.iter().map(|(name, _)| dir.join(name)));
    assert_eq!(photos.len(), 1, "the files make one photo");
    photos.remove(0)
}

/// Makes a panic count as a crash unless rawler raised it. Cerno catches rawler's panics on
/// purpose (`develop.rs`), and a raw that won't develop then shows its preview. libFuzzer's own
/// hook reports and aborts on every panic, so it's passed only the others. A panic in Cerno's code
/// still aborts the run, even where Cerno catches it.
///
/// A panic counts as rawler's when rawler's code is on the stack. Where it was raised isn't
/// enough, since rawler's calls into other crates, such as byteorder, panic in those. A frame
/// that was inlined shows only its function's bare name, so a line with rawler's source folder
/// in Cargo's registry counts too. A checkout's own folder could be named `rawler-…`.
pub fn crash_on_panics_outside_rawler() {
    static SET: Once = Once::new();
    SET.call_once(|| {
        let libfuzzer = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let stack = std::backtrace::Backtrace::force_capture().to_string();
            let in_rawler = |line: &str| {
                line.contains(" rawler::")
                    || (line.contains("/registry/src/") && line.contains("/rawler-"))
            };
            if !stack.lines().any(in_rawler) {
                libfuzzer(info);
            }
        }));
    });
}

/// An ICO with a bitmap of 24 × 16 pixels. It has no file header, and the height counts the mask that
/// may follow.
fn bitmap_ico() -> Vec<u8> {
    let mut bitmap = bmp(24, 16, [180, 90, 40]).split_off(14);
    bitmap[8] = 32;
    ico(&[(24, 16, 24, bitmap)])
}

/// The files the fuzz tests start from, as the test, the file's name and its bytes. The photos come
/// from cerno-test-files, and the sidecars and settings from this crate. Some are files that broke
/// a fuzz test before. None comes from the sample photos (D-20).
pub fn seeds() -> Vec<(&'static str, &'static str, Vec<u8>)> {
    let mut seeds = vec![
        ("jpeg", "plain.jpg", solid_jpeg(24, 16, [180, 90, 40])),
        ("jpeg", "camera.jpg", camera_jpeg()),
        ("raf", "preview.raf", raf(&camera_jpeg(), None)),
        ("raf", "claims-a-raw.raf", camera_raf()),
        ("gif", "still.gif", gif(24, 16, &[[180, 90, 40]])),
        ("gif", "animated.gif", gif(9, 7, &[[180, 90, 40], [0; 3]])),
        ("png", "plain.png", png(24, 16, [180, 90, 40])),
        ("webp", "plain.webp", webp(24, 16, [180, 90, 40])),
        ("webp", "lossy.webp", lossy_webp(24, 16, [180, 90, 40, 99])),
        ("bmp", "plain.bmp", bmp(24, 16, [180, 90, 40])),
        (
            "ico",
            "png.ico",
            ico(&[(24, 16, 32, png(24, 16, [180, 90, 40]))]),
        ),
        ("ico", "bitmap.ico", bitmap_ico()),
        ("develop", "x-t5.raf", developable_raf()),
    ];
    for (name, choices, file) in export::seeds() {
        seeds.push(("export", name, [&choices.bytes()[..], &file].concat()));
    }
    // Each sidecar starts with the byte that picks the mark and the turn to write.
    for (name, pick, xml) in sidecar::SEEDS {
        seeds.push(("sidecar", name, [&[pick], xml.as_bytes()].concat()));
    }
    for (name, data) in sidecar::FOUND {
        seeds.push(("sidecar", name, data.to_vec()));
    }
    for (name, text) in settings::SEEDS {
        seeds.push(("settings", name, text.as_bytes().to_vec()));
    }
    seeds
}

#[cfg(test)]
mod tests {
    use super::*;
    use cerno_core::{Size, develop_picture, load_picture, make_thumbnail, shot_details};

    /// A seed that Cerno refuses at the start would leave the fuzzer far from the code it tests.
    #[test]
    fn the_camera_jpeg_gives_details_a_thumbnail_and_a_picture() {
        let jpeg = camera_jpeg();
        let photo = photo("seed-jpeg", &[("x.JPG", &jpeg)]);
        let details = shot_details(&photo).unwrap();
        assert_eq!(details.film_simulation.as_deref(), Some("Classic Chrome"));
        assert!(details.focus.is_some() && details.frame.is_some());
        let thumbnail = make_thumbnail(&photo).unwrap();
        // Turned by the orientation.
        assert!(thumbnail.height > thumbnail.width);
        load_picture(&photo, Size::long_side(100)).unwrap();
    }

    #[test]
    fn the_raf_shows_its_preview() {
        let raf = camera_raf();
        let photo = photo("seed-raf", &[("x.RAF", &raf)]);
        assert!(shot_details(&photo).unwrap().iso.is_some());
        make_thumbnail(&photo).unwrap();
        let picture = load_picture(&photo, Size::long_side(1000)).unwrap();
        assert_eq!(picture.preview, Some(48));
    }

    #[test]
    fn each_view_only_file_gives_a_thumbnail_and_a_picture() {
        let colour = [180, 90, 40];
        let files = [
            ("x.gif", gif(24, 16, &[colour])),
            ("x.png", png(24, 16, colour)),
            ("x.webp", webp(24, 16, colour)),
            ("x.bmp", bmp(24, 16, colour)),
            ("x.ico", ico(&[(24, 16, 32, png(24, 16, colour))])),
            ("x.ico", bitmap_ico()),
        ];
        for (name, file) in files {
            let photo = photo("seed-view-only", &[(name, &file)]);
            make_thumbnail(&photo).unwrap();
            let picture = load_picture(&photo, Size::long_side(1000)).unwrap();
            assert_eq!(picture.full, (24, 16));
        }
    }

    #[test]
    fn the_x_t5_raf_develops() {
        let raf = developable_raf();
        let photo = photo("seed-develop", &[("x.RAF", &raf)]);
        let picture = develop_picture(&photo, Size::long_side(1000), true).unwrap();
        assert!(picture.rgb.width > 0);
    }
}
