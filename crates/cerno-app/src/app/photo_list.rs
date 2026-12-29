//! The strip and the grid, and the photos in them.

use cerno_core::{DeleteMark, Mark, Settings};
use eframe::egui::{self, emath::GuiRounding};

use super::{
    App, CELL_MARGIN, Changing, DASH, LINE_ABOVE, LINE_BELOW, LINE_GAP, OUTLINE_GAP, STRIP_BOX,
    TAG_PADDING, cell_height, forget_scroll, is_click, paint_fitted, start_afresh,
};
use crate::bursts::{Line, Place};
use crate::crop;
use crate::list::{self, Row, TagTexts};
use crate::look;
use crate::thumbs::{Thumb, Thumbs};

/// How far under that line the one that a burst's frames share is, and how thick it is.
const BURST_LINE: (f32, f32) = (3.0, 2.0);

/// The size of the warning sign in place of a thumbnail that can't be made.
const FAILED_SIGN: f32 = 28.0;

impl App {
    /// The strip of thumbnails, one for each photo in view. Only those on screen are drawn and
    /// loaded (D-33). A key that moves the current photo scrolls it into view.
    pub(super) fn strip(&mut self, ui: &mut egui::Ui) {
        let cell = egui::vec2(
            STRIP_BOX.x + 2.0 * CELL_MARGIN,
            cell_height(ui, STRIP_BOX.y),
        );
        let reveal = std::mem::take(&mut self.reveal);
        let jump = std::mem::take(&mut self.jump);
        let mut picked = None;
        let (current, other) = (self.current.index(), self.other());
        let (rows, thumbs, marks) = (&self.rows, &mut self.thumbs, &self.marks);
        let changing = Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        };
        let bursts = &self.bursts;
        let settings = &self.settings.in_use;
        let selection = &self.selection;
        let in_view = &mut self.in_view;
        // The mouse wheel scrolls the strip sideways, without Shift.
        ui.style_mut().always_scroll_the_only_direction = true;
        let area_name = "strip";
        start_afresh(ui, area_name, self.picks);
        let mut area = egui::ScrollArea::horizontal()
            .id_salt(area_name)
            .auto_shrink(false);
        if jump && let Some(i) = current {
            forget_scroll(ui, area_name);
            let whole = cell.x * rows.len() as f32;
            let offset = centred(i as f32 * cell.x, cell.x, ui.available_width(), whole);
            area = area.horizontal_scroll_offset(offset);
        }
        area.show_viewport(ui, |ui, viewport| {
            ui.set_width(cell.x * rows.len() as f32);
            ui.set_height(cell.y);
            let origin = ui.max_rect().min;
            let at = |i: usize| origin + egui::vec2(i as f32 * cell.x, 0.0);
            if reveal && let Some(i) = current {
                ui.scroll_to_rect(egui::Rect::from_min_size(at(i), cell), None);
            }
            let shown =
                current.is_some_and(|i| ui.is_rect_visible(egui::Rect::from_min_size(at(i), cell)));
            *in_view = still_in_view(ui, *in_view || reveal, shown);
            // One cell past the right edge too, as egui's `show_rows` does, so its thumbnail
            // is loading before it scrolls into view.
            let first = ((viewport.min.x / cell.x).floor().max(0.0) as usize).min(rows.len());
            let end = ((viewport.max.x / cell.x).ceil().max(0.0) as usize + 1).min(rows.len());
            let shown = &rows[first..end];
            // The other side shows its thumbnail while its picture loads.
            let beside = other.filter(|i| !(first..end).contains(i));
            let beside = beside.and_then(|i| rows.get(i));
            let wanted = shown.iter().chain(beside);
            thumbs.want(wanted.map(|r| (r.key.as_path(), &r.photo)));
            ui.skip_ahead_auto_ids(first);
            for (row, i) in shown.iter().zip(first..) {
                let rect = egui::Rect::from_min_size(at(i), cell);
                let photo = Cell {
                    row,
                    mark: marks.get(&row.key),
                    cropped: marks.applied_crop(&row.key).is_some(),
                    bordered: marks.border(&row.key).is_some(),
                    burst: bursts.shown(rows, i),
                    on: current == Some(i),
                    beside: other == Some(i),
                    selected: selection.contains(&row.key),
                };
                let thumb = thumb_of(thumbs, changing, row);
                let response = photo_cell(ui, rect, photo, settings, thumb);
                if response.clicked() {
                    picked = Some(i);
                }
                self.menu.open_on(&response, &row.photo);
            }
        });
        if let Some(i) = picked {
            self.click_photo(ui, i);
        }
    }

    /// The grid: rows of thumbnails, as many to a row as fit. Only the rows on
    /// screen are drawn and loaded (D-33). A key that moves the current photo scrolls it into
    /// view.
    pub(super) fn grid(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        // Too narrow to show anything, as in a window squeezed narrow.
        if width < 1.0 {
            return;
        }
        ui.painter().rect_filled(ui.clip_rect(), 0.0, look::FILM);
        let columns = self.columns;
        let cell_width = (width / columns as f32).floor();
        let thumb_height = ((cell_width - 2.0 * CELL_MARGIN).max(0.0) * 2.0 / 3.0).round();
        let cell = egui::vec2(cell_width, cell_height(ui, thumb_height));
        let reveal = std::mem::take(&mut self.reveal);
        let jump = std::mem::take(&mut self.jump);
        let mut picked = None;
        let (current, other) = (self.current.index(), self.other());
        let (rows, thumbs, marks) = (&self.rows, &mut self.thumbs, &self.marks);
        let changing = Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        };
        let bursts = &self.bursts;
        let settings = &self.settings.in_use;
        let selection = &self.selection;
        let in_view = &mut self.in_view;
        let lines = rows.len().div_ceil(columns);
        let area_name = "grid";
        start_afresh(ui, area_name, self.picks);
        let mut area = egui::ScrollArea::vertical()
            .id_salt(area_name)
            .auto_shrink(false);
        if jump && let Some(i) = current {
            forget_scroll(ui, area_name);
            let (top, whole) = ((i / columns) as f32 * cell.y, lines as f32 * cell.y);
            let offset = centred(top, cell.y, ui.available_height(), whole);
            area = area.vertical_scroll_offset(offset);
        }
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(cell.y * lines as f32);
            let origin = ui.max_rect().min;
            let at = |i: usize| {
                let (line, column) = (i / columns, i % columns);
                origin + egui::vec2(column as f32 * cell.x, line as f32 * cell.y)
            };
            if reveal && let Some(i) = current {
                ui.scroll_to_rect(egui::Rect::from_min_size(at(i), cell), None);
            }
            let shown =
                current.is_some_and(|i| ui.is_rect_visible(egui::Rect::from_min_size(at(i), cell)));
            *in_view = still_in_view(ui, *in_view || reveal, shown);
            let first_line = (viewport.min.y / cell.y).floor().max(0.0) as usize;
            let end_line = (viewport.max.y / cell.y).ceil().max(0.0) as usize + 1;
            let first = (first_line * columns).min(rows.len());
            let end = (end_line * columns).min(rows.len());
            let shown = &rows[first..end];
            // The other side shows its thumbnail while its picture loads.
            let beside = other.filter(|i| !(first..end).contains(i));
            let beside = beside.and_then(|i| rows.get(i));
            let wanted = shown.iter().chain(beside);
            thumbs.want(wanted.map(|r| (r.key.as_path(), &r.photo)));
            ui.skip_ahead_auto_ids(first);
            for (row, i) in shown.iter().zip(first..) {
                let rect = egui::Rect::from_min_size(at(i), cell);
                let photo = Cell {
                    row,
                    mark: marks.get(&row.key),
                    cropped: marks.applied_crop(&row.key).is_some(),
                    bordered: marks.border(&row.key).is_some(),
                    burst: bursts.shown(rows, i),
                    on: current == Some(i),
                    beside: other == Some(i),
                    selected: selection.contains(&row.key),
                };
                let thumb = thumb_of(thumbs, changing, row);
                let response = photo_cell(ui, rect, photo, settings, thumb);
                if response.clicked() {
                    picked = Some(i);
                }
                self.menu.open_on(&response, &row.photo);
            }
        });
        if let Some(i) = picked {
            self.click_photo(ui, i);
        }
    }

    /// A click on photo `i` in the strip or the grid makes it current and selects no photo. With
    /// Ctrl or Cmd, it selects the photo, or takes it out of the selection, and the current photo
    /// stays where it is. In side by side, a click on the other side's photo makes that side active.
    fn click_photo(&mut self, ui: &egui::Ui, i: usize) {
        if ui.input(click_modifiers).command {
            self.selection.toggle(&self.rows[i].key);
        } else {
            self.selection.clear();
            self.go_to(i);
            self.in_view = true;
        }
    }
}

