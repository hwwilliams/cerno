//! The caption under each side in side by side: the photo's name, its mark, its shutter, aperture and ISO,
//! and how far it's zoomed in (D-60). A value that differs from the other side's is underlined.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Stroke, TextStyle,
    text::{LayoutJob, TextFormat, TextWrapping},
};

use cerno_core::{Mark, MoveTarget};

use crate::overlay::Tag;
use crate::{list, look, slots};

/// The space between the caption's text and its edges.
const MARGIN: egui::Vec2 = egui::vec2(8.0, 6.0);

/// The space between two parts of a line, and between two lines.
const GAP: egui::Vec2 = egui::vec2(12.0, 3.0);

/// The space at each end of the mark's tag.
const TAG_PADDING: f32 = 6.0;

/// The least room for a name that gives way to the rest of its line.
const NAME_MIN: f32 = 90.0;

/// The room for a tag beside a name that gives way.
const TAG_ROOM: f32 = 40.0;

/// The size of the blue dot before the active side's name, and the space after it.
const DOT: f32 = 8.0;
const DOT_GAP: f32 = 7.0;

/// The widest exposure that a caption keeps room for, and the widest zoom.
const WIDEST: [&str; 3] = ["1/8000 s", "f/2.8", "ISO 12800"];
const WIDEST_ZOOM: &str = "800%";

/// A shutter speed, an aperture or an ISO.
#[derive(Debug, Clone, PartialEq)]
pub struct Value {
    pub text: String,
    /// The other side has another one, or none.
    pub differs: bool,
}

/// What the captions show of each photo's exposure, given the shutter, aperture and ISO of `ours` and of
/// `theirs`. None of ours differ until theirs are known.
pub fn values(
    ours: [Option<String>; 3],
    theirs: Option<&[Option<String>; 3]>,
) -> [Option<Value>; 3] {
    let mut theirs = theirs.into_iter().flatten();
    ours.map(|text| {
        let other = theirs.next();
        let differs = other.is_some_and(|other| *other != text);
        text.map(|text| Value { text, differs })
    })
}

pub struct Caption<'a> {
    pub name: &'a str,
    pub is_active: bool,
    pub mark: Option<&'a Mark>,
    /// The move targets, for the name of the one that the mark moves to.
    pub targets: &'a [MoveTarget],
    /// The shutter, the aperture and the ISO. None for one that the photo doesn't have.
    pub exposure: [Option<Value>; 3],
    /// How far it's zoomed in, such as "100%".
    pub zoom: Option<String>,
}

/// How a caption is laid out, by its width. It doesn't depend on the photo, so the picture over it keeps
/// its size while stepping.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Shape {
    /// All of it on one line.
    One,
    /// The exposure on a line of its own.
    Two,
    /// Small, as under the preview in the grid layout: the name, then the exposure and the mark on two
    /// lines. The zoom has no room there.
    Small,
}

impl Shape {
    fn new(ui: &egui::Ui, width: f32) -> Shape {
        let width = width - 2.0 * MARGIN.x;
        let slot = |text| slot(ui, text, &TextStyle::Body);
        let exposure: f32 = WIDEST.map(slot).iter().sum::<f32>() + 2.0 * GAP.x;
        let rest = DOT + DOT_GAP + NAME_MIN + TAG_ROOM + slot(WIDEST_ZOOM) + 2.0 * GAP.x;
        if exposure + GAP.x + rest <= width {
            Shape::One
        } else if exposure.max(rest) <= width {
            Shape::Two
        } else {
            Shape::Small
        }
    }

    fn style(self) -> TextStyle {
        match self {
            Shape::One | Shape::Two => TextStyle::Body,
            Shape::Small => TextStyle::Small,
        }
    }

    fn lines(self) -> usize {
        match self {
            Shape::One => 1,
            Shape::Two => 2,
            Shape::Small => 3,
        }
    }

    fn height(self, ui: &egui::Ui) -> f32 {
        let lines = self.lines() as f32;
        lines * ui.text_style_height(&self.style()) + (lines - 1.0) * GAP.y + 2.0 * MARGIN.y
    }
}

/// How high a caption `width` wide is, whatever its photo.
pub fn height(ui: &egui::Ui, width: f32) -> f32 {
    Shape::new(ui, width).height(ui)
}

