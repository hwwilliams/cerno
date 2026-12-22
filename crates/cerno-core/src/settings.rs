//! The choices made in Settings, and the file they're kept in (D-114).
//!
//! The file can be edited by hand. A save changes the values in it and leaves the rest as it is:
//! comments, spacing, and keys that Cerno doesn't know. A target or a cache folder that is cleared
//! becomes empty text, so the comments around it stay too. The whole file looks like this:
//!
//! ```toml
//! [marking]
//! go_to_next = true
//!
//! [marking.targets]
//! 1 = { name = "Picks", folder = "./picks" }
//!
//! [viewing]
//! overlay = ["file-name", "exposure"]
//!
//! [cache]
//! limit_mb = 1000
//! folder = "/mnt/ssd/cerno"
//! ```

use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use toml_edit::{Array, DocumentMut, InlineTable, Item, RawString, Table, TableLike, Value};

use crate::cache::DEFAULT_LIMIT;
use crate::file::{self, folder_of, home_folder};

/// How many move targets there are: one for each of the keys 1–9 (D-17).
pub const TARGETS: usize = 9;

/// A megabyte, as the cache's limit counts it.
const MB: u64 = 1_000_000;

/// Where the settings are kept: `settings.toml` in the system's folder for settings (D-114). That
/// is `~/Library/Application Support/cerno` on macOS, and on Linux `$XDG_CONFIG_HOME/cerno`, or
/// `~/.config/cerno` when that isn't set. None when there is no home folder.
pub fn default_path() -> Option<PathBuf> {
    path_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn path_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = if macos {
        home_folder("Library/Application Support", None, var)
    } else {
        home_folder(".config", Some("XDG_CONFIG_HOME"), var)
    }?;
    Some(folder.join("cerno").join("settings.toml"))
}

/// The choices made in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The move targets, for the keys 1–9 in order. One not in use is empty.
    pub targets: [MoveTarget; TARGETS],
    /// Whether marking a photo goes on to the next one (D-18).
    pub go_to_next: bool,
    /// The shot details the overlay shows (D-117).
    pub overlay: BTreeSet<Detail>,
    /// The folder the cache is in. None for the default one (D-115).
    pub cache_folder: Option<PathBuf>,
    /// The cache's size limit, in megabytes (D-55).
    pub cache_limit_mb: u64,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            targets: Default::default(),
            go_to_next: true,
            overlay: BTreeSet::from([Detail::FileName, Detail::Exposure]),
            cache_folder: None,
            cache_limit_mb: DEFAULT_LIMIT / MB,
        }
    }
}

impl Settings {
    /// The cache's size limit, in bytes.
    pub fn cache_limit(&self) -> u64 {
        self.cache_limit_mb.saturating_mul(MB)
    }

    /// The settings in the file at `path`. A value that isn't there has its default, and so has
    /// every value when there's no file. A file that isn't TOML, or that holds a value of the
    /// wrong kind, is an error.
    pub fn load(path: &Path) -> io::Result<Settings> {
        match read(path)? {
            Some((bytes, _)) => Ok(parse(&bytes)?.1),
            None => Ok(Settings::default()),
        }
    }

