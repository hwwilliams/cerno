//! Border mode (D-56): the border that the current photo is given, and the border bar under it that sets
//! it. Nothing in the bar opens over the photo (D-113), so it has buttons where a menu would do.

use std::path::{Path, PathBuf};

use cerno_core::border::{colour_from_text, colour_text};
use cerno_core::{Border, BorderLayout, BorderShape, BorderText};
use eframe::egui;
use eframe::egui::ecolor::{Hsva, HsvaGamma};

use crate::border_preview::Preview;
use crate::{key_list, look, marks};

/// The space around the photo and its border, so a border as dark as the view still has an outside.
pub const AROUND: f32 = 12.0;

/// The space in the border bar: around it, between its rows, and between its groups.
const BAR_MARGIN: f32 = 12.0;
const ROW_GAP: f32 = 8.0;
const GROUP_GAP: f32 = 24.0;

/// The most of the view's height that the bar takes. Its settings scroll in a window too small for them.
const MOST_BAR: f32 = 0.6;

const SLIDER_WIDTH: f32 = 140.0;
/// Room for `#ffffff` in the typeface's widest digits.
const CODE_WIDTH: f32 = 84.0;
/// The side of the square of colour on a button.
const SWATCH: f32 = 12.0;

const WHITE: [u8; 3] = [255; 3];
const BLACK: [u8; 3] = [0; 3];

const SAVE: &str = "Save";
const CANCEL: &str = "Cancel";
const REMOVE: &str = "Remove border";

/// The widest border, in percent of the photo's long side, and the slider's step (D-57).
const MOST_WIDTH: f64 = 12.0;
const WIDTH_STEP: f64 = 0.5;

/// The shot details that a border can show, by the names of their buttons.
type TextField = fn(&mut BorderText) -> &mut bool;
const TEXTS: [(&str, TextField); 7] = [
    ("Camera", |text| &mut text.camera),
    ("Exposure", |text| &mut text.exposure),
    ("Recipe name", |text| &mut text.recipe_name),
    ("Film", |text| &mut text.film),
    (RECIPE_SETTINGS, |text| &mut text.recipe_settings),
    ("Date", |text| &mut text.date),
    ("File name", |text| &mut text.file_name),
];
const RECIPE_SETTINGS: &str = "Recipe settings";

fn shape_name(shape: BorderShape) -> &'static str {
    match shape {
        BorderShape::Even => "Even",
        BorderShape::Square => "1:1",
        BorderShape::FourByFive => "4:5",
        BorderShape::ThreeByFour => "3:4",
    }
}

fn layout_name(layout: BorderLayout) -> &'static str {
    match layout {
        BorderLayout::Tiers => "Tiers",
        BorderLayout::TwoColumns => "Two columns",
        BorderLayout::RecipeCard => "Recipe card",
        BorderLayout::BottomBar => "Bottom bar",
    }
}

/// What the buttons at the end of the border bar do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BarButton {
    Save,
    Cancel,
    Remove,
}

/// The sliders for any colour, and the text of its code.
struct Picker {
    /// The hue, the saturation and the brightness, each from 0 to 1. They're kept beside the colour, since a
    /// grey has no hue to go back to.
    levels: [f32; 3],
    code: String,
}

impl Picker {
    fn new(colour: [u8; 3]) -> Picker {
        let mut picker = Picker {
            levels: [0.0; 3],
            code: String::new(),
        };
        picker.take(colour);
        picker
    }

    fn take(&mut self, colour: [u8; 3]) {
        self.turn_to(colour);
        self.code = colour_text(colour);
    }

    /// Moves the sliders to `colour`, unless they're there. What the colour doesn't say stays as it was.
    fn turn_to(&mut self, colour: [u8; 3]) {
        if self.colour() != colour {
            let HsvaGamma { h, s, v, .. } = Hsva::from_srgb(colour).into();
            let [hue, saturation, _] = self.levels;
            self.levels = match (s > 0.0, v > 0.0) {
                (true, _) => [h, s, v],
                (false, true) => [hue, 0.0, v],
                (false, false) => [hue, saturation, 0.0],
            };
        }
    }

    fn colour(&self) -> [u8; 3] {
        colour_at(self.levels)
    }
}

fn colour_at([h, s, v]: [f32; 3]) -> [u8; 3] {
    Hsva::from(HsvaGamma { h, s, v, a: 1.0 }).to_srgb()
}

/// Border mode on one photo.
pub struct BorderMode {
    /// The photo, by the path of its files without the extension.
    base: PathBuf,
    border: Border,
    /// The border that the mode opened with, or took in since. One that differs was changed by the user.
    opened: Border,
    /// The saved border, as last seen.
    saved: Option<Border>,
    /// None while the colour picker is closed.
    picker: Option<Picker>,
    pub preview: Preview,
    /// The control of the settings that had the keyboard focus when the bar was last drawn.
    focus: Option<Part>,
    /// Where the border bar is in the window's height, for a message to show over it. None until it's drawn.
    pub bar_at: Option<egui::Rangef>,
}

