//! Tests that kill Cerno partway through a write, as `kill -9` does, and check that no file is left
//! half-written under its own name (#232). Each write runs in a child copy of the test binary, which
//! is killed with SIGKILL after a random delay.
//!
//! A power cut can also lose what the system hasn't written to the disk yet, which a kill can't. So
//! these tests can't check that Cerno syncs its files.

mod clear;
mod settings;
mod sidecars;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Write as _};
use std::os::unix::process::ExitStatusExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

use crate::crash::{child_command, child_folder, no_spawns};
use crate::preview::tests::{camera_jpeg, solid_jpeg};
use crate::scan_tree;

/// How many kills `cargo test` runs of each write.
const FEW: usize = 6;

/// How many kills an ignored test runs of each write, unless `CERNO_KILLS` gives another number.
const MANY: usize = 10_000;

/// The fewest kills whose share that came during the writes is checked. Fewer may all come late by
/// chance.
const SAMPLE: usize = 100;

/// The folder in a kill's temp folder that the write works in.
const RUN: &str = "run";

/// What the child prints on a line of its own just before it starts to write.
const GO: &str = "cerno kill test: go";

/// One kind of write, as these tests run it.
trait Write {
    /// Makes the files the write starts from, in the empty folder `run`.
    fn setup(&self, run: &Path);

    /// Does the writes in `run`, and calls `step` after each one. The run that isn't killed records
    /// the files at each step.
    fn work(&self, run: &Path, step: &mut dyn FnMut());

    /// The contents of `file` as the checks compare them. Cerno writes some things that change from one
    /// run to the next, such as the time a photo went to the trash.
    fn normal(&self, _file: &Path, bytes: Vec<u8>) -> Vec<u8> {
        bytes
    }

    /// What `file` is, when it's something a kill may leave and the run that wasn't killed never had.
    /// None for anything else, which fails the test. A hidden temp file never gets here.
    fn leftover(&self, _run: &Path, _file: &Path) -> Option<&'static str> {
        None
    }

    /// Checks the files in `run` together, once each has passed alone. Panics when they're wrong.
    /// Gives what it found that a kill may leave, such as a pair split between two folders.
    fn check(&self, run: &Path) -> Vec<&'static str>;
}

/// A camera JPEG of a few pixels, for a photo's files.
fn tiny_jpeg() -> Vec<u8> {
    camera_jpeg(&solid_jpeg(8, 8, [90, 120, 150]), Some(1), None, 0)
}

/// Makes the two tests of a write: `$few`, which kills it `FEW` times, and `$many`, an ignored test that
/// kills it `MANY` times, or as many as `CERNO_KILLS` says. `$why` is the reason the second is ignored.
macro_rules! kill_tests {
    ($write:expr, $few:ident, $many:ident, $why:literal) => {
        #[test]
        fn $few() {
            super::kill_often(&$write, module_path!(), stringify!($few), super::FEW);
        }

        #[test]
        #[ignore = $why]
        fn $many() {
            super::kill_often(&$write, module_path!(), stringify!($many), super::many());
        }
    };
}
use kill_tests;