    /// Saves the settings in the file at `path`, making it and its folder if needed. Every value
    /// is set, so one changed by hand since the last `load` is lost.
    ///
    /// A file that `load` can't use is first copied beside it, with `.bak` after its name. When
    /// that fails, nothing is saved.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(folder_of(path))?;
        let target = file::Target::of(path)?.path;
        let old = read(&target)?;
        let (mut doc, current) = match &old {
            None => (DocumentMut::new(), None),
            Some((_, permissions)) if permissions.readonly() => {
                return Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "the settings file is read-only",
                ));
            }
            Some((bytes, permissions)) => match parse(bytes) {
                Ok((doc, current)) => (doc, Some(current)),
                Err(_) => {
                    let mut copy = path.as_os_str().to_owned();
                    copy.push(".bak");
                    file::replace(copy.as_ref(), Some(permissions), bytes, || Ok(true))?;
                    (DocumentMut::new(), None)
                }
            },
        };
        self.write(&mut doc, &current.unwrap_or_default())?;
        let permissions = old.as_ref().map(|(_, permissions)| permissions);
        file::replace(&target, permissions, doc.to_string().as_bytes(), || {
            Ok(true)
        })?;
        Ok(())
    }

    /// Sets the values in `doc`, which now holds those of `current`.
    fn write(&self, doc: &mut DocumentMut, current: &Settings) -> io::Result<()> {
        let marking = section(doc.as_table_mut(), "marking");
        set(marking, "go_to_next", self.go_to_next);
        if self.targets != current.targets {
            let targets = section(marking, "targets");
            for (i, target) in self.targets.iter().enumerate() {
                let key = (i + 1).to_string();
                if target.is_empty() && !targets.contains_key(&key) {
                    continue;
                }
                let new = || Item::Value(InlineTable::new().into());
                let entry = targets.entry(&key).or_insert_with(new);
                if let Some(entry) = entry.as_table_like_mut() {
                    set(entry, "name", target.name.as_str());
                    set(entry, "folder", target.folder.as_str());
                }
            }
        }

        let viewing = section(doc.as_table_mut(), "viewing");
        let new = || Item::Value(Array::new().into());
        if let Some(shown) = viewing.entry("overlay").or_insert_with(new).as_array_mut() {
            // A name Cerno doesn't know stays: a newer Cerno may have written it.
            keep(shown, |v| {
                detail(v).is_none_or(|d| self.overlay.contains(&d))
            });
            for d in &self.overlay {
                if !shown.iter().any(|v| detail(v) == Some(*d)) {
                    shown.push(d.name());
                }
            }
        }

        let cache = section(doc.as_table_mut(), "cache");
        let limit = i64::try_from(self.cache_limit_mb).unwrap_or(i64::MAX);
        set(cache, "limit_mb", limit);
        let folder = self.cache_folder.as_deref().unwrap_or(Path::new(""));
        let folder = folder.to_str().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "the cache folder's name isn't UTF-8 text, so it can't be saved",
            )
        })?;
        set(cache, "folder", folder);
        Ok(())
    }
}

/// The file at `path` and its permissions, or None when there's no file. Refuses anything but a
/// file, such as a named pipe, which would wait for a writer forever.
fn read(path: &Path) -> io::Result<Option<(Vec<u8>, fs::Permissions)>> {
    let meta = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the settings file isn't a file",
        ));
    }
    Ok(Some((fs::read(path)?, meta.permissions())))
}

/// The document in `bytes`, and the settings it holds.
fn parse(bytes: &[u8]) -> io::Result<(DocumentMut, Settings)> {
    let invalid = |e: String| io::Error::new(io::ErrorKind::InvalidData, e);
    let text = str::from_utf8(bytes).map_err(|e| invalid(e.to_string()))?;
    let doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| invalid(e.to_string()))?;
    let settings = settings_in(&doc).map_err(invalid)?;
    Ok((doc, settings))
}

/// The settings `doc` holds, with the default for each one it leaves out. The error says which
/// value is wrong.
fn settings_in(doc: &DocumentMut) -> Result<Settings, String> {
    let mut settings = Settings::default();
    if let Some(marking) = get(doc.as_table(), "marking", "a table", Item::as_table_like)? {
        if let Some(on) = get(marking, "go_to_next", "true or false", Item::as_bool)? {
            settings.go_to_next = on;
        }
        if let Some(targets) = get(marking, "targets", "a table", Item::as_table_like)? {
            for (key, _) in targets.iter() {
                let slot = key
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| settings.targets.get_mut(n.checked_sub(1)?))
                    .ok_or_else(|| format!("a move target's key is 1 to 9, not {key}"))?;
                if let Some(target) = get(targets, key, "a table", Item::as_table_like)? {
                    let text = |key| get(target, key, "text", Item::as_str);
                    slot.name = text("name")?.unwrap_or_default().to_owned();
                    slot.folder = text("folder")?.unwrap_or_default().to_owned();
                }
            }
        }
    }
    if let Some(viewing) = get(doc.as_table(), "viewing", "a table", Item::as_table_like)?
        && let Some(shown) = get(viewing, "overlay", "a list", Item::as_array)?
    {
        settings.overlay = shown.iter().filter_map(detail).collect();
    }
    if let Some(cache) = get(doc.as_table(), "cache", "a table", Item::as_table_like)? {
        let megabytes = |item: &Item| u64::try_from(item.as_integer()?).ok();
        if let Some(limit) = get(cache, "limit_mb", "a whole number", megabytes)? {
            settings.cache_limit_mb = limit;
        }
        settings.cache_folder = get(cache, "folder", "text", Item::as_str)?
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from);
    }
    Ok(settings)
}

