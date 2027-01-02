//! Crop mode (D-25): the box that the current photo's crop is drawn with, how it shows over the
//! picture, and the crop bar under it. Nothing in it covers the photo (D-113).

use std::path::{Path, PathBuf};

use cerno_core::{Crop, SavedCrop};
use eframe::egui;

use crate::crop_box::{self, CropBox, Hold, Point};
use crate::picture::Shape;
use crate::zoom_level::Unsharp;
use crate::{crop, key_list, look, marks, zoom_level};

/// The space around the picture at fit, so the handles on its edges show whole.
pub const AROUND: f32 = 12.0;

/// How dark the picture is while there's no box, in percent.
const NO_BOX: u8 = 35;

/// A handle: the length and width of an edge's, and the side of a corner's.
const EDGE_HANDLE: egui::Vec2 = egui::vec2(30.0, 4.0);
const CORNER_HANDLE: f32 = 11.0;

/// An arrow: half its width, how far its tip is from its ends, and how far the tip is from the box's edge.
const ARROW: (f32, f32) = (9.0, 9.0);
const ARROW_IN: f32 = 16.0;

/// The least width or height that a box shows with to have arrows that way.
const ARROWS_FIT: f32 = 90.0;

/// The space in the crop bar: around it, between its lines, and between its two groups of buttons.
const BAR_MARGIN: f32 = 12.0;
const LINE_GAP: f32 = 8.0;
const GROUP_GAP: f32 = 24.0;

const SAVE: &str = "Save";
const CANCEL: &str = "Cancel";
const REMOVE: &str = "Remove crop";

/// A kind of crop, in the order that C steps through them (D-53).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kind(usize);

/// Each kind's name, and its ratio with the long side first. Free has none.
const KINDS: [(&str, Option<(u8, u8)>); 6] = [
    ("Free", None),
    ("3:2", Some((3, 2))),
    ("1:1", Some((1, 1))),
    ("4:5", Some((5, 4))),
    ("3:4", Some((4, 3))),
    ("16:9", Some((16, 9))),
];

impl Kind {
    const FREE: Kind = Kind(0);

    fn ratio(self) -> Option<(u8, u8)> {
        KINDS[self.0].1
    }

    fn next(self) -> Kind {
        Kind((self.0 + 1) % KINDS.len())
    }
}

/// What a button of the crop bar does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarButton {
    Kind(Kind),
    Save,
    Cancel,
    Remove,
}

/// What to do with the box when it's saved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ToSave {
    /// There's no box, so the saved crop stays as it is.
    NoBox,
    /// The box is the saved crop's.
    Same,
    /// The box has the whole photo in it, which is the same as no crop.
    Whole,
    /// A crop of the photo as its files store it.
    Crop(Crop),
}

/// Crop mode on one photo.
#[derive(Debug)]
pub struct CropMode {
    /// The photo, by the path of its files without the extension.
    base: PathBuf,
    kind: Kind,
    /// The size and the orientation that the picture has. None until it has loaded.
    shape: Option<Shape>,
    /// The saved crop, as last seen.
    saved: Option<Crop>,
    /// The crop's box. None until it's drawn, and until the picture has loaded.
    area: Option<CropBox>,
    drag: Option<Drag>,
    /// Where the crop bar is in the window's height, for a message to show over it. None until it's drawn.
    pub bar_at: Option<egui::Rangef>,
}

/// A drag with the left button.
#[derive(Debug, Clone, Copy)]
struct Drag {
    hold: Hold,
    /// Where it started on the photo.
    from: Point,
    /// The box then.
    start: Option<CropBox>,
}

fn size_of(shape: Shape) -> Point {
    [f64::from(shape.0.0), f64::from(shape.0.1)]
}

/// The box of `crop`, a crop of the stored photo, on the photo as it shows. It has the pixels that export
/// keeps, which are counted on the stored photo.
fn box_of(crop: Crop, shape: Shape) -> CropBox {
    let [width, height] = size_of(shape);
    // These orientations turn the photo by a quarter.
    let stored = match shape.1 {
        5..=8 => [height, width],
        _ => [width, height],
    };
    let exact = CropBox::of(crop, stored).crop();
    CropBox::of(exact.upright(shape.1), size_of(shape))
}

