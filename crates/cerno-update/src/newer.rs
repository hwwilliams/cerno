//! A release newer than this Cerno, with what changed in each version up to it (#184).

use serde_json::{Value, json};

use crate::{Release, Version};

/// The most rows of changes kept for all the versions together, so the window draws them fast.
const MOST_ROWS: usize = 500;

/// About how many characters fit in a row of the update dialog.
const ROW: usize = 60;

/// A release that's offered as an update, and the versions between this Cerno and it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    /// The release that's offered.
    pub release: Release,
    /// The releases between this Cerno and that one, newest first. They're here for their changes,
    /// so they name no files.
    pub between: Vec<Release>,
    /// Whether `between` has every release there is, as far as Cerno knows. It doesn't when
    /// GitHub's list couldn't be read, or when there are too many changes to keep.
    pub whole: bool,
}

impl Newer {
    /// `release`, offered to a Cerno at `current`, with those of `others` that are between the
    /// two. `whole` says whether `others` has them all.
    pub(crate) fn new(
        release: Release,
        others: Vec<Release>,
        whole: bool,
        current: Version,
    ) -> Newer {
        let mut between = others;
        between.retain(|other| current < other.version && other.version < release.version);
        between.sort_by_key(|other| std::cmp::Reverse(other.version));
        between.dedup_by_key(|other| other.version);
        let mut rows = rows(&release);
        let fit = between
            .iter()
            .take_while(|other| {
                rows += self::rows(other);
                rows <= MOST_ROWS
            })
            .count();
        let whole = whole && fit == between.len();
        between.truncate(fit);
        for other in &mut between {
            other.files.clear();
        }
        Newer {
            release,
            between,
            whole,
        }
    }

    /// Reads what `to_json` wrote, for a Cerno at `current`. None when it can't be read, or when
    /// the release isn't newer than `current` any more, such as after an update.
    pub fn from_json(json: &str, current: Version) -> Option<Newer> {
        let value: Value = serde_json::from_str(json).ok()?;
        let release = Release::from_value(value.get("release")?).ok()?;
        if release.version <= current {
            return None;
        }
        let between = value.get("between")?.as_array()?;
        let between = between.iter().map(Release::from_value);
        let between = between.collect::<Result<_, _>>().ok()?;
        let whole = value.get("whole")?.as_bool()?;
        Some(Newer::new(release, between, whole, current))
    }

    /// The release and its changes as text, so they can be kept and read back.
    pub fn to_json(&self) -> String {
        json!({
            "release": self.release.to_value(),
            "between": self.between.iter().map(Release::to_value).collect::<Vec<_>>(),
            "whole": self.whole,
        })
        .to_string()
    }

    /// The offered release and those before it that this Cerno doesn't have, newest first.
    pub fn releases(&self) -> impl Iterator<Item = &Release> {
        std::iter::once(&self.release).chain(&self.between)
    }
}

/// About how many rows the changes in `release` take in the update dialog.
fn rows(release: &Release) -> usize {
    let lines = release.changes.lines();
    lines.map(|line| 1 + line.len() / ROW).sum()
}

/// A release that's offered by itself, for one whose list of releases isn't known.
impl From<Release> for Newer {
    fn from(release: Release) -> Newer {
        Newer {
            release,
            between: Vec::new(),
            whole: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::release::tests::release_json;

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// The release of `version`, with a file.
    fn release(version: &str) -> Release {
        let json = release_json(&format!("v{version}"), &["a"]);
        Release::from_json(json.as_bytes()).unwrap()
    }

    fn versions(newer: &Newer) -> Vec<String> {
        newer.releases().map(|r| r.version.to_string()).collect()
    }

    #[test]
    fn only_the_versions_between_are_kept_newest_first() {
        let others = [
            "0.1.0", "0.0.9", "0.4.0", "0.2.0", "0.10.0", "0.3.0", "0.2.0",
        ];
        let others = others.map(release).to_vec();
        let newer = Newer::new(release("0.4.0"), others, true, v("0.1.0"));
        assert_eq!(versions(&newer), ["0.4.0", "0.3.0", "0.2.0"]);
        assert!(newer.whole);
        assert!(!newer.release.files.is_empty());
        assert!(newer.between.iter().all(|other| other.files.is_empty()));
    }

    #[test]
    fn it_reads_back_what_it_writes() {
        for whole in [true, false] {
            let others = vec![release("0.3.0"), release("0.2.0")];
            let newer = Newer::new(release("0.4.0"), others, whole, v("0.1.0"));
            let read = Newer::from_json(&newer.to_json(), v("0.1.0"));
            assert_eq!(read, Some(newer));
        }
    }

    #[test]
    fn after_an_update_the_versions_it_brought_are_dropped() {
        let others = vec![release("0.3.0"), release("0.2.0")];
        let json = Newer::new(release("0.4.0"), others, true, v("0.1.0")).to_json();
        let read = Newer::from_json(&json, v("0.2.0")).unwrap();
        assert_eq!(versions(&read), ["0.4.0", "0.3.0"]);
        for current in ["0.4.0", "0.5.0"] {
            assert_eq!(Newer::from_json(&json, v(current)), None);
        }
    }

    #[test]
    fn text_that_cant_be_read_gives_none() {
        let lone_release = release("0.4.0").to_value().to_string();
        for json in ["", "{}", "[]", r#"{"release": {}}"#, &lone_release] {
            assert_eq!(Newer::from_json(json, v("0.1.0")), None, "{json}");
        }
    }

    #[test]
    fn too_many_changes_drop_the_oldest_versions() {
        for changes in ["- x\n".repeat(199), "x".repeat(199 * ROW)] {
            let long = |version: &str| Release {
                changes: changes.clone(),
                ..release(version)
            };
            let others = vec![long("0.2.0"), long("0.3.0"), long("0.4.0")];
            let newer = Newer::new(long("0.5.0"), others, true, v("0.1.0"));
            assert_eq!(versions(&newer), ["0.5.0", "0.4.0"]);
            assert!(!newer.whole);
        }
    }
}
