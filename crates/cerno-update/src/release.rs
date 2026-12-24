//! A release on GitHub as its API describes it, and the files on it for each system.

use serde_json::Value;

use crate::{Error, Version, changes};

/// A published release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The version its tag names.
    pub version: Version,
    /// Its page on GitHub, for a person to read.
    pub page: String,
    /// What changed in it, in Markdown, as `changes::lines` reads it (D-172). Empty when the
    /// release lists no change.
    pub changes: String,
    /// The files on it.
    pub files: Vec<Asset>,
}

/// A file on a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    /// Where the file downloads from.
    pub url: String,
    /// Its size in bytes, as GitHub gives it.
    pub size: u64,
}

/// A system the Release workflow builds Cerno for (D-15, D-79).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum System {
    /// x86_64 Linux, with an AppImage.
    Linux,
    /// An Apple Silicon Mac, with a `.dmg` that holds `Cerno.app`.
    Mac,
}

impl System {
    /// The system this Cerno was built for. None for one that has no release files.
    pub fn current() -> Option<System> {
        if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            Some(System::Linux)
        } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
            Some(System::Mac)
        } else {
            None
        }
    }

    /// The name of the release file for this system at `version`, as the packaging scripts give
    /// it.
    pub fn file_name(self, version: Version) -> String {
        match self {
            System::Linux => format!("Cerno-{version}-x86_64.AppImage"),
            System::Mac => format!("Cerno-{version}-arm64.dmg"),
        }
    }
}

/// The two files a system needs from a release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download<'a> {
    /// The AppImage or the `.dmg`.
    pub file: &'a Asset,
    /// Its signature, from the Release workflow's key (D-135).
    pub signature: &'a Asset,
}

impl Release {
    /// The release GitHub describes in `json`, the answer to a request for one release. A draft
    /// or a pre-release is an error, since neither is offered (D-78).
    pub fn from_json(json: &[u8]) -> Result<Release, Error> {
        let value = serde_json::from_slice(json).map_err(|e| Error::Answer(e.to_string()))?;
        Release::from_value(&value)
    }

    pub(crate) fn from_value(value: &Value) -> Result<Release, Error> {
        let bad = |why: String| Error::Answer(why);
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        if !is_published(value) {
            return Err(bad("the release isn't a published one".into()));
        }
        let tag = text("tag_name").ok_or_else(|| bad("the release has no tag".into()))?;
        let version =
            Version::parse(tag).ok_or_else(|| bad(format!("the tag {tag:?} isn't a version")))?;
        let page = text("html_url").ok_or_else(|| bad("the release has no page".into()))?;
        let files = value
            .get("assets")
            .and_then(Value::as_array)
            .ok_or_else(|| bad("the release has no list of files".into()))?
            .iter()
            .map(|asset| {
                let field = |key: &str| asset.get(key).and_then(Value::as_str).map(str::to_owned);
                Some(Asset {
                    name: field("name")?,
                    url: field("browser_download_url")?,
                    size: asset.get("size")?.as_u64()?,
                })
            })
            .collect::<Option<_>>()
            .ok_or_else(|| bad("a file on the release has no name, address or size".into()))?;
        Ok(Release {
            version,
            page: page.to_owned(),
            changes: changes::of_release(text("body").unwrap_or_default()),
            files,
        })
    }

    /// The release as GitHub would describe it, cut down to what `from_value` reads, so it can be
    /// kept and read back.
    pub(crate) fn to_value(&self) -> Value {
        let assets: Vec<_> = self
            .files
            .iter()
            .map(|file| {
                serde_json::json!({
                    "name": file.name,
                    "browser_download_url": file.url,
                    "size": file.size,
                })
            })
            .collect();
        serde_json::json!({
            "tag_name": format!("v{}", self.version),
            "html_url": self.page,
            "draft": false,
            "prerelease": false,
            "body": self.changes,
            "assets": assets,
        })
    }

    /// The file for `system` and its signature. None when the release lacks either one.
    pub fn download_for(&self, system: System) -> Option<Download<'_>> {
        let name = system.file_name(self.version);
        let signature = format!("{name}.minisig");
        let find = |name: &str| self.files.iter().find(|file| file.name == name);
        Some(Download {
            file: find(&name)?,
            signature: find(&signature)?,
        })
    }
}