/// The room a value takes, whatever its digits and whether it differs, so what's after it stays put.
fn slot(ui: &egui::Ui, text: &str, style: &TextStyle) -> f32 {
    let size = style.resolve(ui.style()).size;
    let fonts = [FontId::proportional(size), FontId::new(size, look::bold())];
    let [regular, bold] = fonts.map(|font| slots::fit(ui, text, &font));
    regular.max(bold).ceil()
}

/// A text laid out, and what's behind it or before it.
struct Part {
    galley: Arc<egui::Galley>,
    /// The room it takes.
    width: f32,
    /// Where its text starts in that room.
    indent: f32,
    /// The colour of a text that has none of its own.
    colour: Color32,
    kind: PartKind,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum PartKind {
    Text,
    /// The active side's name, with a dot before it.
    Dotted,
    /// The mark, on a tag of this colour.
    Tag(Color32),
}

/// Draws the caption in `rect`, which is as high as `height` gives. What has no room there is cut off.
/// `side` names its side for a screen reader.
pub fn show(ui: &mut egui::Ui, rect: egui::Rect, side: &str, caption: Caption<'_>) {
    let label = label(side, &caption);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, ui.visuals().panel_fill);
    for (part, room) in lay_out(ui, rect, caption) {
        let middle = room.center().y;
        match part.kind {
            PartKind::Text => {}
            PartKind::Dotted => {
                let at = egui::pos2(room.left() + DOT / 2.0, middle);
                painter.circle_filled(at, DOT / 2.0, look::HERE);
            }
            PartKind::Tag(fill) => {
                painter.rect_filled(room, 2.0, fill);
            }
        }
        let at = egui::pos2(room.left() + part.indent, room.top());
        painter.galley(at, part.galley, part.colour);
    }
    let id = ui.make_persistent_id(("caption", side));
    let response = ui.interact(rect, id, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}

/// What a screen reader says for a caption.
fn label(side: &str, caption: &Caption<'_>) -> String {
    let active = if caption.is_active { ", active" } else { "" };
    let mut label = format!("{side}{active}: {}", caption.name);
    if let Some(mark) = caption.mark {
        label.push_str(&format!(", {}", list::mark_label(mark)));
    }
    for value in caption.exposure.iter().flatten() {
        let differs = if value.differs { " (differs)" } else { "" };
        label.push_str(&format!(", {}{differs}", value.text));
    }
    if let Some(zoom) = &caption.zoom {
        label.push_str(&format!(", zoomed to {zoom}"));
    }
    label
}

/// The parts of the caption in `rect`, and the room each takes there. The lines are in the middle of it.
fn lay_out(ui: &egui::Ui, rect: egui::Rect, caption: Caption<'_>) -> Vec<(Part, egui::Rect)> {
    let shape = Shape::new(ui, rect.width());
    let style = shape.style();
    let room = (rect.width() - 2.0 * MARGIN.x).max(0.0);
    let font = style.resolve(ui.style());
    let (text, dim) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let ink = if caption.is_active { text } else { dim };

    let value = |value: Value| {
        let format = match value.differs {
            true => TextFormat {
                font_id: FontId::new(font.size, look::bold()),
                color: ui.visuals().strong_text_color(),
                underline: Stroke::new(1.0, ui.visuals().strong_text_color()),
                ..TextFormat::default()
            },
            false => TextFormat::simple(font.clone(), dim),
        };
        Part {
            width: slot(ui, &value.text, &style),
            galley: one_line(ui, &value.text, format, f32::INFINITY),
            indent: 0.0,
            colour: dim,
            kind: PartKind::Text,
        }
    };
    let [shutter, aperture, iso] = caption.exposure.map(|it| it.map(value));
    let zoom = caption
        .zoom
        .filter(|_| shape != Shape::Small)
        .map(|zoom| Part {
            width: slot(ui, &zoom, &style),
            galley: one_line(
                ui,
                &zoom,
                TextFormat::simple(font.clone(), dim),
                f32::INFINITY,
            ),
            indent: 0.0,
            colour: dim,
            kind: PartKind::Text,
        });
    let width_of = |parts: &[&Option<Part>]| -> f32 {
        let parts = parts.iter().copied().flatten();
        parts.map(|part| part.width + GAP.x).sum()
    };
    // The tag shows as much of the target's name as fits. With no room for any, it shows its colour.
    let tag = |room: f32| {
        caption.mark.map(|mark| {
            let tag = Tag::new(mark, caption.targets);
            let texts = tag.texts.chain(std::iter::once(String::new()));
            let galley = look::first_that_fits(ui, texts, room - 2.0 * TAG_PADDING, &style);
            let galley = galley.unwrap_or_else(|| {
                one_line(ui, "", TextFormat::simple(font.clone(), tag.ink), 0.0)
            });
            Part {
                width: galley.size().x + 2.0 * TAG_PADDING,
                galley,
                indent: TAG_PADDING,
                colour: tag.ink,
                kind: PartKind::Tag(tag.fill),
            }
        })
    };
    let name = |room: f32| {
        let (indent, kind) = match caption.is_active {
            true => (DOT + DOT_GAP, PartKind::Dotted),
            false => (0.0, PartKind::Text),
        };
        let format = TextFormat::simple(FontId::new(font.size, look::bold()), ink);
        let galley = one_line(ui, caption.name, format, (room - indent).max(0.0));
        Some(Part {
            width: galley.size().x + indent,
            galley,
            indent,
            colour: ink,
            kind,
        })
    };
    let lines = match shape {
        Shape::One => {
            let left = room - width_of(&[&shutter, &aperture, &iso, &zoom]);
            let tag = tag(left - GAP.x - NAME_MIN - DOT - DOT_GAP);
            let name = name(left - width_of(&[&tag]));
            vec![vec![name, tag, shutter, aperture, iso, zoom]]
        }
        Shape::Two => {
            let left = room - width_of(&[&zoom]);
            let tag = tag(left - GAP.x - NAME_MIN - DOT - DOT_GAP);
            let name = name(left - width_of(&[&tag]));
            vec![vec![name, tag, zoom], vec![shutter, aperture, iso]]
        }
        Shape::Small => {
            let tag = tag(room - width_of(&[&iso]));
            vec![vec![name(room)], vec![shutter, aperture], vec![iso, tag]]
        }
    };

    let line_height = ui.text_style_height(&style);
    // Small, the text goes nearer the edges and its parts nearer each other, where a line needs it.
    let (least_margin, least_gap) = match shape {
        Shape::Small => (2.0, 4.0),
        Shape::One | Shape::Two => (MARGIN.x, GAP.x),
    };
    let top = rect.center().y - shape.height(ui) / 2.0 + MARGIN.y;
    let mut placed = Vec::new();
    for (line, i) in lines.into_iter().zip(0_u8..) {
        let parts: Vec<Part> = line.into_iter().flatten().collect();
        let widths: f32 = parts.iter().map(|part| part.width).sum();
        let gaps = parts.len().saturating_sub(1) as f32;
        let gap = (rect.width() - 2.0 * least_margin - widths) / gaps.max(1.0);
        let gap = gap.clamp(least_gap, GAP.x);
        // One that's too wide is cut at its end.
        let start = rect.center().x - (widths + gap * gaps) / 2.0;
        let mut left = start.max(rect.left() + least_margin);
        let top = top + f32::from(i) * (line_height + GAP.y);
        for part in parts {
            let size = egui::vec2(part.width, line_height);
            let room = egui::Rect::from_min_size(egui::pos2(left, top), size);
            left = room.right() + gap;
            placed.push((part, room));
        }
    }
    placed
}

/// `text` on one line, cut short to fit in `room`.
fn one_line(ui: &egui::Ui, text: &str, format: TextFormat, room: f32) -> Arc<egui::Galley> {
    let mut job = LayoutJob::single_section(text.to_owned(), format);
    job.wrap = TextWrapping::truncate_at_width(room);
    ui.fonts_mut(|fonts| fonts.layout_job(job))
}

#[cfg(test)]
mod tests {
    use eframe::egui::{Rect, pos2, vec2};

