//! The shot details drawn over the bottom of the picture, in the browser view and in full view
//! (D-117). They're only painted, so the mouse still acts on the picture under them.

use std::sync::Arc;

use cerno_core::Detail;
use eframe::egui::{self, Color32, FontId};

use crate::list::TagTexts;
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
const TAG_PADDING: egui::Vec2 = egui::vec2(6.0, 1.0);

/// The photo's mark, on a tag of colour `fill` with its text in `ink`. The text is the first of
/// `texts` that fits a line. The tag sits at the right end of its line, so it stays put while
/// stepping.
pub struct Tag<'a> {
    pub texts: TagTexts<'a>,
    pub fill: Color32,
    pub ink: Color32,
}

/// A text laid out, and where its left top goes in the block of text.
struct Placed {
    galley: Arc<egui::Galley>,
    at: egui::Pos2,
    colour: Color32,
    /// The colour of the tag it's on.
    fill: Option<Color32>,
}

/// Draws the `details` and the `tag` over the bottom of the picture in `space`, on as many lines as
/// they need. A detail too wide for a line is cut short, and lines the picture has no height for are
/// left out.
pub fn show(ui: &mut egui::Ui, space: egui::Rect, details: &[(Detail, String)], tag: Option<Tag>) {
    let sizes = Sizes::for_space(space);
    let room = space.size() - 2.0 * sizes.margin;
    if room.x <= 0.0 {
        return;
    }
    let mut placed = place(ui, details, tag, room.x, &sizes);
    let line = ui.text_style_height(&sizes.style);
    placed.retain(|part| part.at.y + line <= room.y);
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
    let texts = placed.iter().map(|part| part.galley.text());
    let texts: Vec<&str> = texts.filter(|text| !text.is_empty()).collect();
    let label = format!("Shot details: {}", texts.join(", "));
    for part in placed {
        let at = part.at + origin;
        if let Some(fill) = part.fill {
            let tag = egui::Rect::from_min_size(at, part.galley.size()).expand2(TAG_PADDING);
            painter.rect_filled(tag, 2.0, fill);
        }
        painter.galley(at, part.galley, part.colour);
    }
    let id = ui.make_persistent_id("shot details");
    let response = ui.interact(block.intersect(space), id, egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}

/// Lays the details and the tag out in lines `width` wide.
fn place(
    ui: &egui::Ui,
    details: &[(Detail, String)],
    tag: Option<Tag>,
    width: f32,
    sizes: &Sizes,
) -> Vec<Placed> {
    let (line, gap) = (ui.text_style_height(&sizes.style), sizes.gap);
    let regular = sizes.style.resolve(ui.style());
    let bold = FontId::new(regular.size, look::bold());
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
    for (detail, text) in details {
        let (font, colour) = match detail {
            Detail::FileName => (&bold, Color32::WHITE),
            _ => (&regular, ui.visuals().text_color()),
        };
        let truncate = Some(egui::TextWrapMode::Truncate);
        let galley = egui::WidgetText::from(egui::RichText::new(text).font(font.clone()))
            .into_galley(ui, truncate, width, sizes.style.clone());
        placed.push(Placed {
            galley,
            // Its digits can change without moving what's after it (D-110).
            at: next(slots::fit(ui, text, font)),
            colour,
            fill: None,
        });
    }
    if let Some(Tag { texts, fill, ink }) = tag {
        let room = width - 2.0 * TAG_PADDING.x;
        // With no room for any of them, the tag has no text. Its colour still shows the mark.
        let texts = texts.chain(std::iter::once(String::new()));
        if let Some(galley) = look::first_that_fits(ui, texts, room, &sizes.style) {
            let wide = galley.size().x + 2.0 * TAG_PADDING.x;
            let left = width - TAG_PADDING.x - galley.size().x;
            placed.push(Placed {
                galley,
                at: egui::pos2(left, next(wide).y),
                colour: ink,
                fill: Some(fill),
            });
        }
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
