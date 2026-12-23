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
    /// Clear was off in the last frame, so Cancel may have the keyboard focus in its place.
    waiting: bool,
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

    /// Draws the dialog when it's open. Call it after the window, so it's over that. Clear takes the marks
    /// off the photos, and this gives how many it took off.
    #[must_use]
    pub fn show(&mut self, ctx: &egui::Context, mut window: Window<'_>) -> Option<usize> {
        let open = self.open.as_mut()?;
        open.live.update(&mut window);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "clear marks", |ui| open.contents(ui, room, &window));
        match modal.inner {
            Some(Click::Clear) => {
                let photos: Vec<_> = open.live.plan.included().collect();
                let marks = photos.iter().map(|photo| (&photo.row, &photo.mark));
                window.marks.clear_all(marks);
                let cleared = photos.len();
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
    /// Whether the count can still change by itself, as photos are found and marks are read.
    fn is_waiting(&self, window: &Window) -> bool {
        window.looking.is_some() || self.live.plan.is_reading()
    }

    /// Draws what's in the dialog, no wider than `room`. Gives the button clicked.
    fn contents(&mut self, ui: &mut egui::Ui, room: egui::Vec2, window: &Window) -> Option<Click> {
        ui.set_width(room.x.min(WIDTH));
        ui.heading("Clear marks");
        let marks = self.live.plan.included().count();
        let waiting = self.is_waiting(window);
        if waiting {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.weak(window.looking.unwrap_or("Reading marks…"));
            });
        } else {
            ui.label(self.summary(marks, window.filter.as_deref()));
        }
        let plan = &self.live.plan;
        let others = match plan.is_reading_others() {
            true => "Include marks in other folders (reading…)".to_owned(),
            false => format!("Include marks in other folders ({})", plan.others()),
        };
        let some = self.live.with_others || plan.others() > 0 || plan.is_reading_others();
        ui.add_enabled_ui(some, |ui| {
            look::checkbox(ui, &mut self.live.with_others, &others);
        });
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
        let place = match (filter, with_others) {
            (Some(filter), false) => format!(" on the photos shown ({filter})"),
            (Some(filter), true) => format!(" on the photos shown ({filter}) and in other folders"),
            (None, true) => " here and in other folders".to_owned(),
            (None, false) => String::new(),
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
            let clear = ui.add_enabled(ready, look::finish_button("Clear marks"));
            if clear.clicked() {
                clicked = Some(Click::Clear);
            }
            let cancel = ui.button("Cancel");
            if cancel.clicked() {
                clicked = Some(Click::Cancel);
            }
            // The keyboard is always in the dialog. It's on Clear once that is on, unless it was moved to
            // something else.
            let focus = ui.ctx().memory(egui::Memory::focused);
            let was_waiting = std::mem::replace(&mut self.waiting, !ready);
            if ready && (focus.is_none() || was_waiting && focus == Some(cancel.id)) {
                clear.request_focus();
            } else if !ready && focus.is_none_or(|id| id == clear.id) {
                cancel.request_focus();
            }
        });
        clicked
    }
}
