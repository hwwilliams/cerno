//! Crop mode and border mode in the window.

use cerno_core::{
    Photo, SavedCrop,
    border::{BorderWords, WordChoices},
};
use eframe::egui;

use super::{Act, App, Dialog, LAST_BORDER, give_up_focus, picture_of, stepped};
use crate::border_mode::{self, BorderMode};
use crate::border_preview;
use crate::crop_mode::{self, BarButton, CropMode, ToSave};
use crate::list::Row;
use crate::marks::Given;
use crate::picture::Shown;
use crate::tools::Tool;

impl App {
    /// Writes the border last kept to the disk when `storage` has another, so a crash doesn't lose it.
    pub(super) fn update_last_border(&self, storage: &mut dyn eframe::Storage) {
        let Some(last) = self.kept_border.map(|border| border.to_line()) else {
            return;
        };
        if storage.get_string(LAST_BORDER).as_ref() != Some(&last) {
            storage.set_string(LAST_BORDER, last);
            storage.flush();
        }
    }

    /// Crop mode, in the browser view and in full view: the whole photo with the crop's box, and the crop
    /// bar under it, in place of the strip or the grid (D-113). Nothing else is drawn over the photo.
    fn crop_view(&mut self, ui: &mut egui::Ui) {
        // To the panel's edges, past its margin.
        let (view, around_bar, bar) = crop_mode::split(ui, ui.clip_rect());
        let space = view.shrink(crop_mode::AROUND.min(view.size().min_elem() / 2.0));
        let Some(row) = self.current_row() else {
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        // Not `Sense::click_and_drag()`, which takes keyboard focus too.
        let sense = egui::Sense::CLICK | egui::Sense::DRAG;
        let response = ui.interact(view, ui.make_persistent_id("crop view"), sense);
        self.menu.open_on(&response, &photo);
        let size = self.zoom_with(ui, &response, space, &[egui::PointerButton::Middle]);
        let ppp = ui.ctx().pixels_per_point();
        let rect = size.map_or(space, |size| self.zoom.rect(size, space, ppp));
        // Too small to show anything, as in a window squeezed short or narrow.
        if space.size().min_elem() * ppp >= 1.0 {
            self.want_near(space, ppp);
        }
        let crop = self.marks.crop(&key);
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| key.clone());
        let is_ready = matches!(shown, Shown::Ready(_));
        let label = match shown {
            Shown::Ready(_) => format!("Picture of {name}"),
            _ => format!("Loading the picture of {name}"),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        match shown {
            Shown::Ready(texture) => {
                let painter = ui.painter().with_clip_rect(view);
                texture.paint(&painter, rect, false);
            }
            // A picture that failed ends crop mode in the next frame (`check_crop_mode`).
            Shown::Loading | Shown::Failed => {
                self.stand_in(ui, &key, &photo, space);
            }
        }
        let shape = self.picture.shape(&key).filter(|_| is_ready);
        let darkness = self.settings.in_use.crop_darkness;
        let zoom = self.zoom.scale().filter(|_| is_ready);
        let Some(mode) = &mut self.crop_mode else {
            return;
        };
        mode.bar_at = Some(around_bar.y_range());
        if let Some(shape) = shape {
            mode.lay_out(shape, crop.and_then(SavedCrop::applied));
            mode.drag(ui, &response, rect);
            mode.show(ui, view, rect, darkness);
        }
        ui.painter()
            .rect_filled(around_bar, 0.0, ui.visuals().panel_fill);
        let area = egui::ScrollArea::vertical().id_salt("crop bar");
        let bar = egui::UiBuilder::new().max_rect(bar);
        let pressed =
            ui.scope_builder(bar, |ui| area.show(ui, |ui| mode.bar(ui, crop, zoom)).inner);
        if let Some(pressed) = pressed.inner {
            self.act(Act::CropBar(pressed), &ui.ctx().clone());
            ui.ctx()
                .request_discard("a button in the crop bar was clicked");
        }
    }

    /// Starts crop mode on the current photo, or in it, goes on to the next kind of crop. A photo that
    /// can't be cropped gets a message that says why. So does one with a tilted crop, which Cerno leaves
    /// as it is (D-184).
    pub(super) fn crop_key(&mut self, ctx: &egui::Context) {
        if let Some(mode) = &mut self.crop_mode {
            mode.step();
            // To see where the new box is.
            self.fit();
            return;
        }
        let Some(index) = self.row_to_edit("cropped", "crop") else {
            return;
        };
        let row = &self.rows[index];
        if self.marks.crop(&row.key) == Some(SavedCrop::Tilted) {
            return self.notice.warn(tilted_crop(&row.photo));
        }
        self.crop_mode = Some(CropMode::new(&row.key));
        self.started_editing(index, ctx);
    }

    /// The index of the current photo, for a mode to open on it. None when the mode can't, with a message that
    /// says why: the photo can't be `done`, or Cerno can't `edit` it, such as "cropped" and "crop".
    fn row_to_edit(&mut self, done: &str, edit: &str) -> Option<usize> {
        let index = self.current.index()?;
        let row = self.rows.get(index)?;
        if !row.can_be_marked() {
            self.refuse(index, done);
            return None;
        }
        // Read now if it hasn't been, so what's saved shows.
        self.marks.read_now(row);
        // Read once more for the reason it can't be.
        if let Some(Err(_)) = self.marks.known(&row.key)
            && let Err(error) = self.marks.read_again(row)
        {
            let name = row.photo.base().to_string_lossy();
            self.notice.warn(format!("Can't {edit} {name}: {error}"));
            return None;
        }
        self.can_go_on(edit).then_some(index)
    }

    /// Readies the window for the mode that has opened on the photo at `index`.
    fn started_editing(&mut self, index: usize, ctx: &egui::Context) {
        self.fit();
        // It stays current, even as a scan brings in photos before it.
        self.current.pick(&self.rows, index);
        // Enter saves, unless the user moves the focus to a button of the bar.
        give_up_focus(ctx);
    }

    /// Whether the mode on the current photo can go on. It can't when the picture failed, and a message says
    /// so, since Cerno can't `edit` the photo then.
    fn can_go_on(&mut self, edit: &str) -> bool {
        let Some(row) = self.current_row().filter(|row| row.can_be_marked()) else {
            return false;
        };
        let has_failed = matches!(self.picture.get(&row.key), Shown::Failed);
        if has_failed && !self.changed.contains(&row.key) {
            let name = row.photo.base().to_string_lossy();
            let text = format!("Can't {edit} {name}: its picture can't be shown.");
            self.notice.warn(text);
            return false;
        }
        true
    }

    /// Does what a button of the crop bar does.
    pub(super) fn crop_bar(&mut self, pressed: BarButton, ctx: &egui::Context) {
        let Some(row) = self.current.index().and_then(|i| self.rows.get(i)) else {
            return;
        };
        // A filter picked in this frame can have changed the current photo already.
        let Some(mode) = (self.crop_mode.as_mut()).filter(|mode| mode.is_on(&row.key)) else {
            return;
        };
        let crop = self.marks.crop(&row.key);
        let saved = crop.and_then(SavedCrop::applied);
        let is_removable = crop.is_some_and(SavedCrop::is_removable);
        match pressed {
            BarButton::Kind(kind) => {
                mode.pick(kind);
                return self.fit();
            }
            BarButton::Save => {
                match mode.to_save(saved) {
                    None => return self.notice.say("The picture is still loading."),
                    Some(ToSave::NoBox) => self.notice.say("No crop drawn."),
                    Some(ToSave::Same) => self.notice.say("The crop hasn't changed."),
                    Some(ToSave::Whole) if is_removable => self.marks.set_crop(row, None),
                    Some(ToSave::Whole) => {
                        self.notice
                            .say("No crop saved, since the whole photo is in it.");
                    }
                    // `poll_marks` says when it's saved.
                    Some(ToSave::Crop(crop)) => self.marks.set_crop(row, Some(crop)),
                }
            }
            BarButton::Cancel => {}
            // Its button isn't there.
            BarButton::Remove if !is_removable => return,
            BarButton::Remove => self.marks.set_crop(row, None),
        }
        self.leave_crop_mode(ctx);
    }

    fn leave_crop_mode(&mut self, ctx: &egui::Context) {
        self.crop_mode = None;
        self.fit();
        // In full view, the way out shows at first.
        self.moved_at = ctx.input(|i| i.time);
    }

    /// Ends crop mode when its photo isn't the current one any more, turns out to have no picture, or gets a
    /// tilted crop from another app. The changes made in it are dropped, as with Cancel. Otherwise the box
    /// takes in the crop that's saved now.
    pub(super) fn check_crop_mode(&mut self, ctx: &egui::Context) {
        let Some(mode) = &self.crop_mode else {
            return;
        };
        let is_on = self.current_row().is_some_and(|row| mode.is_on(&row.key));
        let can_go_on = is_on && self.can_go_on("crop");
        let Some(row) = self.current_row().filter(|_| can_go_on) else {
            return self.leave_crop_mode(ctx);
        };
        if self.marks.crop(&row.key) == Some(SavedCrop::Tilted) {
            let text = tilted_crop(&row.photo);
            self.notice.warn(text);
            return self.leave_crop_mode(ctx);
        }
        let saved = self.marks.applied_crop(&row.key);
        if let Some(mode) = &mut self.crop_mode {
            mode.take_saved(saved);
        }
    }

    /// Border mode, in the browser view and in full view: the photo inside its border as export makes it, and
    /// the border bar under it, in place of the strip or the grid (D-113). Nothing else is drawn over the
    /// photo.
    fn border_view(&mut self, ui: &mut egui::Ui) {
        let Some(row) = self.current_row() else {
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        let photos = self.to_border().count();
        let Some(mode) = &self.border_mode else {
            return;
        };
        // To the panel's edges, past its margin.
        let (view, around_bar, bar) = mode.split(ui, ui.clip_rect(), photos);
        let space = view.shrink(border_mode::AROUND.min(view.size().min_elem() / 2.0));
        // The photo and its border together, for the size that the picture is loaded in.
        let photo_long = mode.preview.photo_long();
        let border = mode.border();
        let response = ui.interact(
            view,
            ui.make_persistent_id("border view"),
            egui::Sense::CLICK,
        );
        self.menu.open_on(&response, &photo);
        let ppp = ui.ctx().pixels_per_point();
        let has_room = space.size().min_elem() * ppp >= 1.0;
        let crop = self.marks.applied_crop(&key);
        let shape = self.picture.shape(&key);
        let kept = shape.map(|shape| crop_mode::kept(crop, shape));
        if has_room {
            let scale = (photo_long.zip(kept))
                .map(|(long, (size, _))| long as f32 / size.0.max(size.1) as f32)
                .map(|scale| {
                    let full = shape.map_or(0, |((width, height), _)| width.max(height));
                    let preview = self.picture.preview(&key);
                    stepped(scale, preview.map(|preview| preview as f32 / full as f32))
                });
            self.want_near_with(space, ppp, scale);
        }
        // Not until its details are there, or the border would show without its text first.
        let words = self.details.is_done(&key).then(|| {
            let choices = WordChoices::from_settings(&self.settings.in_use);
            let details = self.details.get(&key).cloned().unwrap_or_default();
            let name = photo.base().to_string_lossy();
            BorderWords::new(border.text, &details, &name, &choices)
        });
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| key.clone());
        let label = match shown {
            Shown::Ready(_) => format!("Picture of {name}"),
            _ => format!("Loading the picture of {name}"),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        let Some(mode) = &mut self.border_mode else {
            return;
        };
        match (shown, kept) {
            (Shown::Ready(texture), Some((size, part))) if has_room => {
                if let Some(words) = words {
                    let wanted = border_preview::Wanted {
                        border,
                        words,
                        photo: size,
                        within: [space.width(), space.height()].map(|side| (side * ppp) as u32),
                    };
                    mode.preview.update(ui.ctx(), &wanted);
                }
                let painter = ui.painter().with_clip_rect(view);
                if let Some(whole) = mode.preview.show(&painter, space, &texture, part)
                    && let Some((width, height)) = mode.preview.full()
                {
                    let id = ui.make_persistent_id("photo and border");
                    let whole = ui.interact(whole, id, egui::Sense::hover());
                    let label = format!("Photo and border, {width} × {height} pixels");
                    whole
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
                } else {
                    let size = egui::vec2(size.0 as f32, size.1 as f32);
                    texture.paint_part(&painter, self.zoom.rect(size, space, ppp), part);
                }
            }
            // A picture that failed ends border mode in the next frame (`check_border_mode`).
            _ => self.stand_in(ui, &key, &photo, space),
        }
        let has_saved = self.marks.border(&key).is_some();
        let Some(mode) = &mut self.border_mode else {
            return;
        };
        mode.bar_at = Some(around_bar.y_range());
        ui.painter()
            .rect_filled(around_bar, 0.0, ui.visuals().panel_fill);
        let bar = egui::UiBuilder::new().max_rect(bar);
        let pressed = ui.scope_builder(bar, |ui| mode.bar(ui, has_saved, photos));
        if let Some(pressed) = self.after_bar.take().or(pressed.inner) {
            self.act(Act::BorderBar(pressed), &ui.ctx().clone());
            ui.ctx()
                .request_discard("a button in the border bar was clicked");
        }
    }

    /// The photos that Save gives the border in border mode: the current one, which shows it, and the
    /// selected ones (D-57). Those that can't have one are left out.
    fn to_border(&self) -> impl Iterator<Item = &Row> {
        let current = self.current.index();
        let is_in = move |i, row: &Row| Some(i) == current || self.selection.contains(&row.key);
        let rows = self.rows.iter().enumerate();
        // Most often there's no selection to look through all the photos for.
        let (skip, take) = match current {
            Some(i) if self.selection.is_empty() => (i, 1),
            _ => (0, usize::MAX),
        };
        rows.skip(skip)
            .take(take)
            .filter(move |(i, row)| is_in(*i, row) && row.can_be_marked())
            .map(|(_, row)| row)
    }

    /// Starts border mode on the current photo, or leaves it as Cancel does. A photo that can't have a border
    /// gets a message that says why.
    pub(super) fn border_key(&mut self, ctx: &egui::Context) {
        if self.border_mode.is_some() {
            return self.leave_border_mode(ctx);
        }
        let Some(index) = self.row_to_edit("given a border", "add a border to") else {
            return;
        };
        let row = &self.rows[index];
        let saved = self.marks.border(&row.key);
        let new = self.last_border.unwrap_or_default();
        self.border_mode = Some(BorderMode::new(&row.key, saved, new));
        self.started_editing(index, ctx);
    }

    /// Does what a button at the end of the border bar does.
    pub(super) fn border_bar(&mut self, pressed: border_mode::BarButton, ctx: &egui::Context) {
        let Some(row) = self.current.index().and_then(|i| self.rows.get(i)) else {
            return;
        };
        // A filter picked in this frame can have changed the current photo already.
        let Some(mode) = (self.border_mode.as_ref()).filter(|mode| mode.is_on(&row.key)) else {
            return;
        };
        let saved = self.marks.border(&row.key);
        match pressed {
            border_mode::BarButton::Save => {
                let border = mode.border();
                let rows: Vec<_> = self.to_border().cloned().collect();
                let selected = self.selection.len();
                let has_current = self.selection.contains(&row.key);
                let left_out = (selected + usize::from(!has_current)) - rows.len();
                if rows.len() == 1 && saved == Some(border) {
                    let text = "The border hasn't changed.".to_owned();
                    self.notice
                        .say(text + &Given::Border(None).left_out(left_out));
                } else {
                    self.last_border = Some(border);
                    // `poll_marks` says when it's saved.
                    self.marks.set_borders(&rows, Some(border), left_out);
                }
            }
            border_mode::BarButton::Cancel => {}
            // Its button isn't there.
            border_mode::BarButton::Remove if saved.is_none() => return,
            border_mode::BarButton::Remove => self.marks.set_borders([row], None, 0),
        }
        self.leave_border_mode(ctx);
    }

    fn leave_border_mode(&mut self, ctx: &egui::Context) {
        self.border_mode = None;
        // In full view, the way out shows at first.
        self.moved_at = ctx.input(|i| i.time);
    }

    /// Ends border mode when its photo isn't the current one any more or turns out to have no picture. The
    /// changes made in it are dropped, as with Cancel. Otherwise the mode takes in the border that's saved now.
    pub(super) fn check_border_mode(&mut self, ctx: &egui::Context) {
        let Some(mode) = &self.border_mode else {
            return;
        };
        let is_on = self.current_row().is_some_and(|row| mode.is_on(&row.key));
        let can_go_on = is_on && self.can_go_on("add a border to");
        let Some(row) = self.current_row().filter(|_| can_go_on) else {
            return self.leave_border_mode(ctx);
        };
        let saved = self.marks.border(&row.key);
        if let Some(mode) = &mut self.border_mode {
            mode.take_saved(saved);
        }
    }

    /// The button of the mode that's on, crop mode or border mode.
    pub(super) fn editing(&self) -> Option<Tool> {
        match (&self.crop_mode, &self.border_mode) {
            (Some(_), _) => Some(Tool::Crop),
            (_, Some(_)) => Some(Tool::Border),
            _ => None,
        }
    }

    pub(super) fn is_editing(&self) -> bool {
        self.editing().is_some()
    }

    /// Shows crop mode or border mode, and gives whether one is on.
    pub(super) fn edit_view(&mut self, ui: &mut egui::Ui) -> bool {
        match self.editing() {
            Some(Tool::Crop) => self.crop_view(ui),
            Some(_) => self.border_view(ui),
            None => return false,
        }
        true
    }

    /// What `key` does in crop mode and in border mode. The keys that would change the photo, its mark, its
    /// turn or the view do nothing there.
    pub(super) fn edit_key(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Act> {
        let command = modifiers.command;
        Some(match key {
            egui::Key::Enter if command => Act::Open(Dialog::Apply),
            egui::Key::Z if command => return None,
            egui::Key::Comma => Act::Open(Dialog::Settings),
            egui::Key::E => Act::Open(Dialog::Export),
            egui::Key::Questionmark => Act::Open(Dialog::KeyList),
            _ => match &self.border_mode {
                Some(mode) => return border_mode_key(mode, key),
                None => return self.crop_mode_key(key, modifiers),
            },
        })
    }

    fn crop_mode_key(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Act> {
        Some(match key {
            egui::Key::C => Act::Crop,
            egui::Key::Enter => Act::CropBar(BarButton::Save),
            // Esc leaves zoom first.
            egui::Key::Escape if self.zoomed() => Act::Fit,
            egui::Key::Escape => Act::CropBar(BarButton::Cancel),
            egui::Key::Backspace => Act::CropBar(BarButton::Remove),
            egui::Key::Z if modifiers.shift => Act::ZoomToFocus,
            egui::Key::Z => Act::Zoom,
            _ => return None,
        })
    }
}

/// Why the photo can't be cropped, when its crop is tilted (D-184).
fn tilted_crop(photo: &Photo) -> String {
    let name = photo.base().to_string_lossy();
    format!(
        "Can't crop {name}: another app tilted its crop, and Cerno leaves a tilted crop as it is."
    )
}

/// What `key` does in border `mode`, which has no zoom.
fn border_mode_key(mode: &BorderMode, key: egui::Key) -> Option<Act> {
    use border_mode::BarButton;
    Some(match key {
        egui::Key::B => Act::Border,
        egui::Key::Enter => Act::BorderBar(BarButton::Save),
        // It leaves the field for the colour's code first.
        egui::Key::Escape if mode.was_typing() => return None,
        egui::Key::Escape => Act::BorderBar(BarButton::Cancel),
        egui::Key::Backspace => Act::BorderBar(BarButton::Remove),
        _ => return None,
    })
}
