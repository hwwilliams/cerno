//! The buttons at the right end of the top bar (#309). Each one does what a key does, and shows that
//! key under the mouse.

use eframe::egui;

use crate::browse::Layout;
use crate::{key_list, look};

/// A button of the top bar.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Tool {
    Layout(Layout),
    /// Side by side.
    Compare,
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
    &[
        (Tool::Compare, "Side by side", "S"),
        (Tool::FullView, "Full view", "Enter"),
    ],
    &[
        (Tool::Crop, "Crop", "C"),
        (Tool::Border, "Border", "B"),
        (Tool::Export, "Export", "E"),
    ],
    &[(Tool::Settings, "Settings", ","), (Tool::Keys, "Keys", "?")],
];

/// What the window shows, for the buttons to match.
#[derive(Clone, Copy)]
pub struct State {
    /// The layout in use, whose button is lit.
    pub layout: Layout,
    /// Those that need a folder are off without one, as their keys do nothing then.
    pub has_folder: bool,
    /// Crop or Border, while its mode is on. It's lit, and those whose keys do nothing or something else
    /// then are off.
    pub editing: Option<Tool>,
    /// Side by side is on, and its button is lit.
    pub comparing: bool,
}

/// The space between two groups, and at each end of a button's name.
#[derive(Clone, Copy)]
pub struct Spacing {
    group_gap: f32,
    padding: f32,
}

/// The spacings, from the roomiest to the one for the narrowest window. The buttons stand closer together
/// in a narrow window, so the folder's path keeps some room.
const SPACINGS: [Spacing; 3] = [
    Spacing {
        group_gap: 18.0,
        padding: 9.0,
    },
    Spacing {
        group_gap: 12.0,
        padding: 6.0,
    },
    Spacing {
        group_gap: 8.0,
        padding: 4.0,
    },
];

/// The least room that the buttons leave the path, unless they stand as close as they can.
const PATH_MIN: f32 = 120.0;

/// The spacing for buttons that share the rest of `ui`'s width with the path.
pub fn spacing(ui: &egui::Ui) -> Spacing {
    let has_room = |spacing: &Spacing| ui.available_width() - width(ui, *spacing) >= PATH_MIN;
    let last = SPACINGS[SPACINGS.len() - 1];
    SPACINGS.into_iter().find(has_room).unwrap_or(last)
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

/// Adds the buttons to `ui`, from left to right. Gives the one clicked. Where `ui` has no room for them
/// all, as when egui's zoom makes everything bigger, they scroll sideways.
pub fn show(ui: &mut egui::Ui, spacing: Spacing, state: State) -> Option<Tool> {
    // So a mouse wheel scrolls them too.
    ui.style_mut().always_scroll_the_only_direction = true;
    let scroll = egui::ScrollArea::horizontal().id_salt("tools");
    let show = |ui: &mut egui::Ui| buttons(ui, spacing, state);
    scroll.show(ui, show).inner
}

fn buttons(ui: &mut egui::Ui, spacing: Spacing, state: State) -> Option<Tool> {
    let State {
        layout,
        has_folder,
        editing,
        comparing,
    } = state;
    let mut clicked = None;
    let is_on = |tool| match tool {
        Tool::Layout(_) => editing.is_none(),
        Tool::Compare | Tool::FullView => has_folder && editing.is_none(),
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
            _ if editing == Some(tool) || comparing && tool == Tool::Compare => {
                egui::Button::selectable(true, name).fill(look::LIT)
            }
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