impl BorderMode {
    /// Border mode on the photo of the row with this key. It opens with the `saved` border, or else with a
    /// `new` one.
    pub fn new(key: &Path, saved: Option<Border>, new: Border) -> BorderMode {
        let border = saved.unwrap_or(new);
        BorderMode {
            base: marks::base(key),
            border,
            opened: border,
            saved,
            picker: None,
            preview: Preview::default(),
            focus: None,
            bar_at: None,
        }
    }

    /// Whether it's on the photo of the row with this key. The key changes when the photo gets or loses
    /// its JPEG.
    pub fn is_on(&self, key: &Path) -> bool {
        self.base == marks::base(key)
    }

    pub fn border(&self) -> Border {
        self.border
    }

    /// Whether a slider of the bar has the keyboard focus. It has no use for Enter.
    pub fn is_on_slider(&self) -> bool {
        matches!(self.focus, Some(Part::Width | Part::Level(_)))
    }

    /// Whether the text field for the colour had the keyboard focus. egui takes the focus from it as Esc is
    /// pressed, before anything else hears of the key.
    pub fn was_typing(&self) -> bool {
        self.focus == Some(Part::Code)
    }

    /// Takes in the border that's `saved` now. A border that the user hasn't changed follows a change that
    /// another app made to it, so that saving it can't bring the old one back.
    pub fn take_saved(&mut self, saved: Option<Border>) {
        if saved == self.saved {
            return;
        }
        self.saved = saved;
        if let Some(saved) = saved.filter(|_| self.border == self.opened) {
            self.opened = saved;
            self.set_colour(saved.colour);
            self.border = saved;
        }
    }

    fn set_colour(&mut self, colour: [u8; 3]) {
        self.border.colour = colour;
        if let Some(picker) = &mut self.picker {
            picker.take(colour);
        }
    }

    fn set_width(&mut self, percent: f64) {
        let Border {
            colour,
            shape,
            layout,
            text,
            ..
        } = self.border;
        if let Some(border) = Border::new(colour, percent / 100.0, shape, layout, text) {
            self.border = border;
        }
    }

    /// The width in percent, without the digits that only a calculation adds.
    fn percent(&self) -> f64 {
        (self.border.width() * 1e4).round() / 1e2
    }

    fn width_title(&self) -> String {
        format!("Width: {}%", self.percent())
    }

    /// Splits `whole` into the space for the photo and the border bar's, which is under it. The bar's comes
    /// with its margin and without it. `photos` is how many Save goes to.
    pub fn split(
        &self,
        ui: &egui::Ui,
        whole: egui::Rect,
        photos: usize,
    ) -> (egui::Rect, egui::Rect, egui::Rect) {
        let size = (whole.size() - egui::Vec2::splat(2.0 * BAR_MARGIN)).max(egui::Vec2::ZERO);
        let most = (whole.height() * MOST_BAR - 2.0 * BAR_MARGIN).max(0.0);
        let height = Lines::new(self, ui, egui::vec2(size.x, most), photos)
            .height()
            .min(most);
        let top = (whole.bottom() - height - 2.0 * BAR_MARGIN).max(whole.top());
        let (photo, bar) = whole.split_top_bottom_at_y(top);
        (photo, bar, bar.shrink(BAR_MARGIN))
    }

    /// Draws the border bar in `ui`, and changes the border as its controls say. Remove border is there when
    /// `has_saved` says that the photo has a saved border. `photos` is how many Save goes to. Gives the
    /// button pressed at its end.
    pub fn bar(&mut self, ui: &mut egui::Ui, has_saved: bool, photos: usize) -> Option<BarButton> {
        let bar = ui.available_rect_before_wrap();
        let lines = Lines::new(self, ui, bar.size(), photos);
        let mut pressed = None;
        self.focus = None;
        let bottom = bar.bottom() - lines.actions_height;
        let above = bar.with_max_y(bottom - lines.gap());
        ui.scope_builder(egui::UiBuilder::new().max_rect(above), |ui| {
            let area = egui::ScrollArea::vertical().id_salt("border settings");
            area.show(ui, |ui| {
                let size = egui::vec2(ui.available_width(), lines.settings_height);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let mut title = None;
                for (part, at) in &lines.settings {
                    let at = at.translate(rect.min.to_vec2());
                    title = self.setting(ui, *part, at, title);
                }
                if lines.actions_height == 0.0 {
                    pressed = actions(ui, &lines.actions, rect.min, has_saved, photos);
                }
            });
        });
        if lines.actions_height > 0.0 {
            let at = egui::pos2(bar.left(), bottom);
            pressed = actions(ui, &lines.actions, at, has_saved, photos);
        }
        pressed
    }

