//! Cerno's colours and typeface. Each colour has one meaning, and the rest are greys with no tint
//! (D-109). The typeface is Atkinson Hyperlegible, in regular and bold (D-110).

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle, Theme, Visuals,
};

/// Where you are: the current photo, the current folder and the control with keyboard focus.
pub const HERE: Color32 = Color32::from_rgb(0x3b, 0x8e, 0xf5);
/// The outline of a selected photo (D-119).
pub const SELECTED: Color32 = Color32::WHITE;

/// A photo marked for delete. What's drawn on it is `ON_DELETE`.
pub const DELETE: Color32 = Color32::from_rgb(0xd2, 0x33, 0x28);
pub const ON_DELETE: Color32 = Color32::WHITE;
/// The cross over a photo marked for delete (D-111). It's a lighter red, which shows better in thin
/// lines on a dimmed photo.
pub const DELETE_CROSS: Color32 = Color32::from_rgb(0xf4, 0x64, 0x4c);
/// Around the cross, which would hardly show on a white photo without it, dimmed or not.
pub const CROSS_EDGE: Color32 = FILM;
/// Over the thumbnail of a photo marked for delete, to dim it. White becomes this grey.
pub const DIMMED: Color32 = Color32::from_gray(100);

/// A photo marked for a move. What's drawn on it is `ON_MOVE`.
pub const MOVE: Color32 = Color32::from_rgb(0xf0, 0xc2, 0x33);
pub const ON_MOVE: Color32 = Color32::from_rgb(0x1d, 0x16, 0x00);

/// A pixel of the picture at full brightness, while H shows them (D-100).
pub const CLIPPED: Color32 = Color32::from_rgb(0xff, 0x00, 0x00);

/// A warning's text and its triangle. The exclamation mark in the triangle is `ON_WARNING`.
pub const WARNING: Color32 = Color32::from_rgb(0xff, 0x9a, 0x3d);
const ON_WARNING: Color32 = ON_MOVE;

/// Text, and text that matters less, such as a count.
const TEXT: Color32 = Color32::from_gray(0xe9);
const DIM_TEXT: Color32 = Color32::from_gray(0xb8);

/// The bars and the folder tree.
const PANEL: Color32 = Color32::from_gray(0x1e);
/// Around the picture.
pub const VIEW: Color32 = Color32::from_gray(0x26);
/// Behind the thumbnails.
pub const FILM: Color32 = Color32::from_gray(0x0c);
/// The line that the frames of a burst share, under their thumbnails.
pub const BURST: Color32 = Color32::from_gray(0x8a);
/// A button.
pub const RAISED: Color32 = Color32::from_gray(0x33);
/// The row of the current folder and filter, and a control under the mouse.
pub const ROW: Color32 = Color32::from_gray(0x3d);
/// The width of the blue bar at the left of the current folder and filter (D-119).
pub const CURRENT_BAR: f32 = 3.0;
/// A control held down, or with keyboard focus.
const PRESSED: Color32 = Color32::from_gray(0x4a);
/// The layout in use, in the top bar.
pub const LIT: Color32 = PRESSED;
/// The lines between areas of the window.
const LINE: Color32 = Color32::from_gray(0x38);
/// An outline that has to be seen, such as a menu's.
pub const EDGE: Color32 = Color32::from_gray(0x70);
/// A key's cap in the key list.
pub const KEY_CAP: Color32 = Color32::from_gray(0x44);
/// The 0 key in the status bar, while the photo has no mark.
pub const NO_MARK_LIT: Color32 = RAISED;
pub const NO_MARK_EDGE: Color32 = DIM_TEXT;
/// Over a lit mark key's own colour, for the cap in it.
pub const LIT_CAP: Color32 = Color32::from_black_alpha(64);
/// The square where the camera focused.
pub const FOCUS: Color32 = TEXT;
/// Over the picture, behind the shot details and around the focus point's square.
pub const SHADE: Color32 = Color32::from_black_alpha(184);
/// Over the window, behind a dialog or the hint for a drop.
pub const BEHIND_DIALOG: Color32 = Color32::from_black_alpha(158);
/// The button that finishes a dialog, such as Save.
const FINISH: Color32 = TEXT;
const ON_FINISH: Color32 = Color32::from_gray(0x14);
/// A message at the bottom of the window. What's drawn on it is `ON_NOTICE`.
pub const NOTICE: Color32 = TEXT;
pub const ON_NOTICE: Color32 = ON_FINISH;
/// Says that a mark was cleared, over the picture. What's drawn on it is `ON_CLEARED`.
pub const CLEARED: Color32 = PANEL;
pub const ON_CLEARED: Color32 = TEXT;
/// How long egui's own animations take, in seconds (#348): a dialog, a menu, a tooltip or a bar that
/// fades in, a folder in the tree that opens, and a scroll bar that comes or goes.
const FADE: f32 = 0.1;
/// Behind text selected with the mouse.
const SELECTED_TEXT: Color32 = Color32::from_gray(0x60);