/// Runs `write` in a child copy of the test binary and kills it, `kills` times, and checks the files
/// after each kill. `test` is the name of the test in `module` that calls this, which the child runs
/// too: there it does the writes.
fn kill_often(write: &impl Write, module: &str, test: &str, kills: usize) {
    if let Some(folder) = child_folder() {
        // The test harness has printed the test's name, without a line break.
        println!("\n{GO}");
        io::stdout().flush().unwrap();
        write.work(&folder.join(RUN), &mut || {});
        return;
    }
    let base = base_folder(kills);
    let states = record(write, base.path());
    // How long the writes take in a child, which runs alone.
    let took = {
        let tmp = tempfile::tempdir_in(base.path()).unwrap();
        fs::create_dir(tmp.path().join(RUN)).unwrap();
        write.setup(&tmp.path().join(RUN));
        kill_after(module, test, tmp.path(), None).1
    };
    // Some kills come once the writes have ended, which is also a time a kill can come.
    let window = took * 3 / 2;
    let seed = seed();
    println!("{test}: seed {seed}, {kills} kills within {window:?}");
    let mut random = Random(seed);
    let mut found = BTreeMap::<&str, usize>::new();
    let mut during = 0;
    for n in 0..kills {
        let tmp = tempfile::tempdir_in(base.path()).unwrap();
        let run = tmp.path().join(RUN);
        fs::create_dir(&run).unwrap();
        write.setup(&run);
        let delay = window.mul_f64(random.fraction());
        during += usize::from(kill_after(module, test, tmp.path(), Some(delay)).0);
        let checked = panic::catch_unwind(AssertUnwindSafe(|| {
            let mut left = states.check(write, &run);
            scan_tree(&run).expect("the next scan opens the folder");
            left.extend(write.check(&run));
            left
        }));
        match checked {
            Ok(left) => {
                for what in left {
                    *found.entry(what).or_default() += 1;
                }
            }
            Err(e) => {
                let kept = tmp.keep();
                eprintln!(
                    "{test}: kill {n} failed, after {delay:?}, with seed {seed}. The files are in {}",
                    kept.display()
                );
                panic::resume_unwind(e);
            }
        }
    }
    println!("{test}: {during} of {kills} kills came during the writes");
    for (what, count) in &found {
        println!("{test}: {count} left {what}");
    }
    // Too few would leave the writes untested.
    if kills >= SAMPLE {
        assert!(
            during >= kills / 4,
            "only {during} kills came during the writes"
        );
    }
}

/// How many kills an ignored test runs.
fn many() -> usize {
    std::env::var("CERNO_KILLS").map_or(MANY, |n| n.parse().expect("CERNO_KILLS is a number"))
}

/// The folder the kills' temp folders go in. Many kills write a lot, and `/tmp` may be held in memory,
/// so they go in the workspace's `target/kills`.
fn base_folder(kills: usize) -> TempDir {
    if kills <= FEW {
        return tempfile::tempdir().unwrap();
    }
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/kills");
    fs::create_dir_all(&target).unwrap();
    tempfile::tempdir_in(target).unwrap()
}

/// The seed for the delays: `CERNO_KILL_SEED`, to run the same delays again, or the time.
fn seed() -> u64 {
    match std::env::var("CERNO_KILL_SEED") {
        Ok(seed) => seed.parse().expect("CERNO_KILL_SEED is a number"),
        Err(_) => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64,
    }
}

/// Numbers that look random enough for the delays, and come again from the same seed.
struct Random(u64);

