//! The browser view: the top bar, the status bar, and the folder tree with the filters.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{ExportFolder, Folder, Scan};
use eframe::egui::{self, collapsing_header::CollapsingState, emath::GuiRounding};

use super::{
    Act, App, DROP_LINE, Dialog, FOLDER_GONE, OPEN_FOLDER, STRIP_BOX, cell_height, display_name,
    export_part, export_width, forget_scroll, in_the_middle, may_have_more, one_line, start_afresh,
};
use crate::browse::{self, Layout};
use crate::dialog;
use crate::filter_list::{self, Pressed};
use crate::list;
use crate::logo;
use crate::look;
use crate::mark_keys::{self, MarkKeys};
use crate::photo_notes::{self, DOT, Widths as NoteWidths};
use crate::slots;
use crate::tools::{self, Tool};

/// The least width of a cell in the grid. The cells widen to fill each row.
const GRID_CELL_WIDTH: f32 = 150.0;

/// The widest that the current filter's name shows in the top bar and the status bar.
const FILTER_MAX: f32 = 200.0;

/// The least width of a text that gives way to others in a bar, which shows that it's cut short.
const CUT_MIN: f32 = 16.0;

/// Where the top bar has less room than this for the path and the filter, the number of photos shows without
/// its word.
const COUNT_WORD_MIN: f32 = 200.0;

/// How high the button in the middle of a window with no folder is, and the space at each end of its
/// name.
const START_HEIGHT: f32 = 40.0;

const START_PADDING: f32 = 22.0;

/// The space between that button and the line under it.
const START_GAP: f32 = 12.0;

/// The most of the space over the preview that the Show section takes. The tree gets the rest.
const SHOW_SECTION_MAX: f32 = 0.6;

/// The space at each side of the mark keys in the status bar, besides the one between any two parts of
/// it.
const AROUND_KEYS: f32 = 8.0;

/// After the number of photos selected, in the status bar.
const SELECTED_WORD: &str = "selected";

