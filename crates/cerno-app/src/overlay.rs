//! The shot details drawn over the bottom of the picture, in the browser view and in full view
//! (D-117). They're only painted, so the mouse still acts on the picture under them.

use std::sync::Arc;

use cerno_core::{Mark, MoveTarget};
use eframe::egui::{self, Color32};

use crate::list::{self, TagTexts};
use crate::{look, slots};

/// A picture narrower than this, such as the preview under the folder tree, gets the small sizes, so
/// the text covers less of it.
const SMALL_BELOW: f32 = 400.0;

/// Whether a picture in `space` gets the small sizes.
pub fn is_small(space: egui::Rect) -> bool {
    space.width() < SMALL_BELOW
}

/// The sizes the overlay is drawn at.
struct Sizes {
    style: egui::TextStyle,
    /// The space between the text and the picture's edges.
    margin: egui::Vec2,
    /// The space between two texts on a line, and between two lines.
    gap: egui::Vec2,
    /// How far the shade behind the text fades out above it.
    fade: f32,
}

impl Sizes {
    fn for_space(space: egui::Rect) -> Sizes {
        if is_small(space) {
            Sizes {
                style: egui::TextStyle::Small,
                margin: egui::vec2(8.0, 5.0),
                gap: egui::vec2(10.0, 3.0),
                fade: 12.0,
            }
        } else {
            Sizes {
                style: egui::TextStyle::Body,
                margin: egui::vec2(12.0, 10.0),
                gap: egui::vec2(14.0, 4.0),
                fade: 28.0,
            }
        }
    }
}

/// The space around the text on a mark's tag.
pub const TAG_PADDING: egui::Vec2 = egui::vec2(6.0, 1.0);

/// The photo's mark, on a tag of colour `fill` with its text in `ink`. The text is the first of
/// `texts` that fits a line. The tag sits at the right end of its line, or before the photo's place,
/// so it stays put while stepping.
pub struct Tag<'a> {
    pub texts: TagTexts<'a>,
    pub fill: Color32,
    pub ink: Color32,
}

impl<'a> Tag<'a> {
    /// The tag of a photo with `mark`, given the move targets.
    pub fn new(mark: &'a Mark, targets: &'a [MoveTarget]) -> Tag<'a> {
        match list::tag_texts(mark, targets) {
            Some(texts) => Tag {
                texts,
                fill: look::MOVE,
                ink: look::ON_MOVE,
            },
            None => Tag {
                // The key that marks for delete stands in where the word has no room.
                texts: Box::new(["Delete", "X"].map(str::to_owned).into_iter()),
                fill: look::DELETE,
                ink: look::ON_DELETE,
            },
        }
    }

    /// Its text laid out for a tag `room` wide, its padding included. With no room for any of the texts,
    /// it shows "…", or its colour alone when that has no room either. None when there's no room for the padding.
    pub fn text(
        self,
        ui: &egui::Ui,
        room: f32,
        style: &egui::TextStyle,
    ) -> Option<Arc<egui::Galley>> {
        let texts = self.texts.chain(["…", ""].map(str::to_owned));
        look::first_that_fits(ui, texts, room - 2.0 * TAG_PADDING.x, style)
    }
}

/// The photo's place in the view, at the right end of the last line. The block's last line is always
/// at the bottom of the picture, so the place stays put while stepping, with a tag or without.
pub struct Place {
    pub text: String,
    /// The longest text of any photo in the folder. The place takes the room for it, so the tag stays
    /// put too.
    pub longest: String,
}

/// A text laid out, and where its left top goes in the block of text.
struct Placed {
    galley: Arc<egui::Galley>,
    at: egui::Pos2,
    colour: Color32,
    part: Part,
}

/// What a text is.
enum Part {
    Detail,
    /// The mark, on a tag of this colour.
    Tag(Color32),
    Place,
}

