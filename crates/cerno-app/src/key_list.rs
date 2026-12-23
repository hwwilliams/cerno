//! The key list, over the browser view or full view: the keys of the key map that work, in groups
//! (D-61).

use eframe::egui;

use crate::look;

/// A group of keys, under a heading of its own.
struct Group {
    name: &'static str,
    keys: &'static [Keys],
}

/// The keys that do one thing, or two opposite things such as previous and next.
struct Keys {
    /// Each one shows on a key cap of its own.
    caps: &'static [&'static str],
    action: &'static str,
}

const fn keys(caps: &'static [&'static str], action: &'static str) -> Keys {
    Keys { caps, action }
}

const MAC: bool = cfg!(target_os = "macos");
const COMMAND_Z: &str = if MAC { "Cmd+Z" } else { "Ctrl+Z" };
const COMMAND_SCROLL: &str = if MAC { "Cmd+scroll" } else { "Ctrl+scroll" };

/// The keys that work, in the order they're listed. A group with no keys yet doesn't show.
const GROUPS: &[Group] = &[
    Group {
        name: "Moving around",
        keys: &[
            keys(&["←", "→", "A", "D"], "Previous / next photo"),
            keys(&["↑", "↓"], "Previous / next row in the grid"),
            keys(&["Home", "End"], "First / last photo"),
            keys(&["U", "Shift+U"], "Next / previous unmarked photo"),
            keys(&["G"], "Strip or grid"),
        ],
    },
    Group {
        name: "Viewing",
        keys: &[
            keys(&["Enter"], "Full view on or off"),
            keys(&["Z"], "Fit or 100% in full view, at the mouse"),
            keys(&["Shift+Z"], "100% in full view, at the focus point"),
            keys(&["H"], "Show or hide clipped highlights"),
            keys(&["Mouse wheel"], "Zoom in full view"),
            keys(&["Pinch", COMMAND_SCROLL], "Zoom in full view"),
            keys(
                &["Two-finger swipe"],
                if MAC {
                    "Pan when zoomed in"
                } else {
                    "Zoom in full view"
                },
            ),
            keys(&["Drag", "Middle drag"], "Pan when zoomed in"),
            keys(&["I"], "Show or hide the shot details"),
            keys(&["[", "]"], "Turn the photo left / right"),
            keys(&["Esc"], "Leave zoom, then full view"),
        ],
    },
    Group {
        name: "Marking",
        keys: &[
            keys(&["X"], "Delete, or clear it when pressed again"),
            keys(&["1–9"], "Move target, or clear it when pressed again"),
            keys(&["0"], "Clear the mark"),
            keys(&[COMMAND_Z], "Undo the last mark"),
        ],
    },
    Group {
        name: "Crop and border",
        keys: &[],
    },
    Group {
        name: "Other",
        keys: &[
            keys(&[","], "Settings"),
            keys(&["?"], "This list"),
            #[cfg(target_os = "macos")]
            keys(&["Cmd+M"], "Minimise the window"),
            #[cfg(target_os = "macos")]
            keys(&["Cmd+W"], "Quit Cerno"),
            #[cfg(target_os = "macos")]
            keys(&["Ctrl+Cmd+F"], "Full screen on or off"),
        ],
    },
];

/// The width of the list, in a window with room for it.
const WIDTH: f32 = 872.0;

/// The least width that has room for two columns of groups.
const TWO_COLUMNS: f32 = 600.0;

/// The width that a row's key caps share, before what the keys do.
const CAPS_WIDTH: f32 = 150.0;

/// The space over and under the text on a key cap.
const CAP_PADDING: i8 = 1;

/// The space between the dialog's edges and what's in it.
const MARGIN: i8 = 14;

/// The least space between the dialog and the window's edges.
const AROUND: f32 = 16.0;

/// The key list, open or closed.
#[derive(Default)]
pub struct KeyList {
    open: Option<Open>,
}

/// What the list holds while it's open.
#[derive(Default)]
struct Open {
    /// The size last drawn at.
    size: egui::Vec2,
    /// Done has had the keyboard focus, so the keyboard starts in the dialog.
    focused: bool,
}

impl KeyList {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn open(&mut self) {
        self.open.get_or_insert_default();
    }

