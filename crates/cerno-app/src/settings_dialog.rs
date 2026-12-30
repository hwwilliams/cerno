//! The Settings dialog, over the browser view or full view (D-54). A list on the left switches
//! between its sections. Save keeps the changes, and Cancel and Esc drop them.

use std::collections::BTreeSet;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{Cache, Recipe, Settings};
use eframe::egui;

use self::cache::Held;
use self::recipes::CurrentPhoto;
use crate::dialog;
use crate::look;
use crate::task::Task;
use crate::update::Line;

mod about;
mod cache;
pub(crate) mod export;
mod marking;
pub(crate) mod metadata;
pub(crate) mod presets;
pub(crate) mod recipes;
mod viewing;

/// The dialog's size, in a window with room for it.
const SIZE: egui::Vec2 = egui::vec2(832.0, 600.0);

/// The width of the list of sections.
const LIST_WIDTH: f32 = 160.0;

/// The width of a Browse… button, with room to spare.
const BROWSE_WIDTH: f32 = 72.0;

/// The widest a text field in a section gets.
const FIELD_WIDTH: f32 = 360.0;

/// The sections finished so far, in the order they're listed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Section {
    #[default]
    Marking,
    Viewing,
    Export,
    Metadata,
    Recipes,
    Cache,
    About,
}

impl Section {
    const ALL: [Section; 7] = [
        Section::Marking,
        Section::Viewing,
        Section::Export,
        Section::Metadata,
        Section::Recipes,
        Section::Cache,
        Section::About,
    ];

    fn name(self) -> &'static str {
        match self {
            Section::Marking => "Marking",
            Section::Viewing => "Viewing",
            Section::Export => "Export",
            Section::Metadata => "Metadata",
            Section::Recipes => "Recipes",
            Section::Cache => "Cache",
            Section::About => "About",
        }
    }

    /// What the section is called where the window keeps the one used last.
    pub fn key(self) -> &'static str {
        match self {
            Section::Marking => "marking",
            Section::Viewing => "viewing",
            Section::Export => "export",
            Section::Metadata => "metadata",
            Section::Recipes => "recipes",
            Section::Cache => "cache",
            Section::About => "about",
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
    /// The current photo and its recipe settings, for the Recipes section. None without a photo.
    pub(crate) photo: Option<CurrentPhoto>,
    /// How the last Check now went, for the About section to say.
    pub(crate) update_line: Option<Line>,
    /// Whether Check now was clicked since the window last took this.
    pub(crate) check_asked: bool,
    /// The folder the log is written to. None when Cerno runs without a log file.
    pub log_folder: Option<PathBuf>,
    /// Whether Show logs was clicked since the window last took this.
    pub(crate) logs_asked: bool,
    /// Whether Copy system info was clicked since the window last took this.
    pub(crate) copy_asked: bool,
    /// Whether settings were saved since the window last took this.
    pub(crate) saved: bool,
    /// Whether the focus point shows, when a save changed that since the window last took this (D-98).
    pub(crate) focus_saved: Option<bool>,
    open: Option<Open>,
    /// None when Cerno runs without a cache.
    held: Option<Held>,
}

pub(crate) type PickFolder = Box<dyn Fn(Option<&Path>) -> Option<PathBuf>>;

/// Asks with `pick` for a folder in place of `folder`, written as a move target or the export
/// folder has it. The picker starts at that folder when it's a full path. Gives whether one was
/// picked.
fn pick_into(pick: &PickFolder, folder: &mut String) -> bool {
    let from = cerno_core::full_folder(folder.trim(), crate::list::home());
    let from = Some(from.as_ref()).filter(|from| from.is_absolute());
    let Some(picked) = pick(from) else {
        return false;
    };
    // A name that isn't UTF-8 text gets a sign that the folder's problem check finds.
    *folder = picked.to_string_lossy().into_owned();
    true
}