impl Random {
    /// A number from 0 up to 1, without 1.
    fn fraction(&mut self) -> f64 {
        // xorshift64*, which needs a seed that isn't 0.
        let mut x = self.0 | 1;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// Starts the test `test` in `module` in a child, with `folder` as its temp folder, and kills it
/// `delay` after it starts to write, or lets it end without a `delay`. Says whether it was still
/// writing then, and how long it ran after it started to write.
fn kill_after(
    module: &str,
    test: &str,
    folder: &Path,
    delay: Option<Duration>,
) -> (bool, Duration) {
    let stderr = folder.join("stderr");
    let spawning = no_spawns();
    let mut child = child_command(module, test, folder)
        .stdout(Stdio::piped())
        .stderr(fs::File::create(&stderr).unwrap())
        .spawn()
        .unwrap();
    drop(spawning);
    let said = || fs::read_to_string(&stderr).unwrap_or_default();
    // Kept open until the child has ended, which would fail to print the test's result without it.
    let mut out = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while line.trim_end() != GO {
        line.clear();
        if out.read_line(&mut line).unwrap() == 0 {
            let _ = child.wait();
            panic!("the child ended before it started to write: {}", said());
        }
    }
    let start = Instant::now();
    let writing = delay.is_some_and(|delay| {
        thread::sleep(delay);
        // Only this child, by its own process ID. That stays its own until the child is waited for.
        child.try_wait().unwrap().is_none()
    });
    if writing {
        child.kill().unwrap();
    }
    let status = child.wait().unwrap();
    let ran = start.elapsed();
    // It may end by itself between the two.
    let killed = status.signal() == Some(rustix::process::Signal::KILL.as_raw());
    assert!(
        status.success() || writing && killed,
        "the child failed: {}",
        said()
    );
    drop(out);
    (writing, ran)
}

/// The files of a run that wasn't killed, as `files` gives them, at its start and after each step.
struct States(Vec<BTreeMap<PathBuf, Vec<u8>>>);

/// Runs `write` in a folder in `base` without a kill, and gives the states its files passed through.
fn record(write: &impl Write, base: &Path) -> States {
    let tmp = tempfile::tempdir_in(base).unwrap();
    let run = tmp.path().join(RUN);
    fs::create_dir(&run).unwrap();
    write.setup(&run);
    let mut seen = vec![files(write, &run)];
    write.work(&run, &mut || seen.push(files(write, &run)));
    States(seen)
}

impl States {
    /// Checks that each file in `run` is in a state the run that wasn't killed had, or one `write`
    /// says a kill may leave. Gives what was left.
    fn check(&self, write: &impl Write, run: &Path) -> Vec<&'static str> {
        let now = files(write, run);
        let mut left = Vec::new();
        for (path, bytes) in &now {
            if self.allow(path, Some(bytes)) {
                continue;
            }
            if is_temp(path) {
                left.push("a hidden temp file");
                continue;
            }
            match write.leftover(run, &run.join(path)) {
                Some(what) => left.push(what),
                None if self.known(path) => panic!(
                    "{} holds what no write left:\n{}",
                    path.display(),
                    String::from_utf8_lossy(bytes)
                ),
                None => panic!("{} came from nowhere", path.display()),
            }
        }
        for path in self.0.iter().flat_map(BTreeMap::keys) {
            assert!(
                now.contains_key(path) || self.allow(path, None),
                "{} has gone",
                path.display()
            );
        }
        left
    }

    /// Whether the file at `path` held `bytes` at some step, with None for no file.
    fn allow(&self, path: &Path, bytes: Option<&Vec<u8>>) -> bool {
        self.0.iter().any(|files| files.get(path) == bytes)
    }

    /// Whether there was a file at `path` at some step.
    fn known(&self, path: &Path) -> bool {
        self.0.iter().any(|files| files.contains_key(path))
    }
}

/// Whether `path` is the name of a hidden file that a write puts its contents in before the file gets
/// its name. `file::TempFile::name` gives these names.
fn is_temp(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let Some(middle) = (name.strip_prefix(".cerno-")).and_then(|name| name.strip_suffix(".tmp"))
    else {
        return false;
    };
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    middle
        .split_once('-')
        .is_some_and(|(id, n)| digits(id) && digits(n))
}

/// The files in `run` and the folders in it, by their paths in `run`, each as `write` compares it. The
/// path of `run` stands as `<run>` in their contents, since each kill has a folder of its own.
fn files(write: &impl Write, run: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut names = vec![run.to_owned(), fs::canonicalize(run).unwrap()];
    names.dedup();
    let mut found = BTreeMap::new();
    let mut folders = vec![run.to_owned()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).unwrap() {
            let path = entry.unwrap().path();
            // A link to a folder on another disk is followed.
            if fs::metadata(&path).unwrap().is_dir() {
                folders.push(path);
                continue;
            }
            let mut bytes = fs::read(&path).unwrap();
            for name in &names {
                bytes = replaced(&bytes, name.as_os_str().as_encoded_bytes(), b"<run>");
            }
            let path = path.strip_prefix(run).unwrap().to_owned();
            let bytes = write.normal(&path, bytes);
            found.insert(path, bytes);
        }
    }
    found
}

/// `bytes` with each `old` in them replaced by `new`.
fn replaced(bytes: &[u8], old: &[u8], new: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut rest = bytes;
    while let Some(at) = rest.windows(old.len()).position(|part| part == old) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(new);
        rest = &rest[at + old.len()..];
    }
    out.extend_from_slice(rest);
    out
}

#[test]
fn a_temp_file_is_known_by_its_name() {
    assert!(is_temp(Path::new("a/.cerno-123-4.tmp")));
    for name in [
        ".cerno-123.tmp",
        ".cerno--4.tmp",
        ".cerno-1-2-check.tmp",
        "cerno-1-2.tmp",
    ] {
        assert!(!is_temp(Path::new(name)), "{name}");
    }
}

#[test]
fn a_folder_s_name_is_replaced_in_contents() {
    assert_eq!(
        replaced(b"/x/run/a /x/run", b"/x/run", b"<run>"),
        b"<run>/a <run>"
    );
    assert_eq!(replaced(b"", b"/x", b"<run>"), b"");
}