/// Draws the `details`, the `tag` and the `place` over the bottom of the picture in `space`, on as many
/// lines as they need. A detail too wide for a line is cut short, and lines the picture has no height
/// for are left out.
pub fn show(
    ui: &mut egui::Ui,
    space: egui::Rect,
    details: &[String],
    tag: Option<Tag>,
    place: Option<Place>,
) {
    let sizes = Sizes::for_space(space);
    let room = space.size() - 2.0 * sizes.margin;
    if room.x <= 0.0 {
        return;
    }
    let mut placed = lay_out(ui, details, tag, place, room.x, &sizes);
    let line = ui.text_style_height(&sizes.style);
    placed.retain(|text| text.at.y + line <= room.y);
    let Some(last) = placed.last() else {
        return;
    };
    let height = last.at.y + line;
    let block = egui::Rect::from_min_max(
        egui::pos2(space.left(), space.bottom() - height - 2.0 * sizes.margin.y),
        space.max,
    );
    let clip = ui.clip_rect();
    // The shade goes to the panel's edges, past its margin.
    let shaded = clip.with_min_y(block.top());
    let painter = ui.painter_at(clip.with_min_y(space.top()));
    painter.add(shade(shaded, sizes.fade));
    let origin = block.min.to_vec2() + sizes.margin;
    let texts = (placed.iter())
        .filter(|text| !matches!(text.part, Part::Place))
        .map(|text| text.galley.text());
    let texts: Vec<&str> = texts.filter(|text| !text.is_empty()).collect();
    let read_out = |id: &str, rect: egui::Rect, label: &str| {
        let id = ui.make_persistent_id(id);
        let response = ui.interact(rect, id, egui::Sense::hover());
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, label));
    };
    if !texts.is_empty() {
        let label = format!("Shot details: {}", texts.join(", "));
        read_out("shot details", block.intersect(space), &label);
    }
    for text in placed {
        let rect = egui::Rect::from_min_size(text.at + origin, text.galley.size());
        match text.part {
            Part::Detail => {}
            Part::Tag(fill) => {
                painter.rect_filled(rect.expand2(TAG_PADDING), 2.0, fill);
            }
            Part::Place => read_out("place", rect, &list::place_label(text.galley.text())),
        }
        painter.galley(rect.min, text.galley, text.colour);
    }
}

/// Lays the details, the tag and the place out in lines `width` wide.
fn lay_out(
    ui: &egui::Ui,
    details: &[String],
    tag: Option<Tag>,
    place: Option<Place>,
    width: f32,
    sizes: &Sizes,
) -> Vec<Placed> {
    let (line, gap) = (ui.text_style_height(&sizes.style), sizes.gap);
    let font = sizes.style.resolve(ui.style());
    // The place is dimmer, as in the status bar.
    let (grey, dim) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let mut at = egui::Pos2::ZERO;
    // Gives a part `wide` its place: after the one before it, or on a new line when it doesn't fit.
    let mut next = |wide: f32| {
        if at.x > 0.0 && at.x + wide > width {
            at = egui::pos2(0.0, at.y + line + gap.y);
        }
        let place = at;
        at.x += wide + gap.x;
        place
    };
    let mut placed = Vec::new();
    for text in details {
        let truncate = Some(egui::TextWrapMode::Truncate);
        let galley = egui::WidgetText::from(egui::RichText::new(text).font(font.clone()))
            .into_galley(ui, truncate, width, sizes.style.clone());
        placed.push(Placed {
            galley,
            // Its digits can change without moving what's after it (D-110).
            at: next(slots::fit(ui, text, &font)),
            colour: grey,
            part: Part::Detail,
        });
    }
    // The tag and the place go on one line, at its right end.
    let place = place.map(|Place { text, longest }| {
        let galley = ui.painter().layout_no_wrap(text, font.clone(), dim);
        (galley, slots::fit(ui, &longest, &font))
    });
    let right = (place.as_ref()).map_or(width, |(_, slot)| width - slot - gap.x);
    let tag = tag.and_then(|tag| {
        let (fill, ink) = (tag.fill, tag.ink);
        Some((tag.text(ui, right, &sizes.style)?, fill, ink))
    });
    let room = match (&tag, &place) {
        (Some((tag, ..)), _) => tag.size().x + 2.0 * TAG_PADDING.x + width - right,
        (None, Some((_, slot))) => *slot,
        (None, None) => return placed,
    };
    let top = next(room).y;
    if let Some((galley, fill, ink)) = tag {
        placed.push(Placed {
            at: egui::pos2(right - TAG_PADDING.x - galley.size().x, top),
            galley,
            colour: ink,
            part: Part::Tag(fill),
        });
    }
    if let Some((galley, _)) = place {
        placed.push(Placed {
            at: egui::pos2(width - galley.size().x, top),
            galley,
            colour: dim,
            part: Part::Place,
        });
    }
    placed
}

