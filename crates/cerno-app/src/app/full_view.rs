//! The current photo's picture, in the browser view and full view: its zoom, crop outline and overlay.

use std::path::Path;

use cerno_core::{Photo, Size, orient_point};
use eframe::egui;

use super::{
    App, FOLDER_GONE, HIDE_AFTER, double_click_delay, export_part, hand_on, in_the_middle,
    paint_fitted, picture_of,
};
use crate::browse::Move;
use crate::crop;
use crate::focus;
use crate::list::{self, Row};
use crate::look;
use crate::overlay::{self, Tag};
use crate::picture::{Shown, Wanted};
use crate::settings_dialog::recipes::{CurrentPhoto, PhotoRecipe};
use crate::thumbs::Thumb;
use crate::zoom::Zoom;
use crate::zoom_level;

impl App {
    /// The browser view's picture in `rect`, or both in side by side.
    pub(super) fn pictures(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        if self.compare.is_some() {
            self.compare_view(ui, rect);
        } else {
            self.picture(ui, rect);
        }
    }

    /// The current photo's picture, fit to `rect`. The thumbnail stands in while it loads. It never
    /// shows clipped highlights: it's shrunk and compressed again, so it clips in other places.
    fn picture(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        // Too small to show anything, as in a window squeezed short or narrow.
        if self.current_row().is_none() || rect.width() < 1.0 || rect.height() < 1.0 {
            self.drawn = self.current.key().map(Path::to_path_buf);
            return;
        }
        self.want_near(rect, ui.ctx().pixels_per_point());
        let Some((index, row)) = (self.current.index()).and_then(|i| Some((i, self.rows.get(i)?)))
        else {
            return;
        };
        let shown = picture_of(&self.picture, self.changing(), &row.key, &row.photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| row.key.clone());
        let label = shown.label(&row.name);
        // Not `Sense::click()`, which takes keyboard focus too.
        let response = ui.allocate_rect(rect, egui::Sense::CLICK);
        self.menu.open_on(&response, &row.photo);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        match shown {
            Shown::Ready(texture) => {
                let ppp = ui.ctx().pixels_per_point();
                let fitted = Zoom::default().rect(texture.resolution_vec2(), rect, ppp);
                texture.paint(ui.painter(), fitted, self.show_clipped);
                self.crop_outline(ui, index, rect, fitted);
                self.focus_square(ui, index, rect, fitted);
            }
            Shown::Loading => {
                if let Thumb::Ready(texture) = self.thumbs.get(&row.key) {
                    paint_fitted(ui, texture, rect, egui::Color32::WHITE);
                }
            }
            Shown::Failed => look::warn_in(ui, rect, &label),
        }
        self.overlay(ui, rect);
        self.flash.show(ui, rect);
    }

    /// Where the camera focused on the photo at `index`, as parts of the width and height of its picture.
    /// None until both its details and its picture have loaded, and when there's no focus point.
    pub(super) fn focus_point(&self, index: usize) -> Option<egui::Vec2> {
        let key = &self.rows.get(index)?.key;
        let stored = self.details.get(key)?.focus?;
        let upright = orient_point(stored, self.picture.orientation(key)?);
        Some(upright.map(|part| part as f32).into())
    }

    /// Whether the current photo is known to have no focus point, rather than still loading.
    pub(super) fn has_no_focus_point(&self) -> bool {
        self.current_row().is_none_or(|Row { key, .. }| {
            let focus = self.details.get(key).and_then(|details| details.focus);
            !self.changed.contains(key) && self.details.is_done(key) && focus.is_none()
        })
    }

    /// Whether the current photo turned or changed, and its picture or details are still the ones from
    /// before.
    pub fn is_outdated(&self) -> bool {
        self.current.key().is_some_and(|key| {
            self.changed.contains(key)
                || self.marks.is_turning(key)
                || self.picture.is_outdated(key)
                || !self.details.is_done(key)
        })
    }