/// The name of the typeface's bold in egui, both as a font and as a family.
const BOLD: &str = "Atkinson Hyperlegible Bold";
const REGULAR: &str = "Atkinson Hyperlegible";

/// Gives the window Cerno's colours and typeface. It's always dark, whatever the system is set to
/// (D-118).
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.set_visuals_of(Theme::Dark, visuals());
    ctx.set_fonts(fonts());
    ctx.all_styles_mut(|style| {
        for (text, size) in [
            (TextStyle::Small, 12.0),
            (TextStyle::Body, 14.0),
            (TextStyle::Button, 14.0),
        ] {
            style.text_styles.insert(text, FontId::proportional(size));
        }
        let heading = FontId::new(18.0, bold());
        style.text_styles.insert(TextStyle::Heading, heading);
        style.animation_time = FADE;
    });
}

/// The typeface's bold, for a font or for `RichText::family`. egui has no bold of its own, and its
/// `strong` only changes the colour.
pub fn bold() -> FontFamily {
    FontFamily::Name(BOLD.into())
}

/// The first of a tag's `texts` that fits in `room`, laid out in bold, or None when none does.
pub fn first_that_fits(
    ui: &egui::Ui,
    texts: impl Iterator<Item = String>,
    room: f32,
    style: &TextStyle,
) -> Option<Arc<egui::Galley>> {
    let lay_out = |text: String| {
        let truncate = Some(egui::TextWrapMode::Truncate);
        egui::WidgetText::from(bold_text(&text)).into_galley(ui, truncate, room, style.clone())
    };
    // A single character is never `elided`.
    (texts.map(lay_out)).find(|text| !text.elided && text.size().x <= room)
}

/// `text` with its first letter in upper case, such as an error's message to start a sentence.
pub fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(chars).collect()
    })
}

/// `text` in the typeface's bold.
pub fn bold_text(text: &str) -> egui::RichText {
    egui::RichText::new(text).family(bold())
}

/// The typeface, before egui's own fonts, which have the letters and signs it lacks. Its licence
/// is `OFL.txt` beside the font files.
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let regular = include_bytes!(
        "../../../assets/fonts/atkinson-hyperlegible/AtkinsonHyperlegible-Regular.ttf"
    );
    let bold_face =
        include_bytes!("../../../assets/fonts/atkinson-hyperlegible/AtkinsonHyperlegible-Bold.ttf");
    let fallback = fonts.families[&FontFamily::Proportional].clone();
    for (name, data, family) in [
        (REGULAR, &regular[..], FontFamily::Proportional),
        (BOLD, &bold_face[..], bold()),
    ] {
        let data = FontData::from_static(data);
        fonts.font_data.insert(name.to_owned(), Arc::new(data));
        let faces = std::iter::once(name.to_owned()).chain(fallback.iter().cloned());
        fonts.families.insert(family, faces.collect());
    }
    fonts
}

/// A warning's text, with a triangle before it, so it doesn't rely on its colour alone (D-109).
/// The triangle is drawn as a shape, since egui's fonts have no such sign.
pub struct Warning {
    galley: Arc<egui::Galley>,
    /// The height of a line of text, which the triangle fits in.
    line: f32,
}

impl Warning {
    /// Lays out `text`, wrapped at `width`.
    pub fn new(ui: &egui::Ui, text: &str, width: f32) -> Warning {
        Warning::laid_out(ui, text, egui::text::TextWrapping::wrap_at_width(width))
    }

    /// Lays out `text` on one line, cut short at `width`.
    pub fn one_line(ui: &egui::Ui, text: &str, width: f32) -> Warning {
        Warning::laid_out(ui, text, egui::text::TextWrapping::truncate_at_width(width))
    }

    fn laid_out(ui: &egui::Ui, text: &str, wrap: egui::text::TextWrapping) -> Warning {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let line = ui.text_style_height(&egui::TextStyle::Body);
        let mut job = egui::text::LayoutJob {
            wrap,
            ..Default::default()
        };
        let format = egui::TextFormat::simple(font, WARNING);
        // The first line leaves room for the triangle.
        job.append(text, line * 1.25, format);
        Warning {
            galley: ui.painter().layout_job(job),
            line,
        }
    }

