//! The buttons at the right end of the top bar (#309). Each one does what a key does, and shows that
//! key under the mouse.

use eframe::egui;

use crate::browse::Layout;
use crate::{key_list, look};

/// A button of the top bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Layout(Layout),
    FullView,
    Crop,
    Export,
    Settings,
    Keys,
}

/// A button's tool, its name, and the key that does the same, as the key list writes it.
type Button = (Tool, &'static str, &'static str);

/// The two layouts share an outline, since one of them is always in use.
const LAYOUTS: [Button; 2] = [
    (Tool::Layout(Layout::Strip), "Strip", "G"),
    (Tool::Layout(Layout::Grid), "Grid", "G"),
];

/// The other buttons, in groups with more space between them.
const GROUPS: [&[Button]; 3] = [
    &[(Tool::FullView, "Full view", "Enter")],
    &[(Tool::Crop, "Crop", "C"), (Tool::Export, "Export", "E")],
    &[(Tool::Settings, "Settings", ","), (Tool::Keys, "Keys", "?")],
];

/// The space between two groups, and at each end of a button's name.
const GROUP_GAP: f32 = 18.0;
const PADDING: f32 = 9.0;

/// How high the top bar's buttons are, and the layouts' outline.
pub const HEIGHT: f32 = 28.0;

/// The space between the layouts' outline and the buttons in it.
const OUTLINE_GAP: f32 = 2.0;

/// How wide the buttons are together.
pub fn width(ui: &egui::Ui) -> f32 {
    let buttons = |buttons: &[Button]| -> f32 {
        let text = |name| look::text_width(ui, name, egui::TextStyle::Button);
        buttons
            .iter()
            .map(|(_, name, _)| text(*name) + 2.0 * PADDING)
            .sum()
    };
    let groups: f32 = GROUPS.iter().map(|group| GROUP_GAP + buttons(group)).sum();
    2.0 * OUTLINE_GAP + buttons(&LAYOUTS) + groups
}

/// Adds the buttons to `ui`, from left to right, with that of the `layout` in use lit. Gives the one
/// clicked. Those that need a folder are off with none open, as their keys do nothing then. In crop mode,
/// Crop is lit, and those whose keys do something else then are off. Where `ui` has no room for them all,
/// as when egui's zoom makes everything bigger, they scroll sideways.
pub fn show(
    ui: &mut egui::Ui,
    layout: Layout,
    has_folder: bool,
    is_cropping: bool,
) -> Option<Tool> {
    // So a mouse wheel scrolls them too.
    ui.style_mut().always_scroll_the_only_direction = true;
    let scroll = egui::ScrollArea::horizontal().id_salt("tools");
    let show = |ui: &mut egui::Ui| buttons(ui, layout, has_folder, is_cropping);
    scroll.show(ui, show).inner
}

fn buttons(ui: &mut egui::Ui, layout: Layout, has_folder: bool, is_cropping: bool) -> Option<Tool> {
    let mut clicked = None;
    let is_on = |tool| match tool {
        Tool::Layout(_) => !is_cropping,
        Tool::FullView => has_folder && !is_cropping,
        Tool::Crop | Tool::Export => has_folder,
        Tool::Settings | Tool::Keys => true,
    };
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.spacing_mut().button_padding.x = PADDING;
    let mut add = |ui: &mut egui::Ui, (tool, name, key): Button| {
        let button = match tool {
            Tool::Layout(this) if this == layout => {
                egui::Button::selectable(true, name).fill(look::LIT)
            }
            Tool::Layout(_) => egui::Button::selectable(false, name),
            Tool::Crop if is_cropping => egui::Button::selectable(true, name).fill(look::LIT),
            _ => egui::Button::new(name).frame_when_inactive(false),
        };
        let response = ui.add_enabled(is_on(tool), button);
        let show_key = |ui: &mut egui::Ui| key_list::show_cap(ui, key);
        let response = response
            .on_hover_ui(show_key)
            .on_disabled_hover_ui(show_key);
        if response.gained_focus() {
            // It can be out of view in a window too narrow for all of them.
            response.scroll_to_me(None);
        }
        if response.clicked() {
            clicked = Some(tool);
        }
    };
    egui::Frame::NONE
        .stroke(egui::Stroke::new(1.0, look::EDGE))
        .corner_radius(5.0)
        .inner_margin(OUTLINE_GAP - 1.0)
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = HEIGHT - 2.0 * OUTLINE_GAP;
            for button in LAYOUTS {
                add(ui, button);
            }
        });
    for group in GROUPS {
        ui.add_space(GROUP_GAP);
        for &button in group {
            add(ui, button);
        }
    }
    clicked
}
