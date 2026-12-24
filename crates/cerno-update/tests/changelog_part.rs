//! Runs the script that takes a version's part out of the changelog for its release (D-172).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const CHANGELOG: &str = "\
# Changelog

About this page.

## Unreleased

### Added

- Not out yet.

## 0.10.0 – 2027-03-01

### Added

- A tenth thing.

### Fixed

- A crash.

## 0.1.0 – 2027-01-10

### Added

- The first thing.
## 0.0.2
### Added

## 0.0.1
";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs the script for `version` on `CHANGELOG`.
fn part(version: &str) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("CHANGELOG.md");
    std::fs::write(&file, CHANGELOG).unwrap();
    Command::new(repo().join("packaging/release/changelog-part.sh"))
        .arg(version)
        .arg(&file)
        .output()
        .unwrap()
}

#[track_caller]
fn assert_part(version: &str, expected: &str) {
    let output = part(version);
    assert!(output.status.success(), "{version}: {output:?}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), expected);
}

#[track_caller]
fn assert_refused(version: &str, why: &str) {
    let output = part(version);
    assert!(!output.status.success(), "{version}: {output:?}");
    assert!(output.stdout.is_empty(), "{version}: {output:?}");
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains(why), "{version}: {said}");
}

#[test]
fn a_version_gives_its_own_part() {
    let tenth = "### Added\n\n- A tenth thing.\n\n### Fixed\n\n- A crash.\n";
    assert_part("0.10.0", tenth);
    assert_part("0.1.0", "### Added\n\n- The first thing.\n");
}

#[test]
fn a_test_build_has_the_part_of_its_version() {
    assert_part("0.1.0-rc.2", "### Added\n\n- The first thing.\n");
}

#[test]
fn a_version_with_no_heading_is_refused() {
    for version in ["0.2.0", "0.1", "0.1.00", "0.10", "0x1.0"] {
        assert_refused(version, "no heading");
    }
}

#[test]
fn a_version_with_no_change_is_refused() {
    for version in ["0.0.2", "0.0.1"] {
        assert_refused(version, "no change");
    }
}

#[test]
fn the_changelog_starts_with_what_isnt_released() {
    let changelog = std::fs::read_to_string(repo().join("CHANGELOG.md")).unwrap();
    let first = changelog.lines().find(|line| line.starts_with("## "));
    assert_eq!(first, Some("## Unreleased"));
}