/// A line of titles over the columns of a list, each as wide as its column.
fn title_row<'a>(ui: &mut egui::Ui, titles: impl IntoIterator<Item = (&'a str, f32)>) {
    ui.horizontal(|ui| {
        for (title, width) in titles {
            let size = egui::vec2(width, ui.text_style_height(&egui::TextStyle::Body));
            let left = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, left, |ui| {
                ui.set_min_width(width);
                ui.weak(title);
            });
        }
    });
}

/// A field in a list, which readers know by `name`. Typing in it adds its `id` to `typed`. Gives how the
/// field was used.
fn list_field(
    ui: &mut egui::Ui,
    typed: &mut egui::IdSet,
    id: egui::Id,
    text: &mut String,
    hint: &str,
    width: f32,
    name: String,
) -> egui::Response {
    let field = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .desired_width(width);
    let field = look::text_box(ui, field);
    look::name_for_readers(&field, name);
    if field.changed() {
        typed.insert(id);
    }
    field
}

/// The row of `rows` that takes the keyboard focus from the one that was removed at `i`: the one now
/// in its place, or the last one. None when no row is left.
fn row_after_removed<T>(rows: &[T], i: usize) -> Option<&T> {
    rows.get(i).or(rows.last())
}

/// Draws a field for `text`, named by the label `title`, as wide as `width` allows. When it's
/// typed in, `id` goes in `typed`.
fn typed_field(
    ui: &mut egui::Ui,
    typed: &mut egui::IdSet,
    (title, id): (egui::Id, egui::Id),
    text: &mut String,
    hint: &str,
    width: f32,
) {
    let field = egui::TextEdit::singleline(text)
        .id(id)
        .hint_text(hint)
        .desired_width(width.min(FIELD_WIDTH));
    if look::text_box(ui, field).labelled_by(title).changed() {
        typed.insert(id);
    }
}

