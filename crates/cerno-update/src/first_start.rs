//! Tells the first start after an update from the others (D-174).

use std::fs::{self, File, TryLockError};
use std::io::{self, Read, Seek, Write};
use std::path::Path;

use crate::Version;

/// The file in Cerno's state folder that holds the newest version that has run.
const NEWEST_RUN: &str = "newest-version";

/// Whether this is the first start of `current` after an older version ran, as the file in
/// `folder` tells. The file then holds `current`, so each version has one such start. When the
/// file is missing, as at a first install, this is false. An error means the file can't be read or
/// written, so nothing tells whether this is the one.
pub fn first_start_after_update(folder: &Path, current: Version) -> io::Result<bool> {
    fs::create_dir_all(folder)?;
    let file = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(folder.join(NEWEST_RUN))?;
    first_start_in(&file, current)
}

/// Whether this is the first start of `current` after an older version ran, as `file` tells.
fn first_start_in(file: &File, current: Version) -> io::Result<bool> {
    // Of two windows that start together, the one with the lock shows the message.
    match file.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(false),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let first = replace_older(file, current);
    // Closing the file alone doesn't always let go of the lock. A program that another thread is
    // starting holds a copy of the file until it runs, and the lock lasts as long as the copy (#330).
    let _ = file.unlock();
    first
}

/// Writes `current` to `file` when that holds an older version or none. Gives whether it held an
/// older one.
fn replace_older(mut file: &File, current: Version) -> io::Result<bool> {
    // Longer than any version, so a file that holds something else isn't read whole.
    let mut held = Vec::new();
    file.take(100).read_to_end(&mut held)?;
    let last = std::str::from_utf8(&held)
        .ok()
        .and_then(|text| Version::parse(text.trim_end()));
    if last.is_some_and(|last| last >= current) {
        return Ok(false);
    }
    // Written before the rest is cut off, so a full disk leaves the old version to tell from.
    let text = format!("{current}\n");
    file.rewind()?;
    file.write_all(text.as_bytes())?;
    file.set_len(text.len() as u64)?;
    Ok(last.is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// The file in `folder`, once `version` has started there.
    fn after(folder: &Path, version: &str) -> (bool, String) {
        let updated = first_start_after_update(folder, v(version)).unwrap();
        let held = fs::read_to_string(folder.join(NEWEST_RUN)).unwrap();
        (updated, held.trim_end().to_owned())
    }

    #[test]
    fn only_the_first_start_after_an_update_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        // Cerno makes the folder.
        let folder = tmp.path().join("state/cerno");
        for (version, updated, held) in [
            ("0.9.0", false, "0.9.0"), // a first install
            ("0.9.0", false, "0.9.0"),
            ("0.10.0", true, "0.10.0"),
            ("0.10.0", false, "0.10.0"),
            ("0.9.0", false, "0.10.0"), // a downgrade
            ("0.10.0", false, "0.10.0"),
            ("0.10.1", true, "0.10.1"),
            ("1.0.0", true, "1.0.0"), // shorter than the last
            ("1.0.0", false, "1.0.0"),
        ] {
            assert_eq!(after(&folder, version), (updated, held.to_owned()));
        }
    }

    #[test]
    fn a_file_with_something_else_in_it_is_replaced_and_says_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let long = "0".repeat(100_000);
        for held in ["", "\n", "0.1", "nonsense", "\u{0}\u{0}", long.as_str()] {
            fs::write(tmp.path().join(NEWEST_RUN), held).unwrap();
            assert_eq!(after(tmp.path(), "0.2.0"), (false, "0.2.0".to_owned()));
        }
        fs::write(tmp.path().join(NEWEST_RUN), [0xff, 0xfe]).unwrap();
        assert_eq!(after(tmp.path(), "0.2.0"), (false, "0.2.0".to_owned()));
    }

    #[test]
    fn a_file_that_cant_be_kept_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        // A folder where the file goes, and a file where the folder goes.
        fs::create_dir(tmp.path().join(NEWEST_RUN)).unwrap();
        assert!(first_start_after_update(tmp.path(), v("0.2.0")).is_err());
        fs::write(tmp.path().join("file"), "").unwrap();
        assert!(first_start_after_update(&tmp.path().join("file"), v("0.2.0")).is_err());
        // A file that can be read and not written would say it each time.
        let folder = tmp.path().join("read-only");
        assert!(!after(&folder, "0.1.0").0);
        let path = folder.join(NEWEST_RUN);
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        assert!(first_start_after_update(&folder, v("0.2.0")).is_err());
    }

    #[test]
    fn a_window_that_starts_beside_another_leaves_the_message_to_it() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!after(tmp.path(), "0.1.0").0);
        let other = File::open(tmp.path().join(NEWEST_RUN)).unwrap();
        other.try_lock().unwrap();
        assert!(!first_start_after_update(tmp.path(), v("0.2.0")).unwrap());
        other.unlock().unwrap();
        assert!(first_start_after_update(tmp.path(), v("0.2.0")).unwrap());
    }

    #[test]
    fn a_copy_of_the_file_in_a_starting_program_doesnt_keep_the_lock() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(!after(tmp.path(), "0.1.0").0);
        let path = tmp.path().join(NEWEST_RUN);
        let file = File::options().read(true).write(true).open(path).unwrap();
        // Shares the file's lock, as the copy in a program that's starting does.
        let _copy = file.try_clone().unwrap();
        assert!(first_start_in(&file, v("0.2.0")).unwrap());
        drop(file);
        assert_eq!(after(tmp.path(), "0.3.0"), (true, "0.3.0".to_owned()));
    }
}

#[cfg(test)]
mod stress_330 {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    /// The failing test's steps, 5,000 times, while four threads start programs.
    #[test]
    fn stress() {
        let stop = AtomicBool::new(false);
        std::thread::scope(|s| {
            for _ in 0..4 {
                s.spawn(|| {
                    while !stop.load(Ordering::Relaxed) {
                        std::process::Command::new("true").status().unwrap();
                    }
                });
            }
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join(NEWEST_RUN);
            let mut failed = 0;
            for _ in 0..5_000 {
                fs::write(&path, [0xff, 0xfe]).unwrap();
                first_start_after_update(tmp.path(), Version::parse("0.2.0").unwrap()).unwrap();
                failed += usize::from(fs::read(&path).unwrap() != b"0.2.0\n");
            }
            stop.store(true, Ordering::Relaxed);
            println!("== stress: {failed} of 5000 failed");
            assert_eq!(failed, 0);
        });
    }
}