/// What `crop` keeps of a photo that shows with this shape: its width and height at 100%, and the part of
/// the picture that it is, from (0, 0) to (1, 1). It's the whole photo without a crop.
pub fn kept(crop: Option<Crop>, shape: Shape) -> ((u32, u32), egui::Rect) {
    let Some(area) = crop.map(|crop| box_of(crop, shape)) else {
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        return (shape.0, whole);
    };
    let [width, height] = area.size().map(|side| side.round() as u32);
    let [left, top, right, bottom] = area.crop().edges().map(|edge| edge as f32);
    let part = egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom));
    ((width, height), part)
}

impl CropMode {
    /// Crop mode on the photo of the row with this key.
    pub fn new(key: &Path) -> CropMode {
        CropMode {
            base: marks::base(key),
            kind: Kind::FREE,
            shape: None,
            saved: None,
            area: None,
            drag: None,
            bar_at: None,
        }
    }

    /// Whether it's on the photo of the row with this key. The key changes when the photo gets or loses
    /// its JPEG.
    pub fn is_on(&self, key: &Path) -> bool {
        self.base == marks::base(key)
    }

    /// Takes in the `shape` of the picture that shows. The first one opens the `saved` crop, unless a ratio
    /// was picked meanwhile. When the photo turns after that, the box turns with it (D-105).
    pub fn lay_out(&mut self, shape: Shape, saved: Option<Crop>) {
        if self.shape == Some(shape) {
            return;
        }
        let photo = size_of(shape);
        let before = self.shape.replace(shape);
        self.saved = saved;
        self.drag = None;
        self.area = match (before, self.kind.ratio()) {
            (None, None) => saved.map(|crop| box_of(crop, shape)),
            (None, Some(ratio)) => Some(CropBox::largest(photo, ratio)),
            (Some(before), ratio) => self.area.map(|area| {
                let stored = area.crop().stored(before.1);
                let turned = box_of(stored, shape);
                match ratio {
                    Some(ratio) => CropBox::largest(photo, ratio).centred_on(&turned),
                    None => turned,
                }
            }),
        };
    }

    /// Takes in the crop that's `saved` now. A box that still is the saved crop's follows a change that another
    /// app made to it, so that saving it can't bring the old crop back.
    pub fn take_saved(&mut self, saved: Option<Crop>) {
        let Some(shape) = self.shape.filter(|_| saved != self.saved) else {
            return;
        };
        let before = self.saved.map(|crop| box_of(crop, shape));
        self.saved = saved;
        if self.kind == Kind::FREE && self.area == before {
            self.area = saved.map(|crop| box_of(crop, shape));
            self.drag = None;
        }
    }

    /// Goes on to the next kind of crop (D-53).
    pub fn step(&mut self) {
        self.pick(self.kind.next());
    }

    /// Sets the kind of crop. A ratio sets its box, and Free clears the box (D-34, D-43).
    pub fn pick(&mut self, kind: Kind) {
        self.kind = kind;
        self.drag = None;
        self.area = (kind.ratio().zip(self.shape))
            .map(|(ratio, shape)| CropBox::largest(size_of(shape), ratio));
    }

    /// What saving the box comes to, given the crop that's `saved` now. None until the picture has loaded.
    pub fn to_save(&self, saved: Option<Crop>) -> Option<ToSave> {
        let shape = self.shape?;
        let saved = saved.map(|crop| box_of(crop, shape));
        Some(match self.area {
            None => ToSave::NoBox,
            area if area == saved => ToSave::Same,
            Some(area) if area.is_whole() => ToSave::Whole,
            Some(area) => ToSave::Crop(area.crop().stored(shape.1)),
        })
    }

