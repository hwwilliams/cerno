//! The choices made in Settings, and the file they're kept in (D-114).
//!
//! The file can be edited by hand. A save changes the values in it and leaves the rest as it is:
//! comments, spacing, and keys that Cerno doesn't know. Only Windows line endings change, to plain
//! ones. A target or a cache folder that is cleared becomes empty text, so the comments around it
//! stay too.
//!
//! The test `a_new_file_lists_the_values_to_edit` holds a whole new file, and the test
//! `settings_come_back_from_the_text_they_are_kept_as` in `recipe.rs` holds a saved recipe's settings.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use log::LevelFilter;
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike, Value};

use crate::cache::{self, DEFAULT_LIMIT};
use crate::file::{self, folder_of};
use crate::folders::cerno_folder;
use crate::recipe::{Recipe, RecipeSettings};
use crate::xmp;

/// How many move targets there are: one for each of the keys 1–9 (D-17).
pub const TARGETS: usize = 9;

/// A megabyte, as the cache's limit counts it.
pub const MB: u64 = 1_000_000;

/// `bytes` in whole megabytes, as the cache's limit is given.
pub fn megabytes(bytes: u64) -> String {
    match bytes {
        1..MB => "less than 1 MB".to_owned(),
        _ => format!("{} MB", bytes / MB),
    }
}

/// How many times a save starts again when the file changes while Cerno saves it.
const TRIES: usize = 3;

/// The JPEG qualities a size preset can have (D-49).
pub const QUALITIES: std::ops::RangeInclusive<u32> = 50..=100;

/// What errors call the file.
const FILE: &str = "the settings file";

/// Where the settings are kept: `settings.toml` in the system's folder for settings (D-114). That
/// is `~/Library/Application Support/cerno` on macOS, and on Linux `$XDG_CONFIG_HOME/cerno`, or
/// `~/.config/cerno` when that isn't set. None when there is no home folder.
pub fn default_path() -> Option<PathBuf> {
    path_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn path_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let mac = "Library/Application Support";
    let folder = cerno_folder(macos, mac, ".config", "XDG_CONFIG_HOME", var)?;
    Some(folder.join("settings.toml"))
}

/// The choices made in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// The move targets, for the keys 1–9 in order. One not in use is empty.
    pub targets: [MoveTarget; TARGETS],
    /// Whether marking a photo goes on to the next one (D-18).
    pub go_to_next: bool,
    /// How dark the outside of a crop shows in crop mode, in percent (D-40). From 0 to 100.
    pub crop_darkness: u8,
    /// Whether the square on the focus point shows when Cerno starts (D-98).
    pub show_focus_point: bool,
    /// Whether a developed raw is sharpened, on screen and at export (D-108).
    pub sharpen_raws: bool,
    /// Whether an edited copy of a frame shows as part of the frame's burst (D-131).
    pub copies_in_bursts: bool,
    /// Whether Cerno keeps which folder is open, and starts on it (D-77).
    pub open_last_folder: bool,
    /// The shot details the overlay shows (D-117).
    pub overlay: BTreeSet<Detail>,
    /// How every shutter speed is written (D-178).
    pub shutter_unit: ShutterUnit,
    /// The size presets export offers, in the order they're listed (D-48).
    pub presets: Vec<Preset>,
    /// The folder export starts with, as written. One that starts with `./` is inside each
    /// photo's own folder, and a full path may start with `~/` (D-45).
    pub export_folder: String,
    /// The pattern export names files by, without the extension (D-46).
    pub name_pattern: String,
    /// The metadata export leaves out of its files (D-12).
    pub remove_metadata: BTreeSet<Metadata>,
    /// The artist name export adds to its files. Empty for none (D-52).
    pub artist: String,
    /// The copyright line export adds to its files. Empty for none (D-52).
    pub copyright: String,
    /// The film recipes, in the order they're listed (D-58).
    pub recipes: Vec<Recipe>,
    /// The folder the cache is in. None for the default one (D-115).
    pub cache_folder: Option<PathBuf>,
    /// The cache's size limit, in megabytes (D-55).
    pub cache_limit_mb: u64,
    /// Whether Cerno asks GitHub for a newer version when it starts (D-134).
    pub check_for_updates: bool,
    /// The level the log keeps Cerno's lines from (D-149). Settings has no control for it, so it's
    /// written to the file only when the file has it or it isn't the default.
    pub log_level: LevelFilter,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings {
            targets: Default::default(),
            go_to_next: true,
            crop_darkness: 60,
            show_focus_point: true,
            sharpen_raws: true,
            copies_in_bursts: false,
            open_last_folder: false,
            overlay: BTreeSet::from([Detail::FileName, Detail::Exposure]),
            shutter_unit: ShutterUnit::S,
            presets: Preset::defaults(),
            export_folder: "./export".to_owned(),
            name_pattern: "{name}_{preset}".to_owned(),
            remove_metadata: BTreeSet::from([Metadata::Gps, Metadata::SerialNumbers]),
            artist: String::new(),
            copyright: String::new(),
            recipes: Vec::new(),
            cache_folder: None,
            cache_limit_mb: DEFAULT_LIMIT / MB,
            check_for_updates: true,
            log_level: LevelFilter::Info,
        }
    }
}

impl Settings {
    /// The folder the cache goes in: the one the settings file names, or else the default one. None
    /// when there is no home folder to hold that.
    pub fn cache_folder_or_default(&self) -> Option<PathBuf> {
        self.cache_folder.clone().or_else(cache::default_folder)
    }

    /// The cache's size limit, in bytes.
    pub fn cache_limit(&self) -> u64 {
        self.cache_limit_mb.saturating_mul(MB)
    }

    /// The settings in the file at `path`. A value that isn't there has its default, and so has
    /// every value when there's no file. A file that isn't TOML, or that holds a value of the
    /// wrong kind, is an error, and so is a link to a file that isn't there.
    pub fn load(path: &Path) -> io::Result<Settings> {
        let mut found = look_once(path);
        if missed(&found) {
            // A save can have the file out of its name for a moment, on a disk that can't swap
            // two files, so this waits for it.
            let _saved = saving();
            found = look(path);
        }
        match found?.1 {
            Some((bytes, _)) => Ok(parse(&bytes)?.1),
            None => Ok(Settings::default()),
        }
    }

    /// Saves the settings in the file at `path`, making it and its folder if needed. Every value
    /// is set, so one changed by hand since the last `load` is lost. `save_changes` keeps those.
    ///
    /// A file that `load` can't use is first copied beside it, with `.bak` after its name. When
    /// that fails, nothing is saved.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        Settings::update(path, self, |settings| settings.clone_from(self))?;
        Ok(())
    }

    /// Why target `i`, counted from 0, can't be used. None when it can, and when it isn't in use.
    /// A target needs no name. `home` is the user's home folder.
    pub fn target_problem(&self, i: usize, home: Option<&Path>) -> Option<TargetProblem> {
        let target = &self.targets[i];
        if target.is_empty() {
            return None;
        }
        let folder = target.folder.as_str();
        if let Some(problem) = folder_problem(folder) {
            return Some(TargetProblem::Folder(problem));
        }
        // A mark holds only the folder (D-41), so nothing would tell the two apart. Compared as
        // paths, since "./picks/" is "./picks" too.
        let path = full_folder(folder, home);
        let same = |other: &usize| full_folder(&self.targets[*other].folder, home) == path;
        (0..TARGETS)
            .find(|other| *other != i && same(other))
            .map(TargetProblem::SameAs)
    }

    /// Why the export folder can't be used. None when it can. `./` alone is each photo's own
    /// folder.
    pub fn export_folder_problem(&self) -> Option<FolderProblem> {
        export_folder_shape(&self.export_folder)
    }

    /// Why the file-name pattern can't be used. None when it can.
    pub fn pattern_problem(&self) -> Option<PatternProblem> {
        name_parts(&self.name_pattern).err()
    }

    /// The recipe whose name a photo with these settings shows, as `Recipe::matching` picks it.
    pub fn recipe_with(&self, settings: &RecipeSettings) -> Option<&Recipe> {
        Recipe::matching(self.recipes.iter(), settings).filter(|recipe| recipe.has_name())
    }

    /// Saves the values that differ from `before` in the file at `path`, as `save` does. Every
    /// other value stays as the file has it, even one changed by hand since `before` was loaded.
    /// When the file can't be used, those come from `before`. Gives the settings saved.
    pub fn save_changes(&self, path: &Path, before: &Settings) -> io::Result<Settings> {
        Settings::update(path, before, |now| self.copy_changes(before, now))
    }

    /// Sets each value in `now` that differs between these settings and `before`. Each part of a
    /// move target counts on its own, and so does each shot detail and each kind of metadata.
    fn copy_changes(&self, before: &Settings, now: &mut Settings) {
        // Taken apart, so that the compiler asks for every new value here.
        let Settings {
            targets,
            go_to_next,
            crop_darkness,
            show_focus_point,
            sharpen_raws,
            copies_in_bursts,
            open_last_folder,
            overlay,
            shutter_unit,
            presets,
            export_folder,
            name_pattern,
            remove_metadata,
            artist,
            copyright,
            recipes,
            cache_folder,
            cache_limit_mb,
            check_for_updates,
            log_level,
        } = self;
        for ((target, before), now) in targets.iter().zip(&before.targets).zip(&mut now.targets) {
            let MoveTarget { name, folder } = target;
            copy_change(name, &before.name, &mut now.name);
            copy_change(folder, &before.folder, &mut now.folder);
        }
        copy_change(go_to_next, &before.go_to_next, &mut now.go_to_next);
        copy_change(crop_darkness, &before.crop_darkness, &mut now.crop_darkness);
        copy_change(
            show_focus_point,
            &before.show_focus_point,
            &mut now.show_focus_point,
        );
        copy_change(sharpen_raws, &before.sharpen_raws, &mut now.sharpen_raws);
        copy_change(
            copies_in_bursts,
            &before.copies_in_bursts,
            &mut now.copies_in_bursts,
        );
        copy_change(
            open_last_folder,
            &before.open_last_folder,
            &mut now.open_last_folder,
        );
        copy_set_changes(overlay, &before.overlay, &mut now.overlay);
        copy_change(shutter_unit, &before.shutter_unit, &mut now.shutter_unit);
        // The list counts as one value, since its presets can be added, removed and moved.
        copy_change(presets, &before.presets, &mut now.presets);
        copy_change(export_folder, &before.export_folder, &mut now.export_folder);
        copy_change(name_pattern, &before.name_pattern, &mut now.name_pattern);
        copy_set_changes(
            remove_metadata,
            &before.remove_metadata,
            &mut now.remove_metadata,
        );
        copy_change(artist, &before.artist, &mut now.artist);
        copy_change(copyright, &before.copyright, &mut now.copyright);
        // One value too, as the presets are.
        copy_change(recipes, &before.recipes, &mut now.recipes);
        copy_change(cache_folder, &before.cache_folder, &mut now.cache_folder);
        copy_change(
            cache_limit_mb,
            &before.cache_limit_mb,
            &mut now.cache_limit_mb,
        );
        copy_change(
            check_for_updates,
            &before.check_for_updates,
            &mut now.check_for_updates,
        );
        copy_change(log_level, &before.log_level, &mut now.log_level);
    }

    /// Makes `change` to the settings in the file at `path`, and saves them as `save` does. Every
    /// other value stays as the file has it, even one changed while Cerno saves. When the file
    /// can't be used, the other values come from `otherwise`. Gives the settings saved.
    fn update(
        path: &Path,
        otherwise: &Settings,
        change: impl Fn(&mut Settings),
    ) -> io::Result<Settings> {
        let _saving = saving();
        for _ in 0..TRIES {
            // Each try, since another app may have put a link there since the last one.
            let (target, old) = look(path)?;
            let mut settings = match &old {
                None => Settings::default(),
                Some((bytes, _)) => match parse(bytes) {
                    Ok((_, settings)) => settings,
                    Err(_) => otherwise.clone(),
                },
            };
            change(&mut settings);
            if settings.save_over(path, &target, old)? {
                return Ok(settings);
            }
        }
        Err(io::Error::other(
            "the settings file kept changing while Cerno saved it",
        ))
    }

    /// One try at a save over `old`, the file as Cerno read it. `false` means the file changed
    /// after that, so nothing was saved. `target` is the file itself, where `path` may be a link.
    fn save_over(&self, path: &Path, target: &Path, old: Found) -> io::Result<bool> {
        let permissions = old.as_ref().map(|(_, permissions)| permissions);
        if permissions.is_some_and(|p| p.readonly()) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the settings file is read-only",
            ));
        }
        let (mut doc, damaged) = match &old {
            None => (DocumentMut::new(), None),
            Some((bytes, _)) => match parse(bytes) {
                Ok((doc, _)) => (doc, None),
                Err(_) => (DocumentMut::new(), Some(bytes)),
            },
        };
        self.write(&mut doc)?;
        if let Some(bytes) = damaged {
            keep_copy(path, bytes, permissions)?;
        }
        fs::create_dir_all(folder_of(target))?;
        let contents = doc.to_string().into_bytes();
        let still_wanted = || Ok(file::read(target, FILE)? == old);
        let Some((_, permissions)) = &old else {
            return file::replace_unless_saved(target, None, &contents, still_wanted);
        };
        // Another app can save the file between that look and the write, so the file that loses
        // its name is looked at again (#615). A link that has the name by now is another app's.
        let is_old = |at: &Path| Ok(!at.is_symlink() && file::read(at, FILE)? == old);
        file::replace_if_old(target, permissions, &contents, still_wanted, is_old)
    }

    /// Sets the values in `doc`.
    fn write(&self, doc: &mut DocumentMut) -> io::Result<()> {
        if self.log_level != LevelFilter::Info || doc.contains_key("log_level") {
            let level = self.log_level.as_str().to_lowercase();
            set(doc.as_table_mut(), "log_level", level);
        }
        let (marking, marking_inline) = section(doc.as_table_mut(), false, "marking");
        set(marking, "go_to_next", self.go_to_next);
        for (i, target) in self.targets.iter().enumerate() {
            let key = (i + 1).to_string();
            let listed = marking
                .get("targets")
                .and_then(Item::as_table_like)
                .is_some_and(|targets| targets.contains_key(&key));
            if target.is_empty() && !listed {
                continue;
            }
            let entry = section(marking, marking_inline, "targets")
                .0
                .entry(&key)
                .or_insert_with(|| toml_edit::value(InlineTable::new()))
                .as_table_like_mut()
                .expect(CHECKED);
            set(entry, "name", target.name.as_str());
            set(entry, "folder", target.folder.as_str());
        }

        let (viewing, viewing_inline) = section(doc.as_table_mut(), false, "viewing");
        set(viewing, "crop_darkness", i64::from(self.crop_darkness));
        set(viewing, "show_focus_point", self.show_focus_point);
        set(viewing, "sharpen_raws", self.sharpen_raws);
        set(viewing, "copies_in_bursts", self.copies_in_bursts);
        set(viewing, "open_last_folder", self.open_last_folder);
        set(viewing, "shutter_unit", self.shutter_unit.key());
        let (overlay, _) = section(viewing, viewing_inline, "overlay");
        write_switches(overlay, &Detail::ALL, Detail::key, &self.overlay);

        // An inline table can't hold a list of tables.
        let (export, inline_export) = section(doc.as_table_mut(), false, "export");
        set(export, "folder", self.export_folder.as_str());
        set(export, "name_pattern", self.name_pattern.as_str());
        write_list(export, "presets", &self.presets, inline_export);

        let (metadata, metadata_inline) = section(doc.as_table_mut(), false, "metadata");
        set(metadata, "artist", self.artist.as_str());
        set(metadata, "copyright", self.copyright.as_str());
        let (remove, _) = section(metadata, metadata_inline, "remove");
        write_switches(remove, &Metadata::ALL, Metadata::key, &self.remove_metadata);

        // An empty list is left out. One written as `recipes = [...]` stays, since it may hold
        // comments.
        if !self.recipes.is_empty() || doc.get("recipes").is_some_and(Item::is_value) {
            write_list(doc.as_table_mut(), "recipes", &self.recipes, false);
        } else {
            doc.remove("recipes");
        }

        let (cache, _) = section(doc.as_table_mut(), false, "cache");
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

        let (about, _) = section(doc.as_table_mut(), false, "about");
        set(about, "check_for_updates", self.check_for_updates);
        Ok(())
    }
}