    /// Adds one part of the settings at `at`. `title` is the title before it, which names a slider for screen
    /// readers. Gives this part's id when it's a title.
    fn setting(
        &mut self,
        ui: &mut egui::Ui,
        part: Part,
        at: egui::Rect,
        title: Option<egui::Id>,
    ) -> Option<egui::Id> {
        let mut ui = child(ui, part, at);
        let ui = &mut ui;
        let response = match part {
            Part::Title(name) => return Some(ui.label(name).id),
            Part::WidthTitle => return Some(ui.label(self.width_title()).id),
            Part::White => self.colour_button(ui, "White", WHITE),
            Part::Black => self.colour_button(ui, "Black", BLACK),
            Part::Other => {
                let colour = self.border.colour;
                let is_lit = ![WHITE, BLACK].contains(&colour);
                let button = swatch_button(ui, OTHER, is_lit.then_some(colour), is_lit);
                if button.clicked() {
                    self.picker = match self.picker {
                        Some(_) => None,
                        None => Some(Picker::new(colour)),
                    };
                }
                button
            }
            Part::Level(which) => {
                let Some(picker) = &mut self.picker else {
                    return None;
                };
                let slider = level_slider(ui, &mut picker.levels, which);
                if slider.changed() {
                    let colour = picker.colour();
                    picker.code = colour_text(colour);
                    self.border.colour = colour;
                }
                slider
            }
            Part::Code => {
                let Some(picker) = &mut self.picker else {
                    return None;
                };
                let field = egui::TextEdit::singleline(&mut picker.code)
                    .char_limit(7)
                    .desired_width(f32::INFINITY);
                let field = look::text_box(ui, field);
                let typed = picker.code.trim();
                let typed = format!("#{}", typed.strip_prefix('#').unwrap_or(typed));
                if field.changed()
                    && let Some(colour) = colour_from_text(&typed)
                {
                    // The code stays as the user types it.
                    picker.turn_to(colour);
                    self.border.colour = colour;
                }
                if field.lost_focus() {
                    self.set_colour(self.border.colour);
                }
                field
            }
            Part::Width => {
                let mut percent = self.percent();
                ui.spacing_mut().slider_width = at.width();
                let slider = egui::Slider::new(&mut percent, 0.0..=MOST_WIDTH)
                    .step_by(WIDTH_STEP)
                    // Otherwise a saved width that's between two steps would change by itself.
                    .clamping(egui::SliderClamping::Edits)
                    .show_value(false);
                let slider = look::slider(ui, slider);
                if slider.changed() {
                    self.set_width(percent);
                }
                slider
            }
            Part::Shape(i) => {
                let shape = BorderShape::ALL[i];
                let button = chip(ui, shape_name(shape), self.border.shape == shape);
                if button.clicked() {
                    self.border.shape = shape;
                }
                button
            }
            Part::Layout(i) => {
                let layout = BorderLayout::ALL[i];
                let button = chip(ui, layout_name(layout), self.border.layout == layout);
                if button.clicked() {
                    self.border.layout = layout;
                }
                button
            }
            Part::Text(i) => {
                let (name, field) = TEXTS[i];
                let on = field(&mut self.border.text);
                // Bottom bar leaves the recipe settings out (D-63). They're back in the other layouts.
                let has_room =
                    self.border.layout != BorderLayout::BottomBar || name != RECIPE_SETTINGS;
                let button = ui.add_enabled_ui(has_room, |ui| chip(ui, name, *on && has_room));
                if button.inner.clicked() {
                    *on = !*on;
                }
                (button.inner)
                    .on_disabled_hover_text("Recipe settings don't fit in the bottom bar.")
            }
            Part::Action(_) => return None,
        };
        if let Some(title) = title
            && matches!(part, Part::Width | Part::Level(_) | Part::Code)
        {
            response.clone().labelled_by(title);
        }
        if response.has_focus() {
            self.focus = Some(part);
        }
        show_focused(&response);
        None
    }

    fn colour_button(&mut self, ui: &mut egui::Ui, name: &str, colour: [u8; 3]) -> egui::Response {
        let button = swatch_button(ui, name, Some(colour), self.border.colour == colour);
        if button.clicked() {
            self.set_colour(colour);
        }
        button
    }
}

/// The button that opens and closes the colour picker.
const OTHER: &str = "Other colour";

/// The names of the picker's sliders.
const LEVELS: [&str; 3] = ["Hue", "Saturation", "Brightness"];

/// A part of the border bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Title(&'static str),
    WidthTitle,
    White,
    Black,
    Other,
    /// A slider of the colour picker.
    Level(usize),
    /// The colour's code as text.
    Code,
    Width,
    Shape(usize),
    Layout(usize),
    Text(usize),
    Action(BarButton),
}