/// Whether the release that GitHub describes in `value` is one for everybody: neither a draft nor
/// a pre-release (D-78).
pub(crate) fn is_published(value: &Value) -> bool {
    let unset = |key: &str| value.get(key).and_then(Value::as_bool) == Some(false);
    unset("draft") && unset("prerelease")
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// GitHub's answer for a release of `tag` with files named `files`, cut down to the keys Cerno
    /// reads and a few it doesn't.
    pub(crate) fn release_json(tag: &str, files: &[&str]) -> String {
        let assets = files
            .iter()
            .map(|name| {
                serde_json::json!({
                    "name": name,
                    "size": 1234,
                    "content_type": "application/octet-stream",
                    "browser_download_url": format!("https://example.com/{tag}/{name}"),
                })
            })
            .collect::<Vec<_>>();
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Cerno {tag}"),
            "html_url": format!("https://github.com/hwwilliams/cerno/releases/tag/{tag}"),
            "draft": false,
            "prerelease": false,
            "body": "What changed.",
            "assets": assets,
        })
        .to_string()
    }

    fn changed(json: &str, key: &str, value: Value) -> Vec<u8> {
        let mut release: Value = serde_json::from_str(json).unwrap();
        release[key] = value;
        release.to_string().into_bytes()
    }

    #[test]
    fn a_release_reads_its_version_page_changes_and_files() {
        let json = release_json("v0.2.0", &["Cerno-0.2.0-x86_64.AppImage"]);
        let release = Release::from_json(json.as_bytes()).unwrap();
        assert_eq!(release.version, Version::parse("0.2.0").unwrap());
        assert_eq!(
            release.page,
            "https://github.com/hwwilliams/cerno/releases/tag/v0.2.0"
        );
        assert_eq!(release.changes, "What changed.");
        assert_eq!(
            release.files,
            [Asset {
                name: "Cerno-0.2.0-x86_64.AppImage".into(),
                url: "https://example.com/v0.2.0/Cerno-0.2.0-x86_64.AppImage".into(),
                size: 1234,
            }]
        );
    }

    #[test]
    fn a_release_reads_back_what_it_writes() {
        let names = [
            "Cerno-0.2.0-x86_64.AppImage",
            "Cerno-0.2.0-x86_64.AppImage.minisig",
        ];
        let release = Release::from_json(release_json("v0.2.0", &names).as_bytes()).unwrap();
        assert_eq!(Release::from_value(&release.to_value()).unwrap(), release);
    }

    #[test]
    fn a_release_with_no_notes_lists_no_change() {
        let json = release_json("v0.2.0", &[]);
        for notes in [Value::Null, Value::String(String::new())] {
            let json = changed(&json, "body", notes);
            assert_eq!(Release::from_json(&json).unwrap().changes, "");
        }
    }

    #[test]
    fn drafts_and_pre_releases_are_refused() {
        let json = release_json("v0.2.0", &[]);
        for key in ["draft", "prerelease"] {
            for value in [Value::Bool(true), Value::Null] {
                let json = changed(&json, key, value);
                assert!(matches!(Release::from_json(&json), Err(Error::Answer(_))));
            }
        }
    }

    #[test]
    fn a_tag_that_isnt_a_plain_version_is_refused() {
        for tag in ["v0.2.0-rc.1", "latest", ""] {
            let json = release_json(tag, &[]);
            assert!(matches!(
                Release::from_json(json.as_bytes()),
                Err(Error::Answer(_))
            ));
        }
    }

    #[test]
    fn an_answer_that_isnt_a_release_is_refused() {
        let json = release_json("v0.2.0", &["a"]);
        let mut no_size: Value = serde_json::from_str(&json).unwrap();
        no_size["assets"][0].as_object_mut().unwrap().remove("size");
        for json in [
            b"not json".to_vec(),
            b"[]".to_vec(),
            br#"{"message": "Not Found"}"#.to_vec(),
            changed(&json, "assets", Value::Null),
            changed(&json, "html_url", Value::Null),
            no_size.to_string().into_bytes(),
        ] {
            assert!(matches!(Release::from_json(&json), Err(Error::Answer(_))));
        }
    }

    #[test]
    fn each_system_gets_its_own_file_and_signature() {
        let names = [
            "Cerno-0.2.0-x86_64.AppImage",
            "Cerno-0.2.0-x86_64.AppImage.minisig",
            "Cerno-0.2.0-arm64.dmg",
            "Cerno-0.2.0-arm64.dmg.minisig",
            "Cerno-0.2.0-notices.txt",
        ];
        let release = Release::from_json(release_json("v0.2.0", &names).as_bytes()).unwrap();
        let linux = release.download_for(System::Linux).unwrap();
        assert_eq!(linux.file.name, names[0]);
        assert_eq!(linux.signature.name, names[1]);
        let mac = release.download_for(System::Mac).unwrap();
        assert_eq!(mac.file.name, names[2]);
        assert_eq!(mac.signature.name, names[3]);
    }

    #[test]
    fn a_file_with_no_signature_or_another_version_isnt_offered() {
        for names in [
            &["Cerno-0.2.0-x86_64.AppImage"][..],
            &["Cerno-0.2.0-x86_64.AppImage.minisig"],
            &[
                "Cerno-0.1.0-x86_64.AppImage",
                "Cerno-0.1.0-x86_64.AppImage.minisig",
            ],
            &["Cerno-0.2.0-arm64.dmg", "Cerno-0.2.0-arm64.dmg.minisig"],
        ] {
            let release = Release::from_json(release_json("v0.2.0", names).as_bytes()).unwrap();
            assert_eq!(release.download_for(System::Linux), None, "{names:?}");
        }
    }
}
