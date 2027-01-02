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
use crate::zoom_level::Unsharp;
use crate::{list, look, slots};

/// The space between the caption's text and its edges.
const MARGIN: egui::Vec2 = egui::vec2(8.0, 6.0);

/// The space between two parts of a line, and between two lines.
const GAP: egui::Vec2 = egui::vec2(12.0, 3.0);

/// The least room for a name that gives way to the rest of its line. With all of the caption on one line,
/// a name with a date in it, such as "2026-12-20_0022", still fits.
const NAME_MIN: f32 = 90.0;
const NAME_MIN_ON_ONE: f32 = 130.0;

/// The room for a tag on a line, and the least of it, which fits the tag's shortest text.
const TAG_ROOM: f32 = 40.0;
const TAG_MIN: f32 = 24.0;

/// The least room that shows anything of a text. The start of a name fits in the first, and the dots of a
/// value that's cut short in the second.
const NAME_LEAST: f32 = 30.0;
const VALUE_LEAST: f32 = 14.0;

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
    /// It can't show sharp that far in, which is said in place of `zoom`.
    pub unsharp: Option<Unsharp>,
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
}

impl Shape {
    fn new(ui: &egui::Ui, width: f32) -> Shape {
        let name = DOT + DOT_GAP + NAME_MIN_ON_ONE;
        let texts = name + widest_exposure(ui) + slot(ui, WIDEST_ZOOM) + TAG_ROOM;
        if texts + 3.0 * GAP.x + 2.0 * MARGIN.x <= width {
            Shape::One
        } else {
            Shape::Two
        }
    }

    /// The least space between two values. They stand closer where a line of their own needs the room.
    fn least_gap(self) -> f32 {
        match self {
            Shape::One => GAP.x,
            Shape::Two => 8.0,
        }
    }

    fn height(self, ui: &egui::Ui) -> f32 {
        let line = ui.text_style_height(&TextStyle::Body);
        let lines = match self {
            Shape::One => line,
            Shape::Two => 2.0 * line + GAP.y,
        };
        lines + 2.0 * MARGIN.y
    }
}

/// How high a caption `width` wide is, whatever its photo.
pub fn height(ui: &egui::Ui, width: f32) -> f32 {
    Shape::new(ui, width).height(ui)
}

/// The room a value takes, whatever its digits and whether it differs, so what's after it stays put.
fn slot(ui: &egui::Ui, text: &str) -> f32 {
    let size = TextStyle::Body.resolve(ui.style()).size;
    let fonts = [FontId::proportional(size), FontId::new(size, look::bold())];
    let [regular, bold] = fonts.map(|font| slots::fit(ui, text, &font));
    regular.max(bold).ceil()
}

/// The room for the widest exposure on one line with the rest.
fn widest_exposure(ui: &egui::Ui) -> f32 {
    WIDEST.map(|text| slot(ui, text)).iter().sum::<f32>() + 2.0 * GAP.x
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

/// Draws the caption in `rect`, which is as high as `height` gives. What has no room there is cut short,
/// and the zoom is left out.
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
    let label = label(side, caption);
    look::name_painted(ui, ("caption", side), rect, egui::Role::Label, &label);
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
    label.push_str(match caption.unsharp {
        Some(Unsharp::TooBig) => ", too big to show sharp",
        Some(Unsharp::JpegFailed) => ", can't load the JPEG",
        Some(Unsharp::RawFailed) => ", can't develop the raw",
        None => "",
    });
    label
}

