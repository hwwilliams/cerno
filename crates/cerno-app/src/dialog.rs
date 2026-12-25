//! What every dialog shares: its frame, the shade behind it, and the space it leaves to the window's
//! edges.

use eframe::egui;

use crate::look;

/// The space between a dialog's edges and what's in it.
pub(crate) const MARGIN: i8 = 14;

/// The least space between a dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The most space that what's in a dialog can have.
pub fn room(ctx: &egui::Context) -> egui::Vec2 {
    let edges = egui::Vec2::splat(2.0 * (AROUND + f32::from(MARGIN)));
    (ctx.content_rect().size() - edges).max(egui::Vec2::ZERO)
}

/// Draws the dialog called `name`, with `contents` in it, over everything drawn before.
pub fn show<T>(
    ctx: &egui::Context,
    name: &str,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> egui::ModalResponse<T> {
    let id = egui::Id::unique(name);
    let size = || ctx.memory(|memory| memory.area_rect(id).map(|rect| rect.size()));
    let before = size();
    let modal = egui::Modal::new(id)
        .backdrop_color(look::BEHIND_DIALOG)
        .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
        .show(ctx, contents);
    if size() != before {
        // egui centres the dialog by its size in the last frame, so it takes another one.
        ctx.request_repaint();
    }
    modal
}

/// The button that finishes a dialog about marks, on when `ready`. It has another id while it's off. A
/// press from before a mark was read again would otherwise act on the marks read since, which nobody has
/// seen.
pub fn finish_button(ui: &mut egui::Ui, ready: bool, text: &str) -> egui::Response {
    ui.push_id(("finish", ready), |ui| {
        ui.add_enabled(ready, look::finish_button(text))
    })
    .inner
}

/// Puts the keyboard focus on the button that finishes the dialog, `finish`, once it's on, and on
/// `back`, the one that leaves it, while it's off. The keyboard is always in the dialog, never on what's
/// behind it. A focus the user moved elsewhere stays, and so does one they moved to `back`. `on_back`
/// holds whether `back` has the focus only because this put it there.
pub fn focus_finish(
    ui: &egui::Ui,
    on_back: &mut bool,
    ready: bool,
    (finish, back): (&egui::Response, &egui::Response),
) {
    let focus = ui.ctx().memory(egui::Memory::focused);
    *on_back &= focus == Some(back.id);
    if ready && (focus.is_none() || *on_back) {
        finish.request_focus();
        *on_back = false;
    } else if !ready && focus.is_none_or(|id| id == finish.id) {
        back.request_focus();
        *on_back = true;
    }
}

/// Takes the keyboard focus off `back` when `focus_finish` put it there. Call it in place of that one
/// while Enter shouldn't leave the dialog. Then no button has the focus, unless the user moves it.
pub fn focus_nothing(ui: &egui::Ui, on_back: &mut bool, back: &egui::Response) {
    let focus = ui.ctx().memory(egui::Memory::focused);
    if std::mem::take(on_back) && focus == Some(back.id) {
        back.surrender_focus();
    }
}

/// Drops each Enter or Space that repeats while the key is held, or that has another key with it. egui
/// takes them all for a click on the button with the focus. So holding the keys that open a dialog would
/// press its button before anybody has seen it.
pub fn only_new_presses(ctx: &egui::Context) {
    ctx.input_mut(|input| {
        input.events.retain(|event| {
            !matches!(
                event,
                egui::Event::Key { key: egui::Key::Enter | egui::Key::Space, pressed: true, repeat, modifiers, .. }
                    if *repeat || modifiers.any()
            )
        });
    });
}

/// The height left for a list in a dialog that starts at `top`, over a separator and one line of
/// buttons. `room` is the dialog's. In a window too short for all of the list, it then scrolls and
/// the buttons stay in view.
pub fn list_height(ui: &egui::Ui, room: egui::Vec2, top: f32) -> f32 {
    let foot = ui.spacing().interact_size.y + 3.0 * ui.spacing().item_spacing.y + 6.0;
    let above = ui.cursor().top() - top;
    (room.y - above - foot).max(0.0)
}

/// The part of a dialog that a list scrolls in, as wide as the dialog and up to `height` high.
pub fn list_area(height: f32) -> egui::ScrollArea {
    egui::ScrollArea::vertical()
        .max_height(height)
        .min_scrolled_height(0.0)
        .auto_shrink([false, true])
}

/// Scrolls the list that `ui` is in with Page Up, Page Down, Home and End, since egui scrolls only
/// with the mouse. With `arrows`, the up and down keys scroll it too. egui also moves the focus with
/// those, so they're for a dialog with one button.
pub fn scroll_with_keys(ui: &egui::Ui, arrows: bool) {
    let page = ui.clip_rect().height();
    let row = if arrows { 27.0 } else { 0.0 };
    let down: f32 = ui.input(|input| {
        [
            (egui::Key::ArrowDown, row),
            (egui::Key::ArrowUp, -row),
            (egui::Key::PageDown, page),
            (egui::Key::PageUp, -page),
            // Further than a list is long.
            (egui::Key::End, 1.0e5),
            (egui::Key::Home, -1.0e5),
        ]
        .iter()
        .map(|&(key, by)| input.num_presses(key) as f32 * by)
        .sum()
    });
    if down != 0.0 {
        ui.scroll_with_delta(egui::vec2(0.0, -down));
    }
}