/// The bytes of a settings file and its permissions, or None when there's no file.
type Found = Option<(Vec<u8>, fs::Permissions)>;

/// Held while a save may have the settings file out of its name.
static SAVING: Mutex<()> = Mutex::new(());

fn saving() -> MutexGuard<'static, ()> {
    // A save that panicked leaves the file whole.
    SAVING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The file that holds the settings at `path`, which may be a link to it, and what it holds.
fn look_once(path: &Path) -> io::Result<(PathBuf, Found)> {
    let target = file::Target::of(path, FILE)?.path;
    let found = file::read(&target, FILE)?;
    Ok((target, found))
}

/// Whether the look found no file with anything in it. On a disk that D-210 describes, a save's
/// empty file can hold the name.
fn missed(found: &io::Result<(PathBuf, Found)>) -> bool {
    !matches!(found, Ok((_, Some((bytes, _)))) if !bytes.is_empty())
}

/// Does what `look_once` does, and first gives the file its name back when a killed Cerno left it in
/// a hidden folder. The caller holds `saving`, so that no save of this Cerno is at work on it.
fn look(path: &Path) -> io::Result<(PathBuf, Found)> {
    let found = look_once(path);
    if missed(&found) && file::bring_back_beside(path)? {
        return look_once(path);
    }
    found
}

/// Sets `now` to `value` when that differs from `before`.
fn copy_change<T: Clone + PartialEq>(value: &T, before: &T, now: &mut T) {
    if value != before {
        now.clone_from(value);
    }
}

/// Adds to `now` each item that `set` has and `before` doesn't, and takes out each one that
/// `before` has and `set` doesn't.
fn copy_set_changes<T: Ord + Copy>(set: &BTreeSet<T>, before: &BTreeSet<T>, now: &mut BTreeSet<T>) {
    for item in set.symmetric_difference(before) {
        if set.contains(item) {
            now.insert(*item);
        } else {
            now.remove(item);
        }
    }
}

/// Copies `bytes`, a damaged settings file, beside the file at `path`. The copy has `.bak` after
/// its name, or `.bak2` and so on when that name is taken, so an older copy is never lost.
fn keep_copy(path: &Path, bytes: &[u8], permissions: Option<&fs::Permissions>) -> io::Result<()> {
    let mut n = 1;
    loop {
        let mut copy = path.as_os_str().to_owned();
        copy.push(".bak");
        if n > 1 {
            copy.push(n.to_string());
        }
        let copy = Path::new(&copy);
        match file::write_new(copy, permissions, bytes) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            result => return result,
        }
        // An earlier try may have made the copy already. A link doesn't count: it may lead to
        // the settings file itself.
        if fs::symlink_metadata(copy)?.is_file() && fs::read(copy)? == bytes {
            return Ok(());
        }
        n += 1;
    }
}

/// The document in `bytes`, and the settings it holds.
fn parse(bytes: &[u8]) -> io::Result<(DocumentMut, Settings)> {
    let invalid = |e: String| io::Error::new(io::ErrorKind::InvalidData, e);
    let text = str::from_utf8(bytes).map_err(|e| invalid(e.to_string()))?;
    let doc: DocumentMut = text
        .parse()
        .map_err(|e: toml_edit::TomlError| invalid(one_line(text, &e)))?;
    let settings = settings_in(&doc).map_err(invalid)?;
    Ok((with_top(text, doc), settings))
}

/// `doc`, which `text` holds, with the comments at the top of the file as its own. As parsed, they
/// belong to the first table, and would go when a save takes that table out.
fn with_top(text: &str, doc: DocumentMut) -> DocumentMut {
    let top = top_comments(text);
    match text[top.len()..].parse::<DocumentMut>() {
        Ok(mut rest) if !top.is_empty() => {
            rest.decor_mut().set_prefix(top);
            rest
        }
        _ => doc,
    }
}

/// The comments that `text` starts with, up to the last blank line before anything else. Those under
/// that line are about what follows them.
fn top_comments(text: &str) -> &str {
    let (mut top, mut read) = (0, 0);
    for line in text.split_inclusive('\n') {
        match line.trim_start().chars().next() {
            None => top = read,
            Some('#') => {}
            Some(_) => break,
        }
        read += line.len();
    }
    &text[..top]
}

/// What's wrong with `text`, and on which line. The error's own words quote the file too, over
/// several lines.
fn one_line(text: &str, e: &toml_edit::TomlError) -> String {
    let why = e.message().lines().collect::<Vec<_>>().join(", ");
    match e.span().and_then(|span| text.get(..span.start)) {
        Some(before) => format!("line {}: {why}", before.matches('\n').count() + 1),
        None => why,
    }
}

/// The settings `doc` holds, with the default for each one it leaves out. The error says which
/// value is wrong.
fn settings_in(doc: &DocumentMut) -> Result<Settings, String> {
    let mut settings = Settings::default();
    let levels = "\"error\", \"warn\", \"info\" or \"debug\"";
    if let Some(level) = get(doc.as_table(), "log_level", levels, |item| {
        // The log library also knows "off" and "trace".
        let level = item.as_str()?.parse::<LevelFilter>().ok()?;
        (LevelFilter::Error..=LevelFilter::Debug)
            .contains(&level)
            .then_some(level)
    })? {
        settings.log_level = level;
    }
    if let Some(marking) = get(doc.as_table(), "marking", "a table", Item::as_table_like)? {
        if let Some(on) = switch(marking, "marking.go_to_next")? {
            settings.go_to_next = on;
        }
        if let Some(targets) = get(marking, "marking.targets", "a table", Item::as_table_like)? {
            for (key, _) in targets.iter() {
                let slot = (1..=TARGETS)
                    .position(|n| n.to_string() == key)
                    .map(|i| &mut settings.targets[i])
                    .ok_or_else(|| format!("a move target's key is 1 to 9, not {key}"))?;
                let path = format!("marking.targets.{key}");
                if let Some(target) = get(targets, &path, "a table", Item::as_table_like)? {
                    let text = |key| get(target, &format!("{path}.{key}"), "text", Item::as_str);
                    slot.name = text("name")?.unwrap_or_default().to_owned();
                    slot.folder = text("folder")?.unwrap_or_default().to_owned();
                }
            }
        }
    }
    if let Some(viewing) = get(doc.as_table(), "viewing", "a table", Item::as_table_like)? {
        let percent = |item: &Item| u8::try_from(item.as_integer()?).ok().filter(|&p| p <= 100);
        let want = "a whole number from 0 to 100";
        if let Some(darkness) = get(viewing, "viewing.crop_darkness", want, percent)? {
            settings.crop_darkness = darkness;
        }
        if let Some(on) = switch(viewing, "viewing.show_focus_point")? {
            settings.show_focus_point = on;
        }
        if let Some(on) = switch(viewing, "viewing.sharpen_raws")? {
            settings.sharpen_raws = on;
        }
        if let Some(on) = switch(viewing, "viewing.copies_in_bursts")? {
            settings.copies_in_bursts = on;
        }
        if let Some(on) = switch(viewing, "viewing.open_last_folder")? {
            settings.open_last_folder = on;
        }
        let units = "\"s\", \"sec\" or \"quote\"";
        if let Some(unit) = get(viewing, "viewing.shutter_unit", units, |item| {
            ShutterUnit::from_key(item.as_str()?)
        })? {
            settings.shutter_unit = unit;
        }
        if let Some(overlay) = get(viewing, "viewing.overlay", "a table", Item::as_table_like)? {
            let (all, key) = (&Detail::ALL, Detail::key);
            read_switches(overlay, "viewing.overlay", all, key, &mut settings.overlay)?;
        }
    }
    if let Some(export) = get(doc.as_table(), "export", "a table", Item::as_table_like)? {
        let text = |key: &str| get(export, &format!("export.{key}"), "text", Item::as_str);
        if let Some(folder) = text("folder")? {
            folder.clone_into(&mut settings.export_folder);
        }
        if let Some(pattern) = text("name_pattern")? {
            pattern.clone_into(&mut settings.name_pattern);
        }
        if let Some(presets) = export.get("presets") {
            settings.presets = list_in(presets, "export.presets")?;
        }
    }
    if let Some(metadata) = get(doc.as_table(), "metadata", "a table", Item::as_table_like)? {
        let text = |key: &str| get(metadata, &format!("metadata.{key}"), "text", Item::as_str);
        if let Some(artist) = text("artist")? {
            artist.clone_into(&mut settings.artist);
        }
        if let Some(copyright) = text("copyright")? {
            copyright.clone_into(&mut settings.copyright);
        }
        if let Some(remove) = get(metadata, "metadata.remove", "a table", Item::as_table_like)? {
            let (all, key) = (&Metadata::ALL, Metadata::key);
            read_switches(
                remove,
                "metadata.remove",
                all,
                key,
                &mut settings.remove_metadata,
            )?;
        }
    }
    if let Some(recipes) = doc.get("recipes") {
        settings.recipes = list_in(recipes, "recipes")?;
    }
    if let Some(cache) = get(doc.as_table(), "cache", "a table", Item::as_table_like)? {
        let megabytes = |item: &Item| u64::try_from(item.as_integer()?).ok();
        if let Some(limit) = get(cache, "cache.limit_mb", "a whole number", megabytes)? {
            settings.cache_limit_mb = limit;
        }
        settings.cache_folder = get(cache, "cache.folder", "text", Item::as_str)?
            .filter(|folder| !folder.is_empty())
            .map(PathBuf::from);
    }
    if let Some(about) = get(doc.as_table(), "about", "a table", Item::as_table_like)?
        && let Some(on) = switch(about, "about.check_for_updates")?
    {
        settings.check_for_updates = on;
    }
    Ok(settings)
}