/// The parts of the caption in `rect`, and the room each takes there.
fn lay_out(ui: &egui::Ui, rect: egui::Rect, caption: &Caption<'_>) -> Vec<(Part, egui::Rect)> {
    let shape = Shape::new(ui, rect.width());
    let least_gap = shape.least_gap();
    let inner = rect.shrink2(egui::vec2(MARGIN.x, 0.0));
    let room = inner.width().max(0.0);
    let font = TextStyle::Body.resolve(ui.style());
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
            width: slot(ui, &value.text).min(room),
            galley: one_line(ui, &value.text, format, room),
            colour: dim,
            kind: PartKind::Text,
        }
    };
    // Each value takes its room, and leaves the ones after it the least that shows something of them.
    let values = |values: &[Option<Value>], mut room: f32| -> Vec<Part> {
        let mut left = values.iter().flatten().count() as f32;
        let mut parts = Vec::new();
        for it in values.iter().flatten() {
            left -= 1.0;
            let part = value(it, (room - left * (VALUE_LEAST + least_gap)).max(0.0));
            room -= part.width + least_gap;
            parts.push(part);
        }
        parts
    };
    let tag = |room: f32| {
        let tag = Tag::new(caption.mark?, caption.targets);
        let (fill, ink) = (tag.fill, tag.ink);
        let galley = tag.text(ui, room, &TextStyle::Body)?;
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
            width: slot(ui, caption.name).min(room) + kind.indent(),
            galley: one_line(ui, caption.name, format, room),
            colour,
            kind,
        }
    };

    let line_height = ui.text_style_height(&TextStyle::Body);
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
        text: caption.unsharp.map_or(text, |why| why.text().to_owned()),
        differs: false,
    });
    // What the zoom leaves for the mark's tag, which only a longer note of why can take.
    let tag_least = caption.mark.map_or(0.0, |_| TAG_MIN + 2.0 * TAG_PADDING.x);
    let [shutter, aperture, iso] = caption.exposure.clone();
    match shape {
        Shape::One => {
            let exposure = widest_exposure(ui);
            let after = 2.0 * GAP.x + slot(ui, WIDEST_ZOOM) + TAG_ROOM;
            // In the middle, as far as the name and what comes after it leave it there.
            // The name gives way further to a note of why, which is longer than a zoom level.
            let name_least = match caption.unsharp {
                Some(_) => NAME_MIN,
                None => NAME_MIN_ON_ONE,
            };
            let before = PartKind::Dotted.indent() + name_least + GAP.x;
            let middle = rect.center().x - exposure / 2.0;
            let start = middle.max(inner.left() + before);
            let start = start.min(inner.right() - after - exposure);
            let name = name(start - GAP.x - inner.left());
            place(0, start - GAP.x - name.width, GAP.x, vec![name]);
            let room = inner.right() - start;
            let mut parts = values(&[shutter, aperture, iso, zoom], room - tag_least - GAP.x);
            let used = width(&parts, GAP.x) + GAP.x;
            parts.extend(tag(room - used));
            place(0, start, GAP.x, parts);
        }
        Shape::Two => {
            // The name gives way to the zoom and the tag, and the tag to the least of the name. The tag's
            // shortest text always has its room.
            let least = PartKind::Dotted.indent() + NAME_LEAST + TAG_MIN + 2.0 * GAP.x;
            let zoom = zoom.filter(|_| least + slot(ui, WIDEST_ZOOM) <= room);
            let name_least = PartKind::Dotted.indent() + NAME_LEAST + GAP.x;
            let zoom = values(&[zoom], room - name_least - tag_least - GAP.x);
            let rest = room - width(&zoom, GAP.x) - GAP.x;
            let beside_name = rest - GAP.x - NAME_MIN - PartKind::Dotted.indent();
            let tag = tag(beside_name.max(TAG_MIN));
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
            unsharp: None,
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

    /// Each side's width in the smallest window, and beside a folder tree as wide as it goes there.
    const SMALLEST_WINDOW: f32 = 244.0;
    const NARROWEST: f32 = 105.0;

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
                    let too_big = Some(Unsharp::TooBig);
                    for (mark, unsharp) in [(&mark, None), (&Mark::Delete, None), (&mark, too_big)]
                    {
                        let mut shown = caption(name, [speed, "f/2.8", "ISO 102400"], true);
                        shown.mark = Some(mark);
                        shown.zoom = Some("100%".to_owned());
                        shown.unsharp = unsharp;
                        let (rect, parts) = placed(ui, width, &shown);
                        let at = format!("{width}, {name}, {speed}");
                        let mut tags = 0;
                        for (i, (part, room)) in parts.iter().enumerate() {
                            assert!(rect.contains_rect(*room), "{at}: {room:?} in {rect:?}");
                            let text = part.galley.text();
                            let inside = part.galley.size().x + part.kind.indent();
                            assert!(inside <= room.width() + 0.6, "{at}: {text} leaves its room");
                            assert!(part.galley.size().x > 0.0, "{at}: nothing shows of {text}");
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
                        let exposure_is_cut = parts.iter().any(|it| {
                            let text = it.0.galley.text();
                            is_cut(it) && !names.contains(&text) && text != Unsharp::TooBig.text()
                        });
                        let has_room = width >= SMALLEST_WINDOW;
                        assert!(!exposure_is_cut || !has_room, "{at}: the exposure is cut");
                    }
                }
            }
        });
    }

    #[test]
    fn a_dated_name_and_the_zoom_show_in_the_strip_of_a_window_as_small_as_it_goes() {
        in_a_window(|ui| {
            let mut shown = caption("2026-12-20_0022", ["1/8000 s", "f/2.8", "ISO 12800"], true);
            // The last two are for a window of 1200 points, as at the first start.
            for width in [SMALLEST_WINDOW, 483.0, 520.0] {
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
    fn why_a_photo_isnt_sharp_shows_whole_in_the_smallest_window() {
        in_a_window(|ui| {
            let mut shown = caption("DSCF1234", ["1/8000 s", "f/2.8", "ISO 12800"], true);
            shown.zoom = Some("100%".to_owned());
            let reasons = [Unsharp::TooBig, Unsharp::JpegFailed, Unsharp::RawFailed];
            for why in reasons {
                shown.unsharp = Some(why);
                for width in [SMALLEST_WINDOW, 520.0, 900.0] {
                    let (_, parts) = placed(ui, width, &shown);
                    let note = parts
                        .iter()
                        .find(|(part, _)| part.galley.text() == why.text());
                    let at = format!("{width}, {why:?}");
                    let (note, _) = note.unwrap_or_else(|| panic!("{at}: no note"));
                    assert!(!note.galley.elided, "{at}: the note is cut");
                }
                let spoken = label("Left", &shown).to_lowercase();
                assert!(spoken.ends_with(&why.text().to_lowercase()), "{spoken}");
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