impl App {
    /// The top bar: the logo, Open folder, the folder's path, and the buttons that do what a key does.
    pub(super) fn top_bar(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        ui.spacing_mut().interact_size.y = tools::HEIGHT;
        ui.horizontal(|ui| {
            logo::show(ui);
            if ui.button(OPEN_FOLDER).clicked() {
                self.act_on_later_keys(ui.ctx());
                self.pick_folder(ui.ctx());
            }
            // The buttons keep their width and their place, and the path gets the rest.
            let gap = ui.spacing().item_spacing.x;
            let spacing = tools::spacing(ui);
            let room = (ui.available_width() - tools::width(ui, spacing) - gap).max(0.0);
            let size = egui::vec2(room, ui.available_height());
            let left = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, left, |ui| {
                ui.set_min_width(room);
                self.path(ui);
            });
            let state = tools::State {
                layout: self.layout,
                has_folder: self.scan.is_some(),
                editing: self.editing(),
                comparing: self.compare.is_some(),
            };
            clicked = tools::show(ui, spacing, state);
        });
        if clicked.is_some() {
            // Enter pressed the button, so it isn't for the view too.
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        }
        let act = match clicked {
            Some(Tool::Layout(layout)) if layout == self.layout => return,
            Some(Tool::Layout(_)) => Act::Layout,
            Some(Tool::FullView) => {
                self.opened_at = ui.input(|i| i.time);
                Act::FullView
            }
            Some(Tool::Compare) => Act::Compare,
            Some(Tool::Crop) => Act::Crop,
            Some(Tool::Border) => Act::Border,
            Some(Tool::Export) => Act::Open(Dialog::Export),
            Some(Tool::Settings) => Act::Open(Dialog::Settings),
            Some(Tool::Keys) => Act::Open(Dialog::KeyList),
            None => return,
        };
        self.act(act, &ui.ctx().clone());
        // The bar was drawn as it was before.
        ui.ctx()
            .request_discard("a button in the top bar was clicked");
    }

    /// The path of the folder picked, with its counts and the filter. The home folder shows as `~`, and
    /// the path is cut short to fit.
    pub(super) fn path(&self, ui: &mut egui::Ui) {
        let Some(path) = &self.selected else {
            return;
        };
        let export = &self.export_folder.1;
        let counts = self.selected_folder().map(|folder| {
            let subfolders = folder.subfolders_in_view(export);
            (folder.photos_in_view(export), subfolders)
        });
        let text = |path: String| {
            let text = match counts {
                Some((photos, subfolders)) => list::title(&path, photos, subfolders),
                None => path,
            };
            egui::RichText::new(text).weak()
        };
        let whole = || text(path.display().to_string());
        let short = self.homes.short(path).map(text);
        // The filter's name keeps its width, and the folder's text gets the rest. In a very narrow
        // window, the name is cut short too, and the count always shows.
        let gap = ui.spacing().item_spacing.x;
        let count = match ui.available_width() < COUNT_WORD_MIN {
            true => format!("({})", self.rows.len()),
            false => format!("({})", list::photos(self.rows.len())),
        };
        let count = one_line(ui, count, f32::INFINITY);
        let room = ui.available_width() - count.size().x - CUT_MIN - 2.0 * gap;
        let name = self.filter_name(ui, room);
        let filter: Vec<_> = (name.into_iter())
            .flat_map(|name| [name, count.clone()])
            .collect();
        let kept: f32 = filter.iter().map(|text| text.size().x + gap).sum();
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - kept).max(CUT_MIN));
            match short {
                Some(short) => {
                    // egui's own tooltip for a text that's cut short would show the `~`.
                    let label = egui::Label::new(short).truncate();
                    let response = ui.add(label.show_tooltip_when_elided(false));
                    // Like `on_hover_text`, but the whole path is only put together when the
                    // tooltip shows or a screen reader is on.
                    let describe =
                        |node: &mut egui::accesskit::Node| node.set_description(whole().text());
                    ui.ctx().accesskit_node_builder(response.id, describe);
                    response.on_hover_ui(|ui| {
                        ui.set_max_width(ui.spacing().tooltip_width);
                        ui.label(whole());
                    })
                }
                None => ui.add(egui::Label::new(whole()).truncate()),
            }
        });
        for text in filter {
            ui.label(text);
        }
    }

    /// The current filter for the top bar and the status bar, such as "Show: 1 Picks", or None when
    /// every photo shows. A long name is cut short, and so is one wider than `room`.
    fn filter_name(&self, ui: &egui::Ui, room: f32) -> Option<Arc<egui::Galley>> {
        let text = format!("Show: {}", self.show.picked()?.label());
        Some(one_line(ui, text, room.clamp(0.0, FILTER_MAX)))
    }

    /// The current photo's place among the photos in view, such as "31 of 48".
    pub(super) fn place(&self) -> Option<String> {
        (self.current.index()).map(|i| list::place(i + 1, self.rows.len()))
    }

    /// The longest that `place` gets in the folder, whatever the filter shows.
    pub(super) fn longest_place(&self) -> String {
        let photos = self.show.photos().len();
        list::place(photos, photos)
    }

    pub(super) fn status_bar(&mut self, ui: &mut egui::Ui) {
        let font = egui::TextStyle::Body.resolve(ui.style());
        // Of the hidden photos too, so the notes stay put while a filter's photos come in.
        let widths =
            (self.note_widths).get_or_insert_with(|| NoteWidths::new(ui, self.show.photos()));
        let progress = self.scan.as_ref().and_then(|s| {
            let scanned = s.scanned();
            list::progress(scanned.is_listed(), scanned.is_done())
        });
        let counts = list::mark_counts(self.rows.iter().filter_map(|r| self.marks.get(&r.key)));
        let targets = &self.settings.in_use.targets;
        let mut marks = (self.show.photos().iter()).filter_map(|r| self.marks.get(&r.key));
        let has_unlit = marks.any(|mark| mark_keys::lit(Some(mark), targets).is_none());
        let notes = widths.with(ui, &self.bursts, has_unlit);
        let row = self.current_row();
        let mark = row.and_then(|row| self.marks.get(&row.key));
        // None until its sidecar has been read, so 0 never stands for a mark that isn't known.
        let known = row.is_some_and(|row| self.marks.is_known(&row.key));
        let lit = mark_keys::lit(mark, targets).filter(|_| known);
        let photos = self.show.photos().len();
        // Each of these parts of the bar is a dot and a text, with a gap after each.
        let dot = slots::fit(ui, DOT, &font);
        let part = |text: f32| text + dot + 2.0 * ui.spacing().item_spacing.x;
        // At its widest, so selecting another photo doesn't change the keys.
        let selected_room = if self.selection.is_empty() {
            0.0
        } else {
            part(job_width(ui, count_status(ui, &[(photos, SELECTED_WORD)])))
        };
        let filter_room =
            (self.filter_name(ui, FILTER_MAX)).map_or(0.0, |name| part(name.size().x));
        let exporting = self.export.progress();
        // At its widest for the export's count, so the keys don't change as it goes on.
        let export_room = exporting.map_or(0.0, |(_, total, _)| export_width(ui, total));
        let parts = selected_room + export_room;
        // As wide for every photo, and with a filter on. So the keys stay put.
        let place_slot = (photos > 0).then(|| slots::fit(ui, &self.longest_place(), &font));
        let place = self.place();
        let mut clicked = None;
        let mut stop_export = false;
        let update_text = self.update_text();
        let mut update_clicked = false;
        let line = |ui: &mut egui::Ui| {
            if let Some(text) = &update_text {
                // With an id of its own, so it never takes the keyboard focus from the window.
                let button = ui.push_id("update", |ui| ui.button(text));
                update_clicked = button.inner.clicked();
            }
            // For every photo in the folder, so a new count of those shown doesn't change the keys.
            let room = room_beside_counts(ui, photos, parts);
            let gap = ui.spacing().item_spacing.x + AROUND_KEYS;
            let place_room = place_slot.map_or(0.0, |slot| slot + gap);
            let keys_beside = |place_room: f32| {
                let lit_only = room - filter_room - place_room;
                let room = mark_keys::Room {
                    named: lit_only - notes.room(),
                    short: lit_only - notes.least(),
                    lit_only,
                };
                MarkKeys::new(ui, targets, &room)
            };
            // The place comes before the keys' names and before the keys that aren't lit. The filter's
            // name gives way to the place, and to the narrowest of the keys (D-179).
            let mut keys = keys_beside(place_room);
            let has_place = keys.width + place_room <= room;
            if !has_place {
                keys = keys_beside(0.0);
            }
            if let Some(slot) = place_slot.filter(|_| has_place) {
                show_place(ui, place.as_deref(), slot, font);
                ui.add_space(AROUND_KEYS);
            }
            // The keys themselves do nothing in crop mode and border mode.
            let is_on = row.is_some() && !self.is_editing();
            clicked = mark_keys::show(ui, &keys, lit, is_on);
            ui.add_space(AROUND_KEYS);
            // Whether a part is shown, for the dot after it.
            let mut shown = !counts.is_empty();
            if shown {
                ui.label(count_status(ui, &counts));
            }
            let count = self.selection.len();
            if count > 0 {
                if shown {
                    ui.weak("·");
                }
                ui.label(count_status(ui, &[(count, SELECTED_WORD)]));
                shown = true;
            }
            if self.show.picked().is_some() && shown {
                ui.weak("·");
            }
            // It gives way in a narrow window, where the top bar still has it. The export doesn't.
            let room = ui.available_width() - CUT_MIN - ui.spacing().item_spacing.x - export_room;
            if let Some(filter) = self.filter_name(ui, room) {
                ui.label(filter);
            }
            if let Some(text) = progress {
                ui.spinner();
                ui.weak(text);
            }
            if let Some(progress) = exporting {
                stop_export = export_part(ui, progress);
            }
            // The photo's notes get the rest of the line, and are cut short to fit.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let Some(row) = row else {
                    ui.weak("No photo selected");
                    return;
                };
                // The lit key says it for the other marks.
                let unlit = mark.filter(|_| lit.is_none());
                photo_notes::show(ui, row, self.bursts.place(&row.key), unlit, notes);
            });
        };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), line);
        });
        if stop_export {
            self.export.stop();
        }
        if update_clicked {
            self.update_clicked(ui.ctx());
        }
        if let Some(key) = clicked {
            self.mark(key);
            ui.ctx().request_discard("a mark key was clicked");
        }
    }

    /// The left panel: the folder tree, the Show section under it, and in the grid layout, the current
    /// photo's picture under both.
    pub(super) fn side(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_rect_before_wrap();
        // It keeps its space when the filter shows no photo, so the filters stay where they are.
        let has_photos = !self.show.photos().is_empty();
        // Crop mode shows the picture in place of the grid.
        let has_preview = self.layout == Layout::Grid && !self.is_editing();
        let preview = (has_preview && has_photos).then(|| {
            let height = (space.width() * 2.0 / 3.0)
                .min(space.height() / 2.0)
                .max(0.0);
            space.with_min_y(space.bottom() - height)
        });
        let gap = ui.spacing().item_spacing.y;
        let above = match preview {
            Some(preview) => space.with_max_y((preview.top() - gap).max(space.top())),
            None => space,
        };
        // Left out of a window too short for one filter.
        let most = above.height() * SHOW_SECTION_MAX;
        let has_filters = most >= filter_list::LEAST_HEIGHT;
        // The button gives way next. Its key still works.
        let has_button = most >= filter_list::LEAST_HEIGHT + filter_list::BUTTONS_HEIGHT;
        let buttons = if has_button {
            filter_list::BUTTONS_HEIGHT
        } else {
            0.0
        };
        let height = if has_filters {
            (filter_list::height(self.show.choices().len()) + buttons).min(most)
        } else {
            0.0
        };
        let filters = above.with_min_y(above.bottom() - height);
        let tree = above.with_max_y((filters.top() - gap).max(above.top()));
        // In a scope either way, so the tree keeps its scroll and open folders when the preview
        // comes and goes.
        ui.scope_builder(egui::UiBuilder::new().max_rect(tree), |ui| self.tree(ui));
        if has_filters {
            // Its rows take the panel's whole width, and don't hold the panel at that width.
            let (filters, button) = filters.split_top_bottom_at_y(filters.bottom() - buttons);
            let filters = egui::UiBuilder::new().id_salt("filters").max_rect(filters);
            self.filters(&mut ui.new_child(filters));
            if has_button {
                let button = egui::UiBuilder::new().id_salt("apply").max_rect(button);
                self.mark_buttons(&mut ui.new_child(button));
            }
        }
        if let Some(preview) = preview {
            // To the panel's edges, past its margin.
            let around = ui.clip_rect().with_min_y(above.bottom());
            ui.painter().rect_filled(around, 0.0, look::VIEW);
            self.pictures(ui, preview);
        }
    }

    pub(super) fn tree(&mut self, ui: &mut egui::Ui) {
        let Some(scanned) = self.scan.as_ref().map(Scan::scanned) else {
            return;
        };
        let Some(tree) = scanned.tree() else {
            return;
        };
        let mut picked = None;
        start_afresh(ui, "tree", self.opens);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("tree")
            // Never taller than its space, so it stays off the preview under it.
            .min_scrolled_height(0.0);
        // Once the user does something in the tree, it stays where it is.
        let space = ui.available_rect_before_wrap();
        let is_pressed = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|at| space.contains(at))
        });
        if is_pressed || ui.memory(|memory| memory.focused().is_some()) {
            self.tree_left_at = None;
        }
        // Until enough folders are listed, the tree is too short to go back to where it was left.
        let room = self.tree_room;
        let back = (self.tree_left_at).take_if(|at| scanned.is_listed() || *at <= room);
        if let Some(at) = back {
            forget_scroll(ui, "tree");
            area = area.vertical_scroll_offset(at);
        }
        let shown = area.show(ui, |ui| {
            // Long folder names are cut short, so they don't widen the panel.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            // The arrows are dimmer than the names, which take their own colour back.
            let dim = ui.visuals().weak_text_color();
            ui.visuals_mut().widgets.inactive.fg_stroke.color = dim;
            let show = &mut self.reveal_folder;
            let (selected, export) = (self.selected.as_deref(), &self.export_folder.1);
            dialog::follow_focus(ui, |ui| {
                folder_row(ui, tree, true, (selected, export), show, &mut picked);
            });
        });
        self.tree_at = shown.state.clamped_offset().y;
        self.tree_room = shown.content_size.y - shown.inner_rect.height();
        if self.tree_at > 0.0 {
            // It's back there, or the user has scrolled it meanwhile.
            self.tree_left_at = None;
        }
        if back.is_some_and(|at| at != self.tree_at) {
            // The window has more room than it had, so the tree ends above that place.
            ui.ctx()
                .request_discard("the tree was scrolled past its end");
        }
        if let Some(folder) = picked {
            self.act_on_later_keys(ui.ctx());
            self.select_folder(folder);
            // Draw this frame again, so the view doesn't show the old folder's photos for a frame.
            ui.ctx().request_discard("a folder was picked");
        }
    }

    /// The buttons under the filters, which open the plan and the Clear marks dialog.
    fn mark_buttons(&mut self, ui: &mut egui::Ui) {
        let marks = &self.marks;
        let marked = self.rows.iter().filter(|r| marks.get(&r.key).is_some());
        let marked = marked.count();
        let on = marked > 0 || self.more_marked();
        match filter_list::buttons(ui, marked, on, !self.is_editing()) {
            Some(Pressed::Apply) => self.apply.open(),
            Some(Pressed::Clear) => self.clear.open(),
            None => {}
        }
    }

    /// Whether the plan could have a photo besides those shown: one in another folder, or one whose mark
    /// hasn't been read.
    pub(super) fn more_marked(&mut self) -> bool {
        let (Some(scan), Some(selected)) = (&self.scan, &self.selected) else {
            return false;
        };
        let from = (self.marks.version(), self.built_at);
        if let Some((last, more)) = self.more_marked
            && last == from
        {
            return more;
        }
        let scanned = scan.scanned();
        // A scan that failed is done, though it never listed the folders.
        let listing = !(scanned.is_listed() || scanned.is_done());
        let more = listing
            || (scanned.tree()).is_some_and(|tree| {
                may_have_more(tree, (selected, &self.export_folder.1), &self.marks)
            });
        self.more_marked = Some((from, more));
        more
    }

    /// The Show section.
    fn filters(&mut self, ui: &mut egui::Ui) {
        let picked = filter_list::show(ui, self.show.choices(), self.show.filter());
        if let Some(filter) = picked {
            self.act_on_later_keys(ui.ctx());
            self.pick_filter(filter);
            // Draw this frame again, so the bars drawn before this name the new filter.
            ui.ctx().request_discard("a filter was picked");
        }
    }

    /// The browser view, in the strip layout or the grid (D-13).
    pub(super) fn browser(&mut self, ui: &mut egui::Ui) {
        // Kept for every layout, so ↑/↓ pressed with the G that opens the grid move a whole row.
        self.columns = browse::columns(ui.available_width(), GRID_CELL_WIDTH);
        // Read here, once this frame's width is known, so a ↓ pressed while the window resizes
        // moves by the new row. The panels drawn before this are drawn again to match.
        if self.keys(&ui.ctx().clone()) {
            ui.ctx().request_discard("a key acted");
        }
        // Enter opened full view, which draws in the frame's next pass.
        if self.full_view {
            return;
        }
        let Some(scan) = &self.scan else {
            self.start_page(ui);
            return;
        };
        let scanned = scan.scanned();
        if let Some(e) = scanned.error() {
            let path = self.root.as_deref().unwrap_or(Path::new(""));
            self.warning_page(ui, format!("Can't open {}: {e}", path.display()));
            return;
        }
        if let Some(e) = self.selected_folder().and_then(Folder::error)
            && !self.is_folder_gone()
        {
            let path = self.selected.as_deref().unwrap_or(Path::new(""));
            self.warning_page(ui, format!("Can't read {}: {e}", path.display()));
            return;
        }
        if self.rows.is_empty() {
            let text = if !scanned.is_listed() {
                "Listing folders…".to_owned()
            } else if self.is_folder_gone() {
                FOLDER_GONE.to_owned()
            } else {
                let why = self.show.why_empty();
                why.unwrap_or_else(|| "No photos in this folder.".to_owned())
            };
            in_the_middle(ui, text);
            return;
        }
        if self.edit_view(ui) {
            return;
        }
        if self.layout == Layout::Grid {
            self.grid(ui);
            return;
        }
        // The current photo's picture, with a strip of thumbnails under it.
        let space = ui.available_rect_before_wrap();
        let strip_height = cell_height(ui, STRIP_BOX.y) + ui.spacing().scroll.allocated_width();
        // Kept inside the space, so a short window squeezes the picture to nothing first.
        let strip = space.with_min_y((space.bottom() - strip_height).max(space.top()));
        let picture =
            space.with_max_y((strip.top() - ui.spacing().item_spacing.y).max(space.top()));
        self.pictures(ui, picture);
        // To the panel's edges, past its margin.
        let film = ui.clip_rect().with_min_y(picture.bottom());
        ui.painter().rect_filled(film, 0.0, look::FILM);
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| self.strip(ui));
    }

    /// What a window with no folder shows: a button in its middle that opens one (D-77), and where the
    /// window takes drops, a line under it that says so.
    fn start_page(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_rect_before_wrap();
        ui.spacing_mut().button_padding.x = START_PADDING;
        let width = look::button_width(ui, look::bold_text(OPEN_FOLDER));
        let button = egui::Rect::from_center_size(space.center(), egui::vec2(width, START_HEIGHT));
        let button = button.round_ui();
        let clicked = ui.put(button, look::finish_button(OPEN_FOLDER)).clicked();
        if self.takes_drops {
            let line = space.with_min_y(button.bottom() + START_GAP);
            ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| {
                ui.vertical_centered(|ui| ui.weak(DROP_LINE));
            });
        }
        if clicked {
            self.pick_folder(ui.ctx());
            // Draw this frame again, so the button doesn't show for a frame once a folder is open.
            ui.ctx().request_discard("a folder may be open now");
        }
    }

    /// Shows `text` in place of the photos, and logs it the first time it shows (D-150).
    fn warning_page(&self, ui: &mut egui::Ui, text: String) {
        look::warning_page(ui, &text);
        let mut logged = self.page_logged.borrow_mut();
        if logged.as_deref() != Some(text.as_str()) {
            log::warn!("{text}");
            *logged = Some(text);
        }
    }
}