/// A `Ui` for one part of the bar. Its id comes from the part, so the focus stays on a control when others
/// come or go before it.
fn child(ui: &mut egui::Ui, part: Part, at: egui::Rect) -> egui::Ui {
    let layout = match part {
        Part::Title(_) | Part::WidthTitle => egui::Layout::left_to_right(egui::Align::Center),
        _ => egui::Layout::centered_and_justified(egui::Direction::TopDown),
    };
    let id = egui::Id::unique(("border bar", part));
    ui.new_child(
        egui::UiBuilder::new()
            .scope_id(id)
            .max_rect(at)
            .layout(layout),
    )
}

/// Scrolls to a control that the focus came to with Tab.
fn show_focused(control: &egui::Response) {
    if control.gained_focus() {
        control.scroll_to_me(None);
    }
}

/// A button for one of a few choices, lit while it's on.
fn chip(ui: &mut egui::Ui, name: &str, is_lit: bool) -> egui::Response {
    ui.add(look::lit(egui::Button::selectable(is_lit, name), is_lit))
}

/// A button for a colour, with a square of it before its name. Without a colour, the square has every hue.
fn swatch_button(
    ui: &mut egui::Ui,
    name: &str,
    colour: Option<[u8; 3]>,
    is_lit: bool,
) -> egui::Response {
    let id = egui::IdSalt::new("swatch");
    let swatch = egui::Atom::custom(id, egui::Vec2::splat(SWATCH));
    let button = egui::Button::selectable(is_lit, (swatch, name));
    let button = look::lit(button, is_lit).atom_ui(ui);
    if let Some(rect) = button.rect(id) {
        ui.painter().add(match colour {
            Some(colour) => blend(rect, |_| colour),
            None => blend(rect, |hue| colour_at([hue, 1.0, 1.0])),
        });
        let edge = egui::Stroke::new(1.0, look::EDGE);
        ui.painter()
            .rect_stroke(rect, 2.0, edge, egui::StrokeKind::Outside);
    }
    button.response
}

/// `rect` in the colours that `at` gives, from 0 at its left to 1 at its right.
fn blend(rect: egui::Rect, at: impl Fn(f32) -> [u8; 3]) -> egui::Mesh {
    const STEPS: u16 = 24;
    let mut mesh = egui::Mesh::default();
    for step in 0..=STEPS {
        let part = f32::from(step) / f32::from(STEPS);
        let [red, green, blue] = at(part);
        let colour = egui::Color32::from_rgb(red, green, blue);
        let x = egui::lerp(rect.x_range(), part);
        mesh.colored_vertex(egui::pos2(x, rect.top()), colour);
        mesh.colored_vertex(egui::pos2(x, rect.bottom()), colour);
        if step > 0 {
            let next = 2 * u32::from(step);
            mesh.add_triangle(next - 2, next - 1, next);
            mesh.add_triangle(next - 1, next, next + 1);
        }
    }
    mesh
}

/// The picker's slider for one of its `levels`, over the colours that it goes through.
fn level_slider(ui: &mut egui::Ui, levels: &mut [f32; 3], which: usize) -> egui::Response {
    let across = ui.max_rect();
    let rail = across.shrink2(egui::vec2(6.0, (across.height() - 8.0) / 2.0));
    let now = *levels;
    ui.painter().add(blend(rail, |part| {
        // Every hue at its brightest, since a grey has the same colour at each.
        let mut there = if which == 0 { [0.0, 1.0, 1.0] } else { now };
        there[which] = part;
        colour_at(there)
    }));
    let spacing = ui.spacing_mut();
    spacing.slider_width = across.width();
    spacing.slider_rail_height = 0.0;
    // As the user reads them.
    let most = if which == 0 { 360.0 } else { 100.0 };
    let mut shown = levels[which] * most;
    let slider = egui::Slider::new(&mut shown, 0.0..=most)
        .step_by(1.0)
        .clamping(egui::SliderClamping::Edits)
        .show_value(false);
    let slider = look::slider(ui, slider);
    if slider.changed() {
        levels[which] = shown / most;
        let [_, saturation, brightness] = levels;
        // White, greys and black look the same in every hue. So a hue picked for one gives it a colour.
        if which == 0 && *saturation == 0.0 {
            *saturation = 1.0;
        }
        if which == 0 && *brightness == 0.0 {
            *brightness = 1.0;
        }
    }
    slider
}

fn save_text(photos: usize) -> String {
    if photos > 1 {
        format!("{SAVE} to {photos} photos")
    } else {
        SAVE.to_owned()
    }
}