/// The value at `path`, such as `cache.folder`, read by `read`, or None when it isn't there.
/// `table` is the one that holds its last key. A value that `read` can't take is an error, which
/// says that it should be `want`.
pub(crate) fn get<'a, T>(
    table: &'a dyn TableLike,
    path: &str,
    want: &str,
    read: impl FnOnce(&'a Item) -> Option<T>,
) -> Result<Option<T>, String> {
    let key = path.rsplit('.').next().unwrap_or(path);
    match table.get(key) {
        None => Ok(None),
        Some(item) => read(item)
            .map(Some)
            .ok_or_else(|| format!("{path} should be {want}")),
    }
}

/// The setting at `path` that's on or off, as `get` reads it.
fn switch(table: &dyn TableLike, path: &str) -> Result<Option<bool>, String> {
    get(table, path, "true or false", Item::as_bool)
}

/// What a list of tables in the file holds, such as the size presets. Each has a name.
pub(crate) trait Listed: Sized {
    /// What `table` holds. `path` is the table's own, such as `export.presets[1]`.
    fn read(table: &dyn TableLike, path: &str) -> Result<Self, String>;

    /// Sets its values in `table`.
    fn write(&self, table: &mut dyn TableLike);

    fn name(&self) -> &str;

    /// Whether every value but the name is the same.
    fn has_values_of(&self, other: &Self) -> bool;
}

/// What the list of tables in `item` holds. `path` is the list's own.
fn list_in<T: Listed>(item: &Item, path: &str) -> Result<Vec<T>, String> {
    let tables: Option<Vec<&dyn TableLike>> = match item.as_array_of_tables() {
        Some(tables) => Some(tables.iter().map(|t| t as _).collect()),
        None => item.as_array().and_then(|values| {
            let tables = values.iter();
            tables.map(|v| Some(v.as_inline_table()? as _)).collect()
        }),
    };
    let tables = tables.ok_or_else(|| format!("{path} should be a list of tables"))?;
    (1..)
        .zip(tables)
        .map(|(n, table)| T::read(table, &format!("{path}[{n}]")))
        .collect()
}

/// The whole number at `path`, as `get` reads it, or 0 when it isn't there. `most` is the
/// largest that `T` holds.
fn whole_number<T: TryFrom<i64> + Default>(
    table: &dyn TableLike,
    path: &str,
    most: u64,
) -> Result<T, String> {
    let whole = |item: &Item| T::try_from(item.as_integer()?).ok();
    let want = format!("a whole number from 0 to {most}");
    get(table, path, &want, whole).map(Option::unwrap_or_default)
}

/// Writes `list` as `key` in `parent`. `inline` says that `parent` is an inline table.
///
/// Each item takes an entry already there, as `match_entries` picks it, and keeps its
/// comments, also when it has moved.
fn write_list<T: Listed>(parent: &mut dyn TableLike, key: &str, list: &[T], inline: bool) {
    let slot = parent.entry(key).or_insert(Item::None);
    let old = std::mem::take(slot);
    let was_tables = old.is_array_of_tables();
    let at_list = old.as_array().map_or_else(String::new, |values| {
        let after = values.decor().suffix().and_then(|space| space.as_str());
        comment_lines(values.trailing().as_str()) + &comment_lines(after)
    });
    // A list written on one line stays so, unless it's empty.
    let one_line = inline || old.as_array().is_some_and(|values| !values.is_empty());
    *slot = if one_line {
        let values = match old {
            Item::Value(Value::Array(values)) => values,
            _ => toml_edit::Array::new(),
        };
        toml_edit::value(list_on_one_line(values, list))
    } else if list.is_empty() {
        match old {
            // Kept, with any comments in it.
            Item::Value(Value::Array(values)) => toml_edit::value(values),
            // A list of tables with none in it would leave nothing in the file.
            _ => toml_edit::value(toml_edit::Array::new()),
        }
    } else {
        let tables = old.into_array_of_tables().unwrap_or_default();
        Item::ArrayOfTables(list_of_tables(tables, list))
    };
    if was_tables == slot.is_array_of_tables() {
        return;
    }
    // The key keeps the space around it from what it was. `presets = []` needs that space, and
    // the header of a list of tables has none, so a key that changes kind loses it. The comments
    // at an empty list go above the first item.
    let above = parent
        .key_mut(key)
        .map(|mut key| std::mem::take(key.leaf_decor_mut()));
    let above = above.as_ref().and_then(|decor| decor.prefix()?.as_str());
    let comments = comment_lines(above) + &at_list;
    if let Some(tables) = parent.get_mut(key)
        && let Some(first) = tables.as_array_of_tables_mut().and_then(|t| t.get_mut(0))
        && !comments.is_empty()
    {
        first.decor_mut().set_prefix(format!("\n{comments}"));
    }
}

/// The comments in `space`, the text between two parts of the file, each on a line of its own.
fn comment_lines(space: Option<&str>) -> String {
    let lines = space.unwrap_or_default().lines().map(str::trim);
    let comments = lines.filter(|line| line.starts_with('#'));
    comments.map(|line| format!("{line}\n")).collect()
}

/// `list` as a list on one line, from `values`, the one already there. The list may run
/// over several lines in the file, with comments.
fn list_on_one_line<T: Listed>(mut values: toml_edit::Array, list: &[T]) -> toml_edit::Array {
    // Cleared, so that the list keeps the space and comma at its end.
    let mut old: Vec<Option<Value>> = values.iter().cloned().map(Some).collect();
    values.clear();
    let tables = old
        .iter()
        .map(|v| Some(v.as_ref()?.as_inline_table()? as _));
    let taken = match_entries(tables, list);

    // The space before each value starts with the end of the line before it, which may hold a
    // comment on the value before it, or on the list's `[`. The rest is the value's own.
    let (mut ends, own): (Vec<_>, Vec<String>) = old
        .iter()
        .map(|v| split_line_end(v.as_ref().and_then(|v| v.decor().prefix()?.as_str())))
        .unzip();
    let (last_end, rest) = split_line_end(values.trailing().as_str());
    ends.push(last_end);
    let opening = std::mem::take(&mut ends[0]);
    // So `ends[j]` is the end of value `j`'s line.
    ends.remove(0);
    let several_lines = own.iter().any(|space| space.contains('\n'));
    let indent = own.iter().find_map(|space| space.rsplit_once('\n'));
    let next_line = format!("\n{}", indent.map_or("  ", |(_, indent)| indent));
    // What each place keeps when the value there moves.
    let places: Vec<String> = own.iter().map(|space| bare_space(space)).collect();

    let mut line_end = opening;
    for (i, (item, j)) in list.iter().zip(taken).enumerate() {
        let mut value = j.and_then(|j| old[j].take());
        let value_own = j.map_or("", |j| own[j].as_str());
        // Comments above a value move with it. Without them, the space stays in its place.
        let mut space = if value_own.contains('#') {
            value_own.to_owned()
        } else if let Some(place) = places.get(i) {
            place.clone()
        } else if several_lines {
            next_line.clone()
        } else {
            (if i == 0 { "" } else { " " }).to_owned()
        };
        // A comment runs to the end of its line.
        if !line_end.is_empty() && !space.contains('\n') {
            space.clone_from(&next_line);
        }
        let value = value.get_or_insert_with(|| Value::InlineTable(InlineTable::new()));
        value.decor_mut().set_prefix(format!("{line_end}{space}"));
        line_end = j.map(|j| std::mem::take(&mut ends[j])).unwrap_or_default();
        item.write(value.as_inline_table_mut().expect(CHECKED));
        // Pushed as it is, so that it keeps its comments.
        values.push_formatted(value.clone());
    }
    let rest = if !line_end.is_empty() && !rest.contains('\n') {
        format!("\n{rest}")
    } else {
        rest
    };
    values.set_trailing(format!("{line_end}{rest}"));
    values
}

/// `space` split at its first line's end, when that line has a comment: the comment, and the
/// rest. Otherwise nothing, and all of it.
fn split_line_end(space: Option<&str>) -> (String, String) {
    let space = space.unwrap_or_default();
    match space.split_once('\n') {
        Some((first, _)) if first.contains('#') => {
            (first.to_owned(), space[first.len()..].to_owned())
        }
        _ => (String::new(), space.to_owned()),
    }
}

/// `list` as a list of tables, from `tables`, the one already there.
fn list_of_tables<T: Listed>(
    tables: toml_edit::ArrayOfTables,
    list: &[T],
) -> toml_edit::ArrayOfTables {
    let old: Vec<Table> = tables.into_iter().collect();
    let taken = match_entries(old.iter().map(|t| Some(t as _)), list);
    let kept = take_entries(old, &taken);
    // The file lists tables by their place in it, so the tables kept swap places too. A new one
    // shares the place of the one before it, or of the first, and follows it in the list.
    let mut places: Vec<isize> = kept.iter().flatten().filter_map(Table::position).collect();
    places.sort_unstable();
    let mut place = places.first().copied();
    let mut places = places.into_iter();
    let mut tables = toml_edit::ArrayOfTables::new();
    for (item, kept) in list.iter().zip(kept) {
        let mut table = kept.unwrap_or_default();
        if table.position().is_some() {
            place = places.next();
        }
        place_table(&mut table, place);
        item.write(&mut table);
        tables.push(table);
    }
    tables
}

/// Puts `table` at `place` in the file, with the tables in it right after it. Cerno writes none there,
/// but the file may have some added by hand, and a header belongs to the last item above it.
fn place_table(table: &mut Table, place: Option<isize>) {
    table.set_position(place);
    for (_, item) in table.iter_mut() {
        if let Some(inner) = item.as_table_mut() {
            place_table(inner, place);
        } else if let Some(list) = item.as_array_of_tables_mut() {
            list.iter_mut().for_each(|inner| place_table(inner, place));
        }
    }
}

/// The entry of `old` that each item takes, given where `match_entries` found it.
fn take_entries<T>(old: Vec<T>, taken: &[Option<usize>]) -> Vec<Option<T>> {
    let mut old: Vec<Option<T>> = old.into_iter().map(Some).collect();
    taken
        .iter()
        .map(|j| j.and_then(|j| old[j].take()))
        .collect()
}

/// The space before a value, without the lines of comments in it.
fn bare_space(space: &str) -> String {
    match space.rsplit_once('\n') {
        Some((_, last)) if space.contains('#') => format!("\n{last}"),
        _ => space.to_owned(),
    }
}

/// Which of the entries already there each item of `list` takes, by place. `old` has the entries,
/// each read as a table. An item takes the first entry left with its name and its other values, or
/// else the first with its name. A renamed one then takes the first entry left with all its other
/// values, and otherwise the first entry left.
fn match_entries<'a, T: Listed>(
    old: impl Iterator<Item = Option<&'a dyn TableLike>>,
    list: &[T],
) -> Vec<Option<usize>> {
    // `list_in` reported any error already, so no one sees this path.
    let old: Vec<Option<T>> = old.map(|table| T::read(table?, "").ok()).collect();
    let mut left = vec![true; old.len()];
    let mut taken = vec![None; list.len()];
    let tests: [fn(&T, &T) -> bool; 4] = [
        |a, b| a.name() == b.name() && a.has_values_of(b),
        |a, b| a.name() == b.name(),
        |a, b| a.has_values_of(b),
        |_, _| true,
    ];
    for same in tests {
        for (item, taken) in list.iter().zip(&mut taken) {
            if taken.is_some() {
                continue;
            }
            let fits = |j: &usize| left[*j] && old[*j].as_ref().is_some_and(|o| same(o, item));
            *taken = (0..old.len()).find(fits);
            if let Some(j) = *taken {
                left[j] = false;
            }
        }
    }
    taken
}