/// The keys held down as the click in this frame came up. Those of the frame can differ, when a key
/// was let go of in the same frame. A click from a screen reader has no button, and gets those.
fn click_modifiers(input: &egui::InputState) -> egui::Modifiers {
    match input.events.iter().rfind(|event| is_click(event)) {
        Some(egui::Event::PointerButton { modifiers, .. }) => *modifiers,
        _ => input.modifiers,
    }
}

/// Whether the view still shows the current photo, or is on its way to it. `was` is the answer for
/// the last frame, and `shown` says that the photo is on screen in this one.
fn still_in_view(ui: &egui::Ui, was: bool, shown: bool) -> bool {
    // A scroll that a key started has none of these.
    let scrolling = ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO || i.pointer.any_down());
    shown || was && !scrolling
}

/// How far to scroll a view `room` long, for the cell that starts at `start` to be in its middle, or
/// as near as the ends of the `whole` content let it.
fn centred(start: f32, cell: f32, room: f32, whole: f32) -> f32 {
    (start - (room - cell) / 2.0).min(whole - room).max(0.0)
}

/// One photo's cell in the strip or the grid: its thumbnail fitted in the middle, and a line under
/// it (D-111). Its label names the photo, its kind, its subfolder and its place in its burst, and
/// says whether it's selected, for screen readers.
fn photo_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    cell: Cell<'_>,
    settings: &Settings,
    thumb: Thumb,
) -> egui::Response {
    let Cell {
        row,
        mark,
        burst,
        on,
        beside,
        selected,
        ..
    } = cell;
    // Not `Sense::click()`, which takes keyboard focus too. The arrow keys move the current photo,
    // and a focused one would look like a second current one.
    let response = ui.allocate_rect(rect, egui::Sense::CLICK);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, label(cell))
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let inside = rect.shrink(CELL_MARGIN);
    let line = inside.with_max_y(rect.bottom() - LINE_BELOW);
    let line = line.with_min_y(line.bottom() - ui.text_style_height(&egui::TextStyle::Small));
    let frame = inside.with_max_y(line.top() - LINE_ABOVE);
    let tag = mark.and_then(|mark| list::short_tag_texts(mark, &settings.targets));
    photo_line(ui, line, cell, tag);
    if let Some((_, shared)) = burst {
        burst_line(ui, rect, shared);
    }
    // The photo itself, which the outline and the delete mark go on. A portrait photo is narrower
    // than the box.
    let mut photo = frame;
    let mut failed_sign = None;
    match thumb {
        Thumb::Ready(texture) => {
            // A photo marked for delete shows dimmed.
            let tint = match mark {
                Some(Mark::Delete) => look::DIMMED,
                _ => egui::Color32::WHITE,
            };
            photo = paint_fitted(ui, texture, frame, tint);
        }
        // A box squeezed to nothing.
        _ if !frame.is_positive() => {}
        Thumb::Loading => {
            ui.painter()
                .rect_filled(frame, 2.0, ui.visuals().faint_bg_color);
        }
        Thumb::Failed => {
            ui.painter().rect_stroke(
                frame,
                2.0,
                egui::Stroke::new(1.0, look::EDGE),
                egui::StrokeKind::Inside,
            );
            let side = frame.size().min_elem().min(FAILED_SIGN);
            let side = egui::Vec2::splat(side);
            failed_sign = Some(egui::Rect::from_center_size(frame.center(), side));
        }
    }
    // Around the photo itself, with a gap that keeps it apart from the photo's own colours
    // (D-119). Each ring's width and colour, from the photo out. They fit in the cell's margin.
    let rings: &[(f32, egui::Color32)] = match (on || beside, selected) {
        (true, true) => &[(2.0, look::HERE), (1.0, look::SELECTED)],
        (true, false) => &[(3.0, look::HERE)],
        (false, true) => &[(2.0, look::SELECTED)],
        (false, false) if response.hovered() => &[(1.0, look::EDGE)],
        (false, false) => &[],
    };
    if photo.is_positive() {
        let mut edge = photo.expand(OUTLINE_GAP);
        for &(width, colour) in rings {
            let stroke = egui::Stroke::new(width, colour);
            // The other side's photo has a dashed one.
            if beside && colour == look::HERE {
                dashed_outline(ui, edge.expand(width / 2.0), stroke);
            } else {
                ui.painter()
                    .rect_stroke(edge, 0.0, stroke, egui::StrokeKind::Outside);
            }
            edge = edge.expand(width);
        }
    }
    if mark == Some(&Mark::Delete) && photo.is_positive() {
        match settings.delete_mark {
            DeleteMark::Dot => delete_dot(ui, photo),
            DeleteMark::Cross => delete_cross(ui, photo),
        }
    }
    // Over the cross, which meets in the same place.
    if let Some(sign) = failed_sign {
        look::warning_sign(ui.painter(), sign);
    }
    // The line has only the target's key, so its name is here.
    let about = || {
        let target = mark.and_then(|mark| list::tag_texts(mark, &settings.targets)?.next());
        let target = target.map_or(String::new(), |target| format!("  ·  {target}"));
        format!("{}{target}{}", row.name, cell.edits())
    };
    // `on_hover_text` would make the text for every thumbnail on every frame.
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(about()));
    response.on_hover_ui(|ui| {
        // A mark made while it shows makes it longer.
        ui.set_max_width(ui.spacing().tooltip_width);
        ui.label(about());
    })
}