    /// Draws, moves or resizes the box with the drag that `response` has, over the photo's `picture`. Sets
    /// the pointer's shape to what a drag would do.
    pub fn drag(&mut self, ui: &egui::Ui, response: &egui::Response, picture: egui::Rect) {
        let Some(shape) = self.shape.filter(|_| picture.is_positive()) else {
            return;
        };
        let photo = size_of(shape);
        let is_free = self.kind == Kind::FREE;
        let shown = self.area.map(|area| area.on_screen(picture));
        let hold = |at| match shown {
            // Wherever the drag starts, it moves the box (D-34).
            _ if !is_free => Hold::Inside,
            Some(shown) => CropBox::hold(shown, at),
            None => Hold::Outside,
        };
        let primary = egui::PointerButton::Primary;
        if response.drag_started_by(primary)
            && let Some(at) = ui.input(|i| i.pointer.press_origin())
        {
            self.drag = Some(Drag {
                hold: hold(at),
                from: crop_box::on_photo(at, picture, photo),
                start: self.area,
            });
        }
        let is_dragged = response.dragged_by(primary);
        if let (Some(drag), Some(at), true) =
            (self.drag, response.interact_pointer_pos(), is_dragged)
        {
            let to = crop_box::on_photo(at, picture, photo);
            let by = [0, 1].map(|i| to[i] - drag.from[i]);
            let new = match drag.hold {
                Hold::Inside => drag.start.map(|start| start.moved(by)),
                Hold::Edges(edges) => drag.start.map(|start| start.resized(edges, by)),
                Hold::Outside => CropBox::drawn(drag.from, to, photo),
            };
            // One too small to be a box leaves the box there was.
            self.area = new.or(drag.start);
        }
        if !ui.input(|i| i.pointer.primary_down()) {
            self.drag = None;
        }
        let held = self.drag.map(|drag| drag.hold);
        if let Some(hold) = held.or_else(|| response.hover_pos().map(hold)) {
            ui.ctx().set_cursor_icon(cursor(hold));
        }
    }

    /// Draws the box over the photo's `picture`, where that's in `space`, with everything outside the box
    /// `darkness` percent dark (D-40).
    pub fn show(&self, ui: &egui::Ui, space: egui::Rect, picture: egui::Rect, darkness: u8) {
        let painter = ui.painter().with_clip_rect(space);
        let photo = picture.intersect(space);
        let dark = |percent: u8| {
            let alpha = f32::from(percent.min(100)) / 100.0;
            egui::Color32::from_black_alpha((alpha * 255.0).round() as u8)
        };
        let Some(area) = self.area else {
            painter.rect_filled(photo, 0.0, dark(NO_BOX));
            return;
        };
        let shown = area.on_screen(picture);
        for side in around(photo, shown) {
            painter.rect_filled(side, 0.0, dark(darkness));
        }
        let outline = |width, colour| {
            let stroke = egui::Stroke::new(width, colour);
            painter.rect_stroke(shown, 0.0, stroke, egui::StrokeKind::Middle);
        };
        // The light line is on a dark one, so it shows on a white photo too.
        outline(crop::SHADE_WIDTH, look::SHADE);
        outline(crop::WIDTH, egui::Color32::WHITE);
        if self.kind == Kind::FREE {
            handles(&painter, shown);
        }
        // In the part that's in view, which can be a small part of a zoomed box.
        let in_view = shown.intersect(space);
        arrows(&painter, in_view, area.room());
        if in_view.is_positive() {
            let [width, height] = area.size();
            let label = format!("Crop, {width} × {height} pixels");
            look::name_painted(ui, "crop box", in_view, egui::Role::Image, &label);
        }
    }