    pub fn size(&self) -> egui::Vec2 {
        self.galley.size()
    }

    /// Adds it to `ui` as a label.
    pub fn show(&self, ui: &mut egui::Ui) -> egui::Response {
        let label = ui.add(egui::Label::new(self.galley.clone()));
        self.paint_triangle(ui.painter(), label.rect.min);
        label
    }

    /// Where its top left corner goes to put it in the middle of `rect`. One too tall starts at
    /// the top, so that its triangle and first words show.
    fn middle_of(&self, rect: egui::Rect) -> egui::Pos2 {
        (rect.center() - self.size() / 2.0).max(rect.min)
    }

    /// Draws the triangle, for text with its top left corner at `at`.
    fn paint_triangle(&self, painter: &egui::Painter, at: egui::Pos2) {
        let line = egui::Rect::from_min_size(at, egui::Vec2::splat(self.line));
        warning_sign(painter, line.shrink(1.0));
    }
}

/// Draws the warning triangle, as big as `rect`.
pub fn warning_sign(painter: &egui::Painter, rect: egui::Rect) {
    // Half a turn points it up.
    let half_turn = std::f32::consts::PI;
    painter.add(egui::Shape::rotated_triangle(rect, half_turn, WARNING));
    // The exclamation mark in it.
    let height = rect.height();
    let y = |part: f32| rect.top() + part * height;
    let ink = Stroke::new(height * 0.13, ON_WARNING);
    painter.vline(rect.center().x, y(0.36)..=y(0.68), ink);
    painter.vline(rect.center().x, y(0.77)..=y(0.90), ink);
}

/// Draws `text` as a warning in the middle of `rect`, cut off at its edges.
pub fn warn_in(ui: &egui::Ui, rect: egui::Rect, text: &str) {
    let warning = Warning::new(ui, text, rect.width());
    let at = warning.middle_of(rect);
    let painter = ui.painter().with_clip_rect(rect);
    painter.galley(at, warning.galley.clone(), WARNING);
    warning.paint_triangle(&painter, at);
}

/// Shows `text` as a warning in the middle of the space left in `ui`.
pub fn warning_page(ui: &mut egui::Ui, text: &str) {
    let space = ui.available_rect_before_wrap();
    let warning = Warning::new(ui, text, space.width());
    let rect = egui::Rect::from_min_size(warning.middle_of(space), warning.size());
    ui.scope_builder(egui::UiBuilder::new().max_rect(rect), |ui| warning.show(ui));
}

/// The row for where you are in a list: lit all the way across, with a blue bar at its left edge
/// (D-119).
pub fn current_row(across: egui::Rangef, row: egui::Rangef) -> Vec<egui::Shape> {
    let lit = egui::Rect::from_x_y_ranges(across, row);
    let bar = lit.with_max_x(lit.left() + CURRENT_BAR);
    vec![
        egui::Shape::rect_filled(lit, 0.0, ROW),
        egui::Shape::rect_filled(bar, 0.0, HERE),
    ]
}

/// Adds a text box to `ui`, with an outline that shows where it is (D-120), and in blue whether it
/// has the keyboard focus. egui gives a text box no such outline of its own.
pub fn text_box(ui: &mut egui::Ui, text: egui::TextEdit<'_>) -> egui::Response {
    let response = ui.add(text);
    let outline = if response.has_focus() {
        Stroke::new(2.0, HERE)
    } else {
        Stroke::new(1.0, EDGE)
    };
    let corners = ui.visuals().widgets.inactive.corner_radius;
    ui.painter()
        .rect_stroke(response.rect, corners, outline, egui::StrokeKind::Inside);
    response
}

/// Adds a slider to `ui`, with a blue outline while it has the keyboard focus. egui only makes the edge of
/// its handle thicker then.
pub fn slider(ui: &mut egui::Ui, slider: egui::Slider<'_>) -> egui::Response {
    let response = ui.add(slider);
    if response.has_focus() {
        let corners = ui.visuals().widgets.inactive.corner_radius;
        let outline = Stroke::new(2.0, HERE);
        ui.painter()
            .rect_stroke(response.rect, corners, outline, egui::StrokeKind::Inside);
    }
    response
}

/// Adds a checkbox to `ui`, with an outline that shows where it is, as a text box has (D-120).
pub fn checkbox(ui: &mut egui::Ui, on: &mut bool, text: &str) -> egui::Response {
    outlined(ui, |ui| ui.checkbox(on, text))
}

