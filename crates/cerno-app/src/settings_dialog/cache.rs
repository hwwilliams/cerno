//! The Cache section of the Settings dialog: the cache's folder (D-115), its size limit (D-55), and
//! how much it holds (D-116).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::Cache;
use cerno_core::settings::megabytes;
use eframe::egui;

use super::{Open, SettingsDialog};
use crate::look;
use crate::task::Task;

/// The smallest size limit the dialog takes, in megabytes. One set lower by hand stays until it's
/// changed here.
const LEAST_LIMIT_MB: u64 = 100;

/// The cache, and how much it holds. It's kept outside the open dialog, so that closing the dialog
/// never waits for a big cache to empty.
pub(super) struct Held {
    pub(super) cache: Arc<Cache>,
    /// The folder the cache is in. Kept here, since asking the cache waits while it empties.
    pub(super) folder: PathBuf,
    /// The bytes, as of the last count, or what went wrong. None before the first count.
    size: Option<Result<u64, String>>,
    /// A count, or emptying the cache and then a count.
    pub(super) task: Option<Task<Counted>>,
    emptying: bool,
    /// Why the cache couldn't be emptied. It stays through later counts, until it has been shown.
    pub(super) not_emptied: Option<String>,
    /// The cache may have changed since the running count started, so another follows it.
    again: bool,
}

/// What a count found, and why the cache couldn't be emptied before it.
type Counted = (Result<u64, String>, Option<String>);

impl Held {
    pub(super) fn new(cache: Arc<Cache>) -> Held {
        Held {
            folder: cache.folder(),
            cache,
            size: None,
            task: None,
            emptying: false,
            not_emptied: None,
            again: false,
        }
    }

    /// Counts what the cache holds. A count that's running ends first, since dropping its task would
    /// make the window wait for it.
    pub(super) fn count(&mut self, ctx: &egui::Context) {
        if self.task.is_some() {
            self.again = true;
        } else {
            self.start(ctx, false);
        }
    }

    /// Counts what the cache holds, emptying it first when `empty` is set (D-116).
    fn start(&mut self, ctx: &egui::Context, empty: bool) {
        let cache = self.cache.clone();
        self.emptying = empty;
        if empty {
            self.not_emptied = None;
        }
        self.task = Some(Task::start(ctx, "cache", move || {
            let emptied = if empty { cache.empty() } else { Ok(()) };
            let size = cache.size();
            (
                size.map_err(|e| format!("Can't use the cache: {e}")),
                emptied.err().map(|e| format!("Can't empty the cache: {e}")),
            )
        }));
    }

    /// Takes in a count that has ended. Gives whether the cache was emptied.
    pub(super) fn poll(&mut self, ctx: &egui::Context) -> bool {
        let Some(result) = self.task.as_mut().and_then(Task::poll) else {
            return false;
        };
        self.task = None;
        let (size, not_emptied) = result.unwrap_or_else(|_| {
            let why = "Counting what the cache holds stopped partway.";
            (Err(why.to_owned()), None)
        });
        let mut emptied = std::mem::take(&mut self.emptying);
        if not_emptied.is_some() {
            emptied = false;
            self.not_emptied = not_emptied;
        }
        self.size = Some(size);
        if std::mem::take(&mut self.again) {
            self.start(ctx, false);
        }
        emptied
    }

    /// Waits for the cache to empty, if it is. Gives whether it was emptied.
    pub(super) fn finish(&mut self) -> bool {
        let result = self.task.as_mut().filter(|_| self.emptying);
        matches!(result.and_then(Task::wait), Some(Ok((_, None))))
    }