/// Adds the buttons at the bar's end, from `origin`. Gives the one pressed.
fn actions(
    ui: &mut egui::Ui,
    parts: &[(Part, egui::Rect)],
    origin: egui::Pos2,
    has_saved: bool,
    photos: usize,
) -> Option<BarButton> {
    let save = save_text(photos);
    let mut pressed = None;
    for (part, at) in parts {
        let Part::Action(does) = *part else {
            continue;
        };
        let (button, key) = match does {
            BarButton::Remove if !has_saved => continue,
            BarButton::Remove => (egui::Button::new(REMOVE), "Backspace"),
            BarButton::Cancel => (egui::Button::new(CANCEL), "Esc"),
            BarButton::Save => (look::finish_button(&save), "Enter"),
        };
        let button = child(ui, *part, at.translate(origin.to_vec2())).add(button);
        show_focused(&button);
        let button = button.on_hover_ui(|ui| key_list::show_cap(ui, key));
        if button.clicked() {
            pressed = Some(does);
        }
    }
    pressed
}

/// Where the parts of the border bar go, for its width.
struct Lines {
    /// Each part from the top left of the settings, in the order that Tab goes through them.
    settings: Vec<(Part, egui::Rect)>,
    settings_height: f32,
    /// The buttons at the end. They're in the settings' last row when they fit there and the settings don't
    /// scroll. Otherwise they have
    /// rows of their own under it, which stay in view when the settings scroll.
    actions: Vec<(Part, egui::Rect)>,
    /// The height of those rows, or 0.
    actions_height: f32,
}

impl Lines {
    /// The lines for a bar as wide as `room`, and at most as high.
    fn new(mode: &BorderMode, ui: &egui::Ui, room: egui::Vec2, photos: usize) -> Lines {
        let width = room.x;
        let gap = ui.spacing().item_spacing.x;
        let text = |name: &str| look::text_width(ui, name, egui::TextStyle::Body).ceil();
        let button = |name: &str| look::button_width(ui, name).ceil();
        let swatch = |name: &str| button(name) + SWATCH + ui.spacing().icon_spacing;
        let title = |name: &'static str| (Part::Title(name), text(name));

        let mut groups = Vec::new();
        if mode.picker.is_some() {
            // Each slider stays beside its name.
            for (i, name) in LEVELS.into_iter().enumerate() {
                groups.push(vec![title(name), (Part::Level(i), SLIDER_WIDTH)]);
            }
            groups.push(vec![title("Code"), (Part::Code, CODE_WIDTH)]);
        }
        let of_picker = groups.len();
        // As wide as any step's, so the slider stays where it is.
        let width_title = text("Width: 10.5%").max(text(&mode.width_title()));
        groups.push(vec![
            title("Colour"),
            (Part::White, swatch("White")),
            (Part::Black, swatch("Black")),
            (Part::Other, swatch(OTHER)),
        ]);
        groups.push(vec![
            (Part::WidthTitle, width_title),
            (Part::Width, SLIDER_WIDTH),
        ]);
        let shapes = BorderShape::ALL.into_iter().enumerate();
        let shapes = shapes.map(|(i, one)| (Part::Shape(i), button(shape_name(one))));
        groups.push(std::iter::once(title("Shape")).chain(shapes).collect());
        let layouts = BorderLayout::ALL.into_iter().enumerate();
        let layouts = layouts.map(|(i, one)| (Part::Layout(i), button(layout_name(one))));
        groups.push(std::iter::once(title("Layout")).chain(layouts).collect());
        let texts = TEXTS.into_iter().enumerate();
        let texts = texts.map(|(i, (name, _))| (Part::Text(i), button(name)));
        groups.push(std::iter::once(title("Text")).chain(texts).collect());

        let mut flow = Flow {
            width,
            gap,
            row: look::button_height(ui).ceil(),
            at: egui::Pos2::ZERO,
        };
        let mut settings = Vec::new();
        // The picker comes at the top. The bar grows upward for it, so the button that opened it stays under
        // the mouse.
        for (i, group) in groups.iter().enumerate() {
            if i == of_picker && of_picker > 0 {
                flow.next_row();
            }
            flow.group(group, &mut settings);
        }
        // Tab goes to the picker from the button that opens it.
        let first = groups[..of_picker].iter().map(Vec::len).sum::<usize>();
        settings[..first + groups[of_picker].len()].rotate_left(first);

        // Room for Remove border stays when it's not there, so the photo stays where it is.
        let save = look::button_width(ui, look::bold_text(&save_text(photos))).ceil();
        let ends = [
            (Part::Action(BarButton::Remove), button(REMOVE)),
            (Part::Action(BarButton::Cancel), button(CANCEL)),
            (Part::Action(BarButton::Save), save),
        ];
        let settings_height = flow.at.y + flow.row;
        // Not where the settings scroll. The bar is as high as they are otherwise, but for rounding.
        let is_beside = flow.at.x + GROUP_GAP + flow.width_of(&ends) <= width
            && settings_height <= room.y + 0.5;
        let mut actions = Vec::new();
        let mut own = Flow {
            at: egui::Pos2::ZERO,
            ..flow
        };
        own.group(&ends, &mut actions);
        let actions_height = if is_beside { 0.0 } else { own.at.y + own.row };
        // Each row of them ends at the right.
        let down = if is_beside { flow.at.y } else { 0.0 };
        for row in actions.chunk_by_mut(|(_, a), (_, b)| a.top() == b.top()) {
            let across = (width - row[row.len() - 1].1.right()).max(0.0);
            for (_, at) in row {
                *at = at.translate(egui::vec2(across, down));
            }
        }
        Lines {
            settings,
            settings_height,
            actions,
            actions_height,
        }
    }