    /// How to go on, for the crop bar.
    fn hint(&self, saved: Option<SavedCrop>) -> &'static str {
        match (self.kind, self.area) {
            (Kind::FREE, None) if saved == Some(SavedCrop::Damaged) => DAMAGED,
            (Kind::FREE, None) => DRAW,
            (Kind::FREE, Some(_)) => RESIZE,
            _ => MOVE,
        }
    }

    /// Draws the crop bar in `ui`: how to go on and the zoom, then the ratios and the buttons. Remove crop
    /// is there when the photo has a `saved` crop to remove. A photo that can't show sharp at its zoom
    /// says why, `unsharp`, in place of how to go on, so the bar is as high either way. Gives the button pressed.
    pub fn bar(
        &self,
        ui: &mut egui::Ui,
        saved: Option<SavedCrop>,
        zoom: Option<f32>,
        unsharp: Option<Unsharp>,
    ) -> Option<BarButton> {
        let mut pressed = None;
        let lines = Lines::new(ui, ui.available_width());
        let (hint, _) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), lines.hint),
            egui::Sense::hover(),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(hint), |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if let Some(scale) = zoom {
                    let text = zoom_level::text(scale);
                    let label = ui.weak(&text);
                    look::name_for_readers(&label, format!("Zoomed to {text}"));
                }
                ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                    let hint = unsharp.map_or_else(|| self.hint(saved), Unsharp::text);
                    ui.add(egui::Label::new(hint).wrap());
                });
            });
        });
        ui.spacing_mut().item_spacing.y = LINE_GAP;
        let kinds = |ui: &mut egui::Ui, pressed: &mut Option<BarButton>| {
            for (i, (name, _)) in KINDS.iter().enumerate() {
                let is_lit = self.kind == Kind(i);
                let button = egui::Button::selectable(is_lit, *name);
                if ui.add(look::lit(button, is_lit)).clicked() {
                    *pressed = Some(BarButton::Kind(Kind(i)));
                }
            }
        };
        // From right to left.
        let actions = |ui: &mut egui::Ui, pressed: &mut Option<BarButton>| {
            let mut add = |ui: &mut egui::Ui, button: egui::Button<'_>, key: &str, does| {
                let button = ui.add(button);
                let button = button.on_hover_ui(|ui| key_list::show_cap(ui, key));
                if button.clicked() {
                    *pressed = Some(does);
                }
            };
            add(ui, look::finish_button(SAVE), "Enter", BarButton::Save);
            add(ui, egui::Button::new(CANCEL), "Esc", BarButton::Cancel);
            if saved.is_some_and(SavedCrop::is_removable) {
                let button = egui::Button::new(REMOVE);
                add(ui, button, "Backspace", BarButton::Remove);
            }
        };
        let right = egui::Layout::right_to_left(egui::Align::Center);
        if lines.one_row {
            ui.horizontal(|ui| {
                kinds(ui, &mut pressed);
                ui.with_layout(right, |ui| actions(ui, &mut pressed));
            });
        } else {
            ui.horizontal_wrapped(|ui| kinds(ui, &mut pressed));
            let right = right.with_main_wrap(true);
            ui.horizontal(|ui| ui.with_layout(right, |ui| actions(ui, &mut pressed)));
        }
        pressed
    }
}

/// How to go on: with a saved crop that can't be read, with no box, with a free one, and with a ratio's.
const DAMAGED: &str = "The saved crop can't be read. Remove it, or drag to draw a new one.";
const DRAW: &str = "Drag across the picture to draw a crop. C steps to a fixed ratio.";
const RESIZE: &str = "Drag an edge or a corner to resize the crop, or its inside to move it.";
const MOVE: &str = "Drag to move the crop. C steps to the next ratio.";

/// The lines of the crop bar, for its width. They stay the same whatever the bar says, so the picture
/// stays where it is.
struct Lines {
    /// The height of the line that says how to go on.
    hint: f32,
    /// The ratios and the buttons fit in one row.
    one_row: bool,
    /// The height of all of them.
    height: f32,
}