    /// Draws how much the cache holds, and the button that empties it. Gives whether that was
    /// clicked.
    fn show(&self, ui: &mut egui::Ui) -> bool {
        // On a line of its own, so the button stays put as the size changes.
        ui.label(match &self.size {
            Some(Ok(bytes)) => format!("In use: {}", megabytes(*bytes)),
            Some(Err(_)) => "In use: not known".to_owned(),
            None => "In use: counting…".to_owned(),
        });
        let row = ui.horizontal(|ui| {
            let button = egui::Button::new("Empty the cache");
            let clicked = ui.add_enabled(self.task.is_none(), button).clicked();
            if self.emptying {
                ui.spinner();
            }
            clicked
        });
        let size_error = self.size.as_ref().and_then(|size| size.as_ref().err());
        if let Some(why) = self.not_emptied.as_ref().or(size_error) {
            look::Warning::new(ui, why, ui.available_width()).show(ui);
        }
        row.inner
    }
}

/// The section's buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Click {
    /// Picks another folder for the cache.
    Browse,
    /// Empties the cache, at once.
    Empty,
}

impl SettingsDialog {
    pub(super) fn cache_clicked(&mut self, ctx: &egui::Context, click: Click) {
        match click {
            Click::Browse => {
                let Some(open) = &mut self.open else { return };
                let default = self.default_folder.as_deref();
                if let Some(folder) = (self.pick_folder)(open.folder(default)) {
                    let picked = Some(folder).filter(|f| Some(f.as_path()) != default);
                    open.draft.cache_folder = picked;
                }
            }
            Click::Empty => {
                if let Some(held) = &mut self.held {
                    held.start(ctx, true);
                }
            }
        }
    }
}

impl Open {
    /// The folder the cache goes in: the one picked, or else the default one.
    pub(super) fn folder<'a>(&'a self, default: Option<&'a Path>) -> Option<&'a Path> {
        self.draft.cache_folder.as_deref().or(default)
    }

    /// Whether Save moves the cache. The folder may differ from the one in use with nothing changed
    /// here, after an edit to the file by hand.
    pub(super) fn is_moving(&self, default: Option<&Path>, held: Option<&Held>) -> bool {
        held.is_some_and(|held| self.folder(default) != Some(&held.folder))
    }

    /// The size limit typed, or None when it isn't one the dialog takes.
    pub(super) fn limit_mb(&self) -> Option<u64> {
        // The file's numbers are signed.
        let limit = u64::try_from(self.limit.trim().parse::<i64>().ok()?).ok()?;
        (limit >= LEAST_LIMIT_MB || limit == self.saved.cache_limit_mb).then_some(limit)
    }

