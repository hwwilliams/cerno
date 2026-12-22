//! The Settings dialog, over the browser view or full view (D-54). A list on the left switches
//! between its sections. Cancel and Esc drop the changes.

use std::io;
use std::path::PathBuf;

use cerno_core::Settings;
use eframe::egui;

use crate::look;

/// The dialog's size, in a window with room for it.
const SIZE: egui::Vec2 = egui::vec2(600.0, 400.0);

/// The space between the dialog's edges and what's in it.
const MARGIN: i8 = 14;

/// The least space between the dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The width of the list of sections.
const LIST_WIDTH: f32 = 130.0;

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
    file: Option<PathBuf>,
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
    /// What went wrong with reading the file.
    problem: Option<String>,
    /// A click outside found changes, so the dialog asks to save or cancel (D-39).
    ask: bool,
    /// The dialog hasn't been drawn yet, so nothing in it has the keyboard focus.
    new: bool,
}

impl SettingsDialog {
    pub fn new(file: Option<PathBuf>) -> SettingsDialog {
        SettingsDialog {
            file,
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
            new: true,
        });
    }

    /// Draws the dialog when it's open. Call it last in the frame, so it's over everything else.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(open) = &mut self.open else {
            return;
        };
        let size = SIZE
            .min(ctx.content_rect().size() - egui::Vec2::splat(2.0 * (AROUND + f32::from(MARGIN))))
            .max(egui::Vec2::ZERO);
        let section = &mut self.section;
        let modal = egui::Modal::new(egui::Id::unique("settings"))
            .backdrop_color(egui::Color32::from_black_alpha(158))
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, |ui| open.contents(ui, size, section));
        let escape =
            ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        let outside = modal.backdrop_response.clicked();
        if escape || modal.inner || (outside && !open.is_changed()) {
            self.open = None;
        } else if outside {
            open.ask = true;
        }
    }
}

impl Open {
    /// The settings as the dialog has them, or None when one of them isn't valid.
    fn settings(&self) -> Option<Settings> {
        Some(Settings {
            cache_limit_mb: self.limit_mb()?,
            ..self.saved.clone()
        })
    }

    /// The size limit typed, or None when it isn't one the dialog takes.
    fn limit_mb(&self) -> Option<u64> {
        let limit = self.limit.trim();
        if limit == self.saved.cache_limit_mb.to_string() {
            return Some(self.saved.cache_limit_mb);
        }
        // Up to 4 PB, which leaves room to count it in bytes.
        let limit = u64::from(limit.parse::<u32>().ok()?);
        (limit >= LEAST_LIMIT_MB).then_some(limit)
    }

    /// Whether something in the dialog differs from the file.
    fn is_changed(&self) -> bool {
        self.settings().as_ref() != Some(&self.saved)
    }