impl Lines {
    fn new(ui: &egui::Ui, width: f32) -> Lines {
        let font = egui::TextStyle::Body.resolve(ui.style());
        let gap = ui.spacing().item_spacing.x;
        // Beside the zoom at its widest.
        let zoom = look::text_width(ui, "800%", egui::TextStyle::Body) + gap;
        let room = (width - zoom).max(1.0);
        let heights = [DAMAGED, DRAW, RESIZE, MOVE].map(|hint| {
            let colour = egui::Color32::WHITE;
            let text = ui
                .painter()
                .layout(hint.to_owned(), font.clone(), colour, room);
            text.size().y
        });
        let hint = heights.into_iter().fold(0.0, f32::max);
        let kinds = KINDS.map(|(name, _)| look::button_width(ui, name));
        let actions = [
            look::button_width(ui, look::bold_text(SAVE)),
            look::button_width(ui, CANCEL),
            look::button_width(ui, REMOVE),
        ];
        let row = |widths: &[f32]| widths.iter().sum::<f32>() + gap * (widths.len() - 1) as f32;
        let one_row = row(&kinds) + GROUP_GAP + row(&actions) <= width;
        // How many rows the buttons wrap into.
        let wrapped = |widths: &[f32]| {
            let (mut rows, mut used) = (1, 0.0);
            for button in widths {
                if used == 0.0 {
                    used = *button;
                } else if used + gap + button > width {
                    rows += 1;
                    used = *button;
                } else {
                    used += gap + button;
                }
            }
            rows
        };
        let rows = if one_row {
            1
        } else {
            wrapped(&kinds) + wrapped(&actions)
        };
        Lines {
            hint,
            one_row,
            height: hint + rows as f32 * (LINE_GAP + look::button_height(ui)),
        }
    }
}

/// Splits `whole` into the space for the picture and the crop bar's, which is under it. The bar's comes
/// with its margin and without it. In a window too short for both, the picture gives way first.
pub fn split(ui: &egui::Ui, whole: egui::Rect) -> (egui::Rect, egui::Rect, egui::Rect) {
    let width = (whole.width() - 2.0 * BAR_MARGIN).max(0.0);
    let height = Lines::new(ui, width).height + 2.0 * BAR_MARGIN;
    let top = (whole.bottom() - height).max(whole.top());
    let (picture, bar) = whole.split_top_bottom_at_y(top);
    (picture, bar, bar.shrink(BAR_MARGIN))
}

/// The parts of `photo` outside `shown`: over it, under it, and at its two sides.
fn around(photo: egui::Rect, shown: egui::Rect) -> Vec<egui::Rect> {
    let inner = shown.intersect(photo);
    if !inner.is_positive() {
        // The box is out of view.
        return vec![photo];
    }
    let middle = photo.with_min_y(inner.top()).with_max_y(inner.bottom());
    let mut sides = vec![
        photo.with_max_y(inner.top()),
        photo.with_min_y(inner.bottom()),
        middle.with_max_x(inner.left()),
        middle.with_min_x(inner.right()),
    ];
    sides.retain(egui::Rect::is_positive);
    sides
}

/// A handle on each edge and corner of the box `shown`.
fn handles(painter: &egui::Painter, shown: egui::Rect) {
    let handle = |at: egui::Pos2, size: egui::Vec2| {
        let rect = egui::Rect::from_center_size(at, size);
        painter.rect_filled(rect.expand(1.0), 2.0, look::SHADE);
        painter.rect_filled(rect, 2.0, egui::Color32::WHITE);
    };
    // A small box has no room for those on its edges.
    let has_room = |length: f32| length >= 2.0 * EDGE_HANDLE.x;
    if has_room(shown.width()) {
        handle(shown.center_top(), EDGE_HANDLE);
        handle(shown.center_bottom(), EDGE_HANDLE);
    }
    if has_room(shown.height()) {
        let upright = egui::vec2(EDGE_HANDLE.y, EDGE_HANDLE.x);
        handle(shown.left_center(), upright);
        handle(shown.right_center(), upright);
    }
    for corner in [
        shown.left_top(),
        shown.right_top(),
        shown.left_bottom(),
        shown.right_bottom(),
    ] {
        handle(corner, egui::Vec2::splat(CORNER_HANDLE));
    }
}

