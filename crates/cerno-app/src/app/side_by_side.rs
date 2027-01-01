//! Side by side in the window (D-26, D-29): S and Tab, and the two sides with their captions.

use eframe::egui;

use super::{App, double_click_delay, hand_on, paint_fitted, picture_of};
use crate::browse::Layout;
use crate::caption::{self, Caption};
use crate::compare::{self, Compare, Pane, Side};
use crate::list::Row;
use crate::picture::Shown;
use crate::thumbs::Thumb;
use crate::{list, look, zoom_level};

impl App {
    /// S: two photos side by side, or back to one.
    pub(super) fn compare_key(&mut self) {
        if self.compare.is_some() {
            return self.stop_comparing();
        }
        if self.rows.is_empty() {
            return;
        }
        let frame = self.picture_size();
        let Some(mut compare) = Compare::start(&self.rows, &mut self.current, &self.selection)
        else {
            return self.notice.say("There's no next photo to compare with.");
        };
        // The zoom goes on from the photo shown before.
        compare.frame = frame;
        self.compare = Some(compare);
        if self.selection.len() > 2 {
            self.notice
                .say("Select exactly two photos to compare them. These are the current photo and the next.");
        }
    }

    /// Back to the current photo alone. In full view it stays zoomed as it was.
    pub(super) fn stop_comparing(&mut self) {
        let Some(compare) = self.compare.take() else {
            return;
        };
        // The grid comes back at the current photo. The strip was there all along, so it stays where it's
        // scrolled to.
        self.reveal |= self.layout == Layout::Grid;
        // Crop mode has a zoom of its own, on one photo.
        if self.is_editing() {
            return;
        }
        // In full view, the way out shows at first.
        self.moved_at = self.ctx.input(|i| i.time);
        match (compare.frame, self.picture_size()) {
            (Some(frame), Some(size)) if self.full_view => {
                let (space, ppp) = (self.ctx.content_rect(), self.ctx.pixels_per_point());
                self.zoom = self.zoom.alone(frame, size, space, ppp);
            }
            // It goes on from there once its picture has loaded.
            (_, None) if self.full_view => {}
            _ => self.fit(),
        }
    }

    /// Tab, or a click on the other side: makes that side active.
    pub(super) fn switch_sides(&mut self) {
        if let Some(compare) = &mut self.compare {
            compare.switch(&self.rows, &mut self.current);
            // The last mark went to the side left.
            self.flash.clear();
        }
    }

    /// Where the other side's photo sits in the rows, in side by side.
    pub(super) fn other(&self) -> Option<usize> {
        self.compare.as_ref()?.other()
    }

    /// `other`, while its photo is on screen. Crop mode and border mode show the current photo alone.
    pub(super) fn beside(&self) -> Option<usize> {
        self.other().filter(|_| !self.is_editing())
    }

    /// The layout on screen. Two photos side by side take the grid's place, with the strip under them.
    pub(super) fn shown_layout(&self) -> Layout {
        match self.compare {
            Some(_) => Layout::Strip,
            None => self.layout,
        }
    }

    /// The photo at `index` becomes current. When the other side has it, that side becomes active.
    pub(super) fn go_to(&mut self, index: usize) {
        if self.other() == Some(index) {
            self.switch_sides();
        } else {
            self.current.pick(&self.rows, index);
        }
    }