/// The line under a thumbnail (D-111): the end of the photo's name, the badges of its kind, crop and border,
/// and at the right the first of the `tag` texts that fits.
fn photo_line(ui: &egui::Ui, line: egui::Rect, cell: Cell<'_>, tag: Option<TagTexts<'_>>) {
    let Cell {
        row,
        cropped,
        bordered,
        on,
        ..
    } = cell;
    // What a cell in a tiny window has no room for is cut off. A tag keeps room for its colour, which
    // shows the mark even with no text.
    let kept = tag.as_ref().map_or(0.0, |_| 2.0 * TAG_PADDING + LINE_GAP);
    let painter = ui.painter_at(line.with_max_x(line.right() - kept));
    let font = egui::TextStyle::Small.resolve(ui.style());
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let write = |left: f32, part: &str, colour| {
        let at = egui::pos2(left, line.top());
        let written = painter.text(at, egui::Align2::LEFT_TOP, part, font.clone(), colour);
        written.right() + LINE_GAP
    };
    let number = if on { text } else { weak };
    let mut left = write(line.left(), list::name_end(&row.name), number);
    if let Some(badge) = list::kind_badge(row.kind) {
        left = write(left, badge, weak);
    }
    if cropped {
        crop::badge(&painter, line, left, weak);
        left += crop::badge_width(line.height()) + LINE_GAP;
    }
    if bordered {
        crop::border_badge(&painter, line, left, weak);
        left += crop::BORDER_BADGE_WIDTH + LINE_GAP;
    }
    let Some(tag) = tag else {
        return;
    };
    let room = line.right() - left - 2.0 * TAG_PADDING;
    // With no room for any of them, the tag has no text.
    let text = look::first_that_fits(ui, tag, room, &egui::TextStyle::Small);
    let width = text.as_ref().map_or(0.0, |text| text.size().x) + 2.0 * TAG_PADDING;
    let fill = line.with_min_x(line.right() - width);
    let painter = ui.painter_at(line);
    painter.rect_filled(fill, 2.0, look::MOVE);
    if let Some(text) = text {
        let at = fill.min + egui::vec2(TAG_PADDING, 0.0);
        painter.galley(at, text, look::ON_MOVE);
    }
}

