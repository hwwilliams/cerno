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
    Border,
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
    &[
        (Tool::Crop, "Crop", "C"),
        (Tool::Border, "Border", "B"),
        (Tool::Export, "Export", "E"),
    ],
    &[(Tool::Settings, "Settings", ","), (Tool::Keys, "Keys", "?")],
];

/// The space between two groups, and at each end of a button's name.
#[derive(Clone, Copy)]
pub struct Spacing {
    group_gap: f32,
    padding: f32,
}

const ROOMY: Spacing = Spacing {
    group_gap: 18.0,
    padding: 9.0,
};

/// In a narrow window, so the folder's path keeps some room.
const TIGHT: Spacing = Spacing {
    group_gap: 12.0,
    padding: 6.0,
};

/// The least room that the roomy buttons leave the path.
const PATH_MIN: f32 = 150.0;

/// The spacing for buttons that share the rest of `ui`'s width with the path.
pub fn spacing(ui: &egui::Ui) -> Spacing {
    if ui.available_width() - width(ui, ROOMY) < PATH_MIN {
        TIGHT
    } else {
        ROOMY
    }
}

/// How high the top bar's buttons are, and the layouts' outline.
pub const HEIGHT: f32 = 28.0;

/// The space between the layouts' outline and the buttons in it.
const OUTLINE_GAP: f32 = 2.0;

/// How wide the buttons are together, with this `spacing`.
pub fn width(ui: &egui::Ui, spacing: Spacing) -> f32 {
    let Spacing { group_gap, padding } = spacing;
    let buttons = |buttons: &[Button]| -> f32 {
        let text = |name| look::text_width(ui, name, egui::TextStyle::Button);
        buttons
            .iter()
            .map(|(_, name, _)| text(*name) + 2.0 * padding)
            .sum()
    };
    let groups: f32 = GROUPS.iter().map(|group| group_gap + buttons(group)).sum();
    2.0 * OUTLINE_GAP + buttons(&LAYOUTS) + groups
}

/// Adds the buttons to `ui`, from left to right, with that of the `layout` in use lit. Gives the one
/// clicked. Those that need a folder are off with none open, as their keys do nothing then. While
/// `editing` with Crop or Border, that one is lit, and those whose keys do nothing or something else then
/// are off. Where `ui` has no room for them all, as when egui's zoom makes everything bigger, they scroll
/// sideways.
pub fn show(
    ui: &mut egui::Ui,
    spacing: Spacing,
    layout: Layout,
    has_folder: bool,
    editing: Option<Tool>,
) -> Option<Tool> {
    // So a mouse wheel scrolls them too.
    ui.style_mut().always_scroll_the_only_direction = true;
    let scroll = egui::ScrollArea::horizontal().id_salt("tools");
    let show = |ui: &mut egui::Ui| buttons(ui, spacing, layout, has_folder, editing);
    scroll.show(ui, show).inner
}

fn buttons(
    ui: &mut egui::Ui,
    spacing: Spacing,
    layout: Layout,
    has_folder: bool,
    editing: Option<Tool>,
) -> Option<Tool> {
    let mut clicked = None;
    let is_on = |tool| match tool {
        Tool::Layout(_) => editing.is_none(),
        Tool::FullView => has_folder && editing.is_none(),
        Tool::Crop | Tool::Border => has_folder && editing.is_none_or(|now| now == tool),
        Tool::Export => has_folder,
        Tool::Settings | Tool::Keys => true,
    };
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.spacing_mut().button_padding.x = spacing.padding;
    let mut add = |ui: &mut egui::Ui, (tool, name, key): Button| {
        let button = match tool {
            Tool::Layout(this) if this == layout => {
                egui::Button::selectable(true, name).fill(look::LIT)
            }
            Tool::Layout(_) => egui::Button::selectable(false, name),
            _ if editing == Some(tool) => egui::Button::selectable(true, name).fill(look::LIT),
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
        ui.add_space(spacing.group_gap);
        for &button in group {
            add(ui, button);
        }
    }
    clicked
}