    /// The Cache section: its folder (D-115), its size limit (D-55), and how much it holds
    /// (D-116).
    pub(super) fn cache_section(
        &mut self,
        ui: &mut egui::Ui,
        can_save: bool,
        default_folder: Option<&Path>,
        held: Option<&Held>,
    ) -> Option<Click> {
        let mut clicked = None;
        ui.label(look::bold_text("Thumbnail cache"));
        ui.weak(
            "Holds a thumbnail of each photo, so folders open fast, and the last photo viewed in each \
             folder. Emptying it loses no marks. Thumbnails are made again as you browse.",
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(can_save, |ui| {
            if self.folder_and_limit(ui, default_folder, held) {
                clicked = Some(Click::Browse);
            }
        });
        if let Some(held) = held {
            ui.add_space(8.0);
            if held.show(ui) {
                clicked = Some(Click::Empty);
            }
        }
        clicked
    }

    /// The parts of the Cache section that wait for Save. Gives whether Browse… was clicked.
    fn folder_and_limit(
        &mut self,
        ui: &mut egui::Ui,
        default_folder: Option<&Path>,
        held: Option<&Held>,
    ) -> bool {
        ui.label("Folder");
        match self.folder(default_folder) {
            Some(folder) => ui.weak(folder.display().to_string()),
            None => ui.weak("There is no home folder to hold the default one."),
        };
        let browse = ui.horizontal_wrapped(|ui| {
            let browse = ui.button("Browse…").clicked();
            let default = egui::Button::new("Use the default folder");
            let picked = self.draft.cache_folder.is_some();
            if ui.add_enabled(picked, default).clicked() {
                self.draft.cache_folder = None;
            }
            // Beside the buttons, so nothing below moves when it comes.
            if self.is_moving(default_folder, held) {
                ui.weak("Save starts a new cache in this folder and deletes the old one.");
            }
            browse
        });

        ui.add_space(8.0);
        let label = ui.label("Size limit (MB)");
        ui.horizontal(|ui| {
            let limit = egui::TextEdit::singleline(&mut self.limit).desired_width(90.0);
            look::text_box(ui, limit).labelled_by(label.id);
            if self.limit_mb().is_none() {
                let text = format!("Type a whole number of MB, {LEAST_LIMIT_MB} or more.");
                look::Warning::new(ui, &text, ui.available_width()).show(ui);
            }
        });
        ui.weak(
            "A 3,000-photo shoot takes about 100–150 MB. When the cache is full, the photos viewed \
             longest ago go first.",
        );
        browse.inner
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use cerno_core::Settings;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::super::tests::{
        click, click_outside, click_save, dialog, is_off, limit, open, open_at, settle, shown,
        type_limit,
    };
    use super::super::{Save, Saved, Section};
    use super::*;
    use crate::thumbs::tests::{jpeg, photo};

    fn cache(harness: &Harness<'_, SettingsDialog>) -> Arc<Cache> {
        harness.state().held.as_ref().unwrap().cache.clone()
    }

    /// Keeps the thumbnail of one photo, made in `folder`, in the dialog's cache.
    fn keep_one(harness: &Harness<'_, SettingsDialog>, folder: &Path) {
        let photo = photo(folder, "photo", &jpeg(64, 48));
        cache(harness).thumbnail(&photo).unwrap();
    }

    /// A folder from a later start waits for that (D-142).
    #[test]
    fn an_error_from_emptying_the_cache_is_a_problem_until_settings_closes() {
        let (_tmp, _file, mut harness) = open_at(Section::Cache, "");
        assert!(!harness.state().shows_problem());
        let why = "Can't empty the cache: the disk is read-only";
        harness.state_mut().held.as_mut().unwrap().not_emptied = Some(why.to_owned());
        harness.run();
        harness.get_by_label(why);
        assert!(harness.state().shows_problem());
        harness.state_mut().close();
        assert!(!harness.state().shows_problem());

        // One that comes once Settings is closed has no dialog to wait for.
        harness.state_mut().held.as_mut().unwrap().not_emptied = Some(why.to_owned());
        assert!(!harness.state().shows_problem());
    }

    #[test]
    fn a_smaller_limit_drops_thumbnails_without_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let photo = photo(tmp.path(), "photo", &jpeg(64, 48));
        cache.thumbnail(&photo).unwrap();
        assert!(cache.size().unwrap() > 0);
        let cache = Arc::new(cache);
        let save = Save {
            file: tmp.path().join("settings.toml"),
            cache: Some(cache.clone()),
            folder: None,
            moving: false,
            shown: Settings::default(),
            settings: Settings {
                cache_limit_mb: 0,
                ..Settings::default()
            },
        };
        assert!(matches!(save.run(), Saved::Done(_)));
        assert_eq!(cache.size().unwrap(), 0);
    }

    #[test]
    fn a_limit_that_isnt_valid_says_so_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open("");
        for text in ["99", "1.5", "lots", "-200", "9223372036854775808"] {
            type_limit(&mut harness, text);
            harness.get_by_label_contains("Type a whole number of MB");
            assert!(is_off(&harness, "Save"), "with {text}");
        }
        // Save is off, so the dialog doesn't ask for it.
        click_outside(&mut harness);
        harness.get_by_label_contains("Correct them, or Cancel.");
        type_limit(&mut harness, "100");
        assert!(harness.query_by_label_contains("Type a whole").is_none());
        assert!(!is_off(&harness, "Save"));
    }

