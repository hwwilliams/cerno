//! Times making thumbnails for every photo in a folder, for the speed targets in
//! docs/test-plan.md. Each photo is timed from its JPEG's preview, and from its RAF's preview as
//! if it had only a RAF. With an output folder, it also saves the thumbnails there.
//!
//! cargo run --release -p cerno-core --example thumb_speed -- <folder> [output folder]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use cerno_core::{Photo, make_thumbnail, pair, scan_folder};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let folder = PathBuf::from(
        args.next()
            .expect("usage: thumb_speed <folder> [output folder]"),
    );
    let out = args.next().map(PathBuf::from);
    let photos = scan_folder(&folder).expect("the folder can be read");
    let jpegs: Vec<Photo> = photos
        .iter()
        .filter(|p| p.jpg().is_some())
        .cloned()
        .collect();
    // Each RAF on its own, as a photo with no JPEG.
    let rafs: Vec<Photo> = photos
        .iter()
        .filter_map(|p| p.raf())
        .flat_map(|raf| pair([raf.to_owned()]))
        .collect();
    for (name, set) in [("JPEG preview", &jpegs), ("RAF preview", &rafs)] {
        if set.is_empty() {
            continue;
        }
        let mut times: Vec<Duration> = set
            .iter()
            .map(|photo| {
                let start = Instant::now();
                let thumb = make_thumbnail(photo).expect("the thumbnail can be made");
                let took = start.elapsed();
                if let Some(out) = &out {
                    save(out, name, photo, &thumb.jpeg);
                }
                took
            })
            .collect();
        times.sort();
        let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
        let per_second = all_cores(set, threads);
        println!(
            "{name}: {} photos, median {:?} on one thread, {per_second:.0} a second on {threads}",
            set.len(),
            times[times.len() / 2],
        );
    }
}

/// Thumbnails a second, with `threads` threads taking photos from `set` in turn, three times
/// over.
fn all_cores(set: &[Photo], threads: usize) -> f64 {
    let rounds = 3;
    let next = AtomicUsize::new(0);
    let start = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= set.len() * rounds {
                        break;
                    }
                    make_thumbnail(&set[i % set.len()]).expect("the thumbnail can be made");
                }
            });
        }
    });
    (set.len() * rounds) as f64 / start.elapsed().as_secs_f64()
}

fn save(out: &Path, kind: &str, photo: &Photo, jpeg: &[u8]) {
    std::fs::create_dir_all(out).expect("the output folder can be made");
    let suffix = if kind.starts_with("RAF") {
        "raf"
    } else {
        "jpg"
    };
    let mut name = photo.base().to_owned();
    name.push(format!(".{suffix}.jpg"));
    // Never over a file that is there already: the output folder may hold photos.
    let path = out.join(name);
    let mut file = std::fs::File::create_new(&path).unwrap_or_else(|e| {
        panic!(
            "can't save {}: {e}. Use an empty output folder.",
            path.display()
        )
    });
    std::io::Write::write_all(&mut file, jpeg).expect("the thumbnail can be saved");
}
