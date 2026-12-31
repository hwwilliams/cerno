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
    on_cancel: dialog::OnBack,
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
        ui.set_width(room.x.min(WIDTH));
        ui.heading("Clear marks");
        let marks = self.live.plan.included().count();
        let waiting = self.live.is_waiting(window.looking);
        // One line in every case, so the buttons stay where they are while a mark is read again.
        ui.horizontal(|ui| {
            if waiting {
                ui.spinner();
                ui.weak(window.looking.unwrap_or("Reading marks…"));
            } else if marks == 0 {
                ui.label("Nothing is marked here.");
            } else {
                let marks = count(marks, "mark");
                ui.label(format!(
                    "This clears {marks}. {COMMAND_Z} brings them back."
                ));
            }
        });
        self.live.others_checkbox(ui, true);
        ui.separator();
        self.foot(ui, marks > 0, waiting)
    }

    /// The line at the foot of the dialog: Clear and Cancel. Clear is on when there are `some` marks to
    /// clear, unless it's `waiting` for marks to be read.
    fn foot(&mut self, ui: &mut egui::Ui, some: bool, waiting: bool) -> Option<Click> {
        let mut clicked = None;
        // One line high. By itself, it would take all the height that's left.
        let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, from_right, |ui| {
            let state = (some && !waiting, waiting);
            let button = look::finish_button("Clear marks");
            let (clear, cancel) =
                dialog::finish_and_back(ui, &mut self.on_cancel, state, button, "Cancel");
            if clear.clicked() {
                clicked = Some(Click::Clear);
            }
            if cancel.clicked() {
                clicked = Some(Click::Cancel);
            }
        });
        clicked
    }
}
