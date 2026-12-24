//! A release newer than this Cerno, with what changed in each version up to it (#184).

use serde_json::{Value, json};

use crate::changes::{self, Changes};
use crate::{Release, Version};

/// The most rows of changes kept for all the versions together.
const MOST_ROWS: usize = 500;

/// A release that's offered as an update, and the versions between this Cerno and it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Newer {
    /// The release that's offered.
    pub release: Release,
    /// The changes in the versions between this Cerno and that one, newest first.
    pub between: Vec<Changes>,
    /// Whether `between` has every such version, as far as Cerno knows. It doesn't when GitHub's
    /// list couldn't be read, or when there are too many changes to keep.
    pub whole: bool,
}

impl Newer {
    /// `release`, offered to a Cerno at `current`, with those of `others` that are between the
    /// two. `whole` says whether `others` has them all.
    pub(crate) fn new(
        release: Release,
        others: Vec<Changes>,
        whole: bool,
        current: Version,
    ) -> Newer {
        let mut between = others;
        between.retain(|other| current < other.version && other.version < release.version);
        between.sort_by_key(|other| std::cmp::Reverse(other.version));
        between.dedup_by_key(|other| other.version);
        let mut rows = changes::rows(&release.changes);
        let fit = between.iter().take_while(|other| {
            rows += changes::rows(&other.text);
            rows <= MOST_ROWS
        });
        let fit = fit.count();
        let whole = whole && fit == between.len();
        between.truncate(fit);
        Newer {
            release,
            between,
            whole,
        }
    }

    /// This, with the changes that `kept`, an earlier check's result, has when this check couldn't
    /// read any between.
    pub fn or_kept(self, kept: &Newer, current: Version) -> Newer {
        if self.whole || !self.between.is_empty() {
            return self;
        }
        let changes = kept.versions().map(|(version, text)| Changes {
            version,
            text: text.to_owned(),
        });
        let whole = kept.whole && kept.release.version == self.release.version;
        Newer::new(self.release, changes.collect(), whole, current)
    }

    /// Reads what `to_json` wrote, for a Cerno at `current`. None when it can't be read, or when
    /// the release isn't newer than `current` any more, such as after an update.
    pub fn from_json(json: &str, current: Version) -> Option<Newer> {
        let value: Value = serde_json::from_str(json).ok()?;
        let release = Release::from_value(value.get("release")?).ok()?;
        if release.version <= current {
            return None;
        }
        let between = value.get("between")?.as_array()?.iter().map(|other| {
            Some(Changes {
                version: Version::parse(other.get("version")?.as_str()?)?,
                text: changes::of_release(other.get("text")?.as_str()?),
            })
        });
        let between = between.collect::<Option<_>>()?;
        let whole = value.get("whole")?.as_bool()?;
        Some(Newer::new(release, between, whole, current))
    }

    /// The release and its changes as text, so they can be kept and read back.
    pub fn to_json(&self) -> String {
        let between = self.between.iter().map(|other| {
            json!({
                "version": other.version.to_string(),
                "text": other.text,
            })
        });
        json!({
            "release": self.release.to_value(),
            "between": between.collect::<Vec<_>>(),
            "whole": self.whole,
        })
        .to_string()
    }

    /// Each version that this Cerno doesn't have, up to the offered one, with its changes. The
    /// newest comes first.
    pub fn versions(&self) -> impl Iterator<Item = (Version, &str)> {
        let offered = (self.release.version, self.release.changes.as_str());
        let between = self.between.iter();
        std::iter::once(offered).chain(between.map(|other| (other.version, other.text.as_str())))
    }
}

/// A release that's offered by itself, for tests.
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

    fn changes(version: &str) -> Changes {
        Changes {
            version: v(version),
            text: "- A change.".into(),
        }
    }

    fn versions(newer: &Newer) -> Vec<String> {
        newer.versions().map(|(v, _)| v.to_string()).collect()
    }

    #[test]
    fn only_the_versions_between_are_kept_newest_first() {
        let others = [
            "0.1.0", "0.0.9", "0.4.0", "0.2.0", "0.10.0", "0.3.0", "0.2.0",
        ];
        let others = others.map(changes).to_vec();
        let newer = Newer::new(release("0.4.0"), others, true, v("0.1.0"));
        assert_eq!(versions(&newer), ["0.4.0", "0.3.0", "0.2.0"]);
        assert!(newer.whole);
    }

    #[test]
    fn it_reads_back_what_it_writes() {
        for whole in [true, false] {
            let others = vec![changes("0.3.0"), changes("0.2.0")];
            let newer = Newer::new(release("0.4.0"), others, whole, v("0.1.0"));
            let read = Newer::from_json(&newer.to_json(), v("0.1.0"));
            assert_eq!(read, Some(newer));
        }
    }

    #[test]
    fn a_check_that_couldnt_read_the_list_keeps_what_an_earlier_one_read() {
        let others = vec![changes("0.3.0"), changes("0.2.0")];
        let kept = Newer::new(release("0.4.0"), others, true, v("0.1.0"));
        let keep = |newer: Newer| newer.or_kept(&kept, v("0.1.0"));
        assert_eq!(keep(release("0.4.0").into()), kept);
        // Something may have come out between the two.
        let later = keep(release("0.5.0").into());
        assert_eq!(versions(&later), ["0.5.0", "0.4.0", "0.3.0", "0.2.0"]);
        assert!(!later.whole);
        // A list that was read counts as it is.
        let read = Newer::new(release("0.4.0"), vec![changes("0.3.0")], true, v("0.1.0"));
        assert_eq!(keep(read.clone()), read);
    }

    #[test]
    fn after_an_update_the_versions_it_brought_are_dropped() {
        let others = vec![changes("0.3.0"), changes("0.2.0")];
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
        for text in ["- x\n".repeat(199), "x".repeat(199 * 80)] {
            let long = |version: &str| Changes {
                version: v(version),
                text: text.clone(),
            };
            let latest = Release {
                changes: text.clone(),
                ..release("0.5.0")
            };
            let others = vec![long("0.2.0"), long("0.3.0"), long("0.4.0")];
            let newer = Newer::new(latest, others, true, v("0.1.0"));
            assert_eq!(versions(&newer), ["0.5.0", "0.4.0"]);
            assert!(!newer.whole);
        }
    }
}
