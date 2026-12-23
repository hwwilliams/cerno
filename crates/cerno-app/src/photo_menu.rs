//! A photo's right-click menu, with entries for each of its files (D-102).

use std::path::{Path, PathBuf};

use cerno_core::Photo;
use eframe::egui::{self, containers::menu::menu_style};

use crate::app::display_name;
use crate::look;
use crate::other_apps::{Action, SHOW_IN_FOLDER};

/// The widest the menu gets. A longer file name goes on to another line.
const WIDTH: f32 = 280.0;

/// The space around the text of an entry, and of the name over them.
const PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);

/// The entries for each file, from the top.
const ENTRIES: [(Action, &str); 2] = [
    (Action::Open, "Open with the default app"),
    (Action::ShowInFolder, SHOW_IN_FOLDER),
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

    pub fn close(&mut self) {
        self.open = None;
    }

    /// Opens it for `photo` when `response`, where the photo shows, was right-clicked.
    pub fn open_on(&mut self, response: &egui::Response, photo: &Photo) {
        let Some(at) = self.right_click(response) else {
            return;
        };
        let files = photo.raf().into_iter().chain(photo.jpg());
        self.open = Some(Open {
            files: files.map(Path::to_path_buf).collect(),
            at,
        });
        self.second = !self.second;
    }

    /// Where `response` was right-clicked. An open menu takes the clicks on what's behind it, so
    /// the click is looked up there.
    fn right_click(&self, response: &egui::Response) -> Option<egui::Pos2> {
        if !self.is_open() {
            let at = response.interact_pointer_pos();
            return at.filter(|_| response.secondary_clicked());
        }
        let backdrop = response.ctx.read_response(backdrop_id())?;
        let at = backdrop.interact_pointer_pos()?;
        (backdrop.secondary_clicked() && response.interact_rect.contains(at)).then_some(at)
    }

    /// Draws it when it's open. Gives the entry that was picked, with its file.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<(Action, PathBuf)> {
        let Open { files, at } = self.open.as_ref()?;
        let mut open = true;
        let mut picked = None;
        cover_window(ctx);
        let id = egui::Id::unique("photo menu").with(self.second);
        egui::Popup::new(id, ctx.clone(), *at, egui::LayerId::background())
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(style)
            .width(WIDTH)
            .accessible_name("Photo menu")
            // So a click on the scroll bar leaves it open.
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
            .open_bool(&mut open)
            .show(|ui| {
                // For a window too short for all of it.
                let scroll = egui::ScrollArea::vertical().min_scrolled_height(0.0);
                scroll.show(ui, |ui| {
                    for (i, file) in files.iter().enumerate() {
                        if i > 0 {
                            ui.separator();
                        }
                        if let Some(action) = entries(ui, file) {
                            picked = Some((action, file.clone()));
                        }
                    }
                });
            });
        if !open || picked.is_some() {
            self.open = None;
        }
        picked
    }
}

fn backdrop_id() -> egui::Id {
    egui::Id::unique("behind the photo menu")
}

/// Covers the window with a layer under the menu that can't be seen. It takes the clicks and the
/// keyboard focus from everything behind it, as egui's `Modal` does for a dialog. It isn't an
/// `egui::Area`, which would let a click through in the first frame it's drawn.
fn cover_window(ctx: &egui::Context) {
    let window = ctx.content_rect();
    let layer = egui::LayerId::new(egui::Order::Middle, backdrop_id());
    let state = egui::AreaState {
        pivot_pos: Some(window.min),
        size: Some(window.size()),
        ..Default::default()
    };
    ctx.memory_mut(|memory| {
        memory.areas_mut().set_state(layer, state);
        memory.set_modal_layer(layer);
    });
    let ui = egui::UiBuilder::new().layer_id(layer).max_rect(window);
    let sense = egui::Sense::CLICK | egui::Sense::DRAG;
    egui::Ui::new(ctx.clone(), backdrop_id().with("ui"), ui).interact(window, backdrop_id(), sense);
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
        if entry.gained_focus() {
            // It can be out of view in a short window.
            entry.scroll_to_me(None);
        }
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