/// The shade behind the text in `block`. It's the same all over the text, so the text can be read
/// over a white photo too (D-120), and fades out above it.
fn shade(block: egui::Rect, fade: f32) -> egui::Mesh {
    let mut mesh = egui::Mesh::default();
    mesh.add_colored_rect(block, look::SHADE);
    let top = block.top() - fade;
    let start = mesh.vertices.len() as u32;
    for (y, colour) in [(top, Color32::TRANSPARENT), (block.top(), look::SHADE)] {
        for x in [block.left(), block.right()] {
            mesh.colored_vertex(egui::pos2(x, y), colour);
        }
    }
    mesh.add_triangle(start, start + 1, start + 2);
    mesh.add_triangle(start + 1, start + 2, start + 3);
    mesh
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::slots::tests::in_a_window;

    /// Where the texts go in lines `width` wide, for a photo at `place` in a folder of 3,000, with a
    /// mark that shows as `tag` when it has one. The place is the last.
    fn laid_out(ui: &egui::Ui, width: f32, tag: Option<&str>, place: &str) -> Vec<egui::Rect> {
        let details = [
            "DSCF0001-a-name-given-by-another-app",
            "RAF+JPG",
            "1/250 s",
            "XF16-55mmF2.8 R LM WR II",
            "2026-12-20 14:03:27",
        ]
        .map(str::to_owned);
        let tag = tag.map(|text| Tag {
            texts: Box::new([text, "2"].map(str::to_owned).into_iter()),
            fill: look::MOVE,
            ink: look::ON_MOVE,
        });
        let place = Place {
            text: place.into(),
            longest: "3000 of 3000".into(),
        };
        let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(width, 400.0));
        let sizes = Sizes::for_space(space);
        let placed = lay_out(ui, &details, tag, Some(place), width, &sizes);
        assert!(matches!(placed.last().unwrap().part, Part::Place));
        let rect = |text: Placed| {
            let rect = egui::Rect::from_min_size(text.at, text.galley.size());
            match text.part {
                Part::Tag(_) => rect.expand2(egui::vec2(TAG_PADDING.x, 0.0)),
                _ => rect,
            }
        };
        placed.into_iter().map(rect).collect()
    }

    #[test]
    fn no_text_covers_another_and_the_place_ends_the_last_line() {
        in_a_window(|ui| {
            for width in (150..1200).step_by(5).map(|width| width as f32) {
                for tag in [None, Some("2 A target with a long name")] {
                    let at = format!("{tag:?} at {width}");
                    let rects = laid_out(ui, width, tag, "3000 of 3000");
                    let place = rects.last().unwrap();
                    assert!((place.right() - width).abs() < 0.1, "{at}: {place}");
                    for (i, text) in rects.iter().enumerate() {
                        for next in &rects[i + 1..] {
                            let above = text.bottom() <= next.top();
                            let before = text.top() == next.top() && text.right() < next.left();
                            assert!(above || before, "{at}: {text} {next}");
                        }
                    }
                }
            }
        });
    }

    #[test]
    fn the_place_gets_a_line_of_its_own_only_when_it_has_no_room_beside_the_details() {
        in_a_window(|ui| {
            let font = egui::TextStyle::Body.resolve(ui.style());
            let slots = ["2026-12-20 14:03:27", "3000 of 3000"];
            let [last_slot, place_slot] = slots.map(|text| slots::fit(ui, text, &font));
            let mut seen = Vec::new();
            for width in (SMALL_BELOW as u16..1200).map(f32::from) {
                let sizes = Sizes::for_space(egui::Rect::EVERYTHING);
                let rects = laid_out(ui, width, None, "3000 of 3000");
                let (last, place) = (rects[rects.len() - 2], rects[rects.len() - 1]);
                let has_room = last.left() + last_slot + sizes.gap.x + place_slot <= width;
                assert_eq!(last.top() == place.top(), has_room, "at {width}");
                seen.push(has_room);
            }
            assert!(seen.contains(&true) && seen.contains(&false));
        });
    }

    #[test]
    fn details_that_differ_only_in_digits_start_at_the_same_places() {
        in_a_window(|ui| {
            // 1 is the narrowest digit, and 0 the widest.
            let starts = |details: [&str; 4]| {
                let sizes = Sizes::for_space(egui::Rect::EVERYTHING);
                let details = details.map(str::to_owned);
                let placed = lay_out(ui, &details, None, None, 700.0, &sizes);
                placed.iter().map(|text| text.at).collect::<Vec<_>>()
            };
            assert_eq!(
                starts(["2026-11-11_1111", "1/111 s", "f/1.1", "ISO 111"]),
                starts(["2026-08-30_0042", "1/500 s", "f/2.8", "ISO 400"]),
            );
        });
    }

    #[test]
    fn the_tag_stays_put_whatever_the_place() {
        in_a_window(|ui| {
            let tag = |place| {
                let rects = laid_out(ui, 700.0, Some("2 Family"), place);
                rects[rects.len() - 2]
            };
            for place in ["7 of 9", "999 of 3000", "1111 of 3000"] {
                assert_eq!(tag(place), tag("3000 of 3000"), "{place}");
            }
        });
    }
}