    /// Both photos in `space`, each in its own side with its caption under it, so nothing covers a photo
    /// (D-113). They zoom and pan together.
    pub(super) fn compare_view(&mut self, ui: &mut egui::Ui, space: egui::Rect) {
        let ppp = ui.ctx().pixels_per_point();
        let panes = compare::split(ui, space, |width| caption::height(ui, width));
        // Not `Sense::click_and_drag()`, which takes keyboard focus too.
        let sense = egui::Sense::CLICK | egui::Sense::DRAG;
        let sides = Side::BOTH.map(|side| ui.make_persistent_id(side.name()));
        let responses = [0, 1].map(|i| ui.interact(panes[i].whole, sides[i], sense));
        self.zoom_sides(ui, &panes, &responses);
        let Some((active, indexes)) = self.sides() else {
            return;
        };
        for (response, i) in responses.iter().zip(indexes) {
            self.menu.open_on(response, &self.rows[i].photo);
        }
        // The second click of a double-click on the button that opened full view does nothing here.
        let since = ui.input(|i| i.time) - self.opened_at;
        let clickable = since >= double_click_delay(ui);
        let is_double = responses.iter().any(egui::Response::double_clicked);
        if is_double && clickable && self.full_view && self.zoom.is_fit() {
            return self.leave_full_view(ui);
        }
        if responses[active.across() as usize].clicked() && clickable {
            self.switch_sides();
            self.reveal = true;
            ui.ctx().request_discard("a click switched sides");
            return;
        }

        // Too small to show anything, as in a window squeezed short or narrow.
        let has_room = panes[0].space.size().min_elem() * ppp >= 1.0;
        if has_room {
            self.want_near(panes[0].space, ppp);
        }
        self.drawn = None;
        if self.full_view {
            // Asked for here, since nothing else in full view shows thumbnails.
            let both = indexes.map(|i| &self.rows[i]);
            let loading = |row: &&Row| matches!(self.picture.get(&row.key), Shown::Loading);
            let both = both.into_iter().filter(loading);
            (self.thumbs).want(both.map(|row| (row.key.as_path(), &row.photo)));
        }
        for (side, response) in Side::BOTH.into_iter().zip(&responses) {
            let i = side as usize;
            let is_active = side == active;
            let is_drawn = self.side_picture(ui, &panes[i], indexes[i], response);
            if is_active && (is_drawn || !has_room) {
                self.drawn = self.current.key().map(ToOwned::to_owned);
            }
            let caption = self.caption(&panes[i], indexes, side, active, ppp);
            caption::show(ui, panes[i].caption, side.name(), &caption);
        }
        let active = &panes[active as usize];
        let stroke = egui::Stroke::new(compare::OUTLINE, look::HERE);
        ui.painter()
            .rect_stroke(active.whole, 0.0, stroke, egui::StrokeKind::Inside);
        self.flash.show(ui, active.space);
        if let Some(compare) = &mut self.compare {
            compare.bar_at = Some(active.caption.y_range());
        }
    }

    /// The active side, and where the photos of the left side and the right one sit in the rows.
    fn sides(&self) -> Option<(Side, [usize; 2])> {
        let compare = self.compare.as_ref()?;
        let (now, other) = (self.current.index()?, compare.other()?);
        let indexes = match compare.active() {
            Side::Left => [now, other],
            Side::Right => [other, now],
        };
        let are_there = indexes.iter().all(|&i| i < self.rows.len());
        are_there.then_some((compare.active(), indexes))
    }

    /// Zooms and pans both sides with Z, the mouse wheel, a pinch and a drag on either of them.
    fn zoom_sides(&mut self, ui: &egui::Ui, panes: &[Pane; 2], responses: &[egui::Response; 2]) {
        let zoom_key = std::mem::take(&mut self.zoom_key);
        let Some((active, indexes)) = self.sides() else {
            return;
        };
        let sizes = indexes.map(|i| self.size_of(&self.rows[i].key));
        let known = sizes.iter().flatten().copied();
        let Some(frame) = known.reduce(egui::Vec2::max) else {
            return;
        };
        if let Some(compare) = &mut self.compare
            && let Some(before) = compare.frame.replace(frame)
        {
            self.zoom.reframe(before, frame);
        }
        let ppp = ui.ctx().pixels_per_point();
        let under_mouse = responses.iter().position(egui::Response::hovered);
        if zoom_key {
            let i = under_mouse.unwrap_or(active as usize);
            let space = panes[i].space;
            let at = responses[i].hover_pos().unwrap_or(space.center());
            let photo = sizes[i].unwrap_or(frame);
            self.zoom.toggle_in(frame, photo, space, ppp, at);
        }
        // The middle button pans too, as it does in every mode (D-36).
        let buttons = [egui::PointerButton::Primary, egui::PointerButton::Middle];
        for ((pane, response), size) in panes.iter().zip(responses).zip(sizes) {
            let hand = hand_on(ui, response, &buttons);
            let (space, photo) = (pane.space, size.unwrap_or(frame));
            self.zoom.pan(hand.pan, frame, space, ppp);
            if hand.zoom != 1.0 {
                let at = response.hover_pos().unwrap_or(space.center());
                self.zoom.scroll_in(hand.zoom, frame, photo, space, ppp, at);
            }
        }
    }