/// The line that the frames of a burst share (D-99), at the bottom of the cell in `rect`. It reaches the
/// edge of the cell on a side where the burst goes on, so the lines of two cells are one.
fn burst_line(ui: &egui::Ui, rect: egui::Rect, line: Line) {
    let end = |goes_on: bool| if goes_on { 0.0 } else { CELL_MARGIN };
    let (gap, thickness) = BURST_LINE;
    let top = rect.bottom() - LINE_BELOW + gap;
    let line = egui::Rect::from_min_max(
        egui::pos2(rect.left() + end(line.before), top),
        egui::pos2(rect.right() - end(line.after), top + thickness),
    );
    let line = line.round_to_pixels(ui.pixels_per_point());
    ui.painter().rect_filled(line, 0.0, look::BURST);
}

/// The mark on a photo marked for delete: a red dot with a cross and a thin white ring, in the top
/// right corner of `photo` (D-111). Drawn as lines, since the fonts have no such sign.
fn delete_dot(ui: &egui::Ui, photo: egui::Rect) {
    // The dot and its inset are 22 points across. On a photo too thin for that, such as a
    // panorama, all of it shrinks to fit the shorter side, so it stays on the photo.
    let scale = (photo.size().min_elem() / 22.0).min(1.0);
    let (radius, inset) = (9.0 * scale, 2.0 * scale);
    let centre = photo.right_top() + egui::vec2(-radius - inset, radius + inset);
    let painter = ui.painter();
    painter.circle_filled(centre, radius, look::DELETE);
    // The ring makes the dot stand out on a red photo too.
    let ring = egui::Stroke::new(1.5 * scale, look::ON_DELETE);
    painter.circle_stroke(centre, radius + ring.width / 2.0, ring);
    let stroke = egui::Stroke::new(2.0 * scale, look::ON_DELETE);
    let d = radius * 0.45;
    for arm in [egui::vec2(d, d), egui::vec2(d, -d)] {
        painter.line_segment([centre - arm, centre + arm], stroke);
    }
}