    /// The size of the current photo at 100%, or until that's known, of its loaded picture. None when
    /// there's no picture to zoom.
    pub(super) fn picture_size(&self) -> Option<egui::Vec2> {
        self.size_of(&self.current_row()?.key)
    }

    /// The same, for the photo with this `key`.
    pub(super) fn size_of(&self, key: &Path) -> Option<egui::Vec2> {
        if let Some((w, h)) = self.picture.full(key) {
            return Some(egui::vec2(w as f32, h as f32));
        }
        match self.picture.get(key) {
            Shown::Ready(texture) => Some(texture.resolution_vec2()),
            _ => None,
        }
    }

    /// Whether the picture is zoomed, or will be once it's laid out. A photo with no size stays as it is.
    pub(super) fn zoomed(&self) -> bool {
        !self.zoom.is_fit() || self.zoom_key && self.can_zoom()
    }

    /// Whether there's a picture to zoom, on either side in side by side.
    pub(super) fn can_zoom(&self) -> bool {
        let other = self.beside().and_then(|i| self.rows.get(i));
        self.picture_size().is_some() || other.is_some_and(|row| self.size_of(&row.key).is_some())
    }

    /// Back to fit.
    pub(super) fn fit(&mut self) {
        self.zoom.fit();
        self.zoom_key = false;
    }

    /// A small square where the camera focused, on the picture of the photo at `index`, unless it's turned
    /// off (D-98). The picture is drawn in `picture`, and shows in `space`.
    pub(super) fn focus_square(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        space: egui::Rect,
        picture: egui::Rect,
    ) {
        if let Some(at) = self.focus_point(index).filter(|_| self.show_focus) {
            focus::show(ui, space, picture.lerp_inside(at));
        }
    }

    /// The outline of the saved crop of the photo at `index`, while the shot details show. The picture is
    /// drawn in `picture`, and shows in `space`. A tilted crop has none, since Cerno doesn't apply it
    /// (D-184).
    pub(super) fn crop_outline(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        space: egui::Rect,
        picture: egui::Rect,
    ) {
        let Some(row) = self.rows.get(index).filter(|_| self.show_details) else {
            return;
        };
        let crop = self.marks.applied_crop(&row.key);
        // The way the picture on screen is turned, so the two match while a turn is on its way.
        if let (Some(crop), Some(orientation)) = (crop, self.picture.orientation(&row.key)) {
            crop::show(ui, space, picture, crop.upright(orientation));
        }
    }

    /// The current photo and its recipe settings, for Settings to list. Details from before the photo
    /// changed don't count.
    pub(super) fn photo_recipe(&self) -> Option<CurrentPhoto> {
        let row = self.current_row()?;
        let recipe = if self.changed.contains(&row.key) || !self.details.is_done(&row.key) {
            PhotoRecipe::Loading
        } else {
            let details = self.details.get(&row.key);
            let recipe = details.and_then(|details| details.recipe.clone());
            recipe.map_or(PhotoRecipe::None, |recipe| PhotoRecipe::Read(recipe.into()))
        };
        Some(CurrentPhoto {
            name: row.name.clone(),
            recipe,
        })
    }

    /// The current photo's shot details, over the bottom of its picture in `space`, unless I has turned
    /// them off. Full view has no status bar, so the photo's mark and its place in the view are there
    /// too.
    fn overlay(&self, ui: &mut egui::Ui, space: egui::Rect) {
        let Some(row) = self.current_row().filter(|_| self.show_details) else {
            return;
        };
        let settings = &self.settings.in_use;
        let details = self.details.get(&row.key);
        let texts = list::overlay(row, details, settings);
        let mark = (self.marks.get(&row.key)).filter(|_| self.full_view);
        let tag = mark.map(|mark| Tag::new(mark, &settings.targets));
        let place = (self.full_view.then(|| self.place()).flatten()).map(|text| overlay::Place {
            text,
            longest: self.longest_place(),
        });
        overlay::show(ui, space, &texts, tag, place);
    }

