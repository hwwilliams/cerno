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
    Export,
    Settings,
    Keys,
}

/// The two layouts share an outline, since one of them is always in use.
const LAYOUTS: [Tool; 2] = [Tool::Layout(Layout::Strip), Tool::Layout(Layout::Grid)];

/// The other buttons, in groups with more space between them.
const GROUPS: [&[Tool]; 3] = [
    &[Tool::FullView],
    &[Tool::Export],
    &[Tool::Settings, Tool::Keys],
];

/// The space between two groups, and at each end of a button's name.
const GROUP_GAP: f32 = 18.0;
const PADDING: f32 = 9.0;

/// How high the top bar's buttons are, and the layouts' outline.
pub const HEIGHT: f32 = 28.0;

/// The space between the layouts' outline and the buttons in it.
const OUTLINE_GAP: f32 = 2.0;

impl Tool {
    fn name(self) -> &'static str {
        match self {
            Tool::Layout(Layout::Strip) => "Strip",
            Tool::Layout(Layout::Grid) => "Grid",
            Tool::FullView => "Full view",
            Tool::Export => "Export",
            Tool::Settings => "Settings",
            Tool::Keys => "Keys",
        }
    }

    /// The key that does the same, as the key list writes it.
    fn key(self) -> &'static str {
        match self {
            Tool::Layout(_) => "G",
            Tool::FullView => "Enter",
            Tool::Export => "E",
            Tool::Settings => ",",
            Tool::Keys => "?",
        }
    }
}

/// How wide the buttons are together.
pub fn width(ui: &egui::Ui) -> f32 {
    let buttons = |tools: &[Tool]| -> f32 {
        let widths = tools
            .iter()
            .map(|tool| look::text_width(ui, tool.name(), egui::TextStyle::Button) + 2.0 * PADDING);
        widths.sum()
    };
    let groups: f32 = GROUPS.iter().map(|group| GROUP_GAP + buttons(group)).sum();
    2.0 * OUTLINE_GAP + buttons(&LAYOUTS) + groups
}

/// Adds the buttons to `ui`, from left to right, with that of the `layout` in use lit. Gives the one
/// clicked. Export is off with no folder open, as its key does nothing then.
pub fn show(ui: &mut egui::Ui, layout: Layout, has_folder: bool) -> Option<Tool> {
    let mut clicked = None;
    ui.spacing_mut().item_spacing.x = 0.0;
    ui.spacing_mut().button_padding.x = PADDING;
    let mut add = |ui: &mut egui::Ui, tool: Tool| {
        let button = egui::Button::new(tool.name());
        let button = match tool {
            Tool::Layout(this) if this == layout => button.selected(true).fill(look::LIT),
            Tool::Layout(_) => button.selected(false).frame_when_inactive(false),
            _ => button.frame_when_inactive(false),
        };
        let response = ui.add_enabled(tool != Tool::Export || has_folder, button);
        let response = response.on_hover_ui(|ui| key_list::show_cap(ui, tool.key()));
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
            for tool in LAYOUTS {
                add(ui, tool);
            }
        });
    for group in GROUPS {
        ui.add_space(GROUP_GAP);
        for &tool in group {
            add(ui, tool);
        }
    }
    clicked
}
