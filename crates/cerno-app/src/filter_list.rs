//! The Show section under the folder tree: the filters by mark, each with how many of the folder's
//! photos it takes (D-37).

use eframe::egui;

use crate::key_list::COMMAND_ENTER;
use crate::run::count;
use crate::show::{Choice, Filter};
use crate::{list, look};

/// The height of a filter's row.
const ROW_HEIGHT: f32 = 24.0;

/// The space over the heading, and under the last filter.
const PADDING: f32 = 6.0;

/// The side of the square that holds a mark's key.
const KEY_SIDE: f32 = 18.0;

/// The space between the parts of a row.
const GAP: f32 = 8.0;

/// How far the outline of the row with keyboard focus goes past its text on both sides.
const FOCUS_SPACE: f32 = 4.0;

/// The height of the line under the filters, with the buttons that apply and clear the marks.
pub const BUTTONS_HEIGHT: f32 = 36.0;

/// The words on the button that clears the marks.
const CLEAR: &str = "Clear all";

/// The least height the section can be drawn in: its heading and one filter.
pub const LEAST_HEIGHT: f32 = PADDING + 2.0 * ROW_HEIGHT;

/// The height that shows every one of `count` filters.
pub fn height(count: usize) -> f32 {
    2.0 * PADDING + (count + 1) as f32 * ROW_HEIGHT
}

/// Draws the filters in `ui`, which scrolls when they don't all fit. `picked` is the current one. Gives
/// the one that was clicked.
pub fn show(ui: &mut egui::Ui, choices: &[Choice], picked: &Filter) -> Option<Filter> {
    let space = ui.max_rect();
    // Across the whole panel, past its margin.
    let across = ui.clip_rect().x_range();
    let line = ui.visuals().widgets.noninteractive.bg_stroke;
    ui.painter().hline(across, space.top(), line);
    let heading = egui::Rect::from_min_size(
        space.min + egui::vec2(0.0, PADDING),
        egui::vec2(space.width(), ROW_HEIGHT),
    );
    let list = space.with_min_y(heading.bottom());
    ui.scope_builder(egui::UiBuilder::new().max_rect(heading), |ui| {
        ui.horizontal_centered(|ui| ui.label(look::bold_text("Show")));
    });
    let list = egui::UiBuilder::new().max_rect(list);
    ui.scope_builder(list, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        // The scroll bar has its own space, or it would cover the counts.
        let bar = &mut ui.spacing_mut().scroll;
        bar.floating_allocated_width = bar.bar_width;
        egui::ScrollArea::vertical()
            .id_salt("filters")
            .auto_shrink(false)
            // Never taller than its space.
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                let mut clicked = None;
                for choice in choices {
                    if row(ui, choice, choice.filter == *picked) {
                        clicked = Some(choice.filter.clone());
                    }
                }
                clicked
            })
            .inner
    })
    .inner
}

/// A button under the filters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    /// Apply marks, which opens the plan.
    Apply,
    /// Clear all, which opens the Clear marks dialog.
    Clear,
}

/// Draws the buttons that open the plan and the Clear marks dialog (D-112), side by side in `ui`.
/// `marked` photos are in the plan, and with `on` they can be clicked. Gives the one that was.
pub fn buttons(ui: &mut egui::Ui, marked: usize, on: bool) -> Option<Pressed> {
    let text = match marked {
        0 => "Apply marks".to_owned(),
        n => format!("Apply {}", count(n, "mark")),
    };
    // As wide as the section. Clear all keeps the room for its name, and Apply takes the rest.
    let space = ui.max_rect();
    let size = egui::vec2(space.width(), ui.spacing().interact_size.y);
    let line = egui::Rect::from_center_size(space.center(), size);
    let clear_width = width(ui, egui::RichText::new(CLEAR));
    let apply_line = line.with_max_x(line.right() - clear_width - ui.spacing().item_spacing.x);
    let clear_line = line.with_min_x(line.right() - clear_width);
    // In a narrow panel the count matters more than the word after it.
    let short = match marked {
        n if n > 0 && width(ui, look::bold_text(&text)) > apply_line.width() => {
            format!("Apply {n}")
        }
        _ => text.clone(),
    };
    let (apply, clear) = ui
        .add_enabled_ui(on, |ui| {
            let apply = ui.put(apply_line, look::finish_button(&short).truncate());
            (apply, ui.put(clear_line, egui::Button::new(CLEAR)))
        })
        .inner;
    // The dialog has a button with the same words, which moves the photos.
    look::name_for_readers(&apply, format!("{text}, shows the plan first"));
    if apply.on_hover_text(COMMAND_ENTER).clicked() {
        return Some(Pressed::Apply);
    }
    let clear = clear.on_hover_text("Clears every mark in view, once you confirm");
    clear.clicked().then_some(Pressed::Clear)
}