/// The value of `key`, read by `read`, or None when it isn't there. One that `read` can't take is
/// an error, which says that it should be `want`.
fn get<'a, T>(
    table: &'a dyn TableLike,
    key: &str,
    want: &str,
    read: impl FnOnce(&'a Item) -> Option<T>,
) -> Result<Option<T>, String> {
    match table.get(key) {
        None => Ok(None),
        Some(item) => read(item)
            .map(Some)
            .ok_or_else(|| format!("{key} should be {want}")),
    }
}

/// The detail an entry of the overlay's list names.
fn detail(value: &Value) -> Option<Detail> {
    let name = value.as_str()?;
    Detail::ALL.into_iter().find(|d| d.name() == name)
}

/// Drops the entries of `list` that `wanted` says no to, and keeps the comments beside them. TOML
/// has a comment belong to the entry after it, so a dropped entry's comments go to the next one,
/// or to the end of the list.
fn keep(list: &mut Array, wanted: impl Fn(&Value) -> bool) {
    let text = |raw: Option<&RawString>| raw.and_then(RawString::as_str).unwrap_or("").to_owned();
    let join = |comments: &str, rest: &str| {
        let mut joined = comments.trim_end().to_owned();
        // A comment runs to the end of its line, so what follows needs a new one.
        if !joined.is_empty()
            && !rest
                .trim_start_matches([' ', '\t'])
                .starts_with(['\n', '\r', '#'])
        {
            joined.push('\n');
        }
        joined + rest
    };
    let mut comments = String::new();
    let mut i = 0;
    while let Some(entry) = list.get_mut(i) {
        let before = join(&comments, &text(entry.decor().prefix()));
        if wanted(entry) {
            if !comments.is_empty() {
                entry.decor_mut().set_prefix(before);
                comments.clear();
            }
            i += 1;
        } else {
            let around = join(&before, &text(entry.decor().suffix()));
            comments = if around.contains('#') {
                around
            } else {
                String::new()
            };
            list.remove(i);
        }
    }
    if !comments.is_empty() {
        let end = join(&comments, &text(Some(list.trailing())));
        list.set_trailing(end);
    }
}

/// The table `key` in `table`, made if it isn't there.
fn section<'a>(table: &'a mut dyn TableLike, key: &str) -> &'a mut dyn TableLike {
    table
        .entry(key)
        .or_insert_with(|| Item::Table(Table::new()))
        .as_table_like_mut()
        .expect("a section is a table, or reading the file would have failed")
}

/// Sets `key` to `value`, and keeps the comment and the spacing around the old one.
fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(key, Item::Value(value));
        }
    }
}

/// A folder that a number key marks photos to move to (D-17).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveTarget {
    pub name: String,
    /// The folder as written: inside the shoot, such as `./picks`, or a full path (D-41).
    pub folder: String,
}

impl MoveTarget {
    /// Whether the target isn't in use.
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.folder.is_empty()
    }
}

/// A shot detail the overlay can show, in the order they're listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Detail {
    FileName,
    /// RAF+JPG, JPG or RAF.
    FileKind,
    /// Shutter, aperture and ISO.
    Exposure,
    FocalLength,
    Lens,
    FilmSimulation,
    /// Capture date and time.
    CaptureTime,
}

impl Detail {
    pub const ALL: [Detail; 7] = [
        Detail::FileName,
        Detail::FileKind,
        Detail::Exposure,
        Detail::FocalLength,
        Detail::Lens,
        Detail::FilmSimulation,
        Detail::CaptureTime,
    ];

