//! Times a background scan of a folder tree, for the speed targets in docs/test-plan.md.
//!
//! cargo run --release -p cerno-core --example scan_speed -- <folder>

use std::time::Instant;

use cerno_core::{Scan, Scanned, Update};

fn main() {
    let root = std::env::args_os()
        .nth(1)
        .expect("usage: scan_speed <folder>");
    let start = Instant::now();
    let scan = Scan::start(root.into(), || {});
    let mut scanned = Scanned::default();
    let (mut first_photos, mut last_folder) = (None, None);
    for update in scan.wait() {
        if let Update::Folder(folder) = &update {
            if !folder.photos().is_empty() {
                first_photos.get_or_insert(start.elapsed());
            }
            last_folder = Some(start.elapsed());
        }
        scanned.apply(update);
    }
    let done = start.elapsed();
    if let Some(e) = scanned.error() {
        eprintln!("the scan failed: {e}");
        std::process::exit(1);
    }
    let tree = scanned.tree().expect("a finished scan has a tree");
    println!(
        "{} photos in {} folders",
        tree.total_photos(),
        tree.total_subfolders() + 1
    );
    println!("first photos: {:?}", first_photos.unwrap_or_default());
    println!("every folder: {:?}", last_folder.unwrap_or_default());
    println!("every time:   {done:?}");
}