    #[test]
    fn a_lower_limit_set_by_hand_stays() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 20\n");
        assert!(harness.query_by_label_contains("Type a whole").is_none());
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 20);
    }

    /// Clicks Browse…, and picks `folder`.
    fn browse(harness: &mut Harness<'_, SettingsDialog>, folder: &Path) {
        let folder = folder.to_path_buf();
        harness.state_mut().pick_folder = Box::new(move |_| Some(folder.clone()));
        click(harness, "Browse…");
    }

    const DATABASE: &str = "cerno-cache.db";

    #[test]
    fn save_moves_the_cache_to_the_folder_picked_and_back_to_the_default() {
        let (tmp, file, mut harness) = open("");
        let (old, new) = (tmp.path().join("cache"), tmp.path().join("new"));
        cache(&harness).open().unwrap();
        fs::create_dir(&new).unwrap();
        browse(&mut harness, &new);
        harness.get_by_label(&new.display().to_string());
        harness.get_by_label_contains("deletes the old one");
        // Only Save moves it.
        assert!(!new.join(DATABASE).exists());
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        assert_eq!(
            Settings::load(&file).unwrap().cache_folder.as_ref(),
            Some(&new)
        );
        assert!(new.join(DATABASE).exists() && !old.join(DATABASE).exists());

        harness.state_mut().open();
        harness.run();
        click(&mut harness, "Use the default folder");
        harness.get_by_label(&old.display().to_string());
        click_save(&mut harness);
        assert_eq!(Settings::load(&file).unwrap().cache_folder, None);
        assert!(old.join(DATABASE).exists() && !new.join(DATABASE).exists());
    }

    #[test]
    fn picking_the_default_folder_keeps_none_in_the_file() {
        let (tmp, _file, mut harness) = open("");
        browse(&mut harness, &tmp.path().join("cache"));
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[test]
    fn a_folder_that_cant_be_used_says_why_and_nothing_is_saved() {
        let text = "[cache]\nlimit_mb = 500\n";
        let (tmp, file, mut harness) = open(text);
        cache(&harness).open().unwrap();
        let bad = tmp.path().join("a-file");
        fs::write(&bad, "").unwrap();
        browse(&mut harness, &bad);
        click_save(&mut harness);
        assert!(harness.state().is_open());
        harness.get_by_label_contains(&format!("Can't keep the cache in {}", bad.display()));
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert!(tmp.path().join("cache").join(DATABASE).exists());
    }

    #[test]
    fn emptying_the_cache_shows_its_new_size_and_waits_for_no_save() {
        let text = "[cache]\nlimit_mb = 500\n";
        let (tmp, file, mut harness) = open(text);
        keep_one(&harness, tmp.path());
        click(&mut harness, "Cancel");
        harness.state_mut().open();
        harness.run_ok();
        settle(&mut harness);
        harness.get_by_label("In use: less than 1 MB");
        // Changes not saved yet stay as they are.
        type_limit(&mut harness, "250");
        click(&mut harness, "Empty the cache");
        settle(&mut harness);
        harness.get_by_label("In use: 0 MB");
        assert_eq!(limit(&harness), "250");
        assert_eq!(fs::read_to_string(&file).unwrap(), text);
        assert_eq!(cache(&harness).size().unwrap(), 0);
    }

    #[test]
    fn a_count_that_is_running_is_never_waited_for_and_another_follows_it() {
        let (tmp, _file, mut harness) = open("");
        settle(&mut harness);
        keep_one(&harness, tmp.path());
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let task = Task::start(&harness.ctx.clone(), "test", move || {
            let _ = wait.recv_timeout(Duration::from_secs(10));
            (Ok(0), Some("Can't empty the cache: it's busy".to_owned()))
        });
        harness.state_mut().held.as_mut().unwrap().task = Some(task);
        click(&mut harness, "Cancel");
        let start = Instant::now();
        harness.state_mut().open();
        harness.step();
        assert!(start.elapsed() < Duration::from_secs(5));
        end.send(()).unwrap();
        settle(&mut harness);
        harness.get_by_label("In use: less than 1 MB");
        // The count that followed doesn't hide what went wrong before it. Once seen, it goes.
        harness.get_by_label_contains("it's busy");
        click(&mut harness, "Cancel");
        harness.state_mut().open();
        harness.run_ok();
        settle(&mut harness);
        assert!(harness.query_by_label_contains("it's busy").is_none());
    }

    #[test]
    fn the_cache_is_counted_once_its_section_opens() {
        let (_tmp, _file, mut harness) = open_at(Section::Marking, "");
        let counts = |harness: &Harness<'_, SettingsDialog>| {
            let held = harness.state().held.as_ref().unwrap();
            held.task.is_some() || held.size.is_some()
        };
        assert!(!counts(&harness));
        click(&mut harness, "Cache");
        assert!(counts(&harness));
        settle(&mut harness);
        harness.get_by_label("In use: 0 MB");
    }

    #[test]
    fn a_folder_changed_by_hand_is_moved_to_on_save() {
        let (tmp, file, mut harness) = open("");
        let (old, new) = (tmp.path().join("cache"), tmp.path().join("new"));
        cache(&harness).open().unwrap();
        click(&mut harness, "Cancel");
        let text = format!("[cache]\nfolder = {:?}\n", new.to_str().unwrap());
        fs::write(&file, text).unwrap();
        harness.state_mut().open();
        harness.run_ok();
        settle(&mut harness);
        harness.get_by_label(&new.display().to_string());
        harness.get_by_label_contains("deletes the old one");
        type_limit(&mut harness, "250");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        assert!(new.join(DATABASE).exists() && !old.join(DATABASE).exists());
        assert_eq!(
            Settings::load(&file).unwrap().cache_folder.as_ref(),
            Some(&new)
        );
    }

    #[test]
    fn a_folder_changed_by_hand_while_the_dialog_is_open_is_shown_before_it_is_used() {
        // The first edit comes before the dialog opens, or not at all.
        for first in [None, Some("first")] {
            let (tmp, file, mut harness) = open("");
            cache(&harness).open().unwrap();
            let write = |name: &str| {
                let folder = tmp.path().join(name);
                let text = format!("[cache]\nfolder = {:?}\n", folder.to_str().unwrap());
                fs::write(&file, text).unwrap();
                folder
            };
            if let Some(first) = first {
                click(&mut harness, "Cancel");
                write(first);
                harness.state_mut().open();
                harness.run_ok();
            }
            let new = write("new");
            type_limit(&mut harness, "250");
            click_save(&mut harness);
            harness.get_by_label_contains("Save again to move it there");
            harness.get_by_label(&new.display().to_string());
            assert!(!new.join(DATABASE).exists(), "after {first:?}");

            click_save(&mut harness);
            assert!(!harness.state().is_open());
            assert!(new.join(DATABASE).exists(), "after {first:?}");
            assert_eq!(cache(&harness).folder(), new);
            let settings = Settings::load(&file).unwrap();
            assert_eq!(settings.cache_folder, Some(new));
            assert_eq!(settings.cache_limit_mb, 250);
        }
    }

    #[test]
    fn the_default_folder_written_out_is_no_move() {
        let (tmp, file, mut harness) = open("");
        keep_one(&harness, tmp.path());
        click(&mut harness, "Cancel");
        let default = tmp.path().join("cache");
        let text = format!("[cache]\nfolder = {:?}\n", default.to_str().unwrap());
        fs::write(&file, text).unwrap();
        harness.state_mut().open();
        harness.run_ok();
        click(&mut harness, "Use the default folder");
        assert!(harness.query_by_label_contains("deletes the old").is_none());
        click_save(&mut harness);
        assert_eq!(Settings::load(&file).unwrap().cache_folder, None);
        assert!(cache(&harness).size().unwrap() > 0);
    }

    #[cfg(unix)]
    #[test]
    fn an_old_cache_that_cant_be_deleted_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let (tmp, _file, mut harness) = open("");
        let (old, new) = (tmp.path().join("cache"), tmp.path().join("new"));
        keep_one(&harness, tmp.path());
        fs::set_permissions(&old, fs::Permissions::from_mode(0o555)).unwrap();
        // Root can delete anywhere.
        let root = fs::write(old.join("try"), "").is_ok();
        browse(&mut harness, &new);
        click_save(&mut harness);
        fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
        if root {
            return;
        }
        let database = old.join(DATABASE).display().to_string();
        harness.get_by_label_contains(&database);
        harness.get_by_label("In use: 0 MB");
        // It's saved and moved, so there's nothing left to do.
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
        assert!(harness.query_by_label_contains("deletes the old").is_none());
    }

    #[test]
    fn the_cache_can_be_emptied_with_no_settings_file() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        let cache = Cache::new(&folder, 1_000_000_000);
        let mut harness = shown(dialog(None, Some(cache), folder));
        settle(&mut harness);
        let off = |label| is_off(&harness, label);
        assert!(off("Browse…") && off("Save") && !off("Empty the cache"));
    }

    #[test]
    fn with_no_cache_the_folder_waits_for_the_next_start() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        let mut harness = shown(dialog(Some(file.clone()), None, "/none".into()));
        let new = tmp.path().join("new");
        browse(&mut harness, &new);
        click_save(&mut harness);
        harness.get_by_label_contains("from its next start");
        assert_eq!(Settings::load(&file).unwrap().cache_folder, Some(new));
    }

    #[test]
    fn a_cache_that_cant_be_used_says_why() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        fs::write(&folder, "").unwrap();
        let cache = Cache::new(&folder, 1_000_000_000);
        let file = tmp.path().join("settings.toml");
        let mut harness = shown(dialog(Some(file), Some(cache), folder));
        settle(&mut harness);
        harness.get_by_label_contains("Can't use the cache: ");
        click(&mut harness, "Empty the cache");
        settle(&mut harness);
        harness.get_by_label_contains("Can't empty the cache: ");
    }

    #[test]
    fn sizes_read_in_megabytes() {
        assert_eq!(megabytes(0), "0 MB");
        assert_eq!(megabytes(999_999), "less than 1 MB");
        assert_eq!(megabytes(1_000_000), "1 MB");
        assert_eq!(megabytes(420_900_000), "420 MB");
    }

    #[test]
    fn a_save_that_fails_says_why_and_keeps_the_dialog_open() {
        let (tmp, file, mut harness) = open("");
        let new = tmp.path().join("new");
        keep_one(&harness, tmp.path());
        type_limit(&mut harness, "250");
        browse(&mut harness, &new);
        // A folder in the file's place can't be written over.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        click_save(&mut harness);
        assert!(harness.state().is_open());
        harness.get_by_label_contains("Can't save the settings");
        assert_eq!(limit(&harness), "250");
        assert_eq!(harness.state().in_use, Settings::default());
        // The cache stays where it was, and so do its thumbnails.
        assert!(cache(&harness).size().unwrap() > 0);
        assert!(!new.join(DATABASE).exists());
    }

    #[test]
    fn settings_saved_but_not_in_use_cant_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        // The cache's folder is a file, so the cache can't open.
        fs::write(tmp.path().join("cache"), "").unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let folder = tmp.path().join("cache");
        let mut harness = shown(dialog(Some(file.clone()), Some(cache), folder));
        type_limit(&mut harness, "250");
        click_save(&mut harness);
        harness.get_by_label_contains("The settings are saved, but Cerno can't use the cache");
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 250);
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
        assert_eq!(harness.state().in_use.cache_limit_mb, 250);
    }

    #[test]
    fn the_limits_box_has_an_outline_that_turns_blue_with_the_focus() {
        let _turn = crate::graphics_turn::wait();
        let (_tmp, _file, mut harness) = open("");
        let edge = |harness: &mut Harness<'_, SettingsDialog>| {
            let field = harness.get_by_label("Size limit (MB)").rect();
            let image = harness.render().unwrap();
            let at = egui::pos2(field.center().x, field.top() + 0.5);
            let pixel = image.get_pixel(at.x as u32, at.y as u32).0;
            egui::Color32::from_rgb(pixel[0], pixel[1], pixel[2])
        };
        assert_eq!(edge(&mut harness), look::EDGE);
        harness.get_by_label("Size limit (MB)").focus();
        harness.run();
        assert_eq!(edge(&mut harness), look::HERE);
    }
}
