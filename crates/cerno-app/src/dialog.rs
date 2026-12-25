//! What every dialog shares: its frame, the shade behind it, and the space it leaves to the window's
//! edges.

use eframe::egui;

use crate::look;

/// The space between a dialog's edges and what's in it.
pub(crate) const MARGIN: i8 = 14;

/// The least space between a dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The height of a separator.
pub const SEPARATOR: f32 = 6.0;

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
fn finish_button(ui: &mut egui::Ui, ready: bool, button: egui::Button<'_>) -> egui::Response {
    ui.push_id(("finish", ready), |ui| ui.add_enabled(ready, button))
        .inner
}

/// The width of a finishing button that counts photos or marks, with room for any count up to `most`.
/// So another count doesn't move the button beside it. `text` gives what the button says for a count.
/// While `looking`, the scan may still find many more.
pub fn count_width(
    ui: &egui::Ui,
    most: usize,
    looking: bool,
    text: impl FnOnce(&str) -> String,
) -> f32 {
    let digits = most.to_string().len().max(if looking { 4 } else { 1 });
    // 0 is the widest digit.
    let widest = text(&"0".repeat(digits));
    look::button_width(ui, look::bold_text(&widest))
}

/// The height of `text` as a label that wraps at `width`.
pub fn text_height(ui: &egui::Ui, text: String, width: f32) -> f32 {
    let wrap = Some(egui::TextWrapMode::Wrap);
    let text = egui::WidgetText::from(text);
    let text = text.into_galley(ui, wrap, width, egui::TextStyle::Body);
    text.size().y
}

/// Draws the two buttons of a dialog about marks, from the right: `finish`, on when `ready`, and the one
/// that leaves the dialog, which says `back`. While the dialog is `waiting` for marks to be read, an
/// Enter pressed too early does nothing, unless the user moved the focus to `back`. `on_back` is as in
/// `focus_finish`.
pub fn finish_and_back(
    ui: &mut egui::Ui,
    on_back: &mut Option<egui::Id>,
    (ready, waiting): (bool, bool),
    finish: egui::Button<'_>,
    back: &str,
) -> (egui::Response, egui::Response) {
    if waiting {
        focus_nothing(ui, on_back);
    }
    let finish = finish_button(ui, ready, finish);
    let back = ui.button(back);
    if !waiting {
        focus_finish(ui, on_back, ready, (&finish, &back));
    }
    (finish, back)
}

/// Whether `button` was clicked, other than by the second click of a double click. That one was meant for
/// the button that was in the same place before.
pub fn is_single_click(button: &egui::Response) -> bool {
    button.clicked() && !button.double_clicked() && !button.triple_clicked()
}

/// The button that stops what the finishing button started, in the same place. Gives whether it was
/// clicked too. It has an id of its own, or it would take over the focus and a press from the other
/// button.
pub fn stop_button(ui: &mut egui::Ui, on: bool, text: &str) -> (egui::Response, bool) {
    let stop = ui.push_id("stop", |ui| ui.add_enabled(on, egui::Button::new(text)));
    let stop = stop.inner;
    let clicked = is_single_click(&stop);
    (stop, clicked)
}

/// Puts the keyboard focus on the button that finishes the dialog, `finish`, once it's on, and on
/// `back`, the one that leaves it, while it's off. The keyboard is always in the dialog, never on what's
/// behind it. A focus the user moved elsewhere stays, and so does one they moved to `back`. `on_back`
/// holds `back` while it has the focus only because this put it there. With a photo's menu over the
/// dialog, the keyboard is the menu's.
pub fn focus_finish(
    ui: &egui::Ui,
    on_back: &mut Option<egui::Id>,
    ready: bool,
    (finish, back): (&egui::Response, &egui::Response),
) {
    if !ui.memory(|memory| memory.is_above_modal_layer(ui.layer_id())) {
        return;
    }
    let focus = ui.ctx().memory(egui::Memory::focused);
    if focus != *on_back {
        *on_back = None;
    }
    if ready && (focus.is_none() || on_back.is_some()) {
        finish.request_focus();
        *on_back = None;
    } else if !ready && focus.is_none_or(|id| id == finish.id) {
        back.request_focus();
        *on_back = Some(back.id);
    }
}

/// Takes the keyboard focus off the button that `focus_finish` put it on in place of the one that
/// finishes the dialog. Call it in place of `focus_finish` while Enter shouldn't leave the dialog, and before
/// the buttons, since egui presses a button with the focus as it's drawn. Then no button has the focus,
/// unless the user moves it.
pub fn focus_nothing(ui: &egui::Ui, on_back: &mut Option<egui::Id>) {
    if let Some(back) = on_back.take() {
        ui.memory_mut(|memory| memory.surrender_focus(back));
    }
}

/// Takes the keyboard focus off what's in the dialog called `name`, for the frame in which a photo's menu
/// opens over it. egui puts the menu's cover over the dialog only a frame later. Call it before the
/// dialog is drawn, while the menu is open.
pub fn yield_to_menu(ctx: &egui::Context, name: &str) {
    let dialog = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique(name));
    ctx.memory_mut(|memory| {
        if memory.top_modal_layer() == Some(dialog)
            && let Some(focused) = memory.focused()
        {
            memory.surrender_focus(focused);
        }
    });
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
    let foot = ui.spacing().interact_size.y + 3.0 * ui.spacing().item_spacing.y + SEPARATOR;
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

/// Where the dialog called `name` is.
#[cfg(test)]
pub fn rect(ctx: &egui::Context, name: &str) -> egui::Rect {
    let id = egui::Id::unique(name);
    ctx.memory(|memory| memory.area_rect(id)).unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::NodeT as _, kittest::Queryable as _};

    #[test]
    fn the_keyboard_follows_the_finishing_button_unless_the_user_moved_it() {
        for moved in [false, true] {
            // Whether Finish is on, and the button that `focus_finish` gave the focus.
            let mut harness = Harness::new_ui_state(
                |ui, (ready, on_back): &mut (bool, Option<egui::Id>)| {
                    let _ = ui.button("Other");
                    let finish = ui.add_enabled(*ready, egui::Button::new("Finish"));
                    let back = ui.button("Back");
                    focus_finish(ui, on_back, *ready, (&finish, &back));
                },
                (false, None),
            );
            harness.run();
            let focused = |harness: &Harness<'_, _>, label: &str| {
                harness.get_by_label(label).accesskit_node().is_focused()
            };
            assert!(focused(&harness, "Back"));
            if moved {
                // Away from Back and there again.
                for label in ["Other", "Back"] {
                    harness.get_by_label(label).focus();
                    harness.run();
                }
            }
            harness.state_mut().0 = true;
            harness.run();
            assert!(focused(&harness, if moved { "Back" } else { "Finish" }));
        }
    }
}
