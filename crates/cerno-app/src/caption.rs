//! The caption under each side in side by side: the photo's name, its mark, and its shutter, aperture and
//! ISO (D-60). It also says how far the photo is zoomed in. A shutter, aperture or ISO that differs from the
//! other side's is underlined.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, FontId, Stroke, TextStyle,
    text::{LayoutJob, TextFormat, TextWrapping},
};

use cerno_core::{Mark, MoveTarget};

use crate::overlay::{TAG_PADDING, Tag};
use crate::{list, look, slots};

/// The space between the caption's text and its edges.
const MARGIN: egui::Vec2 = egui::vec2(8.0, 6.0);

/// The space between two parts of a line, and between two lines.
const GAP: egui::Vec2 = egui::vec2(12.0, 3.0);

/// The least room for a name that gives way to the rest of its line. With all of the caption on one line,
/// a name with a date in it, such as "2026-12-20_0022", still fits.
const NAME_MIN: f32 = 90.0;
const NAME_MIN_ON_ONE: f32 = 130.0;

/// The least room for a tag on a line, and in a small caption, where it fits the tag's shortest text.
const TAG_ROOM: f32 = 40.0;
const SMALL_TAG_ROOM: f32 = 24.0;

/// The size of the blue dot before the active side's name, and the space after it.
const DOT: f32 = 8.0;
const DOT_GAP: f32 = 7.0;

/// The widest exposure that a caption keeps room for, in any shutter unit, and the widest zoom.
const WIDEST: [&str; 3] = ["1/32000 sec", "f/2.8", "ISO 102400"];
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
    /// All of it on one line, with the exposure in the middle. The name ends where the exposure starts, and
    /// the zoom and the mark come after it, so none of them moves the exposure.
    One,
    /// The exposure on a line of its own.
    Two,
    /// Small, as under the preview in the grid layout: the name, then the exposure and the mark on two
    /// lines, from the left. The mark is at the right end. The zoom has no room there.
    Small,
}