/// The arrows inside the box `shown`, each way that `room` says it can move (D-34): to the left, up, to
/// the right and down.
fn arrows(painter: &egui::Painter, shown: egui::Rect, room: [bool; 4]) {
    let ways = [
        (shown.left_center(), egui::vec2(-1.0, 0.0), shown.width()),
        (shown.center_top(), egui::vec2(0.0, -1.0), shown.height()),
        (shown.right_center(), egui::vec2(1.0, 0.0), shown.width()),
        (shown.center_bottom(), egui::vec2(0.0, 1.0), shown.height()),
    ];
    for ((edge, way, length), has_room) in ways.into_iter().zip(room) {
        if !has_room || length < ARROWS_FIT {
            continue;
        }
        let tip = edge - way * ARROW_IN;
        let (half, long) = ARROW;
        let ends = [1.0, -1.0].map(|side| tip - way * long + way.rot90() * half * side);
        let line = vec![ends[0], tip, ends[1]];
        for (width, colour) in [(6.0, look::SHADE), (3.0, egui::Color32::WHITE)] {
            painter.line(line.clone(), egui::Stroke::new(width, colour));
        }
    }
}

fn cursor(hold: Hold) -> egui::CursorIcon {
    match hold {
        Hold::Inside => egui::CursorIcon::Move,
        Hold::Edges([Some(_), None]) => egui::CursorIcon::ResizeHorizontal,
        Hold::Edges([None, _]) => egui::CursorIcon::ResizeVertical,
        Hold::Edges([Some(across), Some(down)]) if across == down => egui::CursorIcon::ResizeNwSe,
        Hold::Edges([Some(_), Some(_)]) => egui::CursorIcon::ResizeNeSw,
        Hold::Outside => egui::CursorIcon::Crosshair,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHAPE: Shape = ((600, 300), 1);

    fn mode(steps: usize, saved: Option<Crop>) -> CropMode {
        let mut mode = CropMode::new(Path::new("a.jpg"));
        (0..steps).for_each(|_| mode.step());
        mode.lay_out(SHAPE, saved);
        mode
    }

    #[test]
    fn a_ratio_picked_before_the_picture_loads_has_its_box_and_nothing_to_save_till_then() {
        let saved = Crop::new([0.0, 0.0, 0.5, 0.5]);
        let mut early = CropMode::new(Path::new("a.jpg"));
        early.step();
        assert_eq!(early.to_save(saved), None);
        early.lay_out(SHAPE, saved);
        assert_eq!(early.area.unwrap().size(), [450.0, 300.0]);
        // With none picked, the saved crop opens.
        assert_eq!(mode(0, saved).area.unwrap().size(), [300.0, 150.0]);
    }

    #[test]
    fn the_box_turns_with_the_photo() {
        // The left end of the stored photo, which is the top once it's turned to the right.
        let left = Crop::new([0.0, 0.0, 0.5, 1.0]);
        let turned = ((300, 600), 6);
        let mut free = mode(0, left);
        free.lay_out(turned, left);
        assert_eq!(free.area.unwrap().crop().edges(), [0.0, 0.0, 1.0, 0.5]);
        // It's the same crop of the stored photo, so there's nothing to save.
        assert_eq!(free.to_save(left), Some(ToSave::Same));

        let mut ratio = mode(1, None);
        ratio.area = ratio.area.map(|area| area.moved([-600.0, 0.0]));
        ratio.lay_out(turned, None);
        assert_eq!(ratio.area.unwrap().size(), [300.0, 450.0]);
        assert_eq!(ratio.area.unwrap().crop().edges(), [0.0, 0.0, 1.0, 0.75]);
    }

    #[test]
    fn the_box_has_the_pixels_that_export_keeps_of_a_turned_photo() {
        // Half of 601 pixels, which export counts on the stored photo.
        let right = Crop::new([0.5, 0.0, 1.0, 1.0]);
        let kept = f64::from(right.unwrap().pixels((601, 400))[2]);
        for (shape, size) in [
            (((601, 400), 1), [kept, 400.0]),
            (((601, 400), 3), [kept, 400.0]),
            (((400, 601), 6), [400.0, kept]),
            (((400, 601), 8), [400.0, kept]),
        ] {
            let mut mode = CropMode::new(Path::new("a.jpg"));
            mode.lay_out(shape, right);
            assert_eq!(mode.area.unwrap().size(), size, "{shape:?}");
        }
    }

    #[test]
    fn a_box_follows_another_apps_change_until_the_user_changes_it() {
        let [old, new] = [0.5, 0.75].map(|right| Crop::new([0.0, 0.0, right, 1.0]));
        for (before, after) in [(old, new), (old, None), (None, new)] {
            let mut mode = mode(0, before);
            mode.take_saved(after);
            let saved = after.map(|crop| box_of(crop, SHAPE));
            assert_eq!(mode.area, saved);
        }
        let mut changed = mode(0, old);
        changed.area = changed.area.map(|area| area.moved([30.0, 0.0]));
        let area = changed.area;
        changed.take_saved(new);
        assert_eq!(changed.area, area);
        // One that was cleared stays cleared.
        let mut cleared = mode(0, old);
        cleared.pick(Kind::FREE);
        cleared.take_saved(new);
        assert_eq!(cleared.area, None);
    }

    #[test]
    fn the_bar_has_room_for_every_button_at_any_width_and_whatever_it_says() {
        use egui_kittest::kittest::Queryable;
        // Beside a folder tree at its widest, the smallest window leaves about 220 points.
        for width in [220.0, 300.0, 420.0, 520.0, 1200.0] {
            let damaged = Some(SavedCrop::Damaged);
            for (steps, saved, unsharp) in [
                (0, damaged, None),
                (1, damaged, None),
                (1, None, None),
                (1, None, Some(Unsharp::TooBig)),
                (1, None, Some(Unsharp::JpegFailed)),
                (1, None, Some(Unsharp::RawFailed)),
            ] {
                let mode = mode(steps, None);
                let (mut parts, mut looks) = (None, false);
                let mut harness = crate::one_device::builder()
                    .with_size([width, 480.0])
                    .build_ui(|ui| {
                        // The typeface is ready from the frame after.
                        if !std::mem::replace(&mut looks, true) {
                            look::apply(ui.ctx());
                            return;
                        }
                        let (picture, _, bar) = split(ui, ui.ctx().content_rect());
                        let zoom = Some(8.0);
                        let at = egui::UiBuilder::new().max_rect(bar);
                        ui.scope_builder(at, |ui| mode.bar(ui, saved, zoom, unsharp));
                        parts = Some((picture, bar));
                    });
                harness.run();
                let names = KINDS.map(|(name, _)| name).into_iter();
                let names = names.chain([SAVE, CANCEL]).chain(saved.map(|_| REMOVE));
                let rects: Vec<_> = names
                    .map(|name| harness.get_by_label(name).rect())
                    .collect();
                drop(harness);
                let (picture, bar) = parts.unwrap();
                assert!(picture.height() > 250.0, "{width}: {picture:?}");
                for (i, rect) in rects.iter().enumerate() {
                    let at = format!("{width}, {steps}: {rect:?} in {bar:?}");
                    assert!(bar.expand(0.5).contains_rect(*rect), "{at}");
                    assert!(rects[..i].iter().all(|r| !r.intersect(*rect).is_positive()));
                }
            }
        }
    }

    #[test]
    fn the_dark_parts_cover_the_photo_outside_the_box_and_dont_overlap() {
        let rect = |left, top, right, bottom| {
            egui::Rect::from_min_max(egui::pos2(left, top), egui::pos2(right, bottom))
        };
        let photo = rect(0.0, 0.0, 100.0, 50.0);
        for shown in [
            rect(20.0, 10.0, 60.0, 30.0),
            photo,
            rect(-50.0, 10.0, 60.0, 90.0),
            // Out of view, in a zoomed photo.
            rect(200.0, 10.0, 260.0, 30.0),
        ] {
            let sides = around(photo, shown);
            let area: f32 = sides.iter().map(egui::Rect::area).sum();
            let inner = shown.intersect(photo);
            let inside = if inner.is_positive() {
                inner.area()
            } else {
                0.0
            };
            assert_eq!(area, photo.area() - inside, "{shown:?}");
            for (i, side) in sides.iter().enumerate() {
                assert!(photo.contains_rect(*side));
                assert!(!side.intersect(shown).is_positive());
                assert!(sides[..i].iter().all(|s| !s.intersect(*side).is_positive()));
            }
        }
    }
}
