//! Times a background scan of a folder tree, for the speed targets in docs/test-plan.md.
//!
//! cargo run --release -p cerno-core --example scan_speed -- <folder>

use std::time::Instant;

use cerno_core::Scan;

fn main() {
    let root = std::env::args_os()
        .nth(1)
        .expect("usage: scan_speed <folder>");
    let start = Instant::now();
    let mut scan = Scan::start(root.into(), || {});
    let (mut first_photos, mut listed) = (None, None);
    while scan.wait() {
        let scanned = scan.scanned();
        if first_photos.is_none() && scanned.tree().is_some_and(|t| t.total_photos() > 0) {
            first_photos = Some(start.elapsed());
        }
        if listed.is_none() && scanned.is_listed() {
            listed = Some(start.elapsed());
        }
    }
    let done = start.elapsed();
    let scanned = scan.scanned();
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
    println!("every folder: {:?}", listed.unwrap_or_default());
    println!("every time:   {done:?}");
}