/// Reads a table of switches, one for each of `all`, into `set`. `key` names each one in the
/// table, and `path` is the table's own. A switch that isn't there leaves `set` as it is.
fn read_switches<T: Ord + Copy>(
    table: &dyn TableLike,
    path: &str,
    all: &[T],
    key: fn(T) -> &'static str,
    set: &mut BTreeSet<T>,
) -> Result<(), String> {
    for item in all {
        match switch(table, &format!("{path}.{}", key(*item)))? {
            Some(true) => set.insert(*item),
            Some(false) => set.remove(item),
            None => continue,
        };
    }
    Ok(())
}

/// Writes a switch in `table` for each of `all`, on when `on` has it. `key` names each one.
fn write_switches<T: Ord + Copy>(
    table: &mut dyn TableLike,
    all: &[T],
    key: fn(T) -> &'static str,
    on: &BTreeSet<T>,
) {
    for item in all {
        set(table, key(*item), on.contains(item));
    }
}

/// Why a save can count on each table being one: `parse` read the file, or it's a new one.
const CHECKED: &str = "a table, or `parse` would have failed";

/// The table `key` in `parent`, made if it isn't there. A new one in an inline table is inline too,
/// since an inline table can't hold a table with a header. Elsewhere a new one gets a header of its
/// own only when it holds more than other tables.
fn section<'a>(
    parent: &'a mut dyn TableLike,
    inline: bool,
    key: &str,
) -> (&'a mut dyn TableLike, bool) {
    let item = parent.entry(key).or_insert_with(|| {
        if inline {
            toml_edit::value(InlineTable::new())
        } else {
            let mut table = Table::new();
            table.set_implicit(true);
            Item::Table(table)
        }
    });
    let inline = item.is_inline_table();
    (item.as_table_like_mut().expect(CHECKED), inline)
}

/// Sets `key` to `value`, and keeps the comment and the spacing around the old one.
pub(crate) fn set(table: &mut dyn TableLike, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    match table.get_mut(key).and_then(Item::as_value_mut) {
        Some(old) => {
            *value.decor_mut() = old.decor().clone();
            *old = value;
        }
        None => {
            table.insert(key, toml_edit::value(value));
        }
    }
}

/// A folder that a number key marks photos to move to (D-17).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MoveTarget {
    pub name: String,
    /// The folder as written: inside the shoot, such as `./picks`, or a full path, which
    /// may start with `~/` (D-41).
    pub folder: String,
}

impl MoveTarget {
    /// Whether the target isn't in use.
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.folder.is_empty()
    }
}

/// The path of a move folder, with a `~/` at its start written out as `home`, the user's home folder.
pub fn full_folder<'a>(folder: &'a str, home: Option<&Path>) -> Cow<'a, Path> {
    match (folder.strip_prefix("~/"), home) {
        // A second `/` would make what's joined a full path of its own.
        (Some(rest), Some(home)) => home.join(rest.trim_start_matches('/')).into(),
        _ => Path::new(folder).into(),
    }
}

/// Why photos can't be moved to `folder`, whichever target has it. A mark in a sidecar may name one
/// that Settings never had.
pub(crate) fn folder_problem(folder: &str) -> Option<FolderProblem> {
    let shape = folder_shape(folder, false);
    if shape != Some(FolderProblem::Empty) && !xmp::can_hold(folder) {
        return Some(FolderProblem::NotText);
    }
    shape
}

/// What's wrong with the way `folder` is written as the export folder. `./` alone is each photo's own
/// folder.
pub fn export_folder_shape(folder: &str) -> Option<FolderProblem> {
    folder_shape(folder, true)
}

/// What's wrong with the way `folder` is written, as a move target or the export folder has it.
/// `own_folder` says whether `./` alone may name the photo's own folder.
fn folder_shape(folder: &str, own_folder: bool) -> Option<FolderProblem> {
    if folder.trim().is_empty() {
        return Some(FolderProblem::Empty);
    }
    if folder.contains([char::REPLACEMENT_CHARACTER, '\0']) {
        return Some(FolderProblem::NotText);
    }
    if let Some(inside) = folder.strip_prefix("./") {
        let mut parts = Path::new(inside).components();
        let names = parts
            .clone()
            .any(|part| matches!(part, Component::Normal(_)));
        if !(names || own_folder) || parts.any(|part| part == Component::ParentDir) {
            return Some(FolderProblem::NotInside);
        }
    } else if !folder.starts_with("~/") && !Path::new(folder).is_absolute() {
        return Some(FolderProblem::NotFull);
    }
    None
}

/// The parts of an export file-name pattern, in order (D-46). Text between tags is one part.
pub fn name_parts(pattern: &str) -> Result<Vec<NamePart<'_>>, PatternProblem> {
    if pattern.trim().is_empty() {
        return Err(PatternProblem::Empty);
    }
    if let Some(c) = not_in_file_names(pattern) {
        return Err(PatternProblem::Character(c));
    }
    let unknown = |text: String| Err(PatternProblem::Unknown(text));
    let mut parts = Vec::new();
    for (i, piece) in pattern.split('{').enumerate() {
        // Each piece after the first starts with a tag, which runs to the first `}`.
        let text = if i == 0 {
            piece
        } else {
            let Some((tag, after)) = piece.split_once('}') else {
                return unknown(format!("{{{piece}"));
            };
            let Some(tag) = NameTag::ALL.into_iter().find(|t| t.key() == tag) else {
                return unknown(format!("{{{tag}}}"));
            };
            parts.push(NamePart::Tag(tag));
            after
        };
        if text.contains('}') {
            return unknown("}".to_owned());
        }
        if !text.is_empty() {
            parts.push(NamePart::Text(text));
        }
    }
    Ok(parts)
}

/// The first character in `text` that a file name can't hold.
fn not_in_file_names(text: &str) -> Option<char> {
    text.chars().find(|c| matches!(c, '/' | '\0'))
}

/// A part of an export file-name pattern.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamePart<'a> {
    /// Text, written as it is.
    Text(&'a str),
    /// A tag in braces, which export fills in.
    Tag(NameTag),
}

/// What an export file-name pattern can hold in braces (D-46).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NameTag {
    /// `{name}`
    Name,
    /// `{preset}`
    Preset,
    /// `{date}`
    Date,
    /// `{n}`
    N,
}

impl NameTag {
    pub const ALL: [NameTag; 4] = [NameTag::Name, NameTag::Preset, NameTag::Date, NameTag::N];

    /// What the pattern has in braces for it.
    pub fn key(self) -> &'static str {
        match self {
            NameTag::Name => "name",
            NameTag::Preset => "preset",
            NameTag::Date => "date",
            NameTag::N => "n",
        }
    }
}

/// Why a move target can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TargetProblem {
    /// Its folder can't be used.
    Folder(FolderProblem),
    /// This other target has the same folder. Counted from 0.
    SameAs(usize),
}

/// A size that export can save photos at (D-48).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Preset {
    pub name: String,
    /// The long side in pixels, or 0 for full size.
    pub long_side: u32,
    /// The JPEG quality. One outside `QUALITIES` can't be used.
    pub quality: u32,
    /// The most megabytes a file can take, or 0 for no limit (D-49).
    pub max_mb: u64,
}

impl Preset {
    pub fn new(name: &str, long_side: u32, quality: u32, max_mb: u64) -> Preset {
        Preset {
            name: name.to_owned(),
            long_side,
            quality,
            max_mb,
        }
    }

    /// The presets Settings starts with (D-48).
    pub fn defaults() -> Vec<Preset> {
        vec![
            Preset::new("24 MP", 6000, 90, 0),
            Preset::new("Full size", 0, 85, 0),
            Preset::new("Under 10 MB", 0, 95, 10),
            Preset::new("4K", 3840, 90, 0),
            Preset::new("Share", 2048, 85, 0),
            Preset::new("Instagram", 1440, 90, 0),
        ]
    }

    /// Why the preset can't be used. None when it can.
    pub fn problem(&self) -> Option<PresetProblem> {
        if self.name.trim().is_empty() {
            Some(PresetProblem::NoName)
        } else if let Some(c) = not_in_file_names(&self.name) {
            // `{preset}` puts the name in file names (D-46).
            Some(PresetProblem::Character(c))
        } else if !QUALITIES.contains(&self.quality) {
            Some(PresetProblem::Quality)
        } else {
            None
        }
    }

    /// The long side in pixels. None for full size.
    pub fn long_side(&self) -> Option<u32> {
        (self.long_side > 0).then_some(self.long_side)
    }

    /// The most bytes a file can take. None when there's no limit.
    pub fn max_bytes(&self) -> Option<u64> {
        (self.max_mb > 0).then(|| self.max_mb.saturating_mul(MB))
    }
}

/// A value a preset leaves out is 0, or empty text.
impl Listed for Preset {
    fn read(table: &dyn TableLike, path: &str) -> Result<Preset, String> {
        let path = |key: &str| format!("{path}.{key}");
        let name = get(table, &path("name"), "text", Item::as_str)?;
        Ok(Preset {
            name: name.unwrap_or_default().to_owned(),
            long_side: whole_number(table, &path("long_side"), u32::MAX.into())?,
            quality: whole_number(table, &path("quality"), u32::MAX.into())?,
            max_mb: whole_number(table, &path("max_mb"), i64::MAX.unsigned_abs())?,
        })
    }

    fn write(&self, table: &mut dyn TableLike) {
        let whole = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        set(table, "name", self.name.as_str());
        set(table, "long_side", i64::from(self.long_side));
        set(table, "quality", i64::from(self.quality));
        set(table, "max_mb", whole(self.max_mb));
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn has_values_of(&self, other: &Preset) -> bool {
        (self.long_side, self.quality, self.max_mb)
            == (other.long_side, other.quality, other.max_mb)
    }
}

/// Why a size preset can't be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PresetProblem {
    /// It has no name.
    NoName,
    /// Its name has this character, which a file name can't hold.
    Character(char),
    /// Its quality is outside `QUALITIES`.
    Quality,
}

/// Why the export folder can't be used. The checks a move target's folder shares with it give
/// one of these too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderProblem {
    /// There is none.
    Empty,
    /// It has a NUL character, or the sign that stands in for a part that isn't UTF-8 text. For a move
    /// target, it may have another character that a sidecar can't hold.
    NotText,
    /// It starts with `./`, and goes outside the photo's own folder. For a move target, it also
    /// names no folder inside it.
    NotInside,
    /// It starts with none of `./`, `~/` and `/`.
    NotFull,
}

/// Why the export file-name pattern can't be used.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PatternProblem {
    /// There is none.
    Empty,
    /// It has this character, which a file name can't hold.
    Character(char),
    /// It has this in braces, which isn't a `NameTag`, or a brace that isn't closed or opened.
    Unknown(String),
}

/// The unit that shutter speeds are written with (D-178).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShutterUnit {
    /// "1/250 s" and "2.5 s".
    S,
    /// "1/250 sec" and "2.5 sec".
    Sec,
    /// `1/250` and `2.5"`, much as darktable writes them. It has a double prime, which Cerno's typeface
    /// lacks.
    Quote,
}

impl ShutterUnit {
    pub const ALL: [ShutterUnit; 3] = [ShutterUnit::S, ShutterUnit::Sec, ShutterUnit::Quote];

    /// Its name in the settings file.
    fn key(self) -> &'static str {
        match self {
            ShutterUnit::S => "s",
            ShutterUnit::Sec => "sec",
            ShutterUnit::Quote => "quote",
        }
    }

    fn from_key(key: &str) -> Option<ShutterUnit> {
        ShutterUnit::ALL.into_iter().find(|unit| unit.key() == key)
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
    /// The name of the saved film recipe that the photo matches (D-58).
    RecipeName,
    FilmSimulation,
    /// Capture date and time.
    CaptureTime,
}

impl Detail {
    pub const ALL: [Detail; 8] = [
        Detail::FileName,
        Detail::FileKind,
        Detail::Exposure,
        Detail::FocalLength,
        Detail::Lens,
        Detail::RecipeName,
        Detail::FilmSimulation,
        Detail::CaptureTime,
    ];

    /// Its name in the settings file.
    fn key(self) -> &'static str {
        match self {
            Detail::FileName => "file_name",
            Detail::FileKind => "file_kind",
            Detail::Exposure => "exposure",
            Detail::FocalLength => "focal_length",
            Detail::Lens => "lens",
            Detail::RecipeName => "recipe_name",
            Detail::FilmSimulation => "film_simulation",
            Detail::CaptureTime => "capture_time",
        }
    }
}