    /// The space between the settings and the buttons under them.
    fn gap(&self) -> f32 {
        if self.actions_height > 0.0 {
            ROW_GAP
        } else {
            0.0
        }
    }

    fn height(&self) -> f32 {
        self.settings_height + self.gap() + self.actions_height
    }
}

/// Puts groups of parts into rows.
#[derive(Clone, Copy)]
struct Flow {
    width: f32,
    /// The space between two parts of a group.
    gap: f32,
    /// A row's height.
    row: f32,
    /// Where the last part ends, and the top of its row.
    at: egui::Pos2,
}

impl Flow {
    fn width_of(&self, group: &[(Part, f32)]) -> f32 {
        let gaps = self.gap * (group.len() as f32 - 1.0);
        group.iter().map(|(_, width)| width).sum::<f32>() + gaps
    }

    fn next_row(&mut self) {
        self.at = egui::pos2(0.0, self.at.y + self.row + ROW_GAP);
    }

    /// Adds a group after the last one, or in a new row when it doesn't fit there whole. One that is wider
    /// than a row goes on in the next.
    fn group(&mut self, group: &[(Part, f32)], into: &mut Vec<(Part, egui::Rect)>) {
        let mut gap = GROUP_GAP;
        if self.at.x > 0.0 && self.at.x + gap + self.width_of(group) > self.width {
            self.next_row();
        }
        for (part, width) in group {
            // One part can be wider than the bar in a window squeezed very narrow.
            let width = width.min(self.width);
            if self.at.x > 0.0 && self.at.x + gap + width > self.width {
                self.next_row();
            }
            let left = if self.at.x > 0.0 {
                self.at.x + gap
            } else {
                0.0
            };
            let size = egui::vec2(width, self.row);
            into.push((
                *part,
                egui::Rect::from_min_size(egui::pos2(left, self.at.y), size),
            ));
            self.at.x = left + width;
            gap = self.gap;
        }
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;

    fn mode(saved: Option<Border>) -> BorderMode {
        BorderMode::new(Path::new("a.jpg"), saved, Border::default())
    }

    fn with_colour(colour: [u8; 3]) -> Border {
        let mut border = Border::default();
        border.colour = colour;
        border
    }

    /// What a window with the border bar under an empty photo has.
    struct Window {
        mode: BorderMode,
        has_saved: bool,
        photos: usize,
        pressed: Option<BarButton>,
        /// The photo's space, and the bar's without its margin.
        split: [egui::Rect; 2],
        has_looks: bool,
    }

    fn window(size: [f32; 2], mode: BorderMode, photos: usize) -> Harness<'static, Window> {
        let window = Window {
            mode,
            has_saved: true,
            photos,
            pressed: None,
            split: [egui::Rect::NOTHING; 2],
            has_looks: false,
        };
        let mut harness = crate::one_device::builder().with_size(size).build_ui_state(
            |ui, window: &mut Window| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut window.has_looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                let whole = ui.ctx().content_rect();
                let (photo, _, bar) = window.mode.split(ui, whole, window.photos);
                window.split = [photo, bar];
                ui.scope_builder(egui::UiBuilder::new().max_rect(bar), |ui| {
                    let pressed = window.mode.bar(ui, window.has_saved, window.photos);
                    window.pressed = window.pressed.or(pressed);
                });
            },
            window,
        );
        harness.run();
        harness
    }

    fn click(harness: &mut Harness<'_, Window>, label: &str) {
        harness.get_by_label(label).click();
        harness.run();
    }

    /// The names of the bar's buttons, as shown with a saved border.
    fn buttons(photos: usize) -> Vec<String> {
        let names = ["White", "Black", OTHER].into_iter();
        let names = names.chain(BorderShape::ALL.map(shape_name));
        let names = names.chain(BorderLayout::ALL.map(layout_name));
        let names = names.chain(TEXTS.map(|(name, _)| name));
        let names = names.chain([REMOVE, CANCEL]).map(str::to_owned);
        names.chain([save_text(photos)]).collect()
    }

    #[test]
    fn the_bar_has_every_control_at_any_width_and_leaves_room_for_the_photo() {
        // Beside a folder tree at its widest, the smallest window leaves about 220 points.
        for size in [
            [220.0, 400.0],
            [470.0, 400.0],
            [720.0, 400.0],
            [1000.0, 600.0],
            [1600.0, 900.0],
        ] {
            for (has_picker, photos) in [(false, 1), (true, 1), (true, 1234)] {
                let mut mode = mode(None);
                mode.picker = has_picker.then(|| Picker::new(WHITE));
                let harness = window(size, mode, photos);
                let [photo, bar] = harness.state().split;
                assert!(photo.height() >= size[1] * 0.4 - 0.5, "{size:?}: {photo:?}");
                let mut rects = Vec::new();
                for name in buttons(photos) {
                    let rect = harness.get_by_label(&name).rect();
                    let at = format!("{name} at {rect:?} in {bar:?}, {size:?}, {has_picker}");
                    assert!(bar.x_range().expand(0.5).contains(rect.left()), "{at}");
                    assert!(bar.x_range().expand(0.5).contains(rect.right()), "{at}");
                    let is_action = [REMOVE, CANCEL].contains(&&*name) || name.starts_with(SAVE);
                    // The settings can scroll, and the buttons under them are always in view.
                    if is_action || size[0] >= 1000.0 {
                        assert!(bar.expand(0.5).contains_rect(rect), "{at}");
                    }
                    rects.push((name, rect, is_action));
                }
                for (i, (name, rect, is_action)) in rects.iter().enumerate() {
                    for (other, before, was_action) in &rects[..i] {
                        let is_apart = !before.intersect(*rect).is_positive();
                        // One that's scrolled out of view can be behind the buttons.
                        let is_behind = is_action != was_action && size[0] < 1000.0;
                        assert!(is_apart || is_behind, "{name} on {other} in {size:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn the_buttons_at_the_end_stay_in_view_at_any_size() {
        let mut mode = mode(None);
        mode.picker = Some(Picker::new(WHITE));
        let mut harness = window([700.0, 400.0], mode, 1);
        for width in (220..=720).step_by(20) {
            for height in [200, 300, 340, 380, 420, 480] {
                harness.set_size(egui::vec2(width as f32, height as f32));
                harness.run();
                let [_, bar] = harness.state().split;
                for name in [REMOVE, CANCEL, SAVE] {
                    let rect = harness.get_by_label(name).rect();
                    let at = format!("{name} at {rect:?} in {bar:?}, {width} x {height}");
                    assert!(bar.expand(0.5).contains_rect(rect), "{at}");
                }
            }
        }
    }

    #[test]
    fn a_slider_with_the_focus_has_a_blue_outline() {
        let mut harness = window([1000.0, 600.0], mode(None), 1);
        click(&mut harness, OTHER);
        for name in LEVELS.into_iter().chain(["Width: 4%"]) {
            let slider = harness.get_by_role_and_label(egui::Role::Slider, name);
            let rect = slider.rect();
            slider.focus();
            for has_focus in [true, false] {
                harness.run();
                let picture = harness.render().unwrap();
                let is_blue = |x, y| {
                    // The devices that tests draw on round a colour in their own way.
                    let pixel = picture.get_pixel(x, y).0.into_iter();
                    let mut parts = pixel.zip(look::HERE.to_array());
                    parts.all(|(part, wanted)| part.abs_diff(wanted) <= 3)
                };
                // The outline's top edge is somewhere at the slider's.
                let across = rect.left() as u32 + 5..rect.right() as u32 - 5;
                let top = rect.top() as u32;
                let has_outline = (top - 3..top + 3).any(|y| across.clone().all(|x| is_blue(x, y)));
                assert_eq!(has_outline, has_focus, "{name}");
                harness.get_by_label("Black").focus();
            }
        }
    }

    #[test]
    fn a_hue_gives_white_grey_and_black_a_colour() {
        for grey in [WHITE, [90; 3], BLACK] {
            let mut harness = window([1000.0, 600.0], mode(Some(with_colour(grey))), 1);
            click(&mut harness, OTHER);
            let hue = harness.get_by_role_and_label(egui::Role::Slider, "Hue");
            let at = hue.rect().center();
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.run();
            // The middle of the rail.
            let [red, green, blue] = harness.state().mode.border.colour;
            let most = if grey == BLACK { 255 } else { grey[0] };
            assert!(
                red < 20 && green.abs_diff(blue) < 12,
                "{red} {green} {blue}"
            );
            assert!(blue.abs_diff(most) < 12, "{red} {green} {blue}");
        }
    }

    #[test]
    fn each_control_changes_the_border() {
        let mut harness = window([1000.0, 600.0], mode(None), 1);
        let border = |harness: &Harness<'_, Window>| harness.state().mode.border;
        click(&mut harness, "Black");
        assert_eq!(border(&harness), with_colour(BLACK));
        click(&mut harness, "4:5");
        click(&mut harness, "Recipe card");
        click(&mut harness, "Date");
        click(&mut harness, "Camera");
        let wanted = BorderText {
            camera: false,
            date: true,
            ..Border::default().text
        };
        let now = border(&harness);
        assert_eq!(now.shape, BorderShape::FourByFive);
        assert_eq!(now.layout, BorderLayout::RecipeCard);
        assert_eq!(now.text, wanted);

        harness.get_by_label("Width: 4%").rect();
        harness
            .get_by_role_and_label(egui::Role::Slider, "Width: 4%")
            .focus();
        harness.run();
        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        assert_eq!(border(&harness).width(), 0.045);
        harness.get_by_label("Width: 4.5%");
        assert_eq!(harness.state().pressed, None);
        click(&mut harness, SAVE);
        assert_eq!(harness.state().pressed, Some(BarButton::Save));
    }

    #[test]
    fn bottom_bar_turns_recipe_settings_off_and_the_others_bring_it_back() {
        let mut border = Border::default();
        border.text.recipe_settings = true;
        let mut harness = window([1000.0, 600.0], mode(Some(border)), 1);
        let is_off = |harness: &Harness<'_, Window>| {
            let button = harness.get_by_label(RECIPE_SETTINGS);
            button.accesskit_node().is_disabled()
        };
        assert!(!is_off(&harness));
        click(&mut harness, "Bottom bar");
        assert!(is_off(&harness));
        click(&mut harness, RECIPE_SETTINGS);
        click(&mut harness, "Two columns");
        assert!(!is_off(&harness));
        assert!(harness.state().mode.border.text.recipe_settings);
    }

    #[test]
    fn the_picker_gives_any_colour_by_slider_and_by_code() {
        let mut harness = window([1000.0, 600.0], mode(None), 1);
        assert!(harness.query_by_label("Hue").is_none());
        let place = harness.get_by_label(OTHER).rect();
        click(&mut harness, OTHER);
        // The bar grows upward, so the mouse is still on the button.
        assert_eq!(harness.get_by_label(OTHER).rect(), place);

        let code = |harness: &mut Harness<'_, Window>, text: &str| {
            harness.get_by_role(egui::Role::TextInput).focus();
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
            harness.run();
            harness.get_by_role(egui::Role::TextInput).type_text(text);
            harness.run();
        };
        code(&mut harness, "3366cc");
        assert_eq!(harness.state().mode.border.colour, [0x33, 0x66, 0xcc]);
        // Half a code changes nothing, and the field goes back to the colour when it's left.
        code(&mut harness, "#33");
        assert_eq!(harness.state().mode.border.colour, [0x33, 0x66, 0xcc]);
        harness.key_press(egui::Key::Tab);
        harness.run();
        let field = harness.get_by_role(egui::Role::TextInput);
        assert_eq!(field.accesskit_node().value().as_deref(), Some("#3366cc"));

        harness
            .get_by_role_and_label(egui::Role::Slider, "Brightness")
            .focus();
        harness.run();
        harness.key_press(egui::Key::ArrowLeft);
        harness.run();
        let [red, green, blue] = harness.state().mode.border.colour;
        assert!(
            red < 0x33 && green < 0x66 && blue < 0xcc,
            "{red} {green} {blue}"
        );
        // One way of picking a colour closes nothing.
        click(&mut harness, "White");
        assert_eq!(harness.state().mode.border.colour, WHITE);
        click(&mut harness, OTHER);
        assert!(harness.query_by_label("Hue").is_none());
    }

    #[test]
    fn a_colour_opens_as_it_is_and_its_hue_outlasts_a_grey() {
        for colour in [
            [0x33, 0x66, 0xcc],
            [1, 2, 3],
            [250, 251, 0],
            [7; 3],
            WHITE,
            BLACK,
        ] {
            assert_eq!(Picker::new(colour).colour(), colour);
        }
        let mut picker = Picker::new([0, 0, 255]);
        let blue = picker.levels[0];
        for grey in [WHITE, [90; 3], BLACK] {
            picker.take(grey);
            assert_eq!(picker.levels[0], blue);
        }
    }

    #[test]
    fn a_border_follows_another_apps_change_until_the_user_changes_it() {
        let [old, new] = [[1; 3], [2; 3]].map(with_colour);
        for before in [Some(old), None] {
            let mut mode = mode(before);
            mode.take_saved(Some(new));
            assert_eq!(mode.border, new);
            // One that was taken away stays on show, for Save to bring back.
            mode.take_saved(None);
            assert_eq!(mode.border, new);
            mode.set_colour([3; 3]);
            mode.take_saved(Some(old));
            assert_eq!(mode.border, with_colour([3; 3]));
        }
    }

    #[test]
    fn a_saved_width_between_two_steps_stays_until_the_slider_moves() {
        let odd = Border::from_line("#ffffff 0.033333 even tiers camera").unwrap();
        let harness = window([1000.0, 600.0], mode(Some(odd)), 1);
        harness.get_by_label("Width: 3.33%");
        assert_eq!(harness.state().mode.border, odd);
    }
}