    /// Draws the list when it's open. Call it last in the frame, so it's over everything else.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(open) = &mut self.open else {
            return;
        };
        let room = (ctx.content_rect().size()
            - egui::Vec2::splat(2.0 * (AROUND + f32::from(MARGIN))))
        .max(egui::Vec2::ZERO);
        let modal = egui::Modal::new(egui::Id::unique("key list"))
            .backdrop_color(look::BEHIND_DIALOG)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, |ui| open.contents(ui, room));
        let size = modal.response.rect.size();
        if size != open.size {
            // egui centres the dialog by its size in the last frame, so it takes another one.
            open.size = size;
            ctx.request_repaint();
        }
        if modal.should_close() || modal.inner {
            self.open = None;
        }
    }
}

impl Open {
    /// Draws what's in the dialog, no bigger than `room`. Gives whether Done was clicked.
    fn contents(&mut self, ui: &mut egui::Ui, room: egui::Vec2) -> bool {
        let top = ui.cursor().top();
        ui.set_width(room.x.min(WIDTH));
        ui.heading("Keys");
        ui.separator();
        // In a window too short for all of it, the list scrolls and Done stays in view.
        let foot = ui.spacing().interact_size.y + 3.0 * ui.spacing().item_spacing.y + 6.0;
        let above = ui.cursor().top() - top;
        egui::ScrollArea::vertical()
            .max_height((room.y - above - foot).max(0.0))
            .min_scrolled_height(0.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                scroll_with_keys(ui);
                let groups: Vec<&Group> = GROUPS.iter().filter(|g| !g.keys.is_empty()).collect();
                let columns = if ui.available_width() < TWO_COLUMNS {
                    vec![&groups[..]]
                } else {
                    let (left, right) = groups.split_at(balance(&groups));
                    vec![left, right]
                };
                ui.columns(columns.len(), |uis| {
                    for (ui, groups) in uis.iter_mut().zip(columns) {
                        for group in groups {
                            show_group(ui, group);
                        }
                    }
                });
            });
        ui.separator();
        let done = |ui: &mut egui::Ui| {
            let done = ui.add(look::finish_button("Done"));
            if !self.focused {
                done.request_focus();
                self.focused = true;
            }
            done.clicked()
        };
        egui::Sides::new().show(ui, |_| {}, done).1
    }
}