/// Adds the choice of `this` for `value` to `ui`, with an outline as a checkbox has.
pub fn radio<T: PartialEq>(
    ui: &mut egui::Ui,
    value: &mut T,
    this: T,
    text: &str,
) -> egui::Response {
    outlined(ui, |ui| ui.radio_value(value, this, text))
}

/// Has the checkbox or the choice that `add` adds drawn with that outline.
pub fn outlined<T>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> T) -> T {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for widget in [&mut widgets.inactive, &mut widgets.hovered] {
            widget.bg_stroke = Stroke::new(1.0, EDGE);
        }
        add(ui)
    })
    .inner
}

/// How wide `text` is on one line, in `style`.
pub fn text_width(ui: &egui::Ui, text: impl Into<egui::WidgetText>, style: egui::TextStyle) -> f32 {
    let text = text.into().into_galley(ui, None, f32::INFINITY, style);
    text.size().x
}

/// How wide a button with `text` on it is.
pub fn button_width(ui: &egui::Ui, text: impl Into<egui::WidgetText>) -> f32 {
    text_width(ui, text, egui::TextStyle::Button) + 2.0 * ui.spacing().button_padding.x
}

/// How high a button is.
pub fn button_height(ui: &egui::Ui) -> f32 {
    let text = ui.text_style_height(&egui::TextStyle::Button);
    let button = text + 2.0 * ui.spacing().button_padding.y;
    button.max(ui.spacing().interact_size.y)
}

/// `button`, lit when it's the choice in use.
pub fn lit(button: egui::Button<'_>, is_lit: bool) -> egui::Button<'_> {
    if is_lit { button.fill(LIT) } else { button }
}

/// Tells a screen reader that a control is called `name`, for one whose own text doesn't say which
/// it is.
pub fn name_for_readers(control: &egui::Response, name: String) {
    let ctx = &control.ctx;
    ctx.accesskit_node_builder(control.id, |node| node.set_label(name));
}

/// Tells a screen reader that what's painted in `rect` is called `name`.
pub fn name_painted(
    ui: &egui::Ui,
    id: impl egui::AsIdSalt,
    rect: egui::Rect,
    role: egui::Role,
    name: &str,
) {
    let painted = ui.interact(rect, ui.make_persistent_id(id), egui::Sense::hover());
    painted.widget_info(|| egui::WidgetInfo::labeled(role, true, name));
}

/// The main button of a dialog or a view, which stands out from the others.
pub fn finish_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(bold_text(text).color(ON_FINISH)).fill(FINISH)
}

