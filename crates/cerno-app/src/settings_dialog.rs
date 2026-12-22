//! The Settings dialog, over the browser view or full view (D-54). A list on the left switches
//! between its sections. Save keeps the changes, and Cancel and Esc drop them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::settings::MB;
use cerno_core::{Cache, Settings, cache};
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
    /// The settings Cerno uses: those from its start, or from the last save since then.
    pub in_use: Settings,
    /// The settings file. None when there's no home folder to hold it.
    pub file: Option<PathBuf>,
    /// The folder the cache is in when none is picked. None when there's no home folder.
    pub(crate) default_folder: Option<PathBuf>,
    /// Asks for a folder, starting at the one given. A field, so that a test can answer.
    pub(crate) pick_folder: PickFolder,
    /// The section shown, or shown last.
    pub section: Section,
    open: Option<Open>,
    /// None when Cerno runs without a cache.
    held: Option<Held>,
}

/// The cache, and how much it holds. It's kept outside the open dialog, so that closing the dialog
/// never waits for a big cache to empty.
struct Held {
    cache: Arc<Cache>,
    /// The folder the cache is in. Kept here, since asking the cache waits while it empties.
    folder: PathBuf,
    /// The bytes, as of the last count, or what went wrong. None before the first count.
    size: Option<Result<u64, String>>,
    /// A count, or emptying the cache and then a count.
    task: Option<Task<Counted>>,
    emptying: bool,
    /// Why the cache couldn't be emptied. It stays through later counts, until it has been shown.
    not_emptied: Option<String>,
    /// The cache may have changed since the running count started, so another follows it.
    again: bool,
}

/// What a count found, and why the cache couldn't be emptied before it.
type Counted = (Result<u64, String>, Option<String>);