    /// Draws the photo at `index` in a side. Whether its picture is there, or it has none to show.
    fn side_picture(
        &mut self,
        ui: &mut egui::Ui,
        pane: &Pane,
        index: usize,
        response: &egui::Response,
    ) -> bool {
        let space = pane.space;
        let ppp = ui.ctx().pixels_per_point();
        let row = &self.rows[index];
        let shown = picture_of(&self.picture, self.changing(), &row.key, &row.photo);
        let label = shown.label(&row.name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        let is_drawn = !matches!(shown, Shown::Loading);
        match shown {
            Shown::Ready(texture) => {
                let size = self.size_of(&row.key);
                let size = size.unwrap_or_else(|| texture.resolution_vec2());
                let frame = self.compare.as_ref().and_then(|compare| compare.frame);
                let rect = self.zoom.rect_in(frame.unwrap_or(size), size, space, ppp);
                let painter = ui.painter().with_clip_rect(space);
                texture.paint(&painter, rect, self.show_clipped);
                // Each side has its own of these, so they need ids of their own.
                ui.push_id(index, |ui| {
                    self.focus_square(ui, index, space, rect);
                    self.crop_outline(ui, index, space, rect);
                    let scale = self.zoom.scale_in(size, space, ppp);
                    let key = &self.rows[index].key;
                    if scale.is_some_and(|scale| self.picture.too_big(key, scale)) {
                        zoom_level::note_too_big(ui, space);
                    }
                });
            }
            // While the picture loads, the thumbnail shows at fit.
            Shown::Loading => {
                if let Thumb::Ready(texture) = self.thumbs.get(&row.key) {
                    paint_fitted(ui, texture, space, egui::Color32::WHITE);
                }
            }
            Shown::Failed => look::warn_in(ui, space, &label),
        }
        is_drawn
    }

    /// The caption of a side whose photo, and the other one's, sit at `indexes`.
    fn caption(
        &self,
        pane: &Pane,
        indexes: [usize; 2],
        side: Side,
        active: Side,
        ppp: f32,
    ) -> Caption<'_> {
        let settings = &self.settings.in_use;
        let row = &self.rows[indexes[side as usize]];
        let other = &self.rows[indexes[side.across() as usize]];
        let exposure = |key| {
            let details = self.details.get(key);
            details.map_or_else(Default::default, |it| {
                list::exposure(it, settings.shutter_unit)
            })
        };
        // Until both are read, nothing is known to differ.
        let are_read = self.details.is_done(&row.key) && self.details.is_done(&other.key);
        let theirs = are_read.then(|| exposure(&other.key));
        let is_ready = matches!(self.picture.get(&row.key), Shown::Ready(_));
        let size = self.size_of(&row.key).filter(|_| is_ready);
        let scale = size.and_then(|size| self.zoom.scale_in(size, pane.space, ppp));
        Caption {
            name: &row.name,
            is_active: side == active,
            mark: self.marks.get(&row.key),
            targets: &settings.targets,
            exposure: caption::values(exposure(&row.key), theirs.as_ref()),
            zoom: scale.map(zoom_level::text),
        }
    }
}