    /// Its name in the settings file.
    fn name(self) -> &'static str {
        match self {
            Detail::FileName => "file-name",
            Detail::FileKind => "file-kind",
            Detail::Exposure => "exposure",
            Detail::FocalLength => "focal-length",
            Detail::Lens => "lens",
            Detail::FilmSimulation => "film-simulation",
            Detail::CaptureTime => "capture-time",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_live_in_the_systems_settings_folder() {
        let vars = |set: &'static [(&str, &str)]| {
            move |name: &str| {
                set.iter()
                    .find(|(n, _)| *n == name)
                    .map(|(_, v)| OsString::from(v))
            }
        };
        let both = vars(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/etc/u")]);
        let at = |path: &str| Some(PathBuf::from(path));
        assert_eq!(
            path_from(false, vars(&[("HOME", "/home/u")])),
            at("/home/u/.config/cerno/settings.toml")
        );
        assert_eq!(path_from(false, both), at("/etc/u/cerno/settings.toml"));
        // macOS has no XDG folders.
        assert_eq!(
            path_from(true, both),
            at("/home/u/Library/Application Support/cerno/settings.toml")
        );
        assert_eq!(path_from(false, vars(&[])), None);
    }

    #[test]
    fn the_defaults_are_the_designs() {
        let settings = Settings::default();
        assert!(settings.targets.iter().all(MoveTarget::is_empty));
        assert!(settings.go_to_next);
        let shown: Vec<Detail> = settings.overlay.iter().copied().collect();
        assert_eq!(shown, [Detail::FileName, Detail::Exposure]);
        assert_eq!(settings.cache_folder, None);
        assert_eq!(settings.cache_limit(), DEFAULT_LIMIT);
    }

    /// Settings with every value unlike its default.
    fn all_changed() -> Settings {
        let mut settings = Settings {
            go_to_next: false,
            overlay: BTreeSet::from([Detail::Lens, Detail::CaptureTime]),
            cache_folder: Some("/mnt/ssd/cerno".into()),
            cache_limit_mb: 2500,
            ..Settings::default()
        };
        settings.targets[0] = target("Picks", "./picks");
        settings.targets[8] = target("Prints \"A3\"", "/photos/été/prints");
        settings
    }

    fn target(name: &str, folder: &str) -> MoveTarget {
        MoveTarget {
            name: name.into(),
            folder: folder.into(),
        }
    }

    /// A temp folder, and the path of a settings file in it that holds `text`.
    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        fs::write(&path, text).unwrap();
        (tmp, path)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn settings_survive_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cerno").join("settings.toml");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        for settings in [all_changed(), Settings::default()] {
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), settings);
        }
        assert_eq!(names(path.parent().unwrap()), ["settings.toml"]);
    }

    #[test]
    fn a_new_file_lists_the_values_to_edit() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        let mut settings = Settings::default();
        settings.targets[0] = target("Picks", "./picks");
        settings.save(&path).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"[marking]
go_to_next = true

[marking.targets]
1 = { name = "Picks", folder = "./picks" }

[viewing]
overlay = ["file-name", "exposure"]