    use super::*;
    use crate::slots::tests::in_a_window;

    fn texts(texts: [&str; 3]) -> [Option<String>; 3] {
        texts.map(|text| (!text.is_empty()).then(|| text.to_owned()))
    }

    fn caption(name: &str, exposure: [&str; 3], is_active: bool) -> Caption<'static> {
        Caption {
            name: Box::leak(name.to_owned().into_boxed_str()),
            is_active,
            mark: None,
            targets: &[],
            exposure: values(texts(exposure), None),
            zoom: None,
        }
    }

    #[test]
    fn a_value_differs_when_the_other_side_has_another_one_or_none() {
        let ours = || texts(["1/250 s", "f/2.8", "ISO 400"]);
        let differs = |theirs: Option<[&str; 3]>| {
            let theirs = theirs.map(texts);
            values(ours(), theirs.as_ref()).map(|value| value.unwrap().differs)
        };
        assert_eq!(differs(Some(["1/250 s", "f/2.8", "ISO 400"])), [false; 3]);
        assert_eq!(differs(Some(["1/125 s", "f/2.8", ""])), [true, false, true]);
        // Theirs aren't known yet.
        assert_eq!(differs(None), [false; 3]);
        let none = values(texts(["", "f/2", ""]), Some(&ours()));
        assert_eq!(none.map(|value| value.is_some()), [false, true, false]);
    }

