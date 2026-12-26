//! A photo's right-click menu, with entries for each of its files (D-102).

use std::path::{Path, PathBuf};

use cerno_core::{Kind, Photo};
use eframe::egui::{self, containers::menu::menu_style};

use crate::app::display_name;
use crate::look;
use crate::other_apps::{Action, SHOW_IN_FOLDER};

/// The widest the menu gets.
const WIDTH: f32 = 280.0;

/// The space around the text of an entry, and of the heading over a pair's.
const PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);

/// What an entry does with its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Entry {
    /// Puts its picture on the clipboard (D-183).
    Copy,
    OtherApp(Action),
}

/// The entry that was picked, with its file and the photo that has it.
pub struct Picked {
    pub entry: Entry,
    pub file: PathBuf,
    pub photo: Photo,
}

/// The entries for each file, from the top.
const ENTRIES: [(Entry, &str); 3] = [
    (Entry::Copy, "Copy image"),
    (Entry::OtherApp(Action::Open), "Open with the default app"),
    (Entry::OtherApp(Action::ShowInFolder), SHOW_IN_FOLDER),
];

/// The menu, open or closed. It's drawn apart from the photo it was opened on, so it stays as it is
/// when that photo moves or scrolls away.
#[derive(Default)]
pub struct PhotoMenu {
    open: Option<Open>,
    /// Which of two popups it is to egui. It changes each time the menu opens, so the click that
    /// opens it on another photo doesn't close it too.
    second: bool,
    /// Where the photo was drawn that had the keyboard when the menu opened on it. It gets the keyboard
    /// back in the frame after the menu closes, since the menu's cover holds it until then.
    focus: Option<egui::Id>,
}

struct Open {
    photo: Photo,
    at: egui::Pos2,
    /// What the photo is drawn in: the window, or a dialog over it.
    behind: egui::LayerId,
}

impl PhotoMenu {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn close(&mut self) {
        self.open = None;
        self.focus = None;
    }

    /// Opens it for `photo` when `response`, where the photo shows, was right-clicked.
    pub fn open_on(&mut self, response: &egui::Response, photo: &Photo) {
        let Some(at) = self.right_click(response) else {
            return;
        };
        self.open = Some(Open {
            photo: photo.clone(),
            at,
            behind: response.layer_id,
        });
        self.second = !self.second;
        self.focus = response.has_focus().then_some(response.id);
    }

    /// Where `response` was right-clicked. An open menu takes the clicks on what's behind it, so
    /// the click is looked up there.
    fn right_click(&self, response: &egui::Response) -> Option<egui::Pos2> {
        let Some(open) = &self.open else {
            let at = response.interact_pointer_pos();
            return at.filter(|_| response.secondary_clicked());
        };
        // With the menu over a dialog, the photos behind the dialog don't take the click.
        if open.behind != response.layer_id {
            return None;
        }
        let backdrop = response.ctx.read_response(backdrop_id())?;
        let at = backdrop.interact_pointer_pos()?;
        (backdrop.secondary_clicked() && response.interact_rect.contains(at)).then_some(at)
    }

    /// Draws it when it's open. Gives what was picked.
    pub fn show(&mut self, ctx: &egui::Context) -> Option<Picked> {
        let Some(Open { photo, at, behind }) = &self.open else {
            if let Some(focus) = self.focus.take() {
                ctx.memory_mut(|memory| memory.request_focus(focus));
            }
            return None;
        };
        let mut open = true;
        let mut picked = None;
        let id = egui::Id::unique("photo menu").with(self.second);
        cover(ctx, *behind, id);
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
                    let is_pair = photo.kind() == Kind::RafJpg;
                    for (i, file) in photo.images().enumerate() {
                        if i > 0 {
                            ui.separator();
                        }
                        if is_pair {
                            heading(ui, if i == 0 { "RAF" } else { "JPG" });
                        }
                        if let Some(entry) = entries(ui, file) {
                            picked = Some(Picked {
                                entry,
                                file: file.to_path_buf(),
                                photo: photo.clone(),
                            });
                        }
                    }
                });
            });
        if !open || picked.is_some() {
            self.open = None;
            ctx.request_repaint();
        }
        picked
    }
}

fn backdrop_id() -> egui::Id {
    egui::Id::unique("behind the photo menu")
}

/// Covers the window with a layer under the menu that can't be seen, and over `behind`, which the
/// menu was opened in. It takes the clicks and the keyboard focus from everything behind it, as
/// egui's `Modal` does for a dialog. It isn't an `egui::Area`, which would let a click through in the
/// first frame it's drawn.
fn cover(ctx: &egui::Context, behind: egui::LayerId, menu: egui::Id) {
    let window = ctx.content_rect();
    let order = behind.order.max(egui::Order::Middle);
    let layer = egui::LayerId::new(order, backdrop_id());
    let state = egui::AreaState {
        pivot_pos: Some(window.min),
        size: Some(window.size()),
        ..Default::default()
    };
    ctx.memory_mut(|memory| {
        memory.areas_mut().set_state(layer, state);
        if order == behind.order {
            // A dialog and a menu are in the same order, where a click on the dialog would move it to
            // the top.
            for above in [layer, egui::LayerId::new(order, menu)] {
                memory.areas_mut().set_sublayer(behind, above);
            }
        }
        memory.set_modal_layer(layer);
    });
    let ui = egui::UiBuilder::new().layer_id(layer).max_rect(window);
    let sense = egui::Sense::CLICK | egui::Sense::DRAG;
    egui::Ui::new(ctx.clone(), backdrop_id().with("ui"), ui).interact(window, backdrop_id(), sense);
}

/// Which of a pair's two files the entries under it are for.
fn heading(ui: &mut egui::Ui, text: &str) {
    // On one line, since this menu's layout would stretch the letters of a wrapped one apart.
    let label = egui::Label::new(egui::RichText::new(text).weak()).extend();
    egui::Frame::NONE
        .inner_margin(PADDING)
        .show(ui, |ui| ui.add(label));
}

/// The entries for `file`. Gives the one that was picked.
fn entries(ui: &mut egui::Ui, file: &Path) -> Option<Entry> {
    let name = display_name(file);
    let mut picked = None;
    for (entry, label) in ENTRIES {
        let button = ui.button(label);
        look::name_for_readers(&button, format!("{label}: {name}"));
        if button.gained_focus() {
            // It can be out of view in a short window.
            button.scroll_to_me(None);
        }
        if button.clicked() {
            picked = Some(entry);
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