    /// While an export runs in full view, a bar under the picture with its count and Stop, which the
    /// status bar holds outside full view. It covers none of the picture (D-158).
    pub(super) fn export_bar(&mut self, ui: &mut egui::Ui) {
        let Some(progress) = self.export.progress() else {
            return;
        };
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        let stop = egui::Panel::bottom("export").show(ui, |ui| {
            ui.with_layout(from_right, |ui| export_part(ui, progress))
                .inner
        });
        if stop.inner {
            self.export.stop();
        }
    }

    /// Full view: the current photo alone, filling the window, fit or zoomed.
    pub(super) fn full_view(&mut self, ui: &mut egui::Ui) {
        if self.keys(&ui.ctx().clone()) {
            ui.ctx().request_discard("a key acted");
        }
        if !self.full_view {
            return;
        }
        if self.edit_view(ui) {
            return;
        }
        let space = ui.max_rect();
        if self.compare.is_some() {
            self.compare_view(ui, space);
            // No button to leave with, since it would cover a photo (D-113).
            self.exit_hovered = false;
            self.fade_with_pointer(ui, space);
            return;
        }
        let Some((index, row)) = (self.current.index()).and_then(|i| Some((i, self.rows.get(i)?)))
        else {
            let text = if self.is_folder_gone() {
                FOLDER_GONE.to_owned()
            } else {
                let why = self.show.why_empty();
                why.unwrap_or_else(|| "No photo to show.".to_owned())
            };
            ui.scope_builder(egui::UiBuilder::new().max_rect(space), |ui| {
                in_the_middle(ui, text);
            });
            if self.exit_button(ui, space) {
                self.leave_full_view(ui);
            }
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        let ppp = ui.ctx().pixels_per_point();
        let response = ui.interact(
            space,
            ui.make_persistent_id("full view"),
            egui::Sense::click_and_drag(),
        );
        self.menu.open_on(&response, &photo);
        // The middle button pans in every mode, and the left one wherever it doesn't do something else
        // (D-36).
        let buttons = [egui::PointerButton::Primary, egui::PointerButton::Middle];
        let size = self.zoom_with(ui, &response, space, &buttons);
        // At fit, a click on the left or right quarter steps to the previous or next photo, and a
        // double-click in the middle leaves full view. Zoomed, the left button only pans.
        let across = response
            .interact_pointer_pos()
            .map(|at| (at.x - space.left()) / space.width());
        let since = ui.input(|i| i.time) - self.opened_at;
        let clickable = self.zoom.is_fit() && since >= double_click_delay(ui);
        if response.clicked() && clickable {
            let step = match across {
                Some(x) if x < 0.25 => Some(Move::Previous),
                Some(x) if x > 0.75 => Some(Move::Next),
                _ => None,
            };
            if let Some(step) = step {
                self.act_on_later_keys(ui.ctx());
                self.current.go(&self.rows, step, 1, self.other());
                ui.ctx().request_discard("a click stepped to another photo");
                return;
            }
        }
        if response.double_clicked()
            && clickable
            && across.is_some_and(|x| (0.25..=0.75).contains(&x))
        {
            self.leave_full_view(ui);
            return;
        }
        let rect = size.map_or(space, |size| self.zoom.rect(size, space, ppp));
        // Too small to show anything, as in a window squeezed short or narrow.
        let room = space.size().min_elem().min(rect.size().max_elem()) * ppp >= 1.0;
        if room {
            self.want_near(space, ppp);
        }
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!room || !matches!(shown, Shown::Loading)).then(|| key.clone());
        let label = shown.label(&name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        // While the picture loads, the thumbnail shows at fit.
        let zoomed_to = (self.zoom.scale()).filter(|_| matches!(shown, Shown::Ready(_)));
        let painter = ui.painter().with_clip_rect(space);
        match shown {
            Shown::Ready(texture) => {
                texture.paint(&painter, rect, self.show_clipped);
                self.crop_outline(ui, index, space, rect);
                self.focus_square(ui, index, space, rect);
            }
            Shown::Loading => {
                self.stand_in(ui, &key, &photo, rect);
            }
            Shown::Failed => look::warn_in(ui, space, &label),
        }
        self.overlay(ui, space);
        if let Some(scale) = zoomed_to {
            let level = zoom_level::show(ui, space, scale);
            if let Some(why) = self.picture.unsharp(&key, scale) {
                zoom_level::note(ui, space.with_min_y(level.max.y), why);
            }
        }
        self.flash.show(ui, space);
        // Last, so it's drawn over the picture, and a click on it goes to it.
        if self.exit_button(ui, space) {
            self.leave_full_view(ui);
        }
    }

    /// Draws the photo's thumbnail at fit in `rect`, while its picture loads.
    pub(super) fn stand_in(&mut self, ui: &egui::Ui, key: &Path, photo: &Photo, rect: egui::Rect) {
        // Asked for here too, since a photo stepped to in full view may never have been on screen in the
        // browser.
        self.thumbs.want(std::iter::once((key, photo)));
        if let Thumb::Ready(texture) = self.thumbs.get(key) {
            paint_fitted(ui, texture, rect, egui::Color32::WHITE);
        }
    }

    /// Zooms the picture in `space` with Z, the mouse wheel and a pinch, and pans it with a drag of one of
    /// these `buttons`. `response` is that of the space. Gives the photo's size at 100%, when there's a
    /// picture to zoom.
    pub(super) fn zoom_with(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        space: egui::Rect,
        buttons: &[egui::PointerButton],
    ) -> Option<egui::Vec2> {
        // Z zooms the photo shown now, or none, so it can't wait and zoom the next.
        let zoom_key = std::mem::take(&mut self.zoom_key);
        let size = self.picture_size()?;
        let ppp = ui.ctx().pixels_per_point();
        let pointer = response.hover_pos().unwrap_or(space.center());
        if zoom_key {
            self.zoom.toggle(size, space, ppp, pointer);
        }
        let hand = hand_on(ui, response, buttons);
        self.zoom.pan(hand.pan, size, space, ppp);
        if hand.zoom != 1.0 {
            self.zoom.scroll(hand.zoom, size, space, ppp, pointer);
        }
        Some(size)
    }

    /// Asks for the picture of the current photo, shown in `space`, and of those that may show
    /// next. When it's zoomed, the one on each side loads at the same zoom. The others load at fit (D-107).
    /// In side by side, the other side's photo comes right after the current one.
    pub(super) fn want_near(&mut self, space: egui::Rect, ppp: f32) {
        self.want_near_with(space, ppp, None);
    }

    /// Does what `want_near` does, with the current photo at `scale` of 100% when that's given.
    pub(super) fn want_near_with(&mut self, space: egui::Rect, ppp: f32, scale: Option<f32>) {
        // In pixels, not points, so the picture is sharp on a high-density screen.
        let fit = Size {
            within: [space.width(), space.height()].map(|side| (side * ppp).ceil() as u32),
            scale: 1.0,
        };
        // Zoomed past 100%, no bigger than at 100%, which is all the detail there is.
        let at_scale = |scale: f32| Size {
            within: [u32::MAX; 2],
            scale: scale.min(1.0),
        };
        let other = self.other();
        // The other one stays loaded while a mode shows the current photo alone.
        let beside = self.beside();
        let zoomed = |key| {
            // Side by side, a photo that fits larger than the zoom shows at fit.
            let size = beside.and_then(|_| self.size_of(key));
            let scale = size.map_or(self.zoom.scale(), |size| {
                self.zoom.scale_in(size, space, ppp)
            });
            scale.map_or(fit, at_scale)
        };
        let near = self.current.near(self.rows.len(), other);
        let mut near: Vec<_> = near
            .map(|(i, steps)| {
                let Row { key, photo, .. } = &self.rows[i];
                let size = match steps {
                    // The current photo loads at fit first, since that shows soonest.
                    0 if self.picture.full(key).is_none() => fit,
                    0 => scale.map_or_else(|| zoomed(key), at_scale),
                    1 => zoomed(key),
                    _ => fit,
                };
                Wanted { key, photo, size }
            })
            .collect();
        if let Some(Row { key, photo, .. }) = other.and_then(|i| self.rows.get(i)) {
            let size = match beside {
                Some(_) if self.picture.full(key).is_some() => zoomed(key),
                _ => fit,
            };
            near.insert(near.len().min(1), Wanted { key, photo, size });
        }
        self.picture.want(&near, 1 + usize::from(beside.is_some()));
    }

    /// Back to the browser view, which scrolls to the photo full view was on.
    pub(super) fn leave_full_view(&mut self, ui: &egui::Ui) {
        self.act_on_later_keys(ui.ctx());
        self.full_view = false;
        self.zoom.fit();
        self.reveal = true;
        ui.ctx().request_discard("full view closed");
    }

    /// Full view's "Exit full view" button, in its top left corner. It fades out with the
    /// pointer two seconds after the mouse last moved, and stays while the pointer is on it
    /// (D-62). Gives whether it was clicked.
    fn exit_button(&mut self, ui: &mut egui::Ui, space: egui::Rect) -> bool {
        let opacity = self.fade_with_pointer(ui, space);
        self.exit_hovered = false;
        if opacity <= 0.0 {
            return false;
        }
        let corner =
            egui::Rect::from_min_size(space.min, egui::vec2(space.width(), 40.0)).shrink(8.0);
        let button = ui
            .scope_builder(egui::UiBuilder::new().max_rect(corner), |ui| {
                ui.set_opacity(opacity);
                ui.button("Exit full view")
            })
            .inner;
        self.exit_hovered = button.hovered();
        button.clicked()
    }

    /// Hides the pointer over full view's `space` two seconds after the mouse last moved (D-62). Gives how
    /// much of the button that goes with it shows, from 0 to 1.
    fn fade_with_pointer(&mut self, ui: &egui::Ui, space: egui::Rect) -> f32 {
        let now = ui.input(|i| i.time);
        // A move counts by its event: the pointer's delta stays zero for the first move after
        // the pointer comes into the window, since there is no earlier position.
        let moved = ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::PointerMoved(_)))
                || i.pointer.any_pressed()
                || i.smooth_scroll_delta != egui::Vec2::ZERO
                || i.zoom_delta() != 1.0
        });
        // The pointer resting on the button keeps it, though nothing moves.
        if moved || self.exit_hovered {
            self.moved_at = now;
        }
        let shown = now - self.moved_at < HIDE_AFTER;
        let opacity =
            ui.ctx()
                .animate_bool_with_time(ui.make_persistent_id("exit shown"), shown, 0.25);
        if opacity <= 0.0 {
            // A dialog, over full view, needs the pointer, and so does the export's bar under the
            // picture (D-158).
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let under = pointer.is_some_and(|at| !space.contains(at));
            if !self.dialog_open() && !under {
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            }
        } else if !self.exit_hovered && shown {
            // Wakes to hide them, if nothing else does first.
            ui.ctx()
                .request_repaint_after_secs((HIDE_AFTER - (now - self.moved_at)) as f32);
        }
        opacity
    }

    /// Takes in the pictures loaded. When a photo on screen comes back turned or in another size, zoomed,
    /// it would show another part of it, so it fits again.
    pub(super) fn poll_picture(&mut self) {
        self.picture.poll();
        let other = self.beside().and_then(|i| self.rows.get(i));
        let on_screen = [self.current.key(), other.map(|row| row.key.as_path())];
        let mut shapes = Vec::with_capacity(2);
        for key in on_screen.into_iter().flatten() {
            let seen = self.seen_shapes.iter().find(|(seen, _)| seen == key);
            let before = seen.map(|&(_, shape)| shape);
            // One from before may be another photo's, which had this name.
            let now = self.picture.shape(key);
            let now = now.filter(|_| !self.picture.is_outdated(key));
            if before.is_some() && now.is_some() && before != now {
                self.zoom.fit();
            }
            shapes.extend(now.or(before).map(|shape| (key.to_path_buf(), shape)));
        }
        self.seen_shapes = shapes;
    }
}