/// A kind of metadata that export can leave out of its files (D-12), in the order they're listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Metadata {
    /// The GPS location.
    Gps,
    /// The serial numbers of the camera and the lens, and the one in the Fujifilm maker notes.
    SerialNumbers,
    /// Camera make and model.
    Camera,
    Lens,
    /// Shutter, aperture and ISO.
    Exposure,
    /// Capture date and time.
    CaptureTime,
    /// The Fujifilm maker notes, which hold the film simulation.
    MakerNotes,
}

impl Metadata {
    pub const ALL: [Metadata; 7] = [
        Metadata::Gps,
        Metadata::SerialNumbers,
        Metadata::Camera,
        Metadata::Lens,
        Metadata::Exposure,
        Metadata::CaptureTime,
        Metadata::MakerNotes,
    ];

    /// Its name in the settings file.
    fn key(self) -> &'static str {
        match self {
            Metadata::Gps => "gps",
            Metadata::SerialNumbers => "serial_numbers",
            Metadata::Camera => "camera",
            Metadata::Lens => "lens",
            Metadata::Exposure => "exposure",
            Metadata::CaptureTime => "capture_time",
            Metadata::MakerNotes => "maker_notes",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::file::tests::{save_with_the_old_time, set_mode};
    use crate::folders::tests::vars;
    use crate::sidecar::tests::{is_root, names};
    use std::time::Duration;

    #[test]
    fn the_settings_live_in_the_systems_settings_folder() {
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
    fn a_size_of_0_is_no_limit_and_a_megabyte_is_a_million_bytes() {
        let full = preset("Full size", 0, 85, 0);
        assert_eq!((full.long_side(), full.max_bytes()), (None, None));
        let small = preset("Under 10 MB", 2048, 95, 10);
        let bytes = small.max_bytes();
        assert_eq!((small.long_side(), bytes), (Some(2048), Some(10_000_000)));
        assert_eq!(Settings::default().cache_limit(), DEFAULT_LIMIT);
    }

    #[test]
    fn the_log_level_is_in_the_file_only_when_it_has_to_be() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        Settings::default().save(&path).unwrap();
        assert!(!fs::read_to_string(&path).unwrap().contains("log_level"));

        // Written by hand, it goes before the first section, and a save keeps it.
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            format!("# More lines\nlog_level = \"DEBUG\"\n\n{text}"),
        )
        .unwrap();
        let mut settings = Settings::load(&path).unwrap();
        assert_eq!(settings.log_level, LevelFilter::Debug);
        settings.go_to_next = false;
        settings.save(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("# More lines\nlog_level = \"debug\"\n\n[marking]\n"));

        // Set back to the default, it stays in the file as written.
        settings.log_level = LevelFilter::Info;
        settings.save(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(
            saved.starts_with("# More lines\nlog_level = \"info\"\n"),
            "{saved}"
        );

        // A new file gets it only when it isn't the default, and before the first section too.
        fs::remove_file(&path).unwrap();
        settings.log_level = LevelFilter::Warn;
        settings.save(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.starts_with("log_level = \"warn\"\n"), "{saved}");
        assert_eq!(Settings::load(&path).unwrap().log_level, LevelFilter::Warn);
    }

    #[test]
    fn a_file_that_leaves_values_out_has_the_defaults_for_them() {
        let (_tmp, path) = file("[marking]\ngo_to_next = false\n[cache]\nlimit_mb = 500\n");
        let mut settings = Settings::load(&path).unwrap();
        let expected = Settings {
            go_to_next: false,
            cache_limit_mb: 500,
            ..Settings::default()
        };
        assert_eq!(settings, expected);
        for unit in ShutterUnit::ALL {
            settings.shutter_unit = unit;
            settings.save(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), settings);
        }
    }

    /// Settings with every value unlike its default.
    fn all_changed() -> Settings {
        let mut settings = Settings {
            go_to_next: false,
            crop_darkness: 0,
            show_focus_point: false,
            sharpen_raws: false,
            copies_in_bursts: true,
            open_last_folder: true,
            overlay: BTreeSet::from([Detail::Lens, Detail::CaptureTime]),
            shutter_unit: ShutterUnit::Quote,
            presets: vec![
                preset("Web \"small\"", 1200, 80, 0),
                preset("Print", 0, 100, 25),
            ],
            export_folder: "~/Exports/été".into(),
            name_pattern: "{date}-{n} \"{name}\"".into(),
            remove_metadata: BTreeSet::from([Metadata::Lens, Metadata::MakerNotes]),
            artist: "Ana \"AL\" Lima".into(),
            copyright: "© 2026 Ana Lima".into(),
            recipes: vec![
                recipe("Kodachrome \"64\"", CLASSIC),
                recipe("Été", "film_simulation = \"Velvia\""),
            ],
            cache_folder: Some("/mnt/ssd/cerno".into()),
            cache_limit_mb: 2500,
            check_for_updates: false,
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

    fn preset(name: &str, long_side: u32, quality: u32, max_mb: u64) -> Preset {
        Preset::new(name, long_side, quality, max_mb)
    }

    const CLASSIC: &str = r#"film_simulation = "Classic Chrome"
dynamic_range = 200
highlight = -1.5
grain = "weak_small"
white_balance = "daylight"
white_balance_red = 2
white_balance_blue = -4
"#;

    /// The recipe with the settings in `text`, as the file has them.
    fn recipe(name: &str, text: &str) -> Recipe {
        Recipe {
            name: name.into(),
            settings: RecipeSettings::from_text(text).unwrap(),
        }
    }

    /// A temp folder, and the path of a settings file in it that holds `text`.
    fn file(text: &str) -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        fs::write(&path, text).unwrap();
        (tmp, path)
    }

    #[test]
    fn settings_survive_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("cerno").join("settings.toml");
        assert_eq!(Settings::load(&path).unwrap(), Settings::default());
        // One target cleared leaves the others their keys.
        let mut cleared = all_changed();
        cleared.targets[0] = MoveTarget::default();
        // No presets at all is a list of none, which differs from a file without them.
        cleared.presets.clear();
        cleared.recipes.clear();
        for settings in [all_changed(), cleared, Settings::default()] {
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
crop_darkness = 60
show_focus_point = true
sharpen_raws = true
copies_in_bursts = false
open_last_folder = false
shutter_unit = "s"

[viewing.overlay]
file_name = true
file_kind = false
exposure = true
focal_length = false
lens = false
recipe_name = false
film_simulation = false
capture_time = false

[export]
folder = "./export"
name_pattern = "{name}_{preset}"

[[export.presets]]
name = "24 MP"
long_side = 6000
quality = 90
max_mb = 0

[[export.presets]]
name = "Full size"
long_side = 0
quality = 85
max_mb = 0

[[export.presets]]
name = "Under 10 MB"
long_side = 0
quality = 95
max_mb = 10

[[export.presets]]
name = "4K"
long_side = 3840
quality = 90
max_mb = 0

[[export.presets]]
name = "Share"
long_side = 2048
quality = 85
max_mb = 0

[[export.presets]]
name = "Instagram"
long_side = 1440
quality = 90
max_mb = 0

[metadata]
artist = ""
copyright = ""

[metadata.remove]
gps = true
serial_numbers = true
camera = false
lens = false
exposure = false
capture_time = false
maker_notes = false

[cache]
limit_mb = 1000
folder = ""

[about]
check_for_updates = true
"#
        );
    }

    #[test]
    fn a_save_keeps_what_was_written_by_hand() {
        let (_tmp, path) = file(
            r#"# My settings
[marking]
go_to_next = true # faster
# from an older Cerno, which had two looks to pick from
delete_mark = "cross"

[marking.targets]
# for the album
1 = { name = "Picks", folder = "./picks" }
2 = { name = "Maybe", folder = "./maybe" } # look again

[marking.targets.3]
name = "Prints"

[viewing]
crop_dim = 60
sharpen_raws = true # softer than the JPEG
# details
overlay = { sharpness = true, file_name = false }

[cache]
# the fast SSD
folder = "/mnt/ssd/cerno" # 2 TB
limit_mb = 2_000
"#,
        );
        let mut settings = Settings::load(&path).unwrap();
        assert_eq!(settings.overlay, BTreeSet::from([Detail::Exposure]));
        settings.go_to_next = false;
        settings.targets[0].folder = "./best".into();
        settings.targets[1] = MoveTarget::default();
        settings.targets[2].folder = "/prints".into();
        settings.sharpen_raws = false;
        settings.overlay = BTreeSet::from([Detail::Lens]);
        settings.cache_folder = None;
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let saved = fs::read_to_string(&path).unwrap();
        let (by_hand, _) = saved.split_once("\n[export]").unwrap();
        assert_eq!(
            by_hand,
            r#"# My settings
[marking]
go_to_next = false # faster
# from an older Cerno, which had two looks to pick from
delete_mark = "cross"

[marking.targets]
# for the album
1 = { name = "Picks", folder = "./best" }
2 = { name = "", folder = "" } # look again

[marking.targets.3]
name = "Prints"
folder = "/prints"

[viewing]
crop_dim = 60
sharpen_raws = false # softer than the JPEG
# details
overlay = { sharpness = true, file_name = false , file_kind = false, exposure = false, focal_length = false, lens = true, recipe_name = false, film_simulation = false, capture_time = false }
crop_darkness = 60
show_focus_point = true
copies_in_bursts = false
open_last_folder = false
shutter_unit = "s"

[cache]
# the fast SSD
folder = "" # 2 TB
limit_mb = 2000
"#
        );
    }