/// The other mark on a photo marked for delete: a red cross over all of `photo` (D-111), of two
/// slightly bent strokes with a dark edge.
fn delete_cross(ui: &egui::Ui, photo: egui::Rect) {
    // Where each stroke starts, the point it bends towards and where it ends, as parts of the photo.
    const STROKES: [[(f32, f32); 3]; 2] = [
        [(0.07, 0.09), (0.55, 0.47), (0.93, 0.93)],
        [(0.93, 0.07), (0.44, 0.55), (0.06, 0.91)],
    ];
    // Thinner on a photo too thin for it, such as a panorama, but never too faint to see.
    let width = (photo.size().min_elem() * 0.08).clamp(1.0, 4.0);
    let painter = ui.painter();
    // The edge of both first, so neither cuts through the other's red.
    for (width, colour) in [(width * 1.5, look::CROSS_EDGE), (width, look::DELETE_CROSS)] {
        for stroke in STROKES {
            let points = stroke.map(|(x, y)| photo.min + egui::vec2(x, y) * photo.size());
            painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                points,
                false,
                egui::Color32::TRANSPARENT,
                egui::Stroke::new(width, colour),
            ));
            for end in [points[0], points[2]] {
                painter.circle_filled(end, width / 2.0, colour);
            }
        }
    }
}

/// A dashed outline along `edge`, with a corner of the line at each corner.
fn dashed_outline(ui: &egui::Ui, edge: egui::Rect, stroke: egui::Stroke) {
    let half = stroke.width / 2.0;
    let sides = [
        (edge.left_top(), edge.right_top(), egui::vec2(half, 0.0)),
        (edge.right_top(), edge.right_bottom(), egui::vec2(0.0, half)),
        (
            edge.right_bottom(),
            edge.left_bottom(),
            egui::vec2(-half, 0.0),
        ),
        (edge.left_bottom(), edge.left_top(), egui::vec2(0.0, -half)),
    ];
    for (from, to, past) in sides {
        let (from, to) = (from - past, to + past);
        // An odd number of dashes and gaps as long, so each side starts and ends with a dash.
        let length = (to - from).length();
        let parts = 2.0 * (length / (2.0 * DASH)).round().max(1.0) + 1.0;
        let dash = length / parts;
        let line = egui::Shape::dashed_line(&[from, to], stroke, dash, dash);
        ui.painter().extend(line);
    }
}

/// What to show for a photo's thumbnail, as `picture_of` does for its picture.
fn thumb_of<'a>(thumbs: &'a mut Thumbs, changing: Changing<'_>, row: &Row) -> Thumb<'a> {
    match thumbs.get(&row.key) {
        Thumb::Failed if changing.has(&row.key, &row.photo) => Thumb::Loading,
        thumb => thumb,
    }
}

/// What a cell in the strip or the grid shows.
#[derive(Clone, Copy)]
struct Cell<'a> {
    row: &'a Row,
    mark: Option<&'a Mark>,
    /// It has a crop that Cerno applies.
    cropped: bool,
    bordered: bool,
    /// Its place in its burst, and the line it shares with the frames beside it.
    burst: Option<(Place, Line)>,
    /// It's the current photo.
    on: bool,
    /// It's the other side's photo, in side by side.
    beside: bool,
    /// It's one of the photos selected.
    selected: bool,
}

impl Cell<'_> {
    fn edits(&self) -> &'static str {
        match (self.cropped, self.bordered) {
            (true, true) => "  ·  Cropped  ·  With a border",
            (true, false) => "  ·  Cropped",
            (false, true) => "  ·  With a border",
            (false, false) => "",
        }
    }
}

/// A photo's name, kind, subfolder, place in its burst, mark, crop, border and selection, as a screen
/// reader says them.
fn label(cell: Cell<'_>) -> String {
    let Cell {
        row,
        mark,
        burst,
        beside,
        selected,
        ..
    } = cell;
    let mut text = format!("{}  ·  {}", row.name, list::kind_label(row.kind));
    if let Some(sub) = &row.subfolder {
        text.push_str(&format!("  ·  {}", sub.display()));
    }
    if let Some((place, _)) = burst {
        text.push_str(&format!("  ·  {}", place.label()));
    }
    if let Some(mark) = mark {
        text.push_str(&format!("  ·  {}", list::mark_label(mark)));
    }
    text.push_str(cell.edits());
    if beside {
        text.push_str("  ·  On the other side");
    }
    if selected {
        text.push_str("  ·  Selected");
    }
    text
}
