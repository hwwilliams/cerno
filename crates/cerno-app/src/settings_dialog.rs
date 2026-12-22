//! The Settings dialog, over the browser view or full view (D-54). A list on the left switches
//! between its sections. Save keeps the changes, and Cancel and Esc drop them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{Cache, Settings};
use eframe::egui;

use crate::look;
use crate::task::Task;

/// The dialog's size, in a window with room for it.
const SIZE: egui::Vec2 = egui::vec2(832.0, 600.0);

/// The space between the dialog's edges and what's in it.
const MARGIN: i8 = 14;

/// The least space between the dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The width of the list of sections.
const LIST_WIDTH: f32 = 160.0;

/// The smallest size limit the dialog takes, in megabytes. One set lower by hand stays until it's
/// changed here.
const LEAST_LIMIT_MB: u64 = 100;

/// The sections finished so far, in the order they're listed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Cache,
}

impl Section {
    const ALL: [Section; 1] = [Section::Cache];

    fn name(self) -> &'static str {
        match self {
            Section::Cache => "Cache",
        }
    }

    /// What the section is called where the window keeps the one used last.
    pub fn key(self) -> &'static str {
        match self {
            Section::Cache => "cache",
        }
    }

    /// The section `key` names. One this Cerno doesn't have gives the first.
    pub fn from_key(key: &str) -> Section {
        Section::ALL
            .into_iter()
            .find(|section| section.key() == key)
            .unwrap_or_default()
    }
}

/// The dialog, open or closed.
pub struct SettingsDialog {
    /// The settings file. None when there's no home folder to hold it.
    pub file: Option<PathBuf>,
    cache: Option<Arc<Cache>>,
    /// The section shown, or shown last.
    pub section: Section,
    open: Option<Open>,
}

/// What the dialog holds while it's open.
struct Open {
    /// The settings as they are in the file.
    saved: Settings,
    /// The cache's size limit as typed, in megabytes.
    limit: String,
    /// What went wrong: with reading the file, and then with the last save.
    problem: Option<String>,
    /// A click outside found changes, so the dialog asks to save or cancel (D-39).
    ask: bool,
    saving: Option<Task<Saved>>,
    /// The size last drawn at.
    size: egui::Vec2,
    /// The dialog hasn't been drawn yet, so nothing in it has the keyboard focus.
    new: bool,
}

/// How a save went.
#[derive(Debug)]
enum Saved {
    Done,
    /// The file has these settings now, but they couldn't take effect.
    NotInUse(Box<Settings>, String),
    /// Nothing changed.
    Failed(String),
}

impl SettingsDialog {
    pub fn new(file: Option<PathBuf>, cache: Option<Arc<Cache>>) -> SettingsDialog {
        SettingsDialog {
            file,
            cache,
            section: Section::default(),
            open: None,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens the dialog on the section shown last. The file is read again, so a change made to it
    /// by hand since Cerno started isn't lost in the next save.
    pub fn open(&mut self) {
        if self.is_open() {
            return;
        }
        let (saved, problem) = match &self.file {
            None => (
                Settings::default(),
                Some("There is no home folder to keep the settings in.".to_owned()),
            ),
            Some(file) => match Settings::load(file) {
                Ok(settings) => (settings, None),
                Err(e) => (Settings::default(), Some(cant_read(&e))),
            },
        };
        self.open = Some(Open {
            limit: saved.cache_limit_mb.to_string(),
            saved,
            problem,
            ask: false,
            saving: None,
            size: egui::Vec2::ZERO,
            new: true,
        });
    }

    /// Draws the dialog when it's open. Call it last in the frame, so it's over everything else.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(open) = &mut self.open else {
            return;
        };
        if open.take_in_save() {
            self.open = None;
            return;
        }
        let size = SIZE
            .min(ctx.content_rect().size() - egui::Vec2::splat(2.0 * (AROUND + f32::from(MARGIN))))
            .max(egui::Vec2::ZERO);
        if size != open.size {
            // egui centres the dialog by its size in the last frame, so it takes another one.
            open.size = size;
            ctx.request_repaint();
        }
        let section = &mut self.section;
        let can_save = self.file.is_some();
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .backdrop_color(look::BEHIND_DIALOG)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, |ui| open.contents(ui, size, section, can_save));
        if !open.is_changed() {
            open.ask = false;
        }
        // A save that has started runs to its end, since it may fail and have to say so.
        if open.saving.is_some() {
            return;
        }
        let outside = modal.backdrop_response.clicked();
        let dismissed = modal.should_close() && !(outside && open.is_changed());
        if dismissed || modal.inner == Some(Button::Cancel) {
            self.open = None;
        } else if outside {
            open.ask = true;
        } else if modal.inner == Some(Button::Save)
            && let (Some(file), Some(settings)) = (self.file.clone(), open.settings())
        {
            let (cache, shown) = (self.cache.clone(), open.saved.clone());
            open.problem = None;
            open.ask = false;
            open.saving = Some(Task::start(ctx, "settings", move || {
                save(&file, cache.as_deref(), &shown, &settings)
            }));
        }
    }
}

