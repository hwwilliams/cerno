//! Writes the files the fuzz tests start from to `corpus/<test>/`, where `cargo fuzz run` looks
//! for them. Run it from the repository's root before a fuzz test's first run:
//! `cargo run --manifest-path fuzz/Cargo.toml --example seeds`.

use std::path::Path;

fn main() {
    let corpus = Path::new(env!("CARGO_MANIFEST_DIR")).join("corpus");
    for (test, name, bytes) in cerno_fuzz::seeds() {
        let dir = corpus.join(test);
        std::fs::create_dir_all(&dir).expect("the corpus folder can be made");
        std::fs::write(dir.join(name), bytes).expect("the seed can be written");
    }
    println!("Wrote the seeds to {}", corpus.display());
}
