//! Tests that kill Cerno partway through a write, as `kill -9` does, and check that no file is left
//! half-written under its own name (#232). Each write runs in a child copy of the test binary, which
//! is killed with SIGKILL after a random delay.
//!
//! A power cut can also lose what the system hasn't written to the disk yet, which a kill can't. So
//! these tests can't check that Cerno syncs its files.

mod apply;
mod clear;
mod export;
mod settings;
mod sidecars;
mod start;

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, BufReader, Write as _};
use std::os::unix::process::ExitStatusExt;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::{Child, ExitStatus, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use tempfile::TempDir;

use crate::crash::{child_command, child_folder, no_spawns};
use crate::preview::tests::{camera_jpeg, solid_jpeg};
use crate::scan_tree;

/// How many kills `cargo test` runs of each write.
const FEW: usize = 6;

/// How many kills the ignored tests are run with for the story (#232).
const MANY: usize = 10_000;

/// The fewest kills whose share that came during the writes is checked. Fewer may all come late by
/// chance.
const SAMPLE: usize = 100;

/// The folder in a kill's temp folder that the write works in.
const RUN: &str = "run";

/// The link in a run to a folder on another disk, for a write that needs one.
const DISK: &str = "disk";

/// Where the folder on another disk goes.
const SHM: &str = "/dev/shm";

/// What the child prints on a line of its own just before it starts to write.
const GO: &str = "cerno kill test: go";

/// What the child prints on a line of its own once it has written everything.
const DONE: &str = "cerno kill test: done";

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

    /// Whether each file has to be in a state that the run without a kill passed through. A write whose
    /// files hold the time or the process ID can't be compared that way, and its `check` looks at every
    /// file itself.
    fn compares_states(&self) -> bool {
        true
    }

    /// Whether the write needs a folder on another disk than the run's. It's `run/disk`, a link to a temp
    /// folder in `/dev/shm`, which is held in memory.
    fn other_disk(&self) -> bool {
        false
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
/// kills it as many times as `CERNO_KILLS` says. `$why` is the reason the second is ignored.
macro_rules! kill_tests {
    ($write:expr, $few:ident, $many:ident, $why:literal) => {
        #[test]
        fn $few() {
            super::kill_often(&$write, module_path!(), stringify!($few), super::FEW);
        }

        #[test]
        #[ignore = $why]
        fn $many() {
            if let Some(kills) = super::many() {
                super::kill_often(&$write, module_path!(), stringify!($many), kills);
            }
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
        println!("\n{DONE}");
        io::stdout().flush().unwrap();
        return;
    }
    let base = base_folder(kills);
    if write.other_disk() && !has_other_disk(base.path()) {
        println!("skipped: no folder can be made in {SHM} on another disk than the temp folders");
        return;
    }
    let states = write.compares_states().then(|| record(write, base.path()));
    let window = window().unwrap_or_else(|| {
        // How long the writes take in a child, which runs alone. Some kills come once the writes have
        // ended, which is also a time a kill can come.
        let tmp = tempfile::tempdir_in(base.path()).unwrap();
        let _disk = new_run(write, tmp.path());
        kill_after(module, test, tmp.path(), None).1 * 3 / 2
    });
    let seed = seed();
    let again = format!(
        "CERNO_KILL_SEED={seed} CERNO_KILL_WINDOW={}",
        window.as_micros()
    );
    println!("{test}: {kills} kills, with {again}");
    let mut random = Random::new(seed);
    let mut found = BTreeMap::<&str, usize>::new();
    let mut during = 0;
    for n in 0..kills {
        let tmp = tempfile::tempdir_in(base.path()).unwrap();
        let run = tmp.path().join(RUN);
        let delay = window.mul_f64(random.fraction());
        let mut disk = None;
        let checked = panic::catch_unwind(AssertUnwindSafe(|| {
            disk = new_run(write, tmp.path());
            let writing = kill_after(module, test, tmp.path(), Some(delay)).0;
            let mut left =
                (states.as_ref()).map_or_else(Vec::new, |states| states.check(write, &run));
            scan_tree(&run).expect("the next scan opens the folder");
            left.extend(write.check(&run));
            (writing, left)
        }));
        match checked {
            Ok((writing, left)) => {
                during += usize::from(writing);
                for what in left {
                    *found.entry(what).or_default() += 1;
                }
            }
            Err(e) => {
                let kept = tmp.keep();
                // The kept folder is in it.
                let _ = base.keep();
                let disk = disk.map(TempDir::keep);
                let disk = disk.map_or(String::new(), |disk| {
                    format!(", and those on the other disk in {}", disk.display())
                });
                eprintln!(
                    "{test}: kill {n} failed, {delay:?} after the writes started. Run it again with {again}. The files are in {}{disk}",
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

/// Makes the folder `run` in `tmp`, and the files the write starts from in it. Gives the folder on
/// another disk that `run/disk` links to, when the write needs one.
fn new_run(write: &impl Write, tmp: &Path) -> Option<TempDir> {
    let run = tmp.join(RUN);
    fs::create_dir(&run).unwrap();
    let disk = write.other_disk().then(|| {
        let disk = tempfile::tempdir_in(SHM).unwrap();
        std::os::unix::fs::symlink(disk.path(), run.join(DISK)).unwrap();
        disk
    });
    write.setup(&run);
    disk
}

/// Whether a folder can be made in `/dev/shm`, on another disk than `base`.
fn has_other_disk(base: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let disk = |path: &Path| fs::metadata(path).map(|meta| meta.dev()).ok();
    let made = tempfile::tempdir_in(SHM);
    made.is_ok_and(|shm| disk(shm.path()) != disk(base))
}

/// How many kills an ignored test runs: as many as `CERNO_KILLS` says. Without it, the test is skipped,
/// so that `cargo test -- --ignored` doesn't take an hour.
fn many() -> Option<usize> {
    let kills = std::env::var("CERNO_KILLS").ok();
    if kills.is_none() {
        println!("skipped: set CERNO_KILLS to the number of kills, such as {MANY}");
    }
    kills.map(|n| n.parse().expect("CERNO_KILLS is a number"))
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

/// The seed for the delays: `CERNO_KILL_SEED`, or else the time.
fn seed() -> u64 {
    match std::env::var("CERNO_KILL_SEED") {
        Ok(seed) => seed.parse().expect("CERNO_KILL_SEED is a number"),
        Err(_) => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64,
    }
}

/// The time within which the kills come: `CERNO_KILL_WINDOW` in microseconds, or None to time the
/// writes. With the seed, it gives the same delays again.
fn window() -> Option<Duration> {
    let micros = std::env::var("CERNO_KILL_WINDOW").ok()?;
    Some(Duration::from_micros(
        micros.parse().expect("CERNO_KILL_WINDOW is a number"),
    ))
}

/// Numbers that look random enough for the delays, and come again from the same seed. This is
/// xorshift64*.
struct Random(u64);

impl Random {
    fn new(seed: u64) -> Random {
        // It needs a seed that isn't 0.
        Random(seed | 1)
    }

    /// A number from 0 up to 1, without 1.
    fn fraction(&mut self) -> f64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 11) as f64 / (1u64 << 53) as f64
    }
}

/// The longest a child may take to start writing, and to end once it's killed or done.
const LIMIT: Duration = Duration::from_secs(60);

/// Starts the test `test` in `module` in a child, with `folder` as its temp folder, and kills it
/// `delay` after it starts to write. Without a `delay`, it lets the child end. Says whether the child
/// was still writing at the kill, and how long its writes took.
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
    // A thread reads all the child prints, so the child never waits to print, and notes when each line
    // came.
    let out = BufReader::new(child.stdout.take().unwrap());
    let (send, lines) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in out.lines().map_while(Result::ok) {
            let _ = send.send((line, Instant::now()));
        }
    });
    let next = |until: Instant| loop {
        let left = until.saturating_duration_since(Instant::now());
        match lines.recv_timeout(left) {
            Ok((line, at)) if line == GO || line == DONE => return Some((line, at)),
            Ok(_) => {}
            Err(_) => return None,
        }
    };
    let go = match next(Instant::now() + LIMIT) {
        Some((line, at)) if line == GO => at,
        _ => end(&mut child, &stderr, "the child didn't start to write"),
    };
    let (writing, took) = match delay {
        Some(delay) => {
            thread::sleep((go + delay).saturating_duration_since(Instant::now()));
            let done = next(Instant::now()).is_some();
            // Only this child, by its own process ID. That stays its own until the child is waited for.
            if child.try_wait().unwrap().is_none() {
                child.kill().unwrap();
            }
            (!done, delay)
        }
        None => match next(go + LIMIT) {
            Some((_, at)) => (false, at - go),
            None => end(&mut child, &stderr, "the child didn't finish writing"),
        },
    };
    let status = wait(&mut child, &stderr);
    reader.join().unwrap();
    let killed = status.signal() == Some(rustix::process::Signal::KILL.as_raw());
    if !status.success() && !(delay.is_some() && killed) {
        panic!("the child failed: {}", said(&stderr));
    }
    (writing, took)
}

/// Waits for the child to end, for at most `LIMIT`.
fn wait(child: &mut Child, stderr: &Path) -> ExitStatus {
    let until = Instant::now() + LIMIT;
    loop {
        if let Some(status) = child.try_wait().unwrap() {
            return status;
        }
        if Instant::now() > until {
            end(child, stderr, "the child didn't end");
        }
        thread::sleep(Duration::from_millis(1));
    }
}

/// Kills the child and fails with `why` and what the child said.
fn end(child: &mut Child, stderr: &Path, why: &str) -> ! {
    let _ = child.kill();
    let _ = child.wait();
    panic!("{why} within {LIMIT:?}: {}", said(stderr));
}

/// What the child wrote to its `stderr`.
fn said(stderr: &Path) -> String {
    fs::read_to_string(stderr).unwrap_or_default()
}

/// The files of a run that wasn't killed, as `files` gives them, at its start and after each step.
struct States(Vec<BTreeMap<PathBuf, Vec<u8>>>);

/// Runs `write` in a folder in `base` without a kill, and gives the states its files passed through.
fn record(write: &impl Write, base: &Path) -> States {
    let tmp = tempfile::tempdir_in(base).unwrap();
    let _disk = new_run(write, tmp.path());
    let run = tmp.path().join(RUN);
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
            if let Some(what) = temp(path) {
                left.push(what);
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

/// What `path` is, when it's a hidden temp file or folder, or in one. Such a file holds what a write
/// puts in it before the file gets its name, and such a folder holds a file on its way to be deleted.
/// `file::TempFile::name` gives them their names.
fn temp(path: &Path) -> Option<&'static str> {
    let is_temp = |name: &std::ffi::OsStr| {
        let name = name.to_string_lossy();
        let Some(middle) =
            (name.strip_prefix(".cerno-")).and_then(|name| name.strip_suffix(".tmp"))
        else {
            return false;
        };
        let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
        middle
            .split_once('-')
            .is_some_and(|(id, n)| digits(id) && digits(n))
    };
    let mut names = path.iter().rev();
    if names.next().is_some_and(is_temp) {
        return Some("a hidden temp file or folder");
    }
    names
        .any(is_temp)
        .then_some("a file in a hidden folder, on its way to be deleted")
}

/// What `files` gives for a folder.
const FOLDER: &[u8] = b"<folder>";

/// The files and folders in `run`, by their paths in `run`, each file's contents as `write` compares
/// them. The path of `run` stands as `<run>` in their contents, since each kill has a folder of its own.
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
                found.insert(path.strip_prefix(run).unwrap().to_owned(), FOLDER.to_vec());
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
    assert!(temp(Path::new("a/.cerno-123-4.tmp")).is_some());
    let hidden = temp(Path::new(".cerno-123-4.tmp/a.xmp"));
    assert_eq!(
        hidden,
        Some("a file in a hidden folder, on its way to be deleted")
    );
    for name in [
        ".cerno-123.tmp",
        ".cerno--4.tmp",
        ".cerno-1-2-check.tmp",
        "cerno-1-2.tmp",
    ] {
        assert_eq!(temp(Path::new(name)), None, "{name}");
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
