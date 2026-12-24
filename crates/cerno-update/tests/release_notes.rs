//! Runs the script that writes a release's notes from the changelog (D-172).

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use cerno_update::Release;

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
## 0.0.3 – 2027-01-02

- Fixed after the test build.

## 0.0.3 – 2027-01-01

- In the test build.

## 0.0.2
### Added

## 0.0.1
";

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Runs the script for `version` on `CHANGELOG`.
fn notes(version: &str) -> Output {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("CHANGELOG.md");
    std::fs::write(&file, CHANGELOG).unwrap();
    Command::new(repo().join("packaging/release/notes.sh"))
        .arg(version)
        .arg(&file)
        .output()
        .unwrap()
}

/// Checks that the notes for `version` are the changes `expected`, then the install steps.
#[track_caller]
fn assert_changes(version: &str, expected: &str) {
    let output = notes(version);
    assert!(output.status.success(), "{version}: {output:?}");
    let notes = String::from_utf8(output.stdout).unwrap();
    let steps = std::fs::read_to_string(repo().join("packaging/release-notes.md")).unwrap();
    assert_eq!(notes, format!("{expected}\n{steps}"));
    // The update dialog shows the changes and leaves out the install steps.
    let release = serde_json::json!({
        "tag_name": "v0.1.0", "html_url": "", "draft": false, "prerelease": false,
        "body": notes, "assets": [],
    });
    let release = Release::from_json(release.to_string().as_bytes()).unwrap();
    assert_eq!(release.changes, expected.trim_end());
}

#[track_caller]
fn assert_refused(version: &str, why: &str) {
    let output = notes(version);
    assert!(!output.status.success(), "{version}: {output:?}");
    assert!(output.stdout.is_empty(), "{version}: {output:?}");
    let said = String::from_utf8(output.stderr).unwrap();
    assert!(said.contains(why), "{version}: {said}");
}

#[test]
fn a_version_gives_its_own_changes_and_then_the_install_steps() {
    let tenth = "### Added\n\n- A tenth thing.\n\n### Fixed\n\n- A crash.\n";
    assert_changes("0.10.0", tenth);
    assert_changes("0.1.0", "### Added\n\n- The first thing.\n");
}

#[test]
fn a_test_build_has_the_changes_of_its_version() {
    assert_changes("0.1.0-rc.2", "### Added\n\n- The first thing.\n");
}

#[test]
fn a_version_with_no_heading_is_refused() {
    for version in ["0.2.0", "0.1", "0.1.00", "0.10"] {
        assert_refused(version, "no heading");
    }
}

/// Otherwise the changes under one of them would be missing from the notes.
#[test]
fn a_version_with_two_headings_is_refused() {
    assert_refused("0.0.3", "more than one heading");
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