/// The current photo's `place` in the view, at the right of a slot `slot` wide. The slot stays empty
/// while the filter shows no photo.
fn show_place(ui: &mut egui::Ui, place: Option<&str>, slot: f32, font: egui::FontId) {
    // As high as the keys beside it, so their texts are on one line.
    let size = egui::vec2(slot, mark_keys::HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let Some(place) = place else {
        return;
    };
    let colour = ui.visuals().weak_text_color();
    let right = egui::Align2::RIGHT_CENTER;
    ui.painter()
        .text(rect.right_center(), right, place, font, colour);
    let label = list::place_label(place);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}

/// The room the status bar has for the mark keys, the photo's place and the filter's name. It's what the
/// mark counts leave at their widest for this many `photos`, less the room that the other `parts` shown
/// take. So the keys stay as they are while stepping and marking.
fn room_beside_counts(ui: &egui::Ui, photos: usize, parts: f32) -> f32 {
    let counts = job_width(ui, count_status(ui, &list::counts(photos, photos)));
    let gaps = 2.0 * ui.spacing().item_spacing.x + AROUND_KEYS;
    ui.available_width() - counts - parts - gaps
}

/// How wide `job` is, laid out on one line.
fn job_width(ui: &egui::Ui, job: egui::text::LayoutJob) -> f32 {
    ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
}

/// The status bar's mark counts, such as "3 to delete · 5 to move".
fn count_status(ui: &egui::Ui, counts: &[(usize, &str)]) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let part = |colour| egui::text::TextFormat::simple(font.clone(), colour);
    let (plain, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let mut line = egui::text::LayoutJob::default();
    for (i, &(n, what)) in counts.iter().enumerate() {
        if i > 0 {
            line.append(DOT, 0.0, part(weak));
        }
        slots::add_number(ui, &mut line, n, part(plain));
        line.append(&format!(" {what}"), 0.0, part(plain));
    }
    line
}

/// One folder in the tree with its count, which includes its subfolders but not the `export` folders
/// in them (D-31), then its subfolders under it. The top folder starts open. The `selected` folder's
/// row is lit, with a blue bar on its left (D-119). `show` opens the folders it's in and scrolls to
/// it, until the whole row is in view.
fn folder_row(
    ui: &mut egui::Ui,
    folder: &Folder,
    top: bool,
    (selected, export): (Option<&Path>, &ExportFolder),
    show: &mut bool,
    picked: &mut Option<PathBuf>,
) {
    let on = selected == Some(folder.path());
    // Keeps a place under the row's text, for the light that's drawn once its height is known.
    let under = ui.painter().add(egui::Shape::Noop);
    let row =
        |ui: &mut egui::Ui, picked: &mut Option<PathBuf>| {
            // The count and the read error are laid out first and keep their full width. The name
            // gets the rest and is cut short to fit.
            let extend = Some(egui::TextWrapMode::Extend);
            let count = folder.photos_in_view(export);
            let count =
                (count > 0).then(|| {
                    egui::WidgetText::from(egui::RichText::new(count.to_string()).weak())
                        .into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body)
                });
            let error = folder.error().map(|e| {
                let warning = look::Warning::new(ui, "can't read", f32::INFINITY);
                (warning, e.to_string())
            });
            let gap = ui.spacing().item_spacing.x;
            let tail: f32 = (count.iter().map(|c| c.size()))
                .chain(error.iter().map(|(warning, _)| warning.size()))
                .map(|size| size.x + gap)
                .sum();
            let name = ui
                .scope(|ui| {
                    ui.set_max_width((ui.available_width() - tail).max(40.0));
                    // The whole row is lit instead.
                    ui.visuals_mut().selection.bg_fill = egui::Color32::TRANSPARENT;
                    let text = ui.visuals().text_color();
                    ui.visuals_mut().widgets.inactive.fg_stroke.color = text;
                    let mut name = egui::RichText::new(display_name(folder.path()));
                    if on {
                        name = name.family(look::bold());
                    }
                    ui.selectable_label(on, name)
                })
                .inner;
            if name.clicked() {
                *picked = Some(folder.path().to_path_buf());
            }
            if let Some(count) = count {
                ui.add(egui::Label::new(count));
            }
            if let Some((warning, why)) = error {
                warning.show(ui).on_hover_text(why);
            }
        };
    let shown = if folder.children().is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().icon_width + ui.spacing().item_spacing.x);
            row(ui, picked);
        })
    } else {
        let id = ui.make_persistent_id(folder.path());
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, top);
        if *show && !on && selected.is_some_and(|s| s.starts_with(folder.path())) {
            state.set_open(true);
        }
        let (arrow, header, _) = state.show_header(ui, |ui| row(ui, picked)).body(|ui| {
            for child in folder.children() {
                folder_row(ui, child, false, (selected, export), show, picked);
            }
        });
        // egui's own arrow looks the same with keyboard focus as without.
        if arrow.has_focus() {
            let outline = egui::Stroke::new(2.0, look::HERE);
            let kind = egui::StrokeKind::Outside;
            ui.painter().rect_stroke(arrow.rect, 2.0, outline, kind);
        }
        header
    };
    if on {
        // Across the whole panel, past its margin.
        let light = look::current_row(ui.clip_rect().x_range(), shown.response.rect.y_range());
        ui.painter().set(under, light);
        if *show {
            // While a folder it's in opens, the row is cut off, or isn't in its place yet.
            let (row, seen) = (shown.response.rect.y_range(), ui.clip_rect().y_range());
            *show = !(seen.contains(row.min) && seen.contains(row.max));
            if *show {
                shown.response.scroll_to_me(None);
            }
        }
    }
}