impl Held {
    fn new(cache: Arc<Cache>) -> Held {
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
    fn count(&mut self, ctx: &egui::Context) {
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
    fn poll(&mut self, ctx: &egui::Context) -> bool {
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

/// `bytes` in whole megabytes, as the size limit is given.
fn megabytes(bytes: u64) -> String {
    match bytes {
        1..MB => "less than 1 MB".to_owned(),
        _ => format!("{} MB", bytes / MB),
    }
}

pub(crate) type PickFolder = Box<dyn Fn(Option<&Path>) -> Option<PathBuf>>;

/// What the dialog holds while it's open.
struct Open {
    /// The settings as they are in the file.
    saved: Settings,
    /// The settings with the changes made here, apart from what's typed.
    draft: Settings,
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
    /// The file has these settings now.
    Done(Box<Settings>),
    /// It has these, but something else went wrong.
    But(Box<Settings>, String),
    /// The settings stay as they were.
    Failed(String),
}

impl SettingsDialog {
    pub fn new(cache: Option<Arc<Cache>>) -> SettingsDialog {
        SettingsDialog {
            in_use: Settings::default(),
            file: None,
            default_folder: cache::default_folder(),
            pick_folder: Box::new(|from| {
                let dialog = rfd::FileDialog::new();
                match from {
                    Some(from) => dialog.set_directory(from),
                    None => dialog,
                }
                .pick_folder()
            }),
            section: Section::default(),
            open: None,
            held: cache.map(Held::new),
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
            draft: saved.clone(),
            limit: saved.cache_limit_mb.to_string(),
            saved,
            problem,
            ask: false,
            saving: None,
            size: egui::Vec2::ZERO,
            new: true,
        });
    }

    fn close(&mut self) {
        self.open = None;
        if let Some(held) = &mut self.held {
            held.not_emptied = None;
        }
    }

    /// Draws the dialog when it's open. Call it last in the frame, so it's over everything else.
    /// Gives whether the cache starts empty now, so that every thumbnail is to be loaded again.
    #[must_use]
    pub fn show(&mut self, ctx: &egui::Context) -> bool {
        let mut emptied = self.held.as_mut().is_some_and(|held| held.poll(ctx));
        let Some(open) = &mut self.open else {
            return emptied;
        };
        let folder = open.folder(self.default_folder.as_deref());
        let moved_to = folder.map(Path::to_path_buf);
        let saved = open.take_in_save();
        if saved {
            self.in_use.clone_from(&open.saved);
            if let (Some(held), Some(folder)) = (&mut self.held, moved_to)
                && held.folder != folder
            {
                held.folder = folder;
                emptied = true;
            }
            if open.problem.is_none() {
                self.close();
                return emptied;
            }
        }
        // As the dialog opens, and after a save that may have changed it.
        if (open.new || saved)
            && let Some(held) = &mut self.held
        {
            held.count(ctx);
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
        let default_folder = self.default_folder.as_deref();
        let held = self.held.as_ref();
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .backdrop_color(look::BEHIND_DIALOG)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, |ui| {
                open.contents(ui, size, section, can_save, default_folder, held)
            });
        if !open.is_changed() {
            open.ask = false;
        }
        // A save that has started runs to its end, since it may fail and have to say so.
        if open.saving.is_some() {
            return emptied;
        }
        let outside = modal.backdrop_response.clicked();
        let dismissed = modal.should_close() && !(outside && open.is_changed());
        if dismissed {
            self.close();
            return emptied;
        }
        if outside {
            open.ask = true;
        }
        match modal.inner {
            Some(Button::Save) => {
                if let (Some(file), Some(settings)) = (self.file.clone(), open.settings()) {
                    let save = Save {
                        file,
                        moving: open.is_moving(default_folder, held),
                        folder: open.folder(default_folder).map(Path::to_path_buf),
                        cache: held.map(|held| held.cache.clone()),
                        shown: open.saved.clone(),
                        settings,
                    };
                    open.problem = None;
                    open.ask = false;
                    open.saving = Some(Task::start(ctx, "settings", move || save.run()));
                }
            }
            Some(Button::Cancel) => self.close(),
            Some(Button::Browse) => {
                if let Some(folder) = (self.pick_folder)(open.folder(default_folder)) {
                    let picked = Some(folder).filter(|f| Some(f.as_path()) != default_folder);
                    open.draft.cache_folder = picked;
                }
            }
            Some(Button::Empty) => {
                if let Some(held) = &mut self.held {
                    held.start(ctx, true);
                }
            }
            None => {}
        }
        emptied
    }
}

/// The buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Button {
    Save,
    Cancel,
    /// Picks another folder for the cache.
    Browse,
    /// Empties the cache, at once.
    Empty,
}

impl Open {
    /// Takes in a save, once it has ended. Gives whether the file has the settings now. `problem`
    /// then says what else went wrong.
    fn take_in_save(&mut self) -> bool {
        let Some(result) = self.saving.as_mut().and_then(Task::poll) else {
            return false;
        };
        self.saving = None;
        let failed = match result {
            Ok(Saved::Done(settings)) => {
                self.saved = *settings;
                return true;
            }
            Ok(Saved::But(settings, why)) => {
                // Cancel can't take these back any more.
                self.limit = settings.cache_limit_mb.to_string();
                self.draft.clone_from(&settings);
                self.saved = *settings;
                self.problem = Some(why);
                return true;
            }
            Ok(Saved::Failed(why)) => why,
            Err(_) => "Saving the settings stopped partway.".to_owned(),
        };
        self.problem = Some(failed);
        false
    }

    /// The settings as the dialog has them, or None when one of them isn't valid.
    fn settings(&self) -> Option<Settings> {
        Some(Settings {
            cache_limit_mb: self.limit_mb()?,
            ..self.draft.clone()
        })
    }

    /// The folder the cache goes in: the one picked, or else the default one.
    fn folder<'a>(&'a self, default: Option<&'a Path>) -> Option<&'a Path> {
        self.draft.cache_folder.as_deref().or(default)
    }

    /// Whether Save moves the cache. The folder may differ from the one in use with nothing changed
    /// here, after an edit to the file by hand.
    fn is_moving(&self, default: Option<&Path>, held: Option<&Held>) -> bool {
        held.is_some_and(|held| self.folder(default) != Some(&held.folder))
    }

    /// The size limit typed, or None when it isn't one the dialog takes.
    fn limit_mb(&self) -> Option<u64> {
        // The file's numbers are signed.
        let limit = u64::try_from(self.limit.trim().parse::<i64>().ok()?).ok()?;
        (limit >= LEAST_LIMIT_MB || limit == self.saved.cache_limit_mb).then_some(limit)
    }

    /// Whether something in the dialog differs from the file.
    fn is_changed(&self) -> bool {
        self.settings().as_ref() != Some(&self.saved)
    }

    /// Draws what's in the dialog, `size` big. Gives the button clicked.
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        section: &mut Section,
        can_save: bool,
        default_folder: Option<&Path>,
        held: Option<&Held>,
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
        let mut clicked = None;
        ui.scope_builder(part(rest), |ui| {
            ui.shrink_clip_rect(rest);
            egui::ScrollArea::vertical()
                .id_salt(section.key())
                .auto_shrink(false)
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    ui.add_enabled_ui(self.saving.is_none(), |ui| match section {
                        Section::Cache => {
                            clicked = self.cache_section(ui, can_save, default_folder, held);
                        }
                    });
                });
        });
        ui.scope_builder(part(foot), |ui| self.foot(ui, can_save))
            .inner
            .or(clicked)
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
                    let mut warning = look::Warning::new(ui, text, f32::INFINITY);
                    if warning.size().x > ui.available_width() {
                        // The buttons beside it say the rest.
                        warning = look::Warning::new(ui, "Unsaved changes", f32::INFINITY);
                    }
                    warning.show(ui);
                }
            });
        });
        clicked
    }

    /// The Cache section: its folder (D-115), its size limit (D-55), and how much it holds
    /// (D-116).
    fn cache_section(
        &mut self,
        ui: &mut egui::Ui,
        can_save: bool,
        default_folder: Option<&Path>,
        held: Option<&Held>,
    ) -> Option<Button> {
        let mut clicked = None;
        ui.label(egui::RichText::new("Thumbnail cache").family(look::bold()));
        ui.weak(
            "Holds a thumbnail of each photo, so folders open fast. Emptying it loses nothing. \
             Thumbnails are made again as you browse.",
        );
        ui.add_space(8.0);
        ui.add_enabled_ui(can_save, |ui| {
            if self.folder_and_limit(ui, default_folder, held) {
                clicked = Some(Button::Browse);
            }
        });
        if let Some(held) = held {
            ui.add_space(8.0);
            if held.show(ui) {
                clicked = Some(Button::Empty);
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

/// Says that the settings file can't be used, and what a save does with it (D-114).
fn cant_read(e: &io::Error) -> String {
    let mut text = format!("Can't use the settings file, so these are the defaults: {e}.");
    if e.kind() == io::ErrorKind::InvalidData {
        text.push_str(" Save keeps a copy of the old file.");
    }
    text
}

/// A save, and what it needs.
struct Save {
    file: PathBuf,
    /// None when Cerno runs without a cache.
    cache: Option<Arc<Cache>>,
    /// The folder the cache goes in. None when there's no home folder to hold the default one.
    folder: Option<PathBuf>,
    /// That isn't the folder the cache is in now.
    moving: bool,
    /// The settings as they were when the dialog showed them.
    shown: Settings,
    /// The settings as the dialog has them now.
    settings: Settings,
}

impl Save {
    /// Saves what was changed in the dialog, and puts it to use. A value changed in the file while
    /// the dialog was open stays. This can take a while: a smaller size limit drops thumbnails,
    /// and the new folder may be on a slow disk.
    fn run(&self) -> Saved {
        let (shown, settings) = (&self.shown, &self.settings);
        let cache = self.cache.as_deref();
        let folder_changed = settings.cache_folder != shown.cache_folder;
        let update = || {
            Settings::update(&self.file, shown, |now| {
                if folder_changed {
                    now.cache_folder.clone_from(&settings.cache_folder);
                }
                if settings.cache_limit_mb != shown.cache_limit_mb {
                    now.cache_limit_mb = settings.cache_limit_mb;
                }
            })
        };

        let mut left = None;
        let saved = if let Some(cache) = cache.filter(|_| self.moving) {
            let Some(folder) = &self.folder else {
                return Saved::Failed("There is no home folder to hold the cache.".to_owned());
            };
            // Saved partway through the move: a folder that can't be used is never saved, and the
            // old cache stays when the settings can't be.
            let mut saved = None;
            let moved = cache.move_to_when(folder, || saved.insert(update()).is_ok());
            match (moved, saved) {
                (Ok(old), Some(saved)) => {
                    left = old;
                    saved
                }
                (Err(e), _) => {
                    let folder = folder.display();
                    return Saved::Failed(format!("Can't keep the cache in {folder}: {e}"));
                }
                (Ok(_), None) => unreachable!("a move that works always asks"),
            }
        } else {
            update()
        };
        let now = match saved {
            Ok(now) => now,
            Err(e) => return Saved::Failed(format!("Can't save the settings: {e}")),
        };
        // The file has the settings now, whatever else goes wrong.
        let mut problems = Vec::new();
        if let Some(cache) = cache
            && let Err(e) = cache.set_limit(now.cache_limit())
        {
            problems.push(format!(
                "The settings are saved, but Cerno can't use the cache: {e}."
            ));
        }
        if let Some(old) = left {
            let old = old.display();
            problems.push(format!(
                "The cache has moved, but Cerno can't delete the old one. You can delete it: {old}"
            ));
        }
        // Never moved to without the dialog showing it first, since that deletes the old cache.
        if cache.is_some() && now.cache_folder != settings.cache_folder {
            let why = "The settings are saved, but the file names another folder for the cache now. \
                       Save again to move it there.";
            problems.push(why.to_owned());
        }
        if cache.is_none() && folder_changed {
            let why = "The settings are saved. Cerno uses the folder from its next start.";
            problems.push(why.to_owned());
        }
        if problems.is_empty() {
            Saved::Done(Box::new(now))
        } else {
            Saved::But(Box::new(now), problems.join(" "))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::{Duration, Instant};

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::thumbs::tests::{jpeg, photo};

    /// The dialog, open on the settings in `text`, and the file that holds them.
    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let dialog = dialog(Some(file.clone()), Some(cache), tmp.path().join("cache"));
        (tmp, file, shown(dialog))
    }

    /// The dialog, with a default folder for the cache that isn't the user's own.
    fn dialog(
        file: Option<PathBuf>,
        cache: Option<Cache>,
        default_folder: PathBuf,
    ) -> SettingsDialog {
        let mut dialog = SettingsDialog::new(cache.map(Arc::new));
        dialog.file = file;
        dialog.default_folder = Some(default_folder);
        dialog
    }

    fn shown(mut dialog: SettingsDialog) -> Harness<'static, SettingsDialog> {
        dialog.open();
        let mut looks = false;
        let mut harness = Harness::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_ui_state(
                move |ui, dialog: &mut SettingsDialog| {
                    // The typeface is ready from the frame after.
                    if !std::mem::replace(&mut looks, true) {
                        look::apply(ui.ctx());
                        return;
                    }
                    let _ = dialog.show(ui.ctx());
                },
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

    fn cache(harness: &Harness<'_, SettingsDialog>) -> Arc<Cache> {
        harness.state().held.as_ref().unwrap().cache.clone()
    }

    /// Keeps the thumbnail of one photo, made in `folder`, in the dialog's cache.
    fn keep_one(harness: &Harness<'_, SettingsDialog>, folder: &Path) {
        let photo = photo(folder, "photo", &jpeg(64, 48));
        cache(harness).thumbnail(&photo).unwrap();
    }

    fn click_save(harness: &mut Harness<'_, SettingsDialog>) {
        click(harness, "Save");
        settle(harness);
    }

    /// Draws frames until a save, and a count of what the cache holds, have ended.
    fn settle(harness: &mut Harness<'_, SettingsDialog>) {
        let deadline = Instant::now() + Duration::from_secs(10);
        let busy = |dialog: &SettingsDialog| {
            let saving = dialog.open.as_ref().is_some_and(|o| o.saving.is_some());
            saving || dialog.held.as_ref().is_some_and(|h| h.task.is_some())
        };
        while busy(harness.state()) {
            assert!(Instant::now() < deadline, "it never ended");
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
            assert_eq!(harness.state().in_use, Settings::default());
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
        for text in ["99", "1.5", "lots", "-200", "9223372036854775808"] {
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
        let off = |label| {
            let node = harness.get_by_label(label);
            node.accesskit_node().is_disabled()
        };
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
    fn nothing_closes_the_dialog_while_it_saves() {
        let (_tmp, _file, mut harness) = open("");
        let (end, wait) = std::sync::mpsc::channel::<()>();
        let task = Task::start(&harness.ctx.clone(), "test", move || {
            let _ = wait.recv_timeout(Duration::from_secs(10));
            Saved::Done(Box::default())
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
                let empty = harness.get_by_label("Empty the cache").rect();
                assert!(empty.right() <= window.right() || size[0] < 400.0);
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
    fn with_no_home_folder_save_is_off() {
        let harness = shown(dialog(None, None, "/none".into()));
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
        settle(&mut harness);
        // From the section, where the focus starts, past Browse… to the limit, and on past the button
        // that empties the cache to Save.
        for _ in 0..2 {
            harness.key_press(egui::Key::Tab);
            harness.run();
        }
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.event(egui::Event::Text("300".into()));
        harness.run();
        for _ in 0..2 {
            harness.key_press(egui::Key::Tab);
            harness.run();
        }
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