/// What the dialog holds while it's open.
struct Open {
    /// The settings as they are in the file.
    saved: Settings,
    /// The settings with the changes made here, apart from what's typed.
    draft: Settings,
    /// The cache's size limit as typed, in megabytes.
    limit: String,
    /// The text fields typed in, whose text is saved without the spaces around it.
    typed: egui::IdSet,
    /// How many move targets the Marking section lists, from the first.
    targets_listed: usize,
    /// The size presets, with their numbers as typed.
    rows: Vec<presets::Row>,
    /// The film recipes, with their names as typed.
    recipe_rows: Vec<recipes::Row>,
    /// The current photo's recipe under the name typed so far, before it's listed. A save adds it too.
    new_recipe: Option<Recipe>,
    /// The key the next row of either list gets.
    next_row: u64,
    /// What went wrong: with reading the file, and then with the last save.
    problem: Option<String>,
    /// A click outside found changes, so the dialog asks to save or cancel (D-39).
    ask: bool,
    saving: Option<Task<Saved>>,
    /// What the cache holds has been counted for the Cache section.
    counted: bool,
    /// Cerno writes a log file, so Show logs has a folder to open.
    has_logs: bool,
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
            default_folder: cerno_core::cache::default_folder(),
            pick_folder: Box::new(|from| {
                let dialog = rfd::FileDialog::new();
                match from {
                    Some(from) => dialog.set_directory(from),
                    None => dialog,
                }
                .pick_folder()
            }),
            section: Section::default(),
            photo: None,
            update_line: None,
            check_asked: false,
            log_folder: None,
            logs_asked: false,
            copy_asked: false,
            saved: false,
            focus_saved: None,
            open: None,
            held: cache.map(Held::new),
        }
    }

    /// The cache, when Cerno runs with one.
    pub(crate) fn cache(&self) -> Option<Arc<Cache>> {
        self.held.as_ref().map(|held| held.cache.clone())
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens the dialog on the section shown last. The file is read again, so a change made to it
    /// by hand since Cerno started isn't lost in the next save. When it can't be used, the dialog
    /// has the settings in use, so a save keeps those (D-125).
    pub fn open(&mut self) {
        if self.is_open() {
            return;
        }
        let (saved, problem) = match &self.file {
            None => (
                self.in_use.clone(),
                Some("There is no home folder to keep the settings in.".to_owned()),
            ),
            Some(file) => match Settings::load(file) {
                Ok(settings) => (settings, None),
                Err(e) => (self.in_use.clone(), Some(cant_read(&e))),
            },
        };
        let (presets, recipes) = (saved.presets.clone(), saved.recipes.clone());
        let open = self.open.insert(Open {
            draft: saved.clone(),
            limit: saved.cache_limit_mb.to_string(),
            typed: egui::IdSet::default(),
            targets_listed: 0,
            rows: Vec::new(),
            recipe_rows: Vec::new(),
            new_recipe: None,
            next_row: 0,
            saved,
            problem,
            ask: false,
            saving: None,
            counted: false,
            has_logs: self.log_folder.is_some(),
            new: true,
        });
        open.show_presets(&presets);
        open.show_recipes(&recipes);
    }

    /// Whether anything differs from the file, or a save is still under way.
    pub fn has_changes(&self) -> bool {
        (self.open.as_ref()).is_some_and(|open| open.is_changed() || open.saving.is_some())
    }

    /// Whether the dialog is open with a problem that closing it would lose: with reading the file,
    /// with the last save or with emptying the cache.
    pub fn shows_problem(&self) -> bool {
        let not_emptied = (self.held.as_ref()).is_some_and(|held| held.not_emptied.is_some());
        (self.open.as_ref()).is_some_and(|open| open.problem.is_some() || not_emptied)
    }

    pub fn close(&mut self) {
        self.open = None;
        if let Some(held) = &mut self.held {
            held.not_emptied = None;
        }
    }

    /// Waits for the cache to finish emptying or moving, for when the window closes and no frame
    /// comes to hear of it. Gives whether it starts empty now, as `show` does.
    pub fn finish(&mut self) -> bool {
        let Some(held) = &mut self.held else {
            return false;
        };
        let emptied = held.finish();
        let saving = self.open.as_mut().and_then(|open| open.saving.as_mut());
        // Asked only after a save, since the cache may be busy.
        let moved = saving.and_then(Task::wait).is_some() && held.cache.folder() != held.folder;
        emptied || moved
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
        // The file can have another value than the one in use, when it changed since Cerno started.
        let focus_before = [&self.in_use, &open.saved].map(|settings| settings.show_focus_point);
        let saved = open.take_in_save();
        if saved {
            let focus = open.saved.show_focus_point;
            if focus_before.contains(&!focus) {
                self.focus_saved = Some(focus);
            }
            self.in_use.clone_from(&open.saved);
            self.saved = true;
            // What's behind the dialog is drawn already, with the old settings.
            ctx.request_discard("settings were saved");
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
        // Counted once the section that shows it opens, and after a save that may have changed it.
        open.counted &= !saved;
        if self.section == Section::Cache
            && !std::mem::replace(&mut open.counted, true)
            && let Some(held) = &mut self.held
        {
            held.count(ctx);
        }
        let size = SIZE.min(dialog::room(ctx));
        let section = &mut self.section;
        let around = Around {
            can_save: self.file.is_some(),
            default_folder: self.default_folder.as_deref(),
            held: self.held.as_ref(),
            photo: self.photo.as_ref(),
            update_line: self.update_line.as_ref(),
        };
        let modal = dialog::show(ctx, "settings", |ui| {
            open.contents(ui, size, section, &around)
        });
        let Around {
            default_folder,
            held,
            ..
        } = around;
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
            Some(Button::BrowseTarget(i)) => self.browse_target(i),
            Some(Button::BrowseExport) => self.browse_export(),
            Some(Button::BrowseCache) => self.browse_cache(),
            Some(Button::EmptyCache) => {
                if let Some(held) = &mut self.held {
                    held.start(ctx, true);
                }
            }
            Some(Button::CheckNow) => self.check_asked = true,
            Some(Button::ShowLogs) => self.logs_asked = true,
            Some(Button::CopySystemInfo) => {
                self.copy_asked = true;
                // The window copies it in the next frame.
                ctx.request_repaint();
            }
            None => {}
        }
        emptied
    }
}