/// The width of a button with `text` on it.
fn width(ui: &egui::Ui, text: egui::RichText) -> f32 {
    let text = egui::WidgetText::from(text);
    let text = text.into_galley(ui, None, f32::INFINITY, egui::TextStyle::Button);
    text.size().x + 2.0 * ui.spacing().button_padding.x
}

/// One filter: the key of its mark, its name and its count. The current one's row is lit, with a blue
/// bar on its left (D-119). Gives whether it was clicked.
fn row(ui: &mut egui::Ui, choice: &Choice, on: bool) -> bool {
    let size = egui::vec2(ui.available_width(), ROW_HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response.widget_info(|| {
        let label = format!("Show {}, {}", choice.label(), list::photos(choice.count));
        egui::WidgetInfo::selected(egui::Role::RadioButton, ui.is_enabled(), on, label)
    });
    if response.gained_focus() {
        // It can be out of view in a short window.
        response.scroll_to_me(None);
    }
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let painter = ui.painter();
    let across = ui.clip_rect().x_range();
    if on {
        painter.extend(look::current_row(across, rect.y_range()));
    } else if response.hovered() {
        let lit = egui::Rect::from_x_y_ranges(across, rect.y_range());
        painter.rect_filled(lit, 0.0, look::ROW);
    }
    if response.has_focus() {
        let outline = egui::Stroke::new(2.0, look::HERE);
        let around = rect.expand2(egui::vec2(FOCUS_SPACE, 0.0));
        painter.rect_stroke(around, 2.0, outline, egui::StrokeKind::Inside);
    }
    let middle = rect.center().y;
    // The filters with no key leave its place empty, so the names line up.
    let key = egui::Rect::from_min_size(
        egui::pos2(rect.left(), middle - KEY_SIDE / 2.0),
        egui::Vec2::splat(KEY_SIDE),
    );
    let mark = match (&choice.filter, choice.key) {
        (Filter::Delete, _) => Some(("X".to_owned(), look::DELETE, look::ON_DELETE)),
        (_, Some(key)) => Some((key.to_string(), look::MOVE, look::ON_MOVE)),
        _ => None,
    };
    let wrap = Some(egui::TextWrapMode::Truncate);
    let lay_out = |text: egui::RichText, room: f32, style: egui::TextStyle| {
        egui::WidgetText::from(text).into_galley(ui, wrap, room.max(0.0), style)
    };
    let paint = |left: f32, text: std::sync::Arc<egui::Galley>, colour| {
        let at = egui::pos2(left, middle - text.size().y / 2.0);
        painter.galley(at, text, colour);
    };
    if let Some((text, fill, ink)) = mark {
        painter.rect_filled(key, 3.0, fill);
        let text = lay_out(look::bold_text(&text), KEY_SIDE, egui::TextStyle::Small);
        paint(key.center().x - text.size().x / 2.0, text, ink);
    }
    let colour = ui.visuals().text_color();
    let count = egui::RichText::new(choice.count.to_string());
    let count = lay_out(count, f32::INFINITY, egui::TextStyle::Body);
    let count_left = rect.right() - count.size().x;
    paint(count_left, count, ui.visuals().weak_text_color());
    let name = match on {
        true => look::bold_text(&choice.name),
        false => egui::RichText::new(&choice.name),
    };
    let name_left = key.right() + GAP;
    // One too long is cut short, so the count always shows.
    let name = lay_out(name, count_left - GAP - name_left, egui::TextStyle::Body);
    let cut = name.elided;
    paint(name_left, name, colour);
    let clicked = response.clicked();
    if cut {
        response.on_hover_text(&choice.name);
    }
    clicked
}