/// The buttons that end the dialog.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Button {
    Save,
    Cancel,
}

impl Open {
    /// Takes in a save that has ended. Gives whether it went well, so the dialog can close.
    fn take_in_save(&mut self) -> bool {
        let Some(result) = self.saving.as_mut().and_then(Task::poll) else {
            return false;
        };
        self.saving = None;
        match result {
            Ok(Saved::Done) => return true,
            Ok(Saved::NotInUse(settings, why)) => {
                // Cancel can't take these back any more.
                self.limit = settings.cache_limit_mb.to_string();
                self.saved = *settings;
                self.problem = Some(why);
            }
            Ok(Saved::Failed(why)) => self.problem = Some(why),
            Err(_) => self.problem = Some("Saving the settings stopped partway.".to_owned()),
        }
        false
    }

    /// The settings as the dialog has them, or None when one of them isn't valid.
    fn settings(&self) -> Option<Settings> {
        Some(Settings {
            cache_limit_mb: self.limit_mb()?,
            ..self.saved.clone()
        })
    }

    /// The size limit typed, or None when it isn't one the dialog takes.
    fn limit_mb(&self) -> Option<u64> {
        let limit = self.limit.trim().parse().ok()?;
        (limit >= LEAST_LIMIT_MB || limit == self.saved.cache_limit_mb).then_some(limit)
    }

    /// Whether something in the dialog differs from the file.
    fn is_changed(&self) -> bool {
        self.settings().as_ref() != Some(&self.saved)
    }