/// What the sections show from outside the open dialog.
struct Around<'a> {
    /// Whether there's a settings file to save to.
    can_save: bool,
    default_folder: Option<&'a Path>,
    held: Option<&'a Held>,
    photo: Option<&'a CurrentPhoto>,
    update_line: Option<&'a Line>,
}

/// The buttons that need more than what the open dialog holds.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Button {
    Save,
    Cancel,
    BrowseTarget(usize),
    BrowseExport,
    BrowseCache,
    EmptyCache,
    ShowLogs,
    CopySystemInfo,
    CheckNow,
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
                self.show_presets(&settings.presets);
                self.show_recipes(&settings.recipes);
                self.draft.clone_from(&settings);
                self.typed.clear();
                self.saved = *settings;
                log::warn!("{why}");
                self.problem = Some(why);
                return true;
            }
            Ok(Saved::Failed(why)) => why,
            Err(_) => "Saving the settings stopped partway.".to_owned(),
        };
        log::error!("{failed}");
        self.problem = Some(failed);
        false
    }

    /// The settings as the dialog has them. A size limit that isn't valid is left as it was.
    fn edited(&self) -> Settings {
        let mut edited = self.draft.clone();
        self.trim_typed(&mut edited.targets);
        edited.presets = self.presets();
        edited.recipes = self.recipes();
        self.trim_if_typed(export::field_id(export::FOLDER), &mut edited.export_folder);
        self.trim_if_typed(export::field_id(export::PATTERN), &mut edited.name_pattern);
        self.trim_if_typed(metadata::field_id(metadata::ARTIST), &mut edited.artist);
        self.trim_if_typed(
            metadata::field_id(metadata::COPYRIGHT),
            &mut edited.copyright,
        );
        if let Some(limit) = self.limit_mb() {
            edited.cache_limit_mb = limit;
        }
        edited
    }

    /// Drops the spaces around `text` when it was typed in the field `id`. Text picked, or written
    /// by hand, keeps its own.
    fn trim_if_typed(&self, id: egui::Id, text: &mut String) {
        if self.typed.contains(&id) {
            *text = text.trim().to_owned();
        }
    }

    /// The settings to save, or None when something in them has to be corrected first.
    fn settings(&self) -> Option<Settings> {
        let correct = Section::ALL.into_iter().all(|s| !self.has_problem(s));
        correct.then(|| self.edited())
    }

    /// Whether something in `section` has to be corrected before a save.
    fn has_problem(&self, section: Section) -> bool {
        match section {
            Section::Marking => marking::has_problem(&self.edited()),
            Section::Viewing | Section::Metadata | Section::About => false,
            Section::Export => export::has_problem(&self.edited()) || self.has_number_problem(),
            Section::Recipes => self.has_unnamed_recipe(),
            Section::Cache => self.limit_mb().is_none(),
        }
    }

    /// Whether something in the dialog differs from the file.
    fn is_changed(&self) -> bool {
        self.limit_mb().is_none() || self.has_number_problem() || self.edited() != self.saved
    }

    /// Draws what's in the dialog, `size` big. Gives the button clicked.
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        size: egui::Vec2,
        section: &mut Section,
        around: &Around<'_>,
    ) -> Option<Button> {
        let can_save = around.can_save;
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
            // The outline of a choice is drawn outside it.
            ui.shrink_clip_rect(rest.with_min_x(rest.left() - gap / 2.0));
            egui::ScrollArea::vertical()
                .id_salt(section.key())
                .auto_shrink(false)
                .min_scrolled_height(0.0)
                .show(ui, |ui| {
                    dialog::follow_focus(ui, |ui| {
                        ui.add_enabled_ui(self.saving.is_none(), |ui| match section {
                            Section::Marking => clicked = self.marking_section(ui, can_save),
                            Section::Viewing => self.viewing_section(ui, can_save),
                            Section::Export => clicked = self.export_section(ui, can_save),
                            Section::Metadata => self.metadata_section(ui, can_save),
                            Section::Recipes => self.recipes_section(ui, can_save, around.photo),
                            Section::Cache => {
                                let folder = around.default_folder;
                                clicked = self.cache_section(ui, can_save, folder, around.held);
                            }
                            Section::About => {
                                clicked = self.about_section(ui, can_save, around.update_line);
                            }
                        })
                    })
                });
        });
        ui.scope_builder(part(foot), |ui| self.foot(ui, can_save))
            .inner
            .or(clicked)
    }

    /// The list of sections, with `shown` lit.
    fn list(&mut self, ui: &mut egui::Ui, shown: &mut Section) {
        for section in Section::ALL {
            let row = if *shown == section {
                // egui's own grey for it is too close to the warning sign's colour.
                let name = look::bold_text(section.name());
                egui::Button::selectable(true, name).fill(look::ROW)
            } else {
                egui::Button::selectable(false, section.name())
            };
            let row = ui.add(row.min_size(egui::vec2(ui.available_width(), 0.0)));
            if self.has_problem(section) {
                let sign = row.rect.with_min_x(row.rect.right() - row.rect.height());
                look::warning_sign(ui.painter(), sign.shrink(4.0));
                look::name_for_readers(&row, format!("{}, to be corrected", section.name()));
            }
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
}

/// Says that the settings file can't be used, and what a save does with it (D-114).
fn cant_read(e: &io::Error) -> String {
    let mut text =
        format!("Can't use the settings file, so these are the settings in use now: {e}.");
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
        let update = || settings.save_changes(&self.file, shown);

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
        if marking::has_problem(&now) {
            let why = "The settings are saved, but a move target can't be used, after one was \
                       changed by hand.";
            problems.push(why.to_owned());
        }
        if export::has_problem(&now) {
            let why = "The settings are saved, but a size preset, the export folder or the file \
                       names can't be used, after they were changed by hand.";
            problems.push(why.to_owned());
        }
        if !now.recipes.iter().all(Recipe::has_name) {
            let why = "The settings are saved, but a film recipe has no name, after the recipes \
                       were changed by hand.";
            problems.push(why.to_owned());
        }
        if cache.is_none() && settings.cache_folder != shown.cache_folder {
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

/// Draws a checkbox for each of `all`, ticked when `set` has it. `name` names each one.
fn checkboxes<T: Ord + Copy>(
    ui: &mut egui::Ui,
    all: &[T],
    name: fn(T) -> &'static str,
    set: &mut BTreeSet<T>,
) {
    for item in all {
        let mut on = set.contains(item);
        if look::checkbox(ui, &mut on, name(*item)).changed() {
            if on {
                set.insert(*item);
            } else {
                set.remove(item);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::time::Duration;

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;

    /// The dialog, open at the Cache section on the settings in `text`, and the file that holds
    /// them.
    pub(super) fn open(
        text: &str,
    ) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        open_at(Section::Cache, text)
    }

    pub(super) fn open_at(
        section: Section,
        text: &str,
    ) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let cache = Cache::new(&tmp.path().join("cache"), 1_000_000_000);
        let mut dialog = dialog(Some(file.clone()), Some(cache), tmp.path().join("cache"));
        dialog.section = section;
        (tmp, file, shown(dialog))
    }

    /// The dialog, to open on the Cache section. The cache's default folder isn't the user's own.
    pub(super) fn dialog(
        file: Option<PathBuf>,
        cache: Option<Cache>,
        default_folder: PathBuf,
    ) -> SettingsDialog {
        let mut dialog = SettingsDialog::new(cache.map(Arc::new));
        dialog.file = file;
        dialog.default_folder = Some(default_folder);
        dialog.section = Section::Cache;
        dialog
    }

    pub(super) fn shown(mut dialog: SettingsDialog) -> Harness<'static, SettingsDialog> {
        dialog.open();
        let mut looks = false;
        let mut harness = crate::one_device::builder()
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
    pub(super) fn type_limit(harness: &mut Harness<'_, SettingsDialog>, text: &str) {
        type_in(harness, "Size limit (MB)", text);
    }

    /// Types `text` over what the field called `label` holds.
    pub(super) fn type_in(harness: &mut Harness<'_, SettingsDialog>, label: &str, text: &str) {
        harness.get_by_label(label).focus();
        harness.run();
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
        harness.key_press(egui::Key::Backspace);
        harness.run();
        if !text.is_empty() {
            harness.get_by_label(label).type_text(text);
            harness.run();
        }
    }

    /// Whether the control called `label` is turned off.
    pub(super) fn is_off(harness: &Harness<'_, SettingsDialog>, label: &str) -> bool {
        harness.get_by_label(label).accesskit_node().is_disabled()
    }

    /// Whether the checkbox or the choice called `label` is on.
    pub(super) fn is_ticked(harness: &Harness<'_, SettingsDialog>, label: &str) -> bool {
        let node = harness.get_by_label(label).accesskit_node();
        node.toggled() == Some(egui::accesskit::Toggled::True)
    }

    pub(super) fn click(harness: &mut Harness<'_, SettingsDialog>, label: &str) {
        // A control below the window's edge takes no click until it's scrolled into view.
        harness.get_by_label(label).scroll_to_me();
        harness.run();
        harness.get_by_label(label).click();
        // A save draws its spinner until it ends, so the frames may never settle.
        harness.run_ok();
    }

    /// The size limit the field shows.
    pub(super) fn limit(harness: &Harness<'_, SettingsDialog>) -> String {
        value(harness, "Size limit (MB)")
    }

    /// What the field called `label` holds.
    pub(super) fn value(harness: &Harness<'_, SettingsDialog>, label: &str) -> String {
        let field = harness.get_by_label(label);
        field.accesskit_node().value().unwrap_or_default()
    }

    pub(super) fn click_save(harness: &mut Harness<'_, SettingsDialog>) {
        click(harness, "Save");
        settle(harness);
    }

    /// The switch called `label` in a section starts as `default`, and a save keeps each change to it.
    pub(super) fn switch_is_kept(
        section: Section,
        label: &str,
        default: bool,
        saved: impl Fn(&Settings) -> bool,
    ) {
        let (_tmp, file, mut harness) = open_at(section, "");
        assert_eq!(is_ticked(&harness, label), default);
        for expected in [!default, default] {
            click(&mut harness, label);
            click_save(&mut harness);
            assert_eq!(saved(&Settings::load(&file).unwrap()), expected);
            harness.state_mut().open();
            harness.run();
            assert_eq!(is_ticked(&harness, label), expected);
        }
    }

    /// Ticks and unticks the checkboxes of `all` in `section`, and checks that a save keeps which are
    /// ticked. `name` names each one, and `ticked_in` gives those the settings have.
    pub(super) fn checkboxes_are_kept<T: Ord + Copy + std::fmt::Debug>(
        section: Section,
        all: &[T],
        name: fn(T) -> &'static str,
        ticked_in: fn(Settings) -> BTreeSet<T>,
    ) {
        let (_tmp, file, mut harness) = open_at(section, "");
        let ticked = |harness: &_| -> BTreeSet<T> {
            let on = |item: &&T| is_ticked(harness, name(**item));
            all.iter().filter(on).copied().collect()
        };
        let default = ticked_in(Settings::default());
        let mut before = default.clone();
        assert_eq!(ticked(&harness), before);
        let every: BTreeSet<T> = all.iter().copied().collect();
        for expected in [&every - &default, BTreeSet::new(), every, default] {
            for item in before.symmetric_difference(&expected) {
                click(&mut harness, name(*item));
            }
            click_save(&mut harness);
            let settings = Settings::load(&file).unwrap();
            assert_eq!(ticked_in(settings), expected);
            harness.state_mut().open();
            harness.run();
            assert_eq!(ticked(&harness), expected);
            before = expected;
        }
    }

    /// Draws frames until a save, and a count of what the cache holds, have ended.
    pub(super) fn settle(harness: &mut Harness<'_, SettingsDialog>) {
        let busy = |dialog: &SettingsDialog| {
            let saving = dialog.open.as_ref().is_some_and(|o| o.saving.is_some());
            saving || dialog.held.as_ref().is_some_and(|h| h.task.is_some())
        };
        crate::waits::until(harness, "the end of the save or the count", |harness| {
            !busy(harness.state())
        });
        harness.run();
    }

    pub(super) fn click_outside(harness: &mut Harness<'_, SettingsDialog>) {
        let corner = egui::pos2(5.0, 5.0);
        harness.hover_at(corner);
        harness.run();
        // With no other frames in between, since a press held for more than 0.8 seconds is no click,
        // and each frame counts as 0.25.
        harness.drag_at(corner);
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
            assert!(is_off(&harness, button));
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
    fn a_file_damaged_while_cerno_runs_keeps_the_settings_in_use() {
        let (_tmp, file, mut harness) = open("");
        click(&mut harness, "Cancel");
        let mut in_use = Settings::default();
        in_use.targets[0].folder = "./picks".into();
        harness.state_mut().in_use = in_use.clone();
        fs::write(&file, "[marking").unwrap();
        harness.state_mut().open();
        harness.run();
        harness.get_by_label_contains("these are the settings in use now: line 1: ");
        harness.get_by_label_contains("Save keeps a copy");
        // Nothing has changed yet, so a click outside would close it.
        assert!(!harness.state().open.as_ref().unwrap().is_changed());
        type_limit(&mut harness, "250");
        click_save(&mut harness);
        assert!(!harness.state().is_open());
        in_use.cache_limit_mb = 250;
        assert_eq!(Settings::load(&file).unwrap(), in_use);
        assert_eq!(harness.state().in_use, in_use);
        let copy = file.with_file_name("settings.toml.bak");
        assert_eq!(fs::read_to_string(copy).unwrap(), "[marking");
    }

    #[test]
    fn with_no_home_folder_save_is_off() {
        let harness = shown(dialog(None, None, "/none".into()));
        harness.get_by_label_contains("no home folder");
        // With nothing to save, the limit can't be changed either.
        for label in ["Save", "Size limit (MB)"] {
            assert!(is_off(&harness, label), "{label}");
        }
    }

    #[test]
    fn the_keyboard_alone_changes_the_limit() {
        let (_tmp, file, mut harness) = open("");
        settle(&mut harness);
        // From the section, where the focus starts, past About below it and Browse… to the limit, and
        // on past the button that empties the cache to Save.
        for _ in 0..3 {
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
    fn tab_shows_each_control_it_moves_to_in_every_section() {
        let mut text = "[marking.targets]\n".to_owned();
        for key in 1..=9 {
            text += &format!("{key} = {{ name = \"{key}\", folder = \"./{key}\" }}\n");
        }
        for n in 1..=9 {
            text += &format!("[[recipes]]\nname = \"{n}\"\n");
        }
        for section in Section::ALL {
            let (_tmp, _file, mut harness) = open_at(section, &text);
            settle(&mut harness);
            // The sections and the two buttons, and then what's in the section.
            crate::dialog::tab_shows_each_control(&mut harness, Section::ALL.len() + 3);
        }
    }

    #[test]
    fn a_section_is_found_by_its_key() {
        for section in Section::ALL {
            assert_eq!(Section::from_key(section.key()), section);
        }
        assert_eq!(Section::from_key("from a later Cerno"), Section::default());
    }
}
