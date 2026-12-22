//! Times developing every RAF in a folder at full size, as for a photo with only a RAF zoomed to
//! 100%, once without sharpening and once with it. With an output folder, it also saves the
//! pictures there, to compare with their camera JPEGs at 100%.
//!
//! cargo run --release -p cerno-core --example develop_speed -- <folder> [output folder]

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cerno_core::{Photo, Rgb, Size, develop_picture, scan_folder};
use turbojpeg::{Image, PixelFormat, Subsamp};

/// How many times each raw is developed.
const ROUNDS: usize = 3;

fn main() {
    let mut args = std::env::args_os().skip(1);
    let folder = PathBuf::from(
        args.next()
            .expect("usage: develop_speed <folder> [output folder]"),
    );
    let out = args.next().map(PathBuf::from);
    let photos = scan_folder(&folder).expect("the folder can be read");
    let rafs: Vec<(&Path, &Photo)> = photos.iter().filter_map(|p| Some((p.raf()?, p))).collect();
    if rafs.is_empty() {
        return println!("no RAFs");
    }
    let whole = Size::long_side(u32::MAX);
    for (name, sharpened) in [("soft", false), ("sharp", true)] {
        let mut times: Vec<Duration> = Vec::new();
        for (raf, photo) in &rafs {
            for round in 0..ROUNDS {
                let start = Instant::now();
                let picture = develop_picture(photo, whole, sharpened).expect("the raw develops");
                times.push(start.elapsed());
                if let (0, Some(out)) = (round, &out) {
                    save(out, name, raf, &picture.rgb);
                }
            }
        }
        times.sort();
        println!(
            "{name}: {} raws, median {:?}, from {:?} to {:?}",
            rafs.len(),
            times[times.len() / 2],
            times[0],
            times[times.len() - 1],
        );
    }
}

fn save(out: &Path, kind: &str, raf: &Path, rgb: &Rgb) {
    let image = Image {
        pixels: rgb.pixels.as_slice(),
        width: rgb.width as usize,
        pitch: rgb.width as usize * 3,
        height: rgb.height as usize,
        format: PixelFormat::RGB,
    };
    let jpeg = turbojpeg::compress(image, 95, Subsamp::None).expect("the picture can be saved");
    std::fs::create_dir_all(out).expect("the output folder can be made");
    let mut name = raf.file_stem().expect("a RAF has a name").to_owned();
    name.push(format!(".{kind}.jpg"));
    // Never over a file that is there already: the output folder may hold photos.
    let path = out.join(name);
    let mut file = std::fs::File::create_new(&path).unwrap_or_else(|e| {
        panic!(
            "can't save {}: {e}. Use an empty output folder.",
            path.display()
        )
    });
    std::io::Write::write_all(&mut file, &jpeg).expect("the picture can be saved");
}