[cache]
limit_mb = 1000
folder = ""
"#
        );
    }

    #[test]
    fn a_save_keeps_what_was_written_by_hand() {
        let (_tmp, path) = file(
            r#"# My settings
[marking]
go_to_next = true # faster

[marking.targets]
# for the album
1 = { name = "Picks", folder = "./picks" }
2 = { name = "Maybe", folder = "./maybe" } # look again

[marking.targets.3]
name = "Prints"

[viewing]
overlay = [
  "file-name", # always
  "sharpness", # from a newer Cerno
  "exposure",
]
crop_dim = 60

[cache]
# the fast SSD
folder = "/mnt/ssd/cerno"
limit_mb = 2_000
"#,
        );
        let mut settings = Settings::load(&path).unwrap();
        settings.go_to_next = false;
        settings.targets[0].folder = "./best".into();
        settings.targets[2].folder = "/prints".into();
        settings.overlay = BTreeSet::from([Detail::FileName, Detail::Lens]);
        settings.cache_folder = Some("/mnt/other".into());
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"# My settings
[marking]
go_to_next = false # faster

[marking.targets]
# for the album
1 = { name = "Picks", folder = "./best" }
2 = { name = "Maybe", folder = "./maybe" } # look again

[marking.targets.3]
name = "Prints"
folder = "/prints"

[viewing]
overlay = [
  "file-name", # always
  "sharpness", "lens", # from a newer Cerno
]
crop_dim = 60

[cache]
# the fast SSD
folder = "/mnt/other"
limit_mb = 2000
"#
        );
    }

    #[test]
    fn a_target_cleared_in_the_middle_leaves_the_others_their_keys() {
        let (_tmp, path) = file("");
        let mut settings = Settings::default();
        for (i, slot) in settings.targets[..3].iter_mut().enumerate() {
            *slot = target(&format!("{i}"), "./x");
        }
        settings.save(&path).unwrap();
        settings.targets[1] = MoveTarget::default();
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn clearing_values_keeps_the_comments_beside_them() {
        let (_tmp, path) = file(
            r#"[marking.targets]
# above 1
1 = { name = "Picks", folder = "./picks" } # beside 1
[viewing]
overlay = [ # first
  "file-name", # name
  # above kind
  "file-kind", "exposure", # exposure
  "lens" # lens
  , "capture-time" # last
]
[cache]
# above folder
folder = "/mnt/ssd" # beside folder
"#,
        );
        let text = fs::read_to_string(&path).unwrap();
        let comments = |text: &str| text.matches('#').count();
        let listed = Settings::load(&path).unwrap().overlay;
        // Every choice of the details the file lists, and one it doesn't.
        for choice in 0..1u32 << Detail::ALL.len() {
            fs::write(&path, &text).unwrap();
            let settings = Settings {
                overlay: Detail::ALL
                    .into_iter()
                    .enumerate()
                    .filter(|(i, d)| {
                        choice & (1 << i) != 0 && (listed.contains(d) || *d == Detail::FocalLength)
                    })
                    .map(|(_, d)| d)
                    .collect(),
                ..Settings::default()
            };
            settings.save(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), settings, "{saved}");
            assert_eq!(comments(&saved), comments(&text), "{saved}");
        }
    }

    #[test]
    fn a_damaged_file_is_an_error_and_is_kept_when_saved_over() {
        for damaged in [
            &b"[marking"[..],
            b"\xff\xfe",
            b"marking = 1",
            b"[marking]\ngo_to_next = 1",
            b"[marking.targets]\n0 = { name = \"a\" }",
            b"[marking.targets]\n10 = { name = \"a\" }",
            b"[marking.targets]\n1 = \"./picks\"",
            b"[viewing]\noverlay = \"file-name\"",
            b"[cache]\nlimit_mb = -1",
            b"[cache]\nfolder = 1",
        ] {
            let (tmp, path) = file("");
            fs::write(&path, damaged).unwrap();
            let shown = String::from_utf8_lossy(damaged);
            let err = Settings::load(&path).expect_err(&shown);
            assert_eq!(err.kind(), io::ErrorKind::InvalidData, "{shown}");
            // Reading it changes nothing.
            assert_eq!(names(tmp.path()), ["settings.toml"]);

            all_changed().save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), all_changed());
            let copy = tmp.path().join("settings.toml.bak");
            assert_eq!(fs::read(&copy).unwrap(), damaged);
            // A later save leaves the copy alone.
            Settings::default().save(&path).unwrap();
            assert_eq!(fs::read(&copy).unwrap(), damaged);
        }
    }

    #[test]
    fn a_damaged_file_that_cant_be_copied_isnt_saved_over() {
        let (tmp, path) = file("[marking");
        // A folder has the copy's name.
        fs::create_dir(tmp.path().join("settings.toml.bak")).unwrap();
        assert!(Settings::default().save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "[marking");
        assert_eq!(names(tmp.path()), ["settings.toml", "settings.toml.bak"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_save_goes_through_a_link_and_keeps_the_permissions() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, real) = file("# mine\n");
        fs::set_permissions(&real, fs::Permissions::from_mode(0o600)).unwrap();
        let link = tmp.path().join("link.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        all_changed().save(&link).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(Settings::load(&real).unwrap(), all_changed());
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o600
        );
    }

    #[test]
    fn a_read_only_file_is_left_alone() {
        let (tmp, path) = file("# mine\n");
        let mut permissions = fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&path, permissions).unwrap();
        let err = all_changed().save(&path).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");
        assert_eq!(names(tmp.path()), ["settings.toml"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_cache_folder_that_isnt_utf8_leaves_the_file_as_it_was() {
        use std::os::unix::ffi::OsStrExt;
        let (tmp, path) = file("# mine\n");
        let folder = std::ffi::OsStr::from_bytes(b"/mnt/caf\xe9");
        let settings = Settings {
            cache_folder: Some(folder.into()),
            ..Settings::default()
        };
        assert!(settings.save(&path).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");
        assert_eq!(names(tmp.path()), ["settings.toml"]);
    }
}