fn visuals() -> Visuals {
    let mut visuals = Visuals::dark();
    visuals.panel_fill = PANEL;
    visuals.window_fill = PANEL;
    visuals.window_stroke = Stroke::new(1.0, EDGE);
    visuals.extreme_bg_color = Color32::from_gray(0x16);
    visuals.faint_bg_color = VIEW;
    visuals.weak_text_color = Some(DIM_TEXT);
    visuals.warn_fg_color = WARNING;
    visuals.error_fg_color = WARNING;
    visuals.hyperlink_color = HERE;
    visuals.selection.bg_fill = SELECTED_TEXT;
    visuals.selection.stroke = Stroke::new(1.0, TEXT);

    let widgets = &mut visuals.widgets;
    widgets.noninteractive.weak_bg_fill = PANEL;
    widgets.noninteractive.bg_fill = PANEL;
    widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    widgets.noninteractive.fg_stroke.color = TEXT;
    for (widget, fill) in [
        (&mut widgets.inactive, RAISED),
        (&mut widgets.hovered, ROW),
        (&mut widgets.active, PRESSED),
        (&mut widgets.open, ROW),
    ] {
        widget.weak_bg_fill = fill;
        widget.bg_fill = fill;
        widget.bg_stroke = Stroke::NONE;
        widget.fg_stroke.color = TEXT;
    }
    // egui draws the control with keyboard focus as it does one held down.
    widgets.active.bg_stroke = Stroke::new(2.0, HERE);
    visuals
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The contrast between two colours, from 1 to 21, as WCAG 2 defines it.
    fn contrast(a: Color32, b: Color32) -> f32 {
        let luminance = |c: Color32| {
            let [r, g, b, _] = egui::Rgba::from(c).to_array();
            0.2126 * r + 0.7152 * g + 0.0722 * b
        };
        let (a, b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn the_window_stays_dark_when_the_system_is_light() {
        let ctx = egui::Context::default();
        let theme_on_a_light_system = || {
            let input = egui::RawInput {
                system_theme: Some(Theme::Light),
                ..Default::default()
            };
            // Nothing draws this frame, and egui wants to hear that its textures aren't needed.
            ctx.run_ui(input, |_| {}).textures_delta.clear();
            ctx.theme()
        };
        assert_eq!(theme_on_a_light_system(), Theme::Light);
        apply(&ctx);
        assert_eq!(theme_on_a_light_system(), Theme::Dark);
        assert_eq!(ctx.style_of(Theme::Dark).visuals, visuals());
    }

    #[test]
    fn text_is_in_the_typeface_with_eguis_fonts_for_what_it_lacks() {
        let ctx = egui::Context::default();
        apply(&ctx);
        let width = |family: FontFamily, text: &str| {
            let mut width = 0.0;
            ctx.run_ui(Default::default(), |ui| {
                let font = FontId::new(100.0, family.clone());
                let galley = ui.fonts_mut(|f| f.layout_no_wrap(text.into(), font, TEXT));
                width = galley.size().x;
            })
            .textures_delta
            .clear();
            width
        };
        // The widths the font files give a 0, at 100 points.
        assert!((width(FontFamily::Proportional, "0") - 64.8).abs() < 1.0);
        assert!((width(bold(), "0") - 65.2).abs() < 1.0);
        assert!(width(bold(), "Delete") > width(FontFamily::Proportional, "Delete"));
        for family in [FontFamily::Proportional, bold()] {
            let font = FontId::new(14.0, family);
            // Cyrillic isn't in the typeface.
            assert!(ctx.fonts_mut(|f| f.has_glyphs(&font, "Aé…–·Ж")), "{font:?}");
        }
        let styles = &ctx.style_of(Theme::Dark).text_styles;
        assert_eq!(styles[&TextStyle::Body], FontId::proportional(14.0));
        assert_eq!(styles[&TextStyle::Heading].family, bold());
    }

    #[test]
    fn the_contrast_is_wcags() {
        assert!((contrast(Color32::BLACK, Color32::WHITE) - 21.0).abs() < 0.01);
        // The lightest grey that has 4.5 to 1 on white.
        assert!((contrast(Color32::from_gray(0x76), Color32::WHITE) - 4.54).abs() < 0.01);
    }

    #[test]
    fn text_stands_out_from_what_is_behind_it() {
        let visuals = visuals();
        let mut pairs = vec![
            (ON_DELETE, DELETE),
            (ON_MOVE, MOVE),
            (ON_WARNING, WARNING),
            (ON_FINISH, FINISH),
            (ON_NOTICE, NOTICE),
            (ON_CLEARED, CLEARED),
        ];
        for behind in [PANEL, VIEW, FILM, ROW] {
            pairs.extend([
                (visuals.text_color(), behind),
                (visuals.weak_text_color(), behind),
                (WARNING, behind),
            ]);
        }
        pairs.push((visuals.selection.stroke.color, SELECTED_TEXT));
        pairs.push((visuals.text_color(), KEY_CAP));
        pairs.extend([
            (ON_DELETE, DELETE.blend(LIT_CAP)),
            (ON_MOVE, MOVE.blend(LIT_CAP)),
            (visuals.text_color(), NO_MARK_LIT.blend(LIT_CAP)),
            // The photo's place in full view, over a white photo.
            (visuals.weak_text_color(), Color32::WHITE.blend(SHADE)),
        ]);
        let widgets = &visuals.widgets;
        for widget in [
            &widgets.inactive,
            &widgets.hovered,
            &widgets.active,
            &widgets.open,
        ] {
            pairs.push((widget.text_color(), widget.weak_bg_fill));
        }
        for (text, behind) in pairs {
            let ratio = contrast(text, behind);
            assert!(ratio >= 4.5, "{text:?} on {behind:?} is {ratio:.1}");
        }
    }

    #[test]
    fn outlines_and_marks_stand_out_from_what_is_behind_them() {
        for (shape, behind) in [
            (EDGE, PANEL),
            (EDGE, VIEW),
            (EDGE, FILM),
            (HERE, PANEL),
            (HERE, FILM),
            (HERE, ROW),
            (DELETE, FILM),
            (DELETE_CROSS, FILM),
            (DELETE_CROSS, Color32::BLACK),
            (DELETE_CROSS, CROSS_EDGE),
            // The brightest a photo marked for delete gets.
            (CROSS_EDGE, DIMMED),
            (MOVE, FILM),
            (BURST, FILM),
        ] {
            let ratio = contrast(shape, behind);
            assert!(ratio >= 3.0, "{shape:?} on {behind:?} is {ratio:.1}");
        }
    }
}
