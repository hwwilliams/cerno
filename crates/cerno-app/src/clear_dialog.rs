//! The Clear marks dialog: how many marks Clear all takes off, before it does (D-30). Undo puts them
//! back.

use eframe::egui;

use crate::apply_dialog::{LivePlan, Window};
use crate::dialog;
use crate::key_list::COMMAND_Z;
use crate::look;
use crate::run::count;

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 460.0;

/// The dialog, open or closed.
#[derive(Default)]
pub struct ClearDialog {
    open: Option<Open>,
}

/// What the dialog holds while it's open.
#[derive(Default)]
struct Open {
    /// The photos whose marks it clears. None are left out, so the plan's groups don't matter here.
    live: LivePlan,
    /// Cancel has the keyboard focus in place of Clear, and the user didn't move it there.
    on_cancel: bool,
    /// The most height that what the dialog says has taken, and the dialog's width then. It keeps that
    /// height, so its buttons stay where they are while a mark is read again.
    text_height: f32,
    text_width: f32,
}

enum Click {
    Cancel,
    Clear,
}

impl ClearDialog {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn open(&mut self) {
        self.open.get_or_insert_default();
    }

    pub fn close(&mut self) {
        self.open = None;
    }

    /// Draws the dialog when it's open. Call it after the window, so it's over that. Clear takes the marks
    /// off the photos, and this gives how many it took off.
    #[must_use]
    pub fn show(&mut self, ctx: &egui::Context, mut window: Window<'_>) -> Option<usize> {
        let open = self.open.as_mut()?;
        dialog::only_new_presses(ctx);
        open.live.update(&mut window);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "clear marks", |ui| open.contents(ui, room, &window));
        match modal.inner {
            Some(Click::Clear) => {
                let photos = open.live.plan.included();
                let marks: Vec<_> = photos
                    .filter_map(|photo| Some((&photo.row, photo.mark.as_ref()?)))
                    .collect();
                let cleared = marks.len();
                window.marks.clear_all(marks);
                self.open = None;
                Some(cleared)
            }
            Some(Click::Cancel) => {
                self.open = None;
                None
            }
            None => {
                // A click outside closes it too, since nothing in it changes a mark (D-39).
                if modal.should_close() {
                    self.open = None;
                }
                None
            }
        }
    }
}

impl Open {
    /// Draws what's in the dialog, no wider than `room`. Gives the button clicked.
    fn contents(&mut self, ui: &mut egui::Ui, room: egui::Vec2, window: &Window) -> Option<Click> {
        let width = room.x.min(WIDTH);
        ui.set_width(width);
        ui.heading("Clear marks");
        let marks = self.live.plan.included().count();
        let waiting = self.live.is_waiting(window.looking);
        if self.text_width != width {
            (self.text_width, self.text_height) = (width, ui.spacing().interact_size.y);
        }
        let text = ui.scope(|ui| {
            ui.set_min_height(self.text_height);
            if waiting {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.weak(window.looking.unwrap_or("Reading marks…"));
                });
            } else {
                ui.label(self.summary(marks, window.filter.as_deref()));
            }
        });
        self.text_height = text.response.rect.height();
        self.live.others_checkbox(ui, true);
        ui.separator();
        self.foot(ui, marks > 0 && !waiting)
    }

    /// What Clear will do, once every mark it may take off is known. `filter` names the filter that's on.
    fn summary(&self, marks: usize, filter: Option<&str>) -> String {
        let with_others = self.live.with_others && self.live.plan.others() > 0;
        if marks == 0 {
            let place = match filter {
                Some(_) => "among the photos shown",
                None => "in this folder",
            };
            return match self.live.plan.others() > 0 && !self.live.with_others {
                true => {
                    format!("Nothing is marked {place}. Tick the box to clear the other folders.")
                }
                false => format!("Nothing is marked {place}."),
            };
        }
        let here = match with_others {
            true => marks.saturating_sub(self.live.plan.others()) > 0,
            false => true,
        };
        let place = match (filter, here, with_others) {
            (_, false, _) => " in other folders".to_owned(),
            (Some(filter), true, false) => format!(" on the photos shown ({filter})"),
            (Some(filter), true, true) => {
                format!(" on the photos shown ({filter}) and in other folders")
            }
            (None, true, true) => " here and in other folders".to_owned(),
            (None, true, false) => String::new(),
        };
        let marks = count(marks, "mark");
        format!("This clears {marks}{place}. Crops stay. {COMMAND_Z} brings the marks back.")
    }

    /// The line at the foot of the dialog: Clear and Cancel. Clear is on when `ready`.
    fn foot(&mut self, ui: &mut egui::Ui, ready: bool) -> Option<Click> {
        let mut clicked = None;
        // One line high. By itself, it would take all the height that's left.
        let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, from_right, |ui| {
            // With another id while it's off. A press from before a mark was read again would otherwise
            // clear the marks read since, which nobody has seen.
            let clear = ui.push_id(("clear", ready), |ui| {
                ui.add_enabled(ready, look::finish_button("Clear marks"))
            });
            let clear = clear.inner;
            if clear.clicked() {
                clicked = Some(Click::Clear);
            }
            let cancel = ui.button("Cancel");
            if cancel.clicked() {
                clicked = Some(Click::Cancel);
            }
            dialog::focus_finish(ui, &mut self.on_cancel, ready, (&clear, &cancel));
        });
        clicked
    }
}
