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

/// Whether the button that leaves a dialog has the keyboard focus, and why.
#[derive(Default)]
pub enum OnBack {
    #[default]
    No,
    /// `focus_finish` put it on this button, in place of the one that finishes the dialog.
    InPlace(egui::Id),
    /// The user moved it there.
    ByUser,
}

/// Draws the two buttons of a dialog about marks, from the right: `finish`, on when `ready`, and the one
/// that leaves the dialog, which says `back`. While the dialog is `waiting` for marks to be read, an
/// Enter pressed too early does nothing, unless the user moved the focus to `back`.
pub fn finish_and_back(
    ui: &mut egui::Ui,
    on_back: &mut OnBack,
    (ready, waiting): (bool, bool),
    finish: egui::Button<'_>,
    back: &str,
) -> (egui::Response, egui::Response) {
    if waiting {
        focus_nothing(ui, on_back);
    }
    let finish = finish_button(ui, ready, finish);
    let back = ui.button(back);
    if waiting {
        keep_on_back(ui, on_back, &back);
    } else {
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
/// behind it. A focus the user moved elsewhere stays, and so does one they moved to `back`. With a
/// photo's menu over the dialog, the keyboard is the menu's.
pub fn focus_finish(
    ui: &egui::Ui,
    on_back: &mut OnBack,
    ready: bool,
    (finish, back): (&egui::Response, &egui::Response),
) {
    if !has_keyboard(ui) {
        return;
    }
    keep_on_back(ui, on_back, back);
    let focus = ui.ctx().memory(egui::Memory::focused);
    if ready && (focus.is_none() || matches!(on_back, OnBack::InPlace(_))) {
        finish.request_focus();
        *on_back = OnBack::No;
    } else if !ready && focus.is_none_or(|id| id == finish.id) {
        back.request_focus();
        *on_back = OnBack::InPlace(back.id);
    }
}

/// Whether the keyboard is the dialog's that `ui` is in. It's a photo's menu's while that is over it.
fn has_keyboard(ui: &egui::Ui) -> bool {
    ui.memory(|memory| memory.is_above_modal_layer(ui.layer_id()))
}

/// Notes whether `back` has the keyboard focus, and why. Once the user has moved the focus there, it
/// comes back after a click elsewhere, which makes egui take it from the button. Call it in place of
/// `focus_finish` while no button should get the focus by itself.
pub fn keep_on_back(ui: &egui::Ui, on_back: &mut OnBack, back: &egui::Response) {
    if !has_keyboard(ui) {
        return;
    }
    match (ui.ctx().memory(egui::Memory::focused), &on_back) {
        (None, OnBack::ByUser) => back.request_focus(),
        (Some(id), OnBack::No) if id == back.id => *on_back = OnBack::ByUser,
        (Some(id), _) if id == back.id => {}
        _ => *on_back = OnBack::No,
    }
}

/// Takes the keyboard focus off the button that `focus_finish` put it on in place of the one that
/// finishes the dialog. Call it while Enter shouldn't leave the dialog, and before the buttons, since egui
/// presses a button with the focus as it's drawn. Then no button has the focus, unless the user moves it.
fn focus_nothing(ui: &egui::Ui, on_back: &mut OnBack) {
    if let OnBack::InPlace(back) = *on_back {
        ui.memory_mut(|memory| memory.surrender_focus(back));
        *on_back = OnBack::No;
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

/// Draws `contents`, which `ui` scrolls. When Tab or Shift+Tab moves the focus to a control in there, it
/// scrolls that control into view, since egui doesn't. A screen reader that asks for the focus counts too.
/// One that comes with a click doesn't, so the view stays under the mouse.
pub fn follow_focus<T>(ui: &mut egui::Ui, contents: impl FnOnce(&mut egui::Ui) -> T) -> T {
    follow_focus_with_room(ui, 0.0, contents)
}

/// [`follow_focus`], which also brings into view `below` points under the control.
pub fn follow_focus_with_room<T>(
    ui: &mut egui::Ui,
    below: f32,
    contents: impl FnOnce(&mut egui::Ui) -> T,
) -> T {
    let (ctx, layer) = (ui.ctx().clone(), ui.layer_id());
    let before = ctx.viewport(|view| view.this_pass.widgets.get_layer(layer).count());
    let drawn = contents(ui);
    let Some(id) = ctx.memory(egui::Memory::focused) else {
        return drawn;
    };
    // A control outside `contents` can have the focus too, and so can one in an open list.
    let place = ctx.viewport(|view| view.this_pass.widgets.order(id));
    let is_inside = place.is_some_and(|(on, at)| on == layer && at >= before);
    let by_tab = matches!(
        ctx.memory(egui::Memory::focused_via),
        Some(egui::FocusDirection::Next | egui::FocusDirection::Previous)
    );
    let focus = egui::accesskit::Action::Focus;
    let by_reader = ctx.input(|input| input.has_accesskit_action_request(id, focus));
    // Read only for those two. After a click on another control, egui takes the focus away from one
    // that's read, even when that click gave it the focus.
    if is_inside
        && (by_tab || by_reader)
        && let Some(control) = ctx.read_response(id)
        && (by_reader || control.gained_focus())
    {
        let mut target = control.rect;
        target.max.y += below;
        ui.scroll_to_rect(target, None);
    }
    drawn
}

/// Where the dialog called `name` is.
#[cfg(test)]
pub fn rect(ctx: &egui::Context, name: &str) -> egui::Rect {
    let id = egui::Id::unique(name);
    ctx.memory(|memory| memory.area_rect(id)).unwrap()
}

/// Makes the window as small as it gets (D-177), and presses Shift+Tab, and then Tab, until the focus is
/// back where it started. Checks that all of each control on the way is in view, and that there are at
/// least `least` of them.
#[cfg(test)]
pub fn tab_shows_each_control<T>(harness: &mut egui_kittest::Harness<'_, T>, least: usize) {
    harness.set_size(crate::app::MIN_SIZE.into());
    harness.run();
    let focused = |ctx: &egui::Context| ctx.memory(egui::Memory::focused).unwrap();
    let start = focused(&harness.ctx);
    // Shift+Tab goes first, while the end of what scrolls is still out of view.
    for modifiers in [egui::Modifiers::SHIFT, egui::Modifiers::NONE] {
        let mut moves = 0;
        loop {
            harness.key_press_modifiers(modifiers, egui::Key::Tab);
            harness.run();
            moves += 1;
            let id = focused(&harness.ctx);
            let control = harness.ctx.read_response(id).unwrap();
            // What's scrolled out of view is cut off the part that takes the mouse.
            let (all, seen) = (control.rect, control.interact_rect);
            // How far a dialog scrolls is rounded to whole pixels.
            assert!(
                seen.expand(0.5).contains_rect(all),
                "move {moves} with {modifiers:?}: {all:?} shows only {seen:?}"
            );
            if id == start {
                break;
            }
            assert!(moves < 200, "the focus never came back");
        }
        assert!(moves >= least, "{moves} with {modifiers:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::{Harness, kittest::NodeT as _, kittest::Queryable as _};

    #[test]
    fn a_wheel_or_a_click_doesnt_scroll_to_the_focus_but_tab_does() {
        // Ten rows, which a click gives the focus as it does a text field, between two buttons. The room
        // is for two rows and a half.
        let mut harness = crate::one_device::builder().build_ui(|ui| {
            let _ = ui.button("Top");
            list_area(100.0).show(ui, |ui| {
                follow_focus(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for i in 0..10 {
                        let row = egui::Button::new(i.to_string());
                        let row = ui.add_sized([80.0, 40.0], row);
                        if row.clicked() {
                            row.request_focus();
                        }
                    }
                })
            });
            let _ = ui.button("Done");
        });
        harness.run();
        // How far the rows are scrolled, and what has the focus.
        let first = harness.get_by_label("0").rect().top();
        let state = |harness: &Harness<'_>| {
            let labels = (0..10)
                .map(|i| i.to_string())
                .chain(["Top", "Done"].map(str::to_owned));
            let focused = labels
                .into_iter()
                .find(|label| harness.get_by_label(label).is_focused());
            let down = first - harness.get_by_label("0").rect().top();
            (down, focused.unwrap_or_default())
        };
        let tab = |harness: &mut Harness<'_>| {
            harness.key_press(egui::Key::Tab);
            harness.run();
            state(harness)
        };
        let wheel = |harness: &mut Harness<'_>| {
            harness.hover_at(egui::pos2(40.0, 40.0));
            harness.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -120.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            });
            harness.run();
        };
        assert_eq!(tab(&mut harness), (0.0, "Top".to_owned()));
        assert_eq!(tab(&mut harness), (0.0, "0".to_owned()));

        // The wheel takes the row with the focus out of view, and it stays there.
        wheel(&mut harness);
        assert_eq!(state(&harness), (120.0, "0".to_owned()));
        // The row that's cut off at the bottom takes a click where it is.
        let cut_off = harness.get_by_label("5").rect();
        let at = egui::pos2(cut_off.center().x, cut_off.top() + 5.0);
        harness.hover_at(at);
        harness.drag_at(at);
        harness.drop_at(at);
        harness.run();
        assert_eq!(state(&harness), (120.0, "5".to_owned()));

        let (down, focused) = tab(&mut harness);
        assert!(down > 150.0 && focused == "6", "{focused} at {down}");
        for _ in 7..10 {
            tab(&mut harness);
        }
        // The buttons don't scroll with the rows.
        let end = state(&harness).0;
        for button in ["Done", "Top"] {
            assert_eq!(tab(&mut harness), (end, button.to_owned()));
        }

        // A screen reader moves the focus with neither Tab nor a click. It can also ask for the row that
        // has the focus already.
        harness.get_by_label("0").focus();
        harness.run();
        assert_eq!(state(&harness), (0.0, "0".to_owned()));
        wheel(&mut harness);
        assert_eq!(state(&harness), (120.0, "0".to_owned()));
        harness.get_by_label("0").focus();
        harness.run();
        assert_eq!(state(&harness), (0.0, "0".to_owned()));
    }

    #[test]
    fn the_keyboard_follows_the_finishing_button_unless_the_user_moved_it() {
        for moved in [false, true] {
            // Whether Finish is on, and why Back has the focus.
            let mut harness = crate::one_device::builder().build_ui_state(
                |ui, (ready, on_back): &mut (bool, OnBack)| {
                    let _ = ui.button("Other");
                    let finish = ui.add_enabled(*ready, egui::Button::new("Finish"));
                    let back = ui.button("Back");
                    focus_finish(ui, on_back, *ready, (&finish, &back));
                },
                (false, OnBack::No),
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

    #[test]
    fn a_click_elsewhere_leaves_the_keyboard_on_back_until_the_user_moves_it_off() {
        let mut harness = crate::one_device::builder().build_ui_state(
            |ui, on_back: &mut OnBack| {
                ui.label("Text");
                let _ = ui.button("Other");
                let finish = ui.button("Finish");
                let back = ui.button("Back");
                focus_finish(ui, on_back, true, (&finish, &back));
            },
            OnBack::No,
        );
        let click_text = |harness: &mut Harness<'_, _>, button| {
            harness.get_by_label("Text").click_button(button);
            harness.run();
        };
        harness.run();
        harness.key_press(egui::Key::Tab);
        harness.run();
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            click_text(&mut harness, button);
            assert!(harness.get_by_label("Back").is_focused(), "{button:?}");
        }
        harness.key_press(egui::Key::Tab);
        harness.run();
        assert!(harness.get_by_label("Other").is_focused());
        click_text(&mut harness, egui::PointerButton::Primary);
        assert!(harness.get_by_label("Finish").is_focused());
    }
}