    /// Draws what's in the dialog, `size` big. Gives whether Cancel was clicked.
    fn contents(&mut self, ui: &mut egui::Ui, size: egui::Vec2, section: &mut Section) -> bool {
        let (_, space) = ui.allocate_space(size);
        let gap = ui.spacing().item_spacing.y + 4.0;
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        let part = |rect| egui::UiBuilder::new().max_rect(rect);

        let title = ui.scope_builder(part(space), |ui| ui.heading("Settings"));
        let mut middle = space.with_min_y(title.response.rect.bottom() + gap);
        ui.painter().hline(space.x_range(), middle.top(), line);

        // From the bottom up: the buttons, what went wrong, and then the sections in what's left.
        let foot = space.with_min_y(space.bottom() - ui.spacing().interact_size.y);
        middle.max.y = foot.top() - gap;
        if let Some(problem) = &self.problem {
            let warning = look::Warning::new(ui, problem, space.width());
            let rect = middle.with_min_y(middle.bottom() - warning.size().y);
            ui.scope_builder(part(rect), |ui| warning.show(ui));
            middle.max.y = rect.top() - gap;
        }
        ui.painter().hline(space.x_range(), middle.bottom(), line);

        let middle = middle.shrink2(egui::vec2(0.0, gap));
        let list = middle.with_max_x(middle.left() + LIST_WIDTH);
        ui.scope_builder(part(list), |ui| self.list(ui, section));
        ui.painter()
            .vline(list.right() + gap, middle.y_range(), line);
        let rest = middle.with_min_x((list.right() + 2.0 * gap).min(middle.right()));
        ui.scope_builder(part(rest), |ui| {
            egui::ScrollArea::vertical()
                .id_salt(section.key())
                .auto_shrink(false)
                .min_scrolled_height(0.0)
                .show(ui, |ui| match section {
                    Section::Cache => self.cache_section(ui),
                });
        });
        ui.scope_builder(part(foot), |ui| self.foot(ui)).inner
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

    /// The line at the foot of the dialog: Cancel, and what's going on.
    fn foot(&mut self, ui: &mut egui::Ui) -> bool {
        let mut cancelled = false;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            cancelled = ui.button("Cancel").clicked();
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                if self.ask && self.is_changed() {
                    let width = ui.available_width();
                    look::Warning::new(ui, "Unsaved changes. Save, or Cancel.", width).show(ui);
                }
            });
        });
        cancelled
    }

    /// The Cache section: its size limit (D-55).
    fn cache_section(&mut self, ui: &mut egui::Ui) {
        ui.strong("Thumbnail cache");
        ui.weak("Holds a thumbnail of each photo, so folders open fast.");
        ui.add_space(8.0);
        let label = ui.label("Size limit (MB)");
        ui.add(egui::TextEdit::singleline(&mut self.limit).desired_width(90.0))
            .labelled_by(label.id);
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
    // The lines after the first quote the file.
    let why = e.to_string();
    let why = why.lines().next().unwrap_or_default();
    let mut text = format!("Can't use the settings file, so these are the defaults: {why}.");
    if e.kind() == io::ErrorKind::InvalidData {
        text.push_str(" Save keeps a copy of the old file.");
    }
    text
}

#[cfg(test)]
mod tests {
    use std::fs;

    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;

    /// The dialog, open on the settings in `text`, and the file that holds them.
    fn open(text: &str) -> (tempfile::TempDir, PathBuf, Harness<'static, SettingsDialog>) {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        fs::write(&file, text).unwrap();
        let dialog = SettingsDialog::new(Some(file.clone()));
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
            // Opened again, it shows the file's limit rather than the one dropped.
            harness.state_mut().open();
            harness.run();
            let limit = harness.get_by_label("Size limit (MB)");
            assert_eq!(limit.accesskit_node().value().as_deref(), Some("500"));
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

        // Typed back as it was, nothing is unsaved.
        type_limit(&mut harness, "500");
        assert!(harness.query_by_label_contains("Unsaved changes").is_none());
        click_outside(&mut harness);
        assert!(!harness.state().is_open());
    }

    #[test]
    fn a_limit_that_isnt_valid_says_so() {
        let (_tmp, _file, mut harness) = open("");
        for text in ["99", "1.5", "lots", "-200", "99999999999999999999"] {
            type_limit(&mut harness, text);
            harness.get_by_label_contains("Type a whole number of MB");
        }
        type_limit(&mut harness, "100");
        assert!(harness.query_by_label_contains("Type a whole").is_none());
    }

    #[test]
    fn a_change_made_by_hand_shows_the_next_time_the_dialog_opens() {
        let (_tmp, file, mut harness) = open("[cache]\nlimit_mb = 500\n");
        click(&mut harness, "Cancel");
        fs::write(&file, "[cache]\nlimit_mb = 700\n").unwrap();
        harness.state_mut().open();
        harness.run();
        let limit = harness.get_by_label("Size limit (MB)");
        assert_eq!(limit.accesskit_node().value().as_deref(), Some("700"));
    }

    #[test]
    fn a_section_is_found_by_its_key() {
        for section in Section::ALL {
            assert_eq!(Section::from_key(section.key()), section);
        }
        assert_eq!(Section::from_key("from a later Cerno"), Section::default());
    }
}
