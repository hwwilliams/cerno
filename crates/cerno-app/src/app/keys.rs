//! The keys of the window, and what each one does.

use cerno_core::Turn;
use eframe::egui;

use super::{Act, App, Dialog, give_up_focus, is_click};
use crate::border_mode::BorderMode;
use crate::browse::{Layout, Move};
use crate::marks::{self, MarkKey};

impl App {
    /// Whether something over the window has the keys: a dialog, or a photo's menu.
    pub(super) fn dialog_open(&self) -> bool {
        self.settings.is_open()
            || self.key_list.is_open()
            || self.apply.is_open()
            || self.clear.is_open()
            || self.export.is_open()
            || self.menu.is_open()
            || self.update_dialog.is_open()
            || self.updated.is_dialog_open()
    }

    /// Whether the keys act on the photos. A dialog takes them while it's open, and so does a text
    /// field with the focus.
    pub(super) fn has_keys(&self, ctx: &egui::Context) -> bool {
        !self.dialog_open() && !ctx.text_edit_focused()
    }

    /// Whether Enter with `modifiers` is a key of the window, rather than a click on the control with
    /// the focus. Alone, it switches full view, which has nothing to show with no folder open. With
    /// Ctrl or Cmd, it opens Apply marks. In crop mode and border mode, a control with the focus keeps
    /// Enter, and `keys` saves with it when there's none.
    pub(super) fn takes_enter(&self, modifiers: egui::Modifiers) -> bool {
        modifiers.is_none() && self.scan.is_some() && !self.is_editing()
            || modifiers.matches_exact(egui::Modifiers::COMMAND)
    }