    #[test]
    fn a_screen_reader_hears_the_side_the_mark_and_what_differs() {
        let ours = texts(["1/250 s", "f/2.8", ""]);
        let mut shown = caption("a", ["", "", ""], true);
        shown.exposure = values(ours, Some(&texts(["1/250 s", "f/4", ""])));
        shown.mark = Some(&Mark::Delete);
        shown.zoom = Some("100%".to_owned());
        assert_eq!(
            label("Left side", &shown),
            "Left side, active: a, marked for delete, 1/250 s, f/2.8 (differs), zoomed to 100%"
        );
        let other = caption("b", ["", "", ""], false);
        assert_eq!(label("Right side", &other), "Right side: b");
    }

    /// Where each part of `caption` goes in a caption this wide.
    fn rooms(ui: &egui::Ui, width: f32, caption: Caption<'_>) -> (Rect, Vec<Rect>) {
        let size = vec2(width, height(ui, width));
        let rect = Rect::from_min_size(pos2(10.0, 20.0), size);
        let parts = lay_out(ui, rect, caption);
        (rect, parts.into_iter().map(|(_, room)| room).collect())
    }

    #[test]
    fn nothing_overlaps_or_leaves_the_caption_at_any_width() {
        in_a_window(|ui| {
            let mark = Mark::Move("somewhere/with a rather long name".to_owned());
            for width in [
                90.0, 150.0, 170.0, 250.0, 340.0, 420.0, 480.0, 640.0, 1200.0,
            ] {
                for name in [
                    "DSCF1234",
                    "a name that is much longer than cameras give them",
                ] {
                    // As narrow as the grid layout makes it, where the longest shutter speeds are cut.
                    let shutter = if width < 100.0 { "1/800 s" } else { "1/8000 s" };
                    let mut shown = caption(name, [shutter, "f/2.8", "ISO 12800"], true);
                    shown.mark = Some(&mark);
                    shown.zoom = Some("100%".to_owned());
                    let (rect, rooms) = rooms(ui, width, shown);
                    for (i, room) in rooms.iter().enumerate() {
                        assert!(
                            rect.contains_rect(*room),
                            "{width}, {name}: {room:?} in {rect:?}"
                        );
                        for other in &rooms[..i] {
                            let apart = !room.shrink(0.1).intersects(*other);
                            assert!(apart, "{width}, {name}: {room:?} over {other:?}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn stepping_leaves_the_exposure_in_place_and_the_height_the_same() {
        in_a_window(|ui| {
            // Names as long, and values with as many digits.
            let one = caption("DSCF1000", ["1/111 s", "f/1.1", "ISO 111"], true);
            let mut two = caption("DSCF1000", ["1/250 s", "f/2.8", "ISO 400"], true);
            let theirs = texts(["1/500 s", "f/2.8", "ISO 800"]);
            two.exposure = values(texts(["1/250 s", "f/2.8", "ISO 400"]), Some(&theirs));
            assert_eq!(rooms(ui, 700.0, one), rooms(ui, 700.0, two));
        });
    }
}