/// Scrolls the list with the keys that move through the photos elsewhere, and a page at a time.
/// egui scrolls only with the mouse.
fn scroll_with_keys(ui: &egui::Ui) {
    let page = ui.clip_rect().height();
    let down: f32 = ui.input(|input| {
        [
            (egui::Key::ArrowDown, 27.0),
            (egui::Key::ArrowUp, -27.0),
            (egui::Key::PageDown, page),
            (egui::Key::PageUp, -page),
            // Further than the list is long.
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

/// How many of `groups` go in the first of two columns, for columns as even as they can be with
/// the groups whole and in order.
fn balance(groups: &[&Group]) -> usize {
    // The heading takes about as much space as two rows.
    let height = |groups: &[&Group]| groups.iter().map(|g| g.keys.len() + 2).sum::<usize>();
    (0..=groups.len())
        .min_by_key(|&at| height(&groups[..at]).max(height(&groups[at..])))
        .unwrap_or(0)
}

fn show_group(ui: &mut egui::Ui, group: &Group) {
    // Room for the line between the rows.
    ui.spacing_mut().item_spacing.y = 7.0;
    ui.label(egui::RichText::new(group.name).family(look::bold()));
    for Keys { caps, action } in group.keys {
        ui.horizontal_top(|ui| {
            let start = ui.cursor().left();
            for cap in *caps {
                show_cap(ui, cap);
            }
            ui.add_space((start + CAPS_WIDTH - ui.cursor().left()).max(0.0));
            // On a line with the text on the caps.
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(0, CAP_PADDING))
                .show(ui, |ui| ui.add(egui::Label::new(*action).wrap()));
        });
        let line = ui.visuals().widgets.noninteractive.bg_stroke;
        let y = ui.min_rect().bottom() + ui.spacing().item_spacing.y / 2.0;
        ui.painter().hline(ui.max_rect().x_range(), y, line);
    }
    ui.add_space(12.0);
}

fn show_cap(ui: &mut egui::Ui, cap: &str) {
    let arrow = match cap {
        "←" => Some((egui::vec2(-1.0, 0.0), "Left arrow")),
        "→" => Some((egui::vec2(1.0, 0.0), "Right arrow")),
        "↑" => Some((egui::vec2(0.0, -1.0), "Up arrow")),
        "↓" => Some((egui::vec2(0.0, 1.0), "Down arrow")),
        _ => None,
    };
    egui::Frame::NONE
        .fill(look::KEY_CAP)
        .corner_radius(3.0)
        .inner_margin(egui::Margin::symmetric(6, CAP_PADDING))
        .show(ui, |ui| {
            let Some((way, name)) = arrow else {
                ui.label(cap);
                return;
            };
            // Drawn as lines, since the fonts have no arrows.
            let side = ui.text_style_height(&egui::TextStyle::Body);
            let size = egui::vec2(12.0, side);
            let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
            let stroke = egui::Stroke::new(1.5, ui.visuals().text_color());
            let (tip, half) = (rect.center() + way * 5.0, way.rot90() * 3.5);
            let painter = ui.painter();
            painter.line_segment([rect.center() - way * 5.0, tip], stroke);
            painter.line_segment([tip, tip - way * 3.5 + half], stroke);
            painter.line_segment([tip, tip - way * 3.5 - half], stroke);
        });
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    /// The list, open in a window of `size`.
    fn shown(size: egui::Vec2) -> Harness<'static, KeyList> {
        let mut list = KeyList::default();
        list.open();
        let mut looks = false;
        let mut harness = Harness::builder().with_size(size).build_ui_state(
            move |ui, list: &mut KeyList| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                list.show(ui.ctx());
            },
            list,
        );
        harness.run();
        harness
    }

    fn click_at(harness: &mut Harness<'_, KeyList>, at: egui::Pos2) {
        harness.hover_at(at);
        harness.run();
        harness.drag_at(at);
        harness.run();
        harness.drop_at(at);
        harness.run();
    }

    #[test]
    fn only_groups_with_keys_show() {
        let harness = shown(egui::vec2(1000.0, 700.0));
        for group in GROUPS {
            let heading = harness.query_by_label(group.name);
            assert_eq!(heading.is_some(), !group.keys.is_empty(), "{}", group.name);
        }
        harness.get_by_label("Previous / next photo");
    }

    #[test]
    fn esc_done_enter_and_a_click_outside_close_it_and_a_click_inside_doesnt() {
        let mut harness = shown(egui::vec2(1000.0, 700.0));
        let inside = harness.get_by_label("Keys").rect().center();
        click_at(&mut harness, inside);
        assert!(harness.state().is_open());
        click_at(&mut harness, egui::pos2(5.0, 5.0));
        assert!(!harness.state().is_open(), "with a click outside");

        let reopen = |harness: &mut Harness<'_, KeyList>| {
            harness.state_mut().open();
            harness.run();
            assert!(harness.state().is_open());
        };
        reopen(&mut harness);
        harness.get_by_label("Done").click();
        harness.run();
        assert!(!harness.state().is_open(), "with Done");
        // The keyboard starts on Done, so Enter works too.
        for key in [egui::Key::Escape, egui::Key::Enter] {
            reopen(&mut harness);
            harness.key_press(key);
            harness.run();
            assert!(!harness.state().is_open(), "with {key:?}");
        }
    }

    #[test]
    fn it_stays_inside_a_small_window() {
        for size in [[1000.0, 700.0], [500.0, 400.0], [320.0, 200.0]] {
            let harness = shown(size.into());
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            for label in ["Keys", "Done"] {
                let rect = harness.get_by_label(label).rect();
                assert!(window.contains_rect(rect), "{label} in {size:?}: {rect:?}");
            }
        }
    }

    #[test]
    fn the_keyboard_scrolls_a_list_too_long_for_the_window() {
        let mut harness = shown(egui::vec2(500.0, 400.0));
        let top = |harness: &Harness<'_, KeyList>| harness.get_by_label("Viewing").rect().top();
        let start = top(&harness);
        let mut last = start;
        for key in [egui::Key::ArrowDown, egui::Key::PageDown] {
            harness.key_press(key);
            harness.run_steps(30);
            assert!(top(&harness) < last, "{key:?} scrolls down");
            last = top(&harness);
        }
        harness.key_press(egui::Key::Home);
        harness.run_steps(30);
        assert_eq!(top(&harness), start);
        harness.key_press(egui::Key::End);
        harness.run_steps(30);
        let (end, done) = (
            harness.get_by_label("This list").rect(),
            harness.get_by_label("Done").rect(),
        );
        assert!(end.bottom() < done.top(), "the last key shows over Done");
    }

    #[test]
    fn the_columns_are_as_even_as_whole_groups_allow() {
        const KEY: Keys = keys(&[], "");
        let group = |keys| Group { name: "", keys };
        let (short, long) = (group(&[KEY]), group(&[KEY, KEY, KEY, KEY]));
        assert_eq!(balance(&[]), 0);
        assert_eq!(balance(&[&short, &short, &long]), 2);
        assert_eq!(balance(&[&long, &short, &short]), 1);
    }
}