    /// Keeps the order of a click and the keys pressed in the same frame, since a click acts only as what
    /// was clicked is drawn. The keys pressed before it act here. Those pressed after it wait for the next
    /// frame, so they act on the photo that was clicked.
    pub(super) fn order_keys(&mut self, ctx: &egui::Context) {
        // Once for each event, or a key let go of and pressed again in one frame would count as let go. Even
        // when the keys go elsewhere, or one let go of then would stay down.
        ctx.input_mut(|input| self.held_keys.update(input));
        // The frame's second pass is no later frame, and has no events of its own.
        if ctx.current_pass_index() == 0 {
            let later = std::mem::take(&mut self.later_keys);
            ctx.input_mut(|input| drop(input.events.splice(0..0, later)));
        }
        if !self.has_keys(ctx) {
            return;
        }
        // Side by side has Tab. Any other Tab has moved egui's focus already.
        let has_sides = self.beside().is_some();
        let waits = |event: &mut egui::Event| match event {
            egui::Event::Key { key, modifiers, .. } if *key == egui::Key::Tab => {
                has_sides && modifiers.is_none()
            }
            egui::Event::Key { .. } => true,
            egui::Event::Text(_) => true,
            _ => false,
        };
        let later = ctx.input_mut(|input| {
            let click = |events: &[egui::Event]| events.iter().rposition(is_click);
            let first = input.events.iter().position(is_click)?;
            let last = click(&input.events)?;
            // egui gives only the last click, so nothing tells which photo a key between two was for.
            input.events.extract_if(first..last, waits).for_each(drop);
            let click = click(&input.events)?;
            Some(input.events.extract_if(click.., waits).collect())
        });
        let Some(later) = later else {
            return;
        };
        self.later_keys = later;
        self.keys(ctx);
        if self.later_keys.iter().any(moves_focus) {
            // As in `keys`, which sees them too late for that.
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
    }

    /// Acts on the keys pressed after this frame's click too. Call it before the click brings in photos that
    /// weren't on screen when the keys were pressed. In crop mode and border mode, the keys go on waiting,
    /// and they go with the mode when the click ends it.
    pub(super) fn act_on_later_keys(&mut self, ctx: &egui::Context) {
        if self.is_editing() {
            return;
        }
        let later = std::mem::take(&mut self.later_keys);
        ctx.input_mut(|input| input.events.extend(later));
        self.keys(ctx);
    }

    /// Acts on the keys pressed this frame, in the order they were pressed: the moves of the
    /// current photo (D-24), the marks (D-28), the turns (D-105), G, which switches the layout
    /// (D-13), and those that change how the picture shows. A move's key, held down, acts once for
    /// each repeat. In the strip and in full view, a repeat steps only once the current photo's
    /// picture has been on screen, so a held key goes as fast as the pictures load (D-107). Only
    /// keys pressed without Shift, Alt, Ctrl or Cmd count, so those stay free for other commands.
    /// The exceptions are ? and U, which count with Shift too, [ and ], which count with Option on a
    /// Mac, Shift+Z, and Z and Enter, which count with Ctrl or Cmd. Tab counts only in side by side, and
    /// moves the keyboard focus elsewhere. None acts while a dialog is open. In crop mode and border mode,
    /// only the keys in `edit_key` act. With no folder open, Enter is for the control with the focus. Gives
    /// whether any key acted.
    pub(super) fn keys(&mut self, ctx: &egui::Context) -> bool {
        if !self.has_keys(ctx) {
            return false;
        }
        // Taken out of the input, so each key acts before the next is looked at.
        let mut events = ctx.input_mut(|input| std::mem::take(&mut input.events));
        let mut acted = false;
        let mut arrows = false;
        let mut has_switched = false;
        // An arrow has gone to the border bar's slider, which moves once the bar is drawn.
        let mut has_slid = false;
        events.retain(|event| {
            let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
            } = event
            else {
                return true;
            };
            // Shift+Z is a key of its own, and many keyboards need Shift to type a ?. With U, Shift
            // turns the way back.
            let shift = *modifiers == egui::Modifiers::SHIFT;
            let shifts = matches!(key, egui::Key::Questionmark | egui::Key::U | egui::Key::Z);
            let plain = modifiers.is_none()
                || shift && shifts
                || marks::typed_with_option(*key, *modifiers);
            let command = modifiers.matches_exact(egui::Modifiers::COMMAND);
            let undo = *key == egui::Key::Z && command;
            let apply = *key == egui::Key::Enter && command;
            // A key pressed after the one that opens a dialog is for the dialog.
            if self.dialog_open() || !plain && !undo && !apply {
                return true;
            }
            let has_focus = ctx.memory(|memory| memory.focused().is_some());
            let is_on_slider = (self.border_mode.as_ref()).is_some_and(BorderMode::is_on_slider);
            if *key == egui::Key::Enter && !self.takes_enter(*modifiers) {
                // A slider does nothing with it.
                if !self.is_editing() || has_focus && !is_on_slider {
                    return true;
                }
            }
            // Held down, these act once, rather than back and forth, or past fit and out.
            let once = |act| (!*repeat).then_some(act);
            if self.is_editing() {
                let act = self.edit_key(*key, *modifiers);
                // Not ?, for the same reason as below.
                let is_list = *key == egui::Key::Questionmark;
                if let Some(Act::BorderBar(button)) = act
                    && has_slid
                {
                    self.after_bar = Some(button);
                    acted = true;
                } else if let Some(act) = act.filter(|_| is_list || !*repeat) {
                    self.act(act, ctx);
                    acted = true;
                }
                let is_arrow = Move::for_key(*key, Layout::Grid).is_some();
                // These move the slider with the focus.
                if matches!(key, egui::Key::ArrowLeft | egui::Key::ArrowRight) && is_on_slider {
                    has_slid = true;
                    return true;
                }
                arrows |= is_arrow;
                // Every other key of the window does nothing in these modes. These two are egui's.
                return matches!(key, egui::Key::Tab | egui::Key::Space);
            }
            if *key == egui::Key::U && !*repeat {
                self.held_u.back = shift;
            }
            let (full_view, layout) = (self.full_view, self.layout);
            // Full view's keys, held down, are still full view's, though they act once.
            let comparing = self.compare.is_some();
            let can_zoom = full_view || comparing;
            let held = can_zoom && matches!(key, egui::Key::Z | egui::Key::Escape);
            let is_side = comparing && *key == egui::Key::Tab;
            arrows |= is_side;
            has_switched |= is_side;
            let mark = MarkKey::for_key(*key, *physical_key);
            let act = match key {
                _ if undo => once(Act::Undo),
                _ if apply => once(Act::Open(Dialog::Apply)),
                _ if let Some(mark) = mark => once(Act::Mark(mark)),
                egui::Key::U => Some(Act::Unmarked {
                    back: self.held_u.back,
                    repeat: *repeat,
                }),
                egui::Key::G if !full_view => once(Act::Layout),
                egui::Key::Enter => once(Act::FullView),
                egui::Key::H => once(Act::Clipped),
                egui::Key::I => once(Act::Details),
                egui::Key::F => once(Act::FocusPoint),
                egui::Key::C => once(Act::Crop),
                egui::Key::B => once(Act::Border),
                egui::Key::OpenBracket => once(Act::Turn(Turn::Left)),
                egui::Key::CloseBracket => once(Act::Turn(Turn::Right)),
                egui::Key::Comma => once(Act::Open(Dialog::Settings)),
                egui::Key::E => once(Act::Open(Dialog::Export)),
                // Not `once`. With Shift let go first, the key comes up as a /, so egui takes
                // the next ? for a repeat.
                egui::Key::Questionmark => Some(Act::Open(Dialog::KeyList)),
                egui::Key::S => once(Act::Compare),
                egui::Key::Tab if comparing => once(Act::Side),
                egui::Key::Z if can_zoom && modifiers.shift => once(Act::ZoomToFocus),
                egui::Key::Z if can_zoom => once(Act::Zoom),
                // Esc leaves zoom, then side by side, then the selection, then full view.
                egui::Key::Escape if self.zoomed() => once(Act::Fit),
                egui::Key::Escape if comparing => once(Act::Compare),
                egui::Key::Escape if !self.selection.is_empty() => once(Act::Deselect),
                egui::Key::Escape if full_view => once(Act::FullView),
                // ↑ and ↓ have no rows to move through in full view.
                _ if full_view => Move::for_key(*key, Layout::Strip).map(Act::Move),
                _ => Move::for_key(*key, layout).map(Act::Move),
            };
            // Whether the current photo's picture has been on screen. That of a photo stepped to
            // now hasn't.
            let drawn = self.current.key() == self.drawn.as_deref();
            let waits = *repeat && !drawn && (full_view || layout == Layout::Strip);
            if waits && matches!(act, Some(Act::Move(_) | Act::Unmarked { .. })) {
                // Still the view's key, though it doesn't act.
                return false;
            }
            let consumed = act.is_some()
                || held
                || is_side
                || mark.is_some()
                || matches!(
                    key,
                    egui::Key::G
                        | egui::Key::S
                        | egui::Key::Enter
                        | egui::Key::H
                        | egui::Key::I
                        | egui::Key::F
                        | egui::Key::C
                        | egui::Key::B
                        | egui::Key::OpenBracket
                        | egui::Key::CloseBracket
                );
            if let Some(act) = act {
                self.act(act, ctx);
                acted = true;
            }
            !consumed
        });
        ctx.input_mut(|input| input.events = events);
        if has_switched {
            // Pressed in the same frame as S, Tab has moved the focus already.
            give_up_focus(ctx);
        }
        if acted || arrows {
            // egui moves keyboard focus with the arrow keys too. Here they move the photo instead.
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        acted
    }

    /// Does what one key does.
    pub(super) fn act(&mut self, act: Act, ctx: &egui::Context) {
        // A key that leaves the photo where it is still brings it back into view. Opening a dialog
        // leaves the view as it is, and so do H, I, F, C and B, which change only the picture, and Esc
        // when it only selects no photo. U moves the view only when it finds a photo. A mark key can leave
        // the current photo out (`mark`).
        self.reveal |= !matches!(
            act,
            Act::Open(_)
                | Act::Clipped
                | Act::Details
                | Act::FocusPoint
                | Act::Crop
                | Act::Border
                | Act::Deselect
                | Act::Mark(_)
                | Act::Unmarked { .. }
        );
        match act {
            // With no folder there's nothing to show, apply or export.
            Act::FullView | Act::Open(Dialog::Apply | Dialog::Export) if self.scan.is_none() => {}
            // The current photo stays current, and the new layout scrolls to it.
            Act::Layout => self.layout = self.layout.toggled(),
            Act::FullView => {
                self.full_view = !self.full_view;
                // Opened on this photo, so the scan can't put another in its place.
                if self.full_view
                    && let Some(i) = self.current.index()
                {
                    self.current.pick(&self.rows, i);
                }
                self.fit();
                // The way out shows at first.
                self.moved_at = ctx.input(|i| i.time);
            }
            Act::ZoomToFocus
                if !self.is_outdated()
                    && let Some(at) = self.current.index().and_then(|i| self.focus_point(i)) =>
            {
                self.zoom.centre_on(at.to_pos2());
                let compare = self.beside().and(self.compare.as_ref());
                if let Some(frame) = compare.and_then(|compare| compare.frame)
                    && let Some(size) = self.picture_size()
                {
                    self.zoom.reframe(size, frame);
                }
                self.zoom_key = false;
            }
            // Its details or its picture, or those since it turned or changed, are still to come, so
            // there's nowhere to zoom to yet.
            Act::ZoomToFocus if !self.has_no_focus_point() => {}
            Act::Unmarked { back, repeat } => {
                self.held_u.ended &= repeat;
                if !self.held_u.ended {
                    self.go_to_unmarked(back);
                }
            }
            Act::Mark(key) => self.mark(key),
            Act::Undo => self.undo(),
            Act::Turn(turn) => self.turn(turn),
            Act::Zoom | Act::ZoomToFocus if self.zoomed() => self.fit(),
            Act::Zoom | Act::ZoomToFocus => self.zoom_key = self.can_zoom(),
            Act::Fit => self.fit(),
            Act::Deselect => self.selection.clear(),
            Act::Compare => self.compare_key(),
            Act::Side => self.switch_sides(),
            Act::Clipped => self.show_clipped = !self.show_clipped,
            Act::Details => self.show_details = !self.show_details,
            Act::FocusPoint => self.show_focus = !self.show_focus,
            Act::Crop => self.crop_key(ctx),
            Act::CropBar(pressed) => self.crop_bar(pressed, ctx),
            Act::Border => self.border_key(ctx),
            Act::BorderBar(pressed) => self.border_bar(pressed, ctx),
            Act::Open(Dialog::Settings) => self.settings.open(),
            Act::Open(Dialog::KeyList) => self.key_list.open(),
            Act::Open(Dialog::Apply) => self.apply.open(),
            Act::Open(Dialog::Export) => self.export.open(),
            Act::Move(step) => {
                let columns = if self.layout == Layout::Grid && !self.full_view {
                    self.columns
                } else {
                    1
                };
                self.current.go(&self.rows, step, columns, self.other());
            }
        }
    }
}

/// Whether egui moves the keyboard focus with this key.
fn moves_focus(event: &egui::Event) -> bool {
    let egui::Event::Key { key, .. } = event else {
        return false;
    };
    matches!(
        key,
        egui::Key::Tab
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::ArrowLeft
            | egui::Key::ArrowRight
    )
}