    #[test]
    fn settings_survive_in_any_shape_of_table() {
        for text in [
            "marking = {}\nviewing = {}\ncache = {}\n",
            "marking = { targets = {} }\nviewing = { overlay = {} }\nmetadata = { remove = {} }\n",
            // toml_edit panicked on a table with a header in a line that ends in a comma (#156).
            "marking = { x = 1, }\nviewing = { x = 1, }\nmetadata = { x = 1, }\n",
            "marking.go_to_next = true\nviewing.overlay.lens = false\n",
            "[marking.targets.9]\nname = \"Prints\"\n[viewing]\n",
            "export = {}\n",
            "export = { presets = [] }\n",
            "export = { presets = [{ name = \"Old\" }, { name = \"Older\" }, {}] }\n",
            "[export]\npresets = [{ name = \"Old\" }]\n",
            "[export]\npresets = []\n",
            "export.presets = []\n",
            "[[export.presets]]\n[[export.presets]]\n[[export.presets]]\n",
            "recipes = []\n",
            "recipes = [{ name = \"Old\" }]\n[cache]\n",
            "[[recipes]]\n[[recipes]]\n[[recipes]]\n",
        ] {
            let (_tmp, path) = file(text);
            all_changed().save(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), all_changed(), "{saved}");
        }
    }

    #[test]
    fn a_damaged_file_is_an_error_and_is_kept_when_saved_over() {
        for damaged in [
            &b"[marking"[..],
            b"\xff\xfe",
            b"marking = 1",
            b"[marking]\ngo_to_next = 1",
            b"[marking.targets]\n01 = { name = \"a\" }",
            b"[marking.targets]\n0 = { name = \"a\" }",
            b"[marking.targets]\n10 = { name = \"a\" }",
            b"[marking.targets]\n1 = \"./picks\"",
            b"[viewing]\ncrop_darkness = 101",
            b"[viewing]\ncrop_darkness = -1",
            b"[viewing]\ncrop_darkness = \"60\"",
            b"[viewing]\noverlay = \"lens\"",
            b"export = 1",
            b"[export]\npresets = 1",
            b"[export]\npresets = { name = \"Web\" }",
            b"[[export.presets]]\nlong_side = -1",
            b"[[export.presets]]\nlong_side = 5000000000",
            b"[metadata]\nremove = [\"gps\"]",
            b"[viewing]\nshow_focus_point = 1",
            b"[viewing]\ncopies_in_bursts = 1",
            b"[viewing]\nopen_last_folder = 1",
            b"[metadata]\nartist = 1",
            b"[cache]\nlimit_mb = -1",
            b"[about]\ncheck_for_updates = \"yes\"",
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
    fn an_older_copy_is_never_lost() {
        let (tmp, path) = file("");
        let copy = tmp.path().join("settings.toml.bak");
        fs::write(&copy, "# my own").unwrap();
        // The third is the second again, so it needs no copy of its own.
        for damaged in ["[first", "[second", "[second"] {
            fs::write(&path, damaged).unwrap();
            Settings::default().save(&path).unwrap();
        }
        let read = |name| fs::read_to_string(tmp.path().join(name)).unwrap();
        assert_eq!(read("settings.toml.bak"), "# my own");
        assert_eq!(read("settings.toml.bak2"), "[first");
        assert_eq!(read("settings.toml.bak3"), "[second");
        assert_eq!(names(tmp.path()).len(), 4);
    }

    #[cfg(unix)]
    #[test]
    fn a_copy_that_is_a_link_to_the_settings_isnt_taken_for_a_copy() {
        let (tmp, path) = file("[marking");
        let link = tmp.path().join("settings.toml.bak");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        Settings::default().save(&path).unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        let copy = tmp.path().join("settings.toml.bak2");
        assert_eq!(fs::read_to_string(copy).unwrap(), "[marking");
    }

    #[cfg(unix)]
    #[test]
    fn a_damaged_file_that_cant_be_copied_isnt_saved_over() {
        use std::os::unix::fs::PermissionsExt;
        // The link's folder can't take the copy, and the file's own folder could take a save.
        let (_tmp, real) = file("[marking");
        let links = tempfile::tempdir().unwrap();
        let link = links.path().join("settings.toml");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        fs::set_permissions(links.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let result = Settings::default().save(&link);
        fs::set_permissions(links.path(), fs::Permissions::from_mode(0o755)).unwrap();
        // Root can write anywhere.
        if is_root() {
            return;
        }
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(fs::read_to_string(&real).unwrap(), "[marking");
    }

    #[test]
    fn a_file_that_changed_since_it_was_read_isnt_saved_over() {
        let (tmp, path) = file("# old\n");
        let old = file::read(&path, FILE).unwrap();
        fs::write(&path, "# edited meanwhile\n").unwrap();
        let settings = all_changed();
        assert!(!settings.save_over(&path, &path, old).unwrap());
        assert!(!settings.save_over(&path, &path, None).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "# edited meanwhile\n");
        assert_eq!(names(tmp.path()), ["settings.toml"]);
        // A whole save reads it again, and keeps the edit.
        settings.save(&path).unwrap();
        assert!(
            fs::read_to_string(&path)
                .unwrap()
                .contains("# edited meanwhile")
        );
    }

    #[test]
    fn an_update_keeps_what_the_file_says_even_when_it_changes_partway() {
        let (_tmp, path) = file("[marking]\ngo_to_next = true\n");
        let tries = std::cell::Cell::new(0);
        let saved = Settings::update(&path, &Settings::default(), |settings| {
            // Someone edits the file after Cerno read it, the first time round.
            if tries.replace(tries.get() + 1) == 0 {
                fs::write(&path, "[marking]\ngo_to_next = false\n").unwrap();
            }
            settings.cache_limit_mb = 250;
        })
        .unwrap();
        assert_eq!(tries.get(), 2);
        assert!(!saved.go_to_next);
        assert_eq!(saved.cache_limit_mb, 250);
        assert_eq!(Settings::load(&path).unwrap(), saved);
    }

    /// Saves a new cache limit over the file at `path`, while another app does `act` to it just
    /// before Cerno's new one gets its name. `swaps` says whether the disk can swap two files.
    fn save_while_another_app(
        path: &Path,
        swaps: bool,
        act: impl FnOnce(&Path) + 'static,
    ) -> io::Result<Settings> {
        file::hooks::ONLY_LINKS.set(!swaps);
        let mut act = Some(act);
        file::hooks::on_replace(move |path| {
            // Only once, since Cerno tries again with what it then finds.
            if let Some(act) = act.take() {
                act(path);
            }
        });
        Settings::update(path, &Settings::default(), |s| s.cache_limit_mb = 250)
    }

    #[test]
    fn a_settings_edit_saved_as_cerno_is_about_to_write_is_kept() {
        // The same size, and one app saves in place and keeps the time.
        let (old, theirs) = ("crop_darkness = 20\n", "crop_darkness = 70\n");
        let saves: [fn(&Path, &str); 2] = [save_with_the_old_time, |path, text| {
            let new = path.with_extension("new");
            fs::write(&new, text).unwrap();
            fs::rename(&new, path).unwrap();
        }];
        for save in saves {
            for swaps in [true, false] {
                let (tmp, path) = file(&format!("[viewing]\n{old}"));
                let text = format!("[viewing]\n{theirs}");
                let saved =
                    save_while_another_app(&path, swaps, move |path| save(path, &text)).unwrap();
                assert_eq!((saved.crop_darkness, saved.cache_limit_mb), (70, 250));
                assert_eq!(Settings::load(&path).unwrap(), saved);
                assert_eq!(names(tmp.path()), ["settings.toml"]);
            }
        }
    }

    #[test]
    fn a_settings_file_made_as_cerno_is_about_to_make_one_is_kept() {
        for swaps in [true, false] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("settings.toml");
            let saved = save_while_another_app(&path, swaps, |path| {
                fs::write(path, "[viewing]\ncrop_darkness = 70\n").unwrap();
            })
            .unwrap();
            assert_eq!((saved.crop_darkness, saved.cache_limit_mb), (70, 250));
            assert_eq!(Settings::load(&path).unwrap(), saved);
            assert_eq!(names(tmp.path()), ["settings.toml"]);
        }
    }

    #[test]
    fn a_settings_file_made_read_only_as_cerno_is_about_to_write_is_left_alone() {
        for swaps in [true, false] {
            let (tmp, path) = file("# mine\n");
            let error =
                save_while_another_app(&path, swaps, |path| set_mode(path, 0o444)).unwrap_err();
            assert_eq!(error.to_string(), "the settings file is read-only");
            assert_eq!(fs::read_to_string(&path).unwrap(), "# mine\n");
            assert_eq!(names(tmp.path()), ["settings.toml"]);
        }
    }

    #[test]
    fn a_link_put_at_the_name_as_cerno_is_about_to_write_stays_a_link() {
        // A dotfiles tool can move the file away and link to it, so the link leads to the same
        // bytes.
        for swaps in [true, false] {
            let (tmp, path) = file("[viewing]\ncrop_darkness = 70\n");
            let moved = tmp.path().join("moved.toml");
            let to = moved.clone();
            let saved = save_while_another_app(&path, swaps, move |path| {
                fs::rename(path, &to).unwrap();
                std::os::unix::fs::symlink(&to, path).unwrap();
            })
            .unwrap();
            assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
            assert_eq!(Settings::load(&moved).unwrap(), saved);
        }
    }

    #[test]
    fn a_hidden_settings_file_leaves_the_one_that_has_the_name() {
        // Another app can save the file between Cerno's look and its search of the hidden folders.
        let (tmp, path) = file("theirs");
        let room = tmp.path().join(".cerno-1-0.tmp");
        fs::create_dir(&room).unwrap();
        fs::write(room.join("settings.toml"), "old").unwrap();
        assert!(!file::bring_back_beside(&path).unwrap());
        assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
        assert!(room.join("settings.toml").is_file());
    }

    #[test]
    fn settings_that_are_there_are_read_without_waiting_for_a_save() {
        // A save on a disk that stalls can take a long time.
        let (_tmp, path) = file("[viewing]\ncrop_darkness = 70\n");
        let (done, read) = std::sync::mpsc::channel();
        let _held = saving();
        std::thread::spawn(move || {
            let _ = done.send(Settings::load(&path).unwrap().crop_darkness);
        });
        assert_eq!(read.recv_timeout(Duration::from_secs(20)), Ok(70));
    }

    #[test]
    fn settings_read_while_a_save_has_the_file_aside_wait_for_it() {
        file::hooks::ONLY_LINKS.set(true);
        let (_tmp, path) = file("");
        let (tell, told) = std::sync::mpsc::channel();
        let mut reader = Some((path.clone(), tell));
        file::hooks::on_hide(move |_| {
            // Only when the file goes aside. Later names are hidden files of the save's own.
            let Some((reader, tell)) = reader.take() else {
                return;
            };
            let (done, read) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = tell.send(Settings::load(&reader).unwrap());
                let _ = done.send(());
            });
            // A read that doesn't wait ends at once, and finds no file.
            let _ = read.recv_timeout(Duration::from_millis(200));
        });
        Settings::update(&path, &Settings::default(), |s| s.cache_limit_mb = 250).unwrap();
        let read = told.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(read.cache_limit_mb, 250);
    }

    #[test]
    fn a_settings_file_left_in_a_hidden_folder_comes_back() {
        // A Cerno that is killed during a save can leave it there, on a disk that can't swap two
        // files. A linked file is left in the folder of the file the link leads to.
        for linked in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let folder = match linked {
                true => tmp.path().join("dotfiles"),
                false => tmp.path().to_owned(),
            };
            let room = folder.join(".cerno-1-0.tmp");
            fs::create_dir_all(&room).unwrap();
            let path = tmp.path().join("settings.toml");
            if linked {
                std::os::unix::fs::symlink("dotfiles/settings.toml", &path).unwrap();
            }
            let text = "[viewing]\ncrop_darkness = 70\n";
            let leave = || fs::write(room.join("settings.toml"), text).unwrap();
            leave();
            assert_eq!(Settings::load(&path).unwrap().crop_darkness, 70);
            assert!(!room.exists());
            // A save finds it too, so it never starts over from the defaults.
            fs::remove_file(folder.join("settings.toml")).unwrap();
            fs::create_dir(&room).unwrap();
            leave();
            let saved =
                Settings::update(&path, &Settings::default(), |s| s.cache_limit_mb = 250).unwrap();
            assert_eq!((saved.crop_darkness, saved.cache_limit_mb), (70, 250));
            assert!(!room.exists());
        }
    }

    #[test]
    fn settings_read_while_a_sidecar_write_has_its_file_aside_dont_wait_for_it() {
        // A sidecar write on a disk that stalls can hold its file aside for a long time.
        file::hooks::ONLY_LINKS.set(true);
        let tmp = tempfile::tempdir().unwrap();
        let sidecar = tmp.path().join("_DSF0001.xmp");
        fs::write(&sidecar, "old").unwrap();
        let mut missing = Some(tmp.path().join("settings.toml"));
        let (tell, told) = std::sync::mpsc::channel();
        file::hooks::on_hide(move |_| {
            let Some(missing) = missing.take() else {
                return;
            };
            let (done, read) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = done.send(Settings::load(&missing).unwrap());
            });
            let _ = tell.send(read.recv_timeout(Duration::from_secs(20)));
        });
        let permissions = fs::metadata(&sidecar).unwrap().permissions();
        let write =
            file::replace_keeping(&sidecar, &permissions, b"new", || Ok(true), |_| Ok(true));
        file::hooks::ONLY_LINKS.set(false);
        assert!(write.unwrap().is_some());
        let read = told.try_recv().expect("the write never had the file aside");
        assert_eq!(read, Ok(Settings::default()));
    }

    #[test]
    fn a_hidden_settings_file_takes_the_name_from_an_empty_one() {
        // A Cerno that is killed during a save can leave both, on a disk that D-210 describes.
        let (tmp, path) = file("");
        let room = tmp.path().join(".cerno-1-0.tmp");
        fs::create_dir(&room).unwrap();
        fs::write(
            room.join("settings.toml"),
            "[viewing]\ncrop_darkness = 70\n",
        )
        .unwrap();
        assert_eq!(Settings::load(&path).unwrap().crop_darkness, 70);
        assert_eq!(names(tmp.path()), ["settings.toml"]);
    }

    #[test]
    fn a_settings_file_that_cant_leave_its_hidden_folder_is_an_error() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        let room = tmp.path().join(".cerno-1-0.tmp");
        fs::create_dir(&room).unwrap();
        fs::write(room.join("settings.toml"), "[viewing]\n").unwrap();
        set_mode(tmp.path(), 0o555);
        let load = Settings::load(&path);
        let save = Settings::default().save(&path);
        set_mode(tmp.path(), 0o755);
        let hidden = room.join("settings.toml");
        for error in [load.unwrap_err(), save.unwrap_err()] {
            assert!(
                error.to_string().contains(hidden.to_str().unwrap()),
                "{error}"
            );
        }
        assert!(hidden.is_file());
    }

    #[test]
    fn an_update_of_a_damaged_file_takes_the_other_values_given() {
        let (_tmp, path) = file("not toml");
        let otherwise = all_changed();
        let saved = Settings::update(&path, &otherwise, |s| s.cache_limit_mb = 250).unwrap();
        let expected = Settings {
            cache_limit_mb: 250,
            ..otherwise
        };
        assert_eq!(saved, expected);
        assert_eq!(
            fs::read(path.with_file_name("settings.toml.bak")).unwrap(),
            b"not toml"
        );
    }

    #[test]
    fn a_target_that_cant_be_used_says_why() {
        use FolderProblem::*;
        for (name, folder, problem) in [
            ("", "", None),
            ("Picks", "./picks", None),
            ("", "./picks", None),
            ("Best", "./2026/best of", None),
            ("Prints", "/photos/été/prints", None),
            ("Prints", "~/Pictures/Prints", None),
            ("Hidden", "./.picks", None),
            ("Picks", "", Some(Empty)),
            ("Picks", " ", Some(Empty)),
            ("Bell", "./a\u{7}b", Some(NotText)),
            ("Cafe", "/photos/caf\u{fffd}", Some(NotText)),
            ("Shoot", "./", Some(NotInside)),
            ("Shoot", "././", Some(NotInside)),
            ("Beside", "./../other", Some(NotInside)),
            ("Shoot", "./picks/..", Some(NotInside)),
            ("Picks", "picks", Some(NotFull)),
            ("Picks", ".", Some(NotFull)),
            ("Beside", "../picks", Some(NotFull)),
            ("Home", "~", Some(NotFull)),
            ("Someone", "~someone/picks", Some(NotFull)),
        ] {
            let mut settings = Settings::default();
            settings.targets[1] = target(name, folder);
            assert_eq!(
                settings.target_problem(1, None),
                problem.map(TargetProblem::Folder),
                "{name:?} {folder:?}"
            );
            assert_eq!(settings.target_problem(0, None), None);
        }
    }

    #[test]
    fn presets_keep_their_comments_when_added_removed_renamed_or_moved() {
        let (_tmp, path) = file(
            r#"[export]
folder = "./export"

# Mine, smallest first.
[[export.presets]]
name = "Share" # for chat
long_side = 2048
quality = 85
max_mb = 0

# For the lab
[[export.presets]]
name = "Print"
long_side = 0
quality = 100 # best
max_mb = 0

[[export.presets]]
name = "Old"
long_side = 1024
quality = 70
max_mb = 0

# The site
[[export.presets]]
name = "Web"
long_side = 1600
quality = 80
max_mb = 0

[cache]
limit_mb = 500
"#,
        );
        let before = Settings::load(&path).unwrap();
        let mut settings = before.clone();
        // Print moves to the top, Old goes, Web is renamed in its place, and Mail is new.
        settings.presets = vec![
            preset("Print", 0, 100, 25),
            preset("Share", 2048, 85, 0),
            preset("Site", 1600, 80, 0),
            preset("Mail", 1024, 75, 0),
        ];
        settings.save_changes(&path, &before).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let text = fs::read_to_string(&path).unwrap();
        let end = text.find("folder = \"\"").unwrap();
        assert_eq!(
            &text[..end],
            r#"[export]
folder = "./export"
name_pattern = "{name}_{preset}"

# For the lab
[[export.presets]]
name = "Print"
long_side = 0
quality = 100 # best
max_mb = 25

# Mine, smallest first.
[[export.presets]]
name = "Share" # for chat
long_side = 2048
quality = 85
max_mb = 0

# The site
[[export.presets]]
name = "Site"
long_side = 1600
quality = 80
max_mb = 0

[[export.presets]]
name = "Mail"
long_side = 1024
quality = 75
max_mb = 0

[cache]
limit_mb = 500
"#
        );
    }

    /// Changes the presets in the file holding `text`, and gives the file as it was saved.
    fn with_presets(text: &str, change: impl FnOnce(&mut Vec<Preset>)) -> String {
        let (_tmp, path) = file(text);
        let mut settings = Settings::load(&path).unwrap();
        change(&mut settings.presets);
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap().presets, settings.presets);
        fs::read_to_string(&path).unwrap()
    }

    /// The `presets = [...]` list in `text`.
    fn presets_list(text: &str) -> &str {
        let start = text.find("presets = [").unwrap();
        let end = text[start..].find("]\n").unwrap();
        &text[start..=start + end]
    }

    #[test]
    fn presets_on_one_line_keep_their_comments_when_moved() {
        let (_tmp, path) = file(
            r#"[export]
presets = [ # mine
  # small
  { name = "A", quality = 80 }, # for chat
  { name = "B", quality = 90 }, # for the lab
  { name = "D", quality = 70 }, # going
]
"#,
        );
        let mut settings = Settings::load(&path).unwrap();
        settings.presets.swap(0, 1);
        settings.presets.push(preset("C", 0, 95, 0));
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path).unwrap().presets, settings.presets);
        let text = fs::read_to_string(&path).unwrap();
        assert_eq!(
            presets_list(&text),
            r#"presets = [ # mine
  { name = "B", quality = 90 , long_side = 0, max_mb = 0 }, # for the lab
  # small
  { name = "A", quality = 80 , long_side = 0, max_mb = 0 }, # for chat
  { name = "D", quality = 70 , long_side = 0, max_mb = 0 }, # going
  { name = "C", long_side = 0, quality = 95, max_mb = 0 },
]"#
        );

        // Taking the last one out takes its comment too, and leaves the others theirs.
        let before = settings.clone();
        settings.presets.truncate(2);
        settings.save_changes(&path, &before).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(text.contains("max_mb = 0 }, # for chat\n]"), "{text}");
        assert!(!text.contains("going"), "{text}");
    }

    #[test]
    fn an_empty_list_keeps_its_comments() {
        let text = "[export]\npresets = [ # none for now\n  # { name = \"Web\" },\n]\n";
        let (_tmp, path) = file(text);
        let mut settings = Settings::load(&path).unwrap();
        assert_eq!(settings.presets, []);
        settings.go_to_next = false;
        settings.save(&path).unwrap();
        assert!(fs::read_to_string(&path).unwrap().contains(text), "{text}");
    }

    #[test]
    fn a_list_of_tables_with_every_preset_removed_is_written_as_an_empty_list() {
        let (_tmp, path) =
            file("[export]\nfolder = \"./out\"\n\n[[export.presets]]\nname = \"Web\"\n");
        let mut settings = Settings::load(&path).unwrap();
        settings.presets.clear();
        settings.save(&path).unwrap();
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            text.starts_with("[export]\nfolder = \"./out\"\npresets = []\n"),
            "{text}"
        );
        assert_eq!(Settings::load(&path).unwrap().presets, []);
    }

    #[test]
    fn a_new_preset_at_the_top_stays_there() {
        // The export table's own header comes after its presets.
        let (_tmp, path) = file(
            "[[export.presets]]\nname = \"Web\"\nquality = 80\n\n[export]\nfolder = \"./out\"\n",
        );
        let mut settings = Settings::load(&path).unwrap();
        settings.presets.insert(0, preset("Mail", 1024, 75, 0));
        settings.presets.push(preset("Print", 0, 100, 0));
        settings.save(&path).unwrap();
        let names: Vec<_> = Settings::load(&path)
            .unwrap()
            .presets
            .into_iter()
            .map(|p| p.name)
            .collect();
        assert_eq!(names, ["Mail", "Web", "Print"]);
    }

    #[test]
    fn a_preset_that_cant_be_used_says_why() {
        use PresetProblem::*;
        for (preset, problem) in [
            (preset("Web", 1200, 50, 0), None),
            (preset("Web", 1200, 100, 0), None),
            (preset("", 1200, 80, 0), Some(NoName)),
            (preset("  ", 1200, 80, 0), Some(NoName)),
            (preset("Web", 1200, 49, 0), Some(Quality)),
            (preset("Web", 1200, 101, 0), Some(Quality)),
            (preset("", 1200, 101, 0), Some(NoName)),
            (preset("1/2 size", 0, 80, 0), Some(Character('/'))),
            (preset("a\0b", 0, 80, 0), Some(Character('\0'))),
        ] {
            assert_eq!(preset.problem(), problem, "{preset:?}");
        }
    }

    #[test]
    fn a_preset_written_by_hand_has_what_it_leaves_out_as_0() {
        let (_tmp, path) = file("[[export.presets]]\nname = \"Web\"\nlong_side = 1200\n");
        let settings = Settings::load(&path).unwrap();
        assert_eq!(settings.presets, [preset("Web", 1200, 0, 0)]);
        assert_eq!(settings.presets[0].problem(), Some(PresetProblem::Quality));
        // An empty list stays empty.
        let (_tmp, path) = file("[export]\npresets = []\n");
        assert_eq!(Settings::load(&path).unwrap().presets, []);
    }

    #[test]
    fn an_export_folder_that_cant_be_used_says_why() {
        use FolderProblem::*;
        for (folder, problem) in [
            ("./export", None),
            ("./", None),
            (".", Some(NotFull)),
            ("./a\0b", Some(NotText)),
            ("./a/b", None),
            ("~/Exports", None),
            ("/photos/été/out", None),
            ("", Some(Empty)),
            ("  ", Some(Empty)),
            ("/photos/caf\u{fffd}", Some(NotText)),
            ("./../out", Some(NotInside)),
            ("./out/..", Some(NotInside)),
            ("export", Some(NotFull)),
            ("../out", Some(NotFull)),
            ("~", Some(NotFull)),
        ] {
            let settings = Settings {
                export_folder: folder.into(),
                ..Settings::default()
            };
            assert_eq!(settings.export_folder_problem(), problem, "{folder:?}");
        }
    }

    #[test]
    fn a_pattern_that_cant_be_used_says_why() {
        use PatternProblem::*;
        let unknown = |tag: &str| Some(Unknown(tag.into()));
        for (pattern, problem) in [
            ("{name}_{preset}", None),
            ("{date}-{n}", None),
            ("holiday", None),
            ("{name}{name} été", None),
            ("", Some(Empty)),
            (" ", Some(Empty)),
            ("a/{name}", Some(Character('/'))),
            ("a\0b", Some(Character('\0'))),
            ("{size}", unknown("{size}")),
            ("{name}_{}", unknown("{}")),
            ("{Name}", unknown("{Name}")),
            ("{name", unknown("{name")),
            ("{a{name}", unknown("{a")),
            ("name}", unknown("}")),
            ("{name}}", unknown("}")),
        ] {
            let settings = Settings {
                name_pattern: pattern.into(),
                ..Settings::default()
            };
            assert_eq!(settings.pattern_problem(), problem, "{pattern:?}");
        }
    }

    #[test]
    fn a_pattern_is_split_into_text_and_tags() {
        use NamePart::*;
        assert_eq!(
            name_parts("{date} trip {name}_{n}.v2").unwrap(),
            [
                Tag(NameTag::Date),
                Text(" trip "),
                Tag(NameTag::Name),
                Text("_"),
                Tag(NameTag::N),
                Text(".v2"),
            ]
        );
        assert_eq!(name_parts("{preset}").unwrap(), [Tag(NameTag::Preset)]);
        assert_eq!(name_parts("holiday").unwrap(), [Text("holiday")]);
    }

    #[test]
    fn two_targets_with_one_folder_name_each_other() {
        let mut settings = all_changed();
        settings.targets[4] = target("Again", "./picks/");
        assert_eq!(
            settings.target_problem(0, None),
            Some(TargetProblem::SameAs(4))
        );
        assert_eq!(
            settings.target_problem(4, None),
            Some(TargetProblem::SameAs(0))
        );
        assert_eq!(settings.target_problem(8, None), None);

        settings.targets[7].folder = "~/best".into();
        settings.targets[8].folder = "/home/u/best/".into();
        let home = Some(Path::new("/home/u"));
        assert_eq!(settings.target_problem(7, None), None);
        for (i, other) in [(7, 8), (8, 7)] {
            let same = Some(TargetProblem::SameAs(other));
            assert_eq!(settings.target_problem(i, home), same);
        }
    }

    #[test]
    fn only_the_values_changed_are_saved() {
        let (_tmp, path) = file("");
        let before = Settings::load(&path).unwrap();
        // Edited by hand after that.
        let mut by_hand = all_changed();
        by_hand.save(&path).unwrap();
        assert_eq!(before.save_changes(&path, &before).unwrap(), by_hand);

        let mut settings = before.clone();
        settings.targets[1] = target("Family", "./family");
        settings.targets[8].name = "Prints".into();
        settings.overlay = BTreeSet::from([Detail::FileName, Detail::FileKind]);
        settings.remove_metadata = BTreeSet::from([Metadata::SerialNumbers, Metadata::Camera]);
        let saved = settings.save_changes(&path, &before).unwrap();
        by_hand.targets[1] = target("Family", "./family");
        by_hand.targets[8].name = "Prints".into();
        by_hand.overlay.insert(Detail::FileKind);
        // Serial numbers stay as the file has them, since they weren't changed.
        by_hand.remove_metadata.insert(Metadata::Camera);
        assert_eq!(saved, by_hand);
        assert_eq!(Settings::load(&path).unwrap(), by_hand);

        // Every value changed is every value saved, also back to its default.
        for (before, settings) in [
            (Settings::default(), all_changed()),
            (all_changed(), Settings::default()),
        ] {
            before.save(&path).unwrap();
            settings.save_changes(&path, &before).unwrap();
            assert_eq!(Settings::load(&path).unwrap(), settings);
        }
    }

    #[test]
    fn the_error_says_which_value_is_wrong() {
        for (text, wrong) in [
            (
                "[marking.targets]\n7 = { folder = 5 }",
                "marking.targets.7.folder should be text",
            ),
            (
                "[viewing]\ncrop_darkness = 300",
                "viewing.crop_darkness should be a whole number from 0 to 100",
            ),
            (
                "[viewing]\nsharpen_raws = 1",
                "viewing.sharpen_raws should be true or false",
            ),
            (
                "[viewing]\nshutter_unit = \"min\"",
                "viewing.shutter_unit should be \"s\", \"sec\" or \"quote\"",
            ),
            (
                "[viewing.overlay]\nlens = 1",
                "viewing.overlay.lens should be true or false",
            ),
            ("[export]\nfolder = 1", "export.folder should be text"),
            (
                "[[export.presets]]\nname = \"A\"\n[[export.presets]]\nquality = \"high\"",
                "export.presets[2].quality should be a whole number from 0 to 4294967295",
            ),
            (
                "[[export.presets]]\nmax_mb = -1",
                "export.presets[1].max_mb should be a whole number from 0 to 9223372036854775807",
            ),
            (
                "[export]\npresets = [1]",
                "export.presets should be a list of tables",
            ),
            (
                "[metadata.remove]\ngps = \"yes\"",
                "metadata.remove.gps should be true or false",
            ),
            ("recipes = 1", "recipes should be a list of tables"),
            ("[[recipes]]\nname = 1", "recipes[1].name should be text"),
            (
                "[[recipes]]\n[[recipes]]\ncolor = \"high\"",
                "recipes[2].color should be a whole number from -4 to 4",
            ),
            ("[cache]\nfolder = 1", "cache.folder should be text"),
            (
                "log_level = \"trace\"",
                "log_level should be \"error\", \"warn\", \"info\" or \"debug\"",
            ),
        ] {
            let (_tmp, path) = file(text);
            assert_eq!(Settings::load(&path).unwrap_err().to_string(), wrong);
        }
    }

    #[test]
    fn a_file_that_isnt_toml_gives_its_line_and_the_reason_on_one_line() {
        let (_tmp, path) = file("[cache]\nlimit_mb = lots\n");
        let e = Settings::load(&path).unwrap_err().to_string();
        assert!(e.starts_with("line 2: "), "{e}");
        assert!(e.len() > "line 2: ".len() && !e.contains('\n'), "{e}");
    }

    #[cfg(unix)]
    #[test]
    fn a_link_to_nothing_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("settings.toml");
        std::os::unix::fs::symlink(tmp.path().join("gone"), &path).unwrap();
        for err in [
            Settings::load(&path).unwrap_err(),
            Settings::default().save(&path).unwrap_err(),
        ] {
            assert_eq!(
                err.to_string(),
                "the settings file is a link to a file that isn't there"
            );
        }
        assert_eq!(names(tmp.path()), ["settings.toml"]);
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
        let (tmp, path) = file("");
        let folder = std::ffi::OsStr::from_bytes(b"/mnt/caf\xe9");
        let settings = Settings {
            cache_folder: Some(folder.into()),
            ..Settings::default()
        };
        // A damaged file isn't copied either, since nothing is saved over it.
        for text in ["# mine\n", "[marking"] {
            fs::write(&path, text).unwrap();
            assert!(settings.save(&path).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            assert_eq!(names(tmp.path()), ["settings.toml"]);
        }
    }

    #[test]
    fn a_size_under_a_megabyte_says_so() {
        assert_eq!(megabytes(0), "0 MB");
        assert_eq!(megabytes(1), "less than 1 MB");
        assert_eq!(megabytes(MB - 1), "less than 1 MB");
        assert_eq!(megabytes(MB), "1 MB");
        assert_eq!(megabytes(2_500_000), "2 MB");
    }

    #[test]
    fn presets_on_one_line_stay_on_one_line() {
        let a = r#"{ name = "A", long_side = 0, quality = 80, max_mb = 0 }"#;
        let b = r#"{ name = "B", long_side = 0, quality = 90, max_mb = 0 }"#;
        let text = with_presets(&format!("[export]\npresets = [{a}, {b}]\n"), |presets| {
            presets.swap(0, 1);
        });
        assert_eq!(presets_list(&text), format!("presets = [{b}, {a}]"));
    }

    #[test]
    fn the_blank_lines_and_spaces_in_a_list_stay_in_their_places() {
        let [a, b, c] = ["A", "B", "C"].map(|name| {
            format!("{{ name = \"{name}\", long_side = 0, quality = 80, max_mb = 0 }}")
        });
        // A blank line after the first preset, and a space at the end of some lines.
        let list = |first: &str, second: &str| {
            format!("presets = [ \n  {first}, \n\n  {second},\n  {c},\n]")
        };
        let text = format!("[export]\n{}\n", list(&a, &b));
        let text = with_presets(&text, |presets| presets.swap(0, 1));
        assert_eq!(presets_list(&text), list(&b, &a));
    }

    #[test]
    fn presets_added_to_an_empty_list_get_plain_headers_under_its_comments() {
        for (list, comments) in [
            ("presets = []", ""),
            ("# above\npresets = []", "# above\n"),
            ("folder = \"x\"\n\n# above\npresets = []", "# above\n"),
            (
                "# above\npresets = [ # in\n  # { name = \"C\" },\n] # after",
                "# above\n# in\n# { name = \"C\" },\n# after\n",
            ),
        ] {
            let text = with_presets(&format!("[export]\n{list}\n"), |presets| {
                presets.extend([preset("A", 0, 80, 0), preset("B", 0, 90, 0)]);
            });
            let first = format!("\n\n{comments}[[export.presets]]\nname = \"A\"");
            assert!(text.contains(&first), "{text}");
            assert!(!text.contains(&format!("\n{first}")), "{text}");
            assert!(
                text.contains("\n\n[[export.presets]]\nname = \"B\""),
                "{text}"
            );
            assert_eq!(text.matches('#').count(), comments.matches('#').count());
        }
    }

    #[test]
    fn a_preset_added_to_a_list_on_one_line_follows_a_space() {
        let text = "[export]\npresets = [{ name = \"A\", quality = 80 }]\n";
        let text = with_presets(text, |presets| presets.push(preset("B", 0, 90, 0)));
        assert!(text.contains(" }, { name = \"B\""), "{text}");
    }

    #[test]
    fn recipes_keep_their_comments_when_added_removed_or_renamed() {
        let text = format!(
            r#"# For the street
[[recipes]]
name = "Street" # Ana's
{CLASSIC}
[[recipes]]
name = "Old"
film_simulation = "Provia"

[cache]
limit_mb = 500
"#
        );
        let (_tmp, path) = file(&text);
        let before = Settings::load(&path).unwrap();
        assert_eq!(before.recipes[0], recipe("Street", CLASSIC));
        let mut settings = before.clone();
        settings.recipes.remove(1);
        settings.recipes[0].name = "City".into();
        let velvia = "film_simulation = \"Velvia\"\ncolor = 2\n";
        settings.recipes.push(recipe("Hills", velvia));
        settings.save_changes(&path, &before).unwrap();
        assert_eq!(Settings::load(&path).unwrap(), settings);
        let saved = fs::read_to_string(&path).unwrap();
        let expected = format!(
            r#"# For the street
[[recipes]]
name = "City" # Ana's
{CLASSIC}
[[recipes]]
name = "Hills"
{velvia}
[cache]
limit_mb = 500
"#
        );
        assert!(saved.starts_with(&expected), "{saved}");

        // The last one takes the list with it.
        let before = settings.clone();
        settings.recipes.clear();
        settings.save_changes(&path, &before).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(!saved.contains("recipes"), "{saved}");
        assert_eq!(Settings::load(&path).unwrap(), settings);
    }

    #[test]
    fn a_photo_has_the_first_recipe_with_all_its_settings() {
        let settings = |text: &str| RecipeSettings::from_text(text).unwrap();
        let saved = Settings {
            recipes: vec![
                recipe("Hills", "film_simulation = \"Velvia\""),
                recipe(" ", CLASSIC),
                recipe("Street", CLASSIC),
                recipe("Street again", CLASSIC),
                recipe("Untoned", "film_simulation = \"Acros\""),
            ],
            ..Settings::default()
        };
        let name = |photo: &str| Some(saved.recipe_with(&settings(photo))?.name.as_str());
        assert_eq!(name(CLASSIC), Some("Street"));
        // One setting apart, and one that only the photo has.
        assert_eq!(name(&CLASSIC.replace("-1.5", "-1")), None);
        assert_eq!(name(&format!("{CLASSIC}clarity = 0\n")), None);
        // Toned, and not, as a recipe saved before Cerno read the toning.
        let toned = |warm, green| {
            format!("film_simulation = \"Acros\"\ntoning_warm = {warm}\ntoning_green = {green}\n")
        };
        assert_eq!(name(&toned(0, 0)), Some("Untoned"));
        assert_eq!((name(&toned(3, 0)), name(&toned(0, -3))), (None, None));
        assert_eq!(Settings::default().recipe_with(&settings(CLASSIC)), None);
    }

    #[test]
    fn two_recipes_with_one_name_keep_their_own_comments() {
        let (_tmp, path) = file(
            "# summer\n[[recipes]]\nname = \"Street\"\nfilm_simulation = \"Velvia\"\n\n\
             # winter\n[[recipes]]\nname = \"Street\"\nfilm_simulation = \"Provia\"\n",
        );
        let mut settings = Settings::load(&path).unwrap();
        settings.recipes.remove(0);
        settings.save(&path).unwrap();
        let saved = fs::read_to_string(&path).unwrap();
        assert!(saved.contains("# winter\n[[recipes]]"), "{saved}");
        assert!(!saved.contains("# summer"), "{saved}");
    }

    #[test]
    fn a_table_added_to_a_recipe_by_hand_stays_with_it() {
        let (_tmp, path) = file(
            "[[recipes]]\nname = \"Street\"\nfilm_simulation = \"Provia\"\n\n\
             [recipes.notes]\nauthor = \"Ana\"\n\n[[recipes.notes.days]]\nday = 1\n",
        );
        let mut settings = Settings::load(&path).unwrap();
        let hills = recipe("Hills", "film_simulation = \"Velvia\"");
        settings.recipes.push(hills);
        for _ in 0..2 {
            settings.save(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            let doc: DocumentMut = saved.parse().unwrap();
            let recipes = doc["recipes"].as_array_of_tables().unwrap().iter();
            let street = recipes
                .filter(|recipe| recipe.contains_key("notes"))
                .map(|recipe| recipe["name"].as_str());
            assert_eq!(street.collect::<Vec<_>>(), [Some("Street")], "{saved}");
            let days = saved.find("[[recipes.notes.days]]");
            assert!(days > saved.find("[recipes.notes]"), "{saved}");
            // The other way round for the second save.
            settings.recipes.swap(0, 1);
        }
    }

    #[test]
    fn the_comment_at_the_top_stays_when_what_follows_it_goes() {
        for (text, kept) in [
            ("# Synced\n\n# mine\n", "# Synced\n\n[cache]"),
            (
                "# Synced\n\n# for\n# all\n\n",
                "# Synced\n\n# for\n# all\n\n[cache]",
            ),
            // Right above the recipe, it's about the recipe.
            ("# mine\n", "[cache]"),
        ] {
            let recipe = "[[recipes]]\nname = \"Street\"\n\n[cache]\nlimit_mb = 500\n";
            let (_tmp, path) = file(&format!("{text}{recipe}"));
            let mut settings = Settings::load(&path).unwrap();
            settings.save(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.starts_with(&format!("{text}[[recipes]]")), "{saved}");
            settings.recipes.clear();
            settings.save(&path).unwrap();
            let saved = fs::read_to_string(&path).unwrap();
            assert!(saved.trim_start().starts_with(kept), "{saved}");
        }
    }

    #[test]
    fn a_recipe_written_by_hand_without_a_name_loads() {
        let (_tmp, path) = file("[[recipes]]\nfilm_simulation = \"Velvia\"\n");
        assert!(!Settings::load(&path).unwrap().recipes[0].has_name());
    }
}
