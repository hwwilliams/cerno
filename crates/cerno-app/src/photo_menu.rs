//! A photo's right-click menu, with entries for each of its files (D-102).

use std::path::{Path, PathBuf};

use cerno_core::Photo;
use eframe::egui::{self, containers::menu::menu_style};

use crate::app::{display_name, drop_focus};
use crate::look;
use crate::other_apps::Action;

/// The widest the menu gets. A longer file name goes on to another line.
const WIDTH: f32 = 280.0;

/// The space around the text of an entry, and of the name over them.
const PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);

/// The entries for each file, from the top.
const ENTRIES: [(Action, &str); 2] = [
    (Action::Open, "Open with the default app"),
    (Action::ShowInFolder, "Show in folder"),
];

/// The menu, open or closed. It's drawn apart from the photo it was opened on, so it stays as it is
/// when that photo moves or scrolls away.
#[derive(Default)]
pub struct PhotoMenu {
    open: Option<Open>,
    /// Which of two popups it is to egui. It changes each time the menu opens, so the click that
    /// opens it on another photo doesn't close it too.
    second: bool,
}

struct Open {
    files: Vec<PathBuf>,
    at: egui::Pos2,
}

impl PhotoMenu {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens it for `photo` when `response`, where the photo shows, was right-clicked.
    pub fn open_on(&mut self, response: &egui::Response, photo: &Photo) {
        if !response.secondary_clicked() {
            return;
        }
        let Some(at) = response.interact_pointer_pos() else {
            return;
        };
        let files = photo.raf().into_iter().chain(photo.jpg());
        self.open = Some(Open {
            files: files.map(Path::to_path_buf).collect(),
            at,
        });
        self.second = !self.second;
        // A control in the window would still take Enter.
        drop_focus(&response.ctx);
    }

    /// Has Tab and Shift+Tab move through the entries while it's open, as ↓ and ↑ do. egui would
    /// take them to a control behind the menu. Call it before the window's controls are drawn.
    pub fn take_tab(&self, ctx: &egui::Context) {
        if !self.is_open() {
            return;
        }
        let tab = ctx.input(|i| i.key_pressed(egui::Key::Tab).then_some(i.modifiers.shift));
        let direction = match tab {
            Some(false) => egui::FocusDirection::Down,
            Some(true) => egui::FocusDirection::Up,
            None => return,
        };
        ctx.memory_mut(|memory| memory.move_focus(direction));
    }

    /// Draws it when it's open. Gives the entry that was picked, with its file.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(Action, PathBuf)> {
        let Open { files, at } = self.open.as_ref()?;
        let mut open = true;
        let mut picked = None;
        let id = egui::Id::unique("photo menu").with(self.second);
        egui::Popup::new(id, ctx.clone(), *at, egui::LayerId::background())
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(style)
            .width(WIDTH)
            .accessible_name("Photo menu")
            .open_bool(&mut open)
            .show(|ui| {
                for (i, file) in files.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    if let Some(action) = entries(ui, file) {
                        picked = Some((action, file.clone()));
                    }
                }
            });
        // egui closes it on a click, and not on Enter.
        if !open || picked.is_some() {
            self.open = None;
        }
        picked
    }
}

/// The name of `file` and its entries. Gives the one that was picked.
fn entries(ui: &mut egui::Ui, file: &Path) -> Option<Action> {
    let name = display_name(file);
    // Wrapped, not cut short, since the extension at the end tells a pair's two files apart.
    let heading = egui::Label::new(egui::RichText::new(&name).weak()).wrap();
    egui::Frame::NONE
        .inner_margin(PADDING)
        .show(ui, |ui| ui.add(heading));
    let mut picked = None;
    for (action, label) in ENTRIES {
        let entry = ui.button(label);
        look::name_for_readers(&entry, format!("{label}: {name}"));
        if entry.clicked() {
            picked = Some(action);
        }
    }
    picked
}

/// egui's style for a menu, with more room, and the outline that shows the keyboard focus.
fn style(style: &mut egui::Style) {
    let focus = style.visuals.widgets.active.bg_stroke;
    menu_style(style);
    style.visuals.widgets.active.bg_stroke = focus;
    style.spacing.button_padding = PADDING;
}