    /// Draws what's in the dialog, `size` big. Gives the button clicked at its foot.
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        section: &mut Section,
        can_save: bool,
    ) -> Option<Button> {
        let (_, space) = ui.allocate_space(size);
        // What's too wide for a small window is cut off, rather than making the dialog wider.
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(space));
        let gap = ui.spacing().item_spacing.y + 4.0;
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        let part = |rect| egui::UiBuilder::new().max_rect(rect);

        let title = ui.scope_builder(part(space), |ui| ui.heading("Settings"));
        let top = (title.response.rect.bottom() + gap).min(space.bottom());
        let mut middle = space.with_min_y(top);
        ui.painter().hline(space.x_range(), middle.top(), line);

        // From the bottom up: the buttons, what went wrong, and then the sections in what's left.
        // In a window too small for all of it, the sections are squeezed out first.
        let foot = space.with_min_y((space.bottom() - ui.spacing().interact_size.y).max(top));
        middle.max.y = (foot.top() - gap).max(top);
        if let Some(problem) = &self.problem {
            let warning = look::Warning::new(ui, problem, space.width());
            let rect = middle.with_min_y((middle.bottom() - warning.size().y).max(top));
            ui.scope_builder(part(rect), |ui| {
                ui.shrink_clip_rect(rect);
                warning.show(ui)
            });
            middle.max.y = (rect.top() - gap).max(top);
        }
        ui.painter().hline(space.x_range(), middle.bottom(), line);

        let middle = middle.with_min_y((top + gap).min(middle.bottom()));
        let list = middle.with_max_x((middle.left() + LIST_WIDTH).min(middle.right()));
        ui.scope_builder(part(list), |ui| {
            ui.shrink_clip_rect(list);
            self.list(ui, section);
        });
        ui.painter()
            .vline(list.right() + gap, middle.y_range(), line);
        let rest = middle.with_min_x((list.right() + 2.0 * gap).min(middle.right()));
        ui.scope_builder(part(rest), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(section.key())
                .auto_shrink(false)
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    ui.add_enabled_ui(can_save && self.saving.is_none(), |ui| match section {
                        Section::Cache => self.cache_section(ui),
                    });
                });
        });
        ui.scope_builder(part(foot), |ui| self.foot(ui, can_save))
            .inner
    }

    /// The list of sections, with `shown` lit.
    fn list(&mut self, ui: &mut egui::Ui, shown: &mut Section) {
        for section in Section::ALL {
            let row = egui::Button::selectable(*shown == section, section.name())
                .min_size(egui::vec2(ui.available_width(), 0.0));
            let row = ui.add(row);
            if row.clicked() {
                *shown = section;
            }
            // The keyboard starts in the dialog, not on what's behind it.
            if self.new && *shown == section {
                row.request_focus();
                self.new = false;
            }
        }
    }

    /// The line at the foot of the dialog: Save, Cancel, and what's going on.
    fn foot(&mut self, ui: &mut egui::Ui, can_save: bool) -> Option<Button> {
        let mut clicked = None;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let idle = self.saving.is_none();
            let ready = can_save && idle && self.settings().is_some();
            if ui.add_enabled(ready, look::finish_button("Save")).clicked() {
                clicked = Some(Button::Save);
            }
            if ui.add_enabled(idle, egui::Button::new("Cancel")).clicked() {
                clicked = Some(Button::Cancel);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.shrink_clip_rect(ui.max_rect());
                if !idle {
                    ui.spinner();
                    ui.weak("Saving…");
                } else if self.ask && self.is_changed() {
                    let text = if self.settings().is_some() {
                        "Unsaved changes. Save, or Cancel."
                    } else {
                        "Unsaved changes. Correct them, or Cancel."
                    };
                    look::Warning::new(ui, text, f32::INFINITY).show(ui);
                }
            });
        });
        clicked
    }

    /// The Cache section: its size limit (D-55).
    fn cache_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Thumbnail cache");
        ui.weak("Holds a thumbnail of each photo, so folders open fast.");
        ui.add_space(8.0);
        let label = ui.label("Size limit (MB)");
        let limit = egui::TextEdit::singleline(&mut self.limit).desired_width(90.0);
        look::text_box(ui, limit).labelled_by(label.id);
        if self.limit_mb().is_none() {
            let text = format!("Type a whole number of MB, {LEAST_LIMIT_MB} or more.");
            look::Warning::new(ui, &text, ui.available_width()).show(ui);
        }
        ui.weak(
            "A 3,000-photo shoot takes about 100–150 MB. When the cache is full, the photos viewed \
             longest ago go first.",
        );
    }
}

/// Says that the settings file can't be used, and what a save does with it (D-114).
fn cant_read(e: &io::Error) -> String {
    let mut text = format!("Can't use the settings file, so these are the defaults: {e}.");
    if e.kind() == io::ErrorKind::InvalidData {
        text.push_str(" Save keeps a copy of the old file.");
    }
    text
}