impl Shape {
    fn new(ui: &egui::Ui, width: f32) -> Shape {
        let width = width - 2.0 * MARGIN.x;
        let exposure = |shape: Shape| widest_exposure(ui, shape.least().1);
        let zoom = slot(ui, WIDEST_ZOOM, &TextStyle::Body);
        let rest = |name: f32| DOT + DOT_GAP + name + TAG_ROOM + zoom + 2.0 * GAP.x;
        if exposure(Shape::One) + GAP.x + rest(NAME_MIN_ON_ONE) <= width {
            Shape::One
        } else if exposure(Shape::Two).max(rest(NAME_MIN)) <= width {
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

    /// The least space between the text and the caption's sides, and between two values. They stand closer
    /// where a line of their own needs the room.
    fn least(self) -> (f32, f32) {
        match self {
            Shape::One => (MARGIN.x, GAP.x),
            Shape::Two => (MARGIN.x, 8.0),
            Shape::Small => (2.0, 4.0),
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

/// The room for the widest exposure on a line, with `gap` between its values.
fn widest_exposure(ui: &egui::Ui, gap: f32) -> f32 {
    let widths = WIDEST.map(|text| slot(ui, text, &TextStyle::Body));
    widths.iter().sum::<f32>() + 2.0 * gap
}

/// A text laid out, and what's behind it or before it.
struct Part {
    galley: Arc<egui::Galley>,
    /// The room it takes.
    width: f32,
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

impl PartKind {
    /// Where the text starts in the part's room.
    fn indent(self) -> f32 {
        match self {
            PartKind::Text => 0.0,
            PartKind::Dotted => DOT + DOT_GAP,
            PartKind::Tag(_) => TAG_PADDING.x,
        }
    }
}

/// Draws the caption in `rect`, which is as high as `height` gives. What has no room there is cut short.
/// `side` names its side for a screen reader.
pub fn show(ui: &mut egui::Ui, rect: egui::Rect, side: &str, caption: &Caption<'_>) {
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
        let at = egui::pos2(room.left() + part.kind.indent(), room.top());
        painter.galley(at, part.galley, part.colour);
    }
    let id = ui.make_persistent_id(("caption", side));
    let response = ui.interact(rect, id, egui::Sense::hover());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label(side, caption)));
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

/// The parts of the caption in `rect`, and the room each takes there.
fn lay_out(ui: &egui::Ui, rect: egui::Rect, caption: &Caption<'_>) -> Vec<(Part, egui::Rect)> {
    let shape = Shape::new(ui, rect.width());
    let style = shape.style();
    let (margin, least_gap) = shape.least();
    let inner = rect.shrink2(egui::vec2(margin, 0.0));
    let room = inner.width().max(0.0);
    let font = style.resolve(ui.style());
    let bold = FontId::new(font.size, look::bold());
    let (text, dim) = (ui.visuals().text_color(), ui.visuals().weak_text_color());

    let value = |value: &Value, room: f32| {
        let strong = ui.visuals().strong_text_color();
        let format = match value.differs {
            true => TextFormat {
                underline: Stroke::new(1.0, strong),
                ..TextFormat::simple(bold.clone(), strong)
            },
            false => TextFormat::simple(font.clone(), dim),
        };
        Part {
            width: slot(ui, &value.text, &style).min(room),
            galley: one_line(ui, &value.text, format, room),
            colour: dim,
            kind: PartKind::Text,
        }
    };
    // Each value takes its room, and the ones after it get what's left.
    let values = |values: &[Option<Value>], mut room: f32| -> Vec<Part> {
        let mut parts = Vec::new();
        for it in values.iter().flatten() {
            let part = value(it, room.max(0.0));
            room -= part.width + least_gap;
            parts.push(part);
        }
        parts
    };
    let tag = |room: f32| {
        let tag = Tag::new(caption.mark?, caption.targets);
        let (fill, ink) = (tag.fill, tag.ink);
        let galley = tag.text(ui, room, &style)?;
        Some(Part {
            width: galley.size().x + 2.0 * TAG_PADDING.x,
            galley,
            colour: ink,
            kind: PartKind::Tag(fill),
        })
    };
    let name = |room: f32| {
        let (kind, colour) = match caption.is_active {
            true => (PartKind::Dotted, text),
            false => (PartKind::Text, dim),
        };
        let format = TextFormat::simple(bold.clone(), colour);
        let room = (room - kind.indent()).max(0.0);
        Part {
            width: slot(ui, caption.name, &style).min(room) + kind.indent(),
            galley: one_line(ui, caption.name, format, room),
            colour,
            kind,
        }
    };

    let line_height = ui.text_style_height(&style);
    let top = rect.center().y - shape.height(ui) / 2.0 + MARGIN.y;
    let mut placed = Vec::new();
    let mut place = |line: u8, mut left: f32, gap: f32, parts: Vec<Part>| {
        let top = top + f32::from(line) * (line_height + GAP.y);
        for part in parts {
            let size = egui::vec2(part.width, line_height);
            let room = egui::Rect::from_min_size(egui::pos2(left, top), size);
            left = room.right() + gap;
            placed.push((part, room));
        }
    };
    let zoom = caption.zoom.clone().map(|text| Value {
        text,
        differs: false,
    });
    let [shutter, aperture, iso] = caption.exposure.clone();
    match shape {
        Shape::One => {
            let exposure = widest_exposure(ui, GAP.x);
            let after = 2.0 * GAP.x + slot(ui, WIDEST_ZOOM, &style) + TAG_ROOM;
            // In the middle, as far as the name and what comes after it leave it there.
            let before = PartKind::Dotted.indent() + NAME_MIN_ON_ONE + GAP.x;
            let middle = rect.center().x - exposure / 2.0;
            let start = middle.max(inner.left() + before);
            let start = start.min(inner.right() - after - exposure);
            let name = name(start - GAP.x - inner.left());
            place(0, start - GAP.x - name.width, GAP.x, vec![name]);
            let room = inner.right() - start;
            let mut parts = values(&[shutter, aperture, iso, zoom], room);
            let used = width(&parts, GAP.x) + GAP.x;
            parts.extend(tag(room - used));
            place(0, start, GAP.x, parts);
        }
        Shape::Two => {
            // The name gives way to the zoom and the tag, and the tag to the least of the name.
            let zoom = values(&[zoom], room);
            let rest = room - width(&zoom, GAP.x) - GAP.x;
            let tag = tag(rest - GAP.x - NAME_MIN - PartKind::Dotted.indent());
            let mut after: Vec<Part> = tag.into_iter().collect();
            after.extend(zoom);
            let mut first = vec![name(room - width(&after, GAP.x) - GAP.x)];
            first.extend(after);
            let second = values(&[shutter, aperture, iso], room);
            let gap = gap_in(&second, room, least_gap);
            for (line, gap, parts) in [(0, GAP.x, first), (1, gap, second)] {
                let start = rect.center().x - width(&parts, gap) / 2.0;
                place(line, start, gap, parts);
            }
        }
        Shape::Small => {
            place(0, inner.left(), GAP.x, vec![name(room)]);
            // The shutter gives way to the aperture, since its unit is what's cut first.
            let aperture = values(&[aperture], room);
            let kept = width(&aperture, 0.0) + least_gap;
            let mut parts = values(&[shutter], room - kept);
            parts.extend(aperture);
            let gap = gap_in(&parts, room, least_gap);
            place(1, inner.left(), gap, parts);
            // The tag gives way to the ISO, which gives way to the tag's shortest text.
            let beside = room - width(&values(std::slice::from_ref(&iso), room), 0.0);
            let tag = tag((beside - least_gap).max(SMALL_TAG_ROOM));
            let kept = tag.as_ref().map_or(0.0, |tag| tag.width + least_gap);
            place(2, inner.left(), GAP.x, values(&[iso], room - kept));
            if let Some(tag) = tag {
                place(2, inner.right() - tag.width, GAP.x, vec![tag]);
            }
        }
    }
    placed
}

/// How wide `parts` are on a line with `gap` between them.
fn width(parts: &[Part], gap: f32) -> f32 {
    let gaps = parts.len().saturating_sub(1) as f32;
    parts.iter().map(|part| part.width).sum::<f32>() + gap * gaps
}

/// The space between `parts` on a line with this much `room`, which is no less than `least`.
fn gap_in(parts: &[Part], room: f32, least: f32) -> f32 {
    let gaps = parts.len().saturating_sub(1).max(1) as f32;
    ((room - width(parts, 0.0)) / gaps).clamp(least, GAP.x)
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

    fn caption(name: &'static str, exposure: [&str; 3], is_active: bool) -> Caption<'static> {
        Caption {
            name,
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

    /// The caption's room when it's this wide, and where each of its parts goes.
    fn placed(ui: &egui::Ui, width: f32, caption: &Caption<'_>) -> (Rect, Vec<(Part, Rect)>) {
        let size = vec2(width, height(ui, width));
        let rect = Rect::from_min_size(pos2(10.0, 20.0), size);
        (rect, lay_out(ui, rect, caption))
    }

    /// The narrowest side in the grid layout, under a folder tree as narrow as it goes.
    const NARROWEST: f32 = 83.0;

    #[test]
    fn nothing_overlaps_or_leaves_the_caption_at_any_width() {
        in_a_window(|ui| {
            let mark = Mark::Move("somewhere/with a rather long name".to_owned());
            let names = [
                "DSCF1234",
                "a name that is much longer than cameras give them",
            ];
            let speeds = ["1/250 s", "1/32000 s", "1/32000 sec", "1/32000"];
            let widths = (0..).map(|step| NARROWEST + 7.0 * step as f32);
            for width in widths.take_while(|width| *width < 1000.0) {
                for (name, speed) in names.into_iter().flat_map(|n| speeds.map(|s| (n, s))) {
                    for mark in [&mark, &Mark::Delete] {
                        let mut shown = caption(name, [speed, "f/2.8", "ISO 102400"], true);
                        shown.mark = Some(mark);
                        shown.zoom = Some("100%".to_owned());
                        let (rect, parts) = placed(ui, width, &shown);
                        let at = format!("{width}, {name}, {speed}");
                        let mut tags = 0;
                        for (i, (part, room)) in parts.iter().enumerate() {
                            assert!(rect.contains_rect(*room), "{at}: {room:?} in {rect:?}");
                            let text = part.galley.text();
                            let inside = part.galley.size().x + part.kind.indent();
                            assert!(inside <= room.width() + 0.6, "{at}: {text} leaves its room");
                            if let PartKind::Tag(_) = part.kind {
                                assert!(!text.is_empty(), "{at}: the mark is a colour alone");
                                tags += 1;
                            }
                            for (_, other) in &parts[..i] {
                                let apart = !room.shrink(0.1).intersects(*other);
                                assert!(apart, "{at}: {room:?} over {other:?}");
                            }
                        }
                        assert_eq!(tags, 1, "{at}");
                        let is_cut = |(part, _): &(Part, Rect)| part.galley.elided;
                        let exposure_is_cut = parts
                            .iter()
                            .any(|it| is_cut(it) && !names.contains(&it.0.galley.text()));
                        let is_small = Shape::new(ui, width) == Shape::Small;
                        assert!(!exposure_is_cut || is_small, "{at}: the exposure is cut");
                    }
                }
            }
        });
    }

    #[test]
    fn a_dated_name_and_the_zoom_show_in_the_strip_of_a_window_as_small_as_it_goes() {
        in_a_window(|ui| {
            let mut shown = caption("2026-12-20_0022", ["1/8000 s", "f/2.8", "ISO 12800"], true);
            // Each side's width in a window of 720 points, and of 1200 at the first start.
            for width in [244.0, 483.0, 520.0] {
                shown.zoom = Some("100%".to_owned());
                let (_, parts) = placed(ui, width, &shown);
                let texts: Vec<_> = parts.iter().map(|(part, _)| part.galley.text()).collect();
                assert!(texts.contains(&"100%"), "{width}: {texts:?}");
                let is_cut = parts.iter().any(|(part, _)| part.galley.elided);
                assert!(!is_cut, "{width}: {texts:?}");
            }
        });
    }

    #[test]
    fn stepping_leaves_the_exposure_in_place_and_the_height_the_same() {
        in_a_window(|ui| {
            let texts_of = ["1/250 s", "f/2.8", "ISO 400"];
            let one = caption("DSCF1000", ["1/111 s", "f/1.1", "ISO 111"], true);
            let mut two = caption("another name", texts_of, true);
            two.exposure = values(texts(texts_of), Some(&texts(["1/500 s", "f/2.8", ""])));
            two.mark = Some(&Mark::Delete);
            for width in [NARROWEST, 150.0, 350.0, 700.0, 1000.0] {
                let exposure = |caption: &Caption<'_>| {
                    let (rect, parts) = placed(ui, width, caption);
                    let shown = caption.exposure.iter().flatten();
                    let left = shown.map(|value| {
                        let mut of_value = parts.iter();
                        let found = of_value.find(|(part, _)| part.galley.text() == value.text);
                        found.expect("a value").1.left()
                    });
                    (rect, left.collect::<Vec<_>>())
                };
                assert_eq!(exposure(&one), exposure(&two), "{width}");
            }
        });
    }
}
