//! The Show section under the folder tree: the filters by mark, each with how many of the folder's
//! photos it takes (D-37).

use eframe::egui;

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

/// The width of the bar at the left of the current filter.
const BAR: f32 = 3.0;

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
        egui::ScrollArea::vertical()
            .id_salt("filters")
            .auto_shrink(false)
            // Never taller than its space.
            .min_scrolled_height(0.0)
            .show(ui, |ui| {
                let clicked = |choice: &&Choice| row(ui, choice, choice.filter == *picked);
                // Every row is drawn, whichever is clicked.
                let clicked: Vec<_> = choices.iter().filter(clicked).collect();
                clicked.first().map(|choice| choice.filter.clone())
            })
            .inner
    })
    .inner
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
    if !ui.is_rect_visible(rect) {
        return response.clicked();
    }
    let painter = ui.painter();
    let lit = egui::Rect::from_x_y_ranges(ui.clip_rect().x_range(), rect.y_range());
    if on || response.hovered() {
        painter.rect_filled(lit, 0.0, look::ROW);
    }
    if on {
        let bar = lit.with_max_x(lit.left() + BAR);
        painter.rect_filled(bar, 0.0, look::HERE);
    }
    if response.has_focus() {
        let outline = egui::Stroke::new(2.0, look::HERE);
        painter.rect_stroke(rect, 2.0, outline, egui::StrokeKind::Inside);
    }
    let middle = rect.center().y;
    // The filters with no key leave its place empty, so the names line up.
    let key = egui::Rect::from_min_size(
        egui::pos2(rect.left() + BAR, middle - KEY_SIDE / 2.0),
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
    paint(name_left, name, colour);
    response.clicked()
}