/// Saves in `file` what `settings` changed from the ones `shown`, and puts it to use. The file is
/// read again first, so a value changed there while the dialog was open stays. A smaller size
/// limit drops thumbnails, which can take a while.
fn save(file: &Path, cache: Option<&Cache>, shown: &Settings, settings: &Settings) -> Saved {
    // A file that can't be used has nothing to keep, beyond the copy the save makes.
    let mut now = Settings::load(file).unwrap_or_else(|_| shown.clone());
    if settings.cache_limit_mb != shown.cache_limit_mb {
        now.cache_limit_mb = settings.cache_limit_mb;
    }
    if let Err(e) = now.save(file) {
        return Saved::Failed(format!("Can't save the settings: {e}"));
    }
    if let Some(cache) = cache
        && let Err(e) = cache.set_limit(now.cache_limit())
    {
        let why = format!("The settings are saved, but Cerno can't use the cache: {e}");
        return Saved::NotInUse(Box::new(now), why);
    }
    Saved::Done
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::thumbs::tests::jpeg;

    /// The dialog, open on the settings in `text`, and the file that holds them.
    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let dialog = SettingsDialog::new(Some(file.clone()), Some(Arc::new(cache)));
        (tmp, file, shown(dialog))
    }

    fn shown(mut dialog: SettingsDialog) -> Harness<'static, SettingsDialog> {
        dialog.open();
        let mut harness = Harness::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_ui_state(
                |ui, dialog: &mut SettingsDialog| dialog.show(ui.ctx()),
                dialog,
            );
        harness.run();
        harness
    }

    /// Types `text` over what the size limit's field holds.
    fn type_limit(harness: &mut Harness<'_, SettingsDialog>, text: &str) {
        harness.get_by_label("Size limit (MB)").focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.run();
        harness.get_by_label("Size limit (MB)").type_text(text);
        harness.run();
    }

    fn click(harness: &mut Harness<'_, SettingsDialog>, label: &str) {
        harness.get_by_label(label).click();
        // A save draws its spinner until it ends, so the frames may never settle.
        harness.run_ok();
    }

    /// The size limit the field shows.
    fn limit(harness: &Harness<'_, SettingsDialog>) -> String {
        let field = harness.get_by_label("Size limit (MB)");
        field.accesskit_node().value().unwrap_or_default()
    }

    fn click_save(harness: &mut Harness<'_, SettingsDialog>) {
        click(harness, "Save");
        settle(harness);
    }

    /// Draws frames until a save has ended.
    fn settle(harness: &mut Harness<'_, SettingsDialog>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while harness
            .state()
            .open
            .as_ref()
            .is_some_and(|o| o.saving.is_some())
        {
            assert!(Instant::now() < deadline, "the save never ended");
            std::thread::sleep(Duration::from_millis(1));
            harness.step();
        }
        harness.run();
    }

    fn click_outside(harness: &mut Harness<'_, SettingsDialog>) {
        let corner = egui::pos2(5.0, 5.0);
        harness.hover_at(corner);
        harness.run();
        harness.drag_at(corner);
        harness.run();
        harness.drop_at(corner);
        harness.run();
    }

    #[test]
    fn save_writes_the_limit_and_the_cache_takes_it_at_once() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 500 # by hand\n");
        type_limit(&mut harness, "250");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 250);
        assert!(fs::read_to_string(&file).unwrap().contains("# by hand"));
    }

    #[test]
    fn a_smaller_limit_drops_thumbnails_without_a_restart() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let photo = tmp.path().join("a.jpg");
        fs::write(&photo, jpeg(64, 48)).unwrap();
        cache
            .thumbnail(&cerno_core::pair([photo]).remove(0))
            .unwrap();
        assert!(cache.size().unwrap() > 0);
        let settings = Settings {
            cache_limit_mb: 0,
            ..Settings::default()
        };
        let file = tmp.path().join("settings.toml");
        let saved = save(&file, Some(&cache), &Settings::default(), &settings);
        assert!(matches!(saved, Saved::Done));
        assert_eq!(cache.size().unwrap(), 0);
    }

    #[test]
    fn cancel_and_esc_leave_the_file_as_it_was() {
        let text = "[cache]\nlimit_mb = 500\n";
        for escape in [false, true] {
            let (_tmp, file, mut harness) = open(text);
            type_limit(&mut harness, "250");
            if escape {
                harness.key_press(egui::Key::Escape);
                harness.run();
            } else {
                click(&mut harness, "Cancel");
            }
            assert!(!harness.state().is_open(), "with Esc: {escape}");
            assert_eq!(fs::read_to_string(&file).unwrap(), text);
        }
    }

    #[test]
    fn a_click_outside_closes_the_dialog_only_when_nothing_changed() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 500\n");
        click_outside(&mut harness);
        assert!(!harness.state().is_open());

        harness.state_mut().open();
        harness.run();
        type_limit(&mut harness, "250");
        assert!(harness.query_by_label_contains("Unsaved changes").is_none());
        click_outside(&mut harness);
        assert!(harness.state().is_open());
        harness.get_by_label_contains("Unsaved changes");
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 500);

        // Typed back as it was, nothing is unsaved, and the next change starts afresh.
        type_limit(&mut harness, "500");
        assert!(harness.query_by_label_contains("Unsaved changes").is_none());
        type_limit(&mut harness, "300");
        assert!(harness.query_by_label_contains("Unsaved changes").is_none());
        type_limit(&mut harness, "500");
        click_outside(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn a_limit_that_isnt_valid_says_so_and_turns_save_off() {
        let (_tmp, _file, mut harness) = open("");
        for text in ["99", "1.5", "lots", "-200", "99999999999999999999"] {
            type_limit(&mut harness, text);
            harness.get_by_label_contains("Type a whole number of MB");
            let save = harness.get_by_label("Save");
            assert!(save.accesskit_node().is_disabled(), "with {text}");
        }
        // Save is off, so the dialog doesn't ask for it.
        click_outside(&mut harness);
        harness.get_by_label_contains("Correct them, or Cancel.");
        type_limit(&mut harness, "100");
        assert!(harness.query_by_label_contains("Type a whole").is_none());
        assert!(!harness.get_by_label("Save").accesskit_node().is_disabled());
    }

    #[test]
    fn a_lower_limit_set_by_hand_stays() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 20\n");
        assert!(harness.query_by_label_contains("Type a whole").is_none());
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 20);
    }

    #[test]
    fn a_change_made_by_hand_shows_the_next_time_the_dialog_opens() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 500\n");
        click(&mut harness, "Cancel");
        fs::write(&file, "[cache]\nlimit_mb = 700\n").unwrap();
        harness.state_mut().open();
        harness.run();
        assert_eq!(limit(&harness), "700");
    }

    #[test]
    fn a_change_made_by_hand_while_the_dialog_is_open_stays() {
        // Damaged as the dialog opens, or not.
        for text in ["[cache]\nlimit_mb = 500\n", "not toml"] {
            let (_tmp, file, mut harness) = open(text);
            fs::write(&file, "[marking]\ngo_to_next = false\n").unwrap();
            type_limit(&mut harness, "250");
            click_save(&mut harness);
            assert!(!harness.state().is_open());
            let settings = Settings::load(&file).unwrap();
            assert_eq!(settings.cache_limit_mb, 250);
            assert!(!settings.go_to_next, "from {text}");
        }
    }

    #[test]
    fn nothing_closes_the_dialog_while_it_saves() {
        let (_tmp, _file, mut harness) = open("");
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let task = Task::start(&harness.ctx.clone(), "test", move || {
            let _ = wait.recv_timeout(Duration::from_secs(10));
            Saved::Done
        });
        harness.state_mut().open.as_mut().unwrap().saving = Some(task);
        harness.run_ok();
        harness.key_press(egui::Key::Escape);
        harness.run_ok();
        let corner = egui::pos2(5.0, 5.0);
        harness.hover_at(corner);
        harness.drag_at(corner);
        harness.drop_at(corner);
        harness.run_ok();
        assert!(harness.state().is_open());
        for button in ["Save", "Cancel"] {
            let button = harness.get_by_label(button);
            assert!(button.accesskit_node().is_disabled());
        }
        end.send(()).unwrap();
        settle(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn in_a_small_window_the_parts_stay_apart_and_inside() {
        let (_tmp, _file, mut harness) = open("not toml");
        type_limit(&mut harness, "5");
        for size in [[400.0, 300.0], [200.0, 200.0], [120.0, 90.0], [20.0, 20.0]] {
            harness.set_size(size.into());
            harness.run();
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            let title = harness.get_by_label("Settings").rect();
            let cancel = harness.get_by_label("Cancel").rect();
            if size[0] >= 200.0 {
                assert!(title.bottom() <= cancel.top(), "at {size:?}");
                assert!(window.contains_rect(cancel), "at {size:?}: {cancel:?}");
            }
        }
    }

    #[test]
    fn a_damaged_file_says_so_and_is_kept_on_save() {
        let (_tmp, file, mut harness) = open("not toml");
        harness.get_by_label_contains("these are the defaults: line 1: ");
        harness.get_by_label_contains("Save keeps a copy");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        let copy = file.with_file_name("settings.toml.bak");
        assert_eq!(fs::read_to_string(copy).unwrap(), "not toml");
    }

    #[test]
    fn a_save_that_fails_says_why_and_keeps_the_dialog_open() {
        let (_tmp, file, mut harness) = open("");
        type_limit(&mut harness, "250");
        // A folder in the file's place can't be written over.
        fs::remove_file(&file).unwrap();
        fs::create_dir(&file).unwrap();
        click_save(&mut harness);
        assert!(harness.state().is_open());
        harness.get_by_label_contains("Can't save the settings");
        assert_eq!(limit(&harness), "250");
    }

    #[test]
    fn settings_saved_but_not_in_use_cant_be_cancelled() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        // The cache's folder is a file, so the cache can't open.
        fs::write(tmp.path().join("cache"), "").unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let mut harness = shown(SettingsDialog::new(
            Some(file.clone()),
            Some(Arc::new(cache)),
        ));
        type_limit(&mut harness, "250");
        click_save(&mut harness);
        harness.get_by_label_contains("The settings are saved, but Cerno can't use the cache");
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 250);
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
    }

    #[test]
    fn with_no_home_folder_save_is_off() {
        let harness = shown(SettingsDialog::new(None, None));
        harness.get_by_label_contains("no home folder");
        // With nothing to save, the limit can't be changed either.
        for label in ["Save", "Size limit (MB)"] {
            let node = harness.get_by_label(label);
            assert!(node.accesskit_node().is_disabled(), "{label}");
        }
    }

    #[test]
    fn the_limits_box_has_an_outline_that_turns_blue_with_the_focus() {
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

    #[test]
    fn the_keyboard_alone_changes_the_limit() {
        let (_tmp, file, mut harness) = open("");
        // From the section, where the focus starts, to the limit, and on to Save.
        harness.key_press(egui::Key::Tab);
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("300".into()));
        harness.run();
        harness.key_press(egui::Key::Tab);
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.run_ok();
        settle(&mut harness);
        assert!(!harness.state().is_open());
        assert_eq!(Settings::load(&file).unwrap().cache_limit_mb, 300);
    }

    #[test]
    fn a_section_is_found_by_its_key() {
        for section in Section::ALL {
            assert_eq!(Section::from_key(section.key()), section);
        }
        assert_eq!(Section::from_key("from a later Cerno"), Section::default());
    }
}
