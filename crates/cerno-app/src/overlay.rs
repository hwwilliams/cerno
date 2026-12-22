//! The shot details drawn over the bottom of the picture, in the browser view and in full view
//! (D-117). They're only painted, so the mouse still acts on the picture under them.

use std::sync::Arc;

use eframe::egui::{self, Color32, FontId};

use crate::{look, slots};

/// A picture narrower than this, such as the preview under the folder tree, gets the small sizes, so
/// the text covers less of it.
const SMALL_BELOW: f32 = 400.0;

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
    fn for_width(width: f32) -> Sizes {
        if width < SMALL_BELOW {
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

/// One text of the overlay.
pub struct Part {
    pub text: String,
    pub look: Look,
}

pub enum Look {
    /// The file name.
    Name,
    Detail,
    /// The photo's mark, on a tag of this colour, with the text in the other. It goes to the right
    /// end of its line, so it stays put while stepping.
    Tag(Color32, Color32),
}

/// A part laid out, and where its left top goes in the block of text.
struct Placed<'a> {
    look: &'a Look,
    galley: Arc<egui::Galley>,
    at: egui::Pos2,
}

/// Draws `parts` over the bottom of the picture in `space`, on as many lines as they need. A text
/// too wide for a line is cut short.
pub fn show(ui: &mut egui::Ui, space: egui::Rect, parts: &[Part]) {
    let sizes = Sizes::for_width(space.width());
    let width = space.width() - 2.0 * sizes.margin.x;
    if parts.is_empty() || width <= 0.0 {
        return;
    }
    let (placed, height) = place(ui, parts, width, &sizes);
    let block = egui::Rect::from_min_max(
        egui::pos2(space.left(), space.bottom() - height - 2.0 * sizes.margin.y),
        space.max,
    );
    let clip = ui.clip_rect();
    // The shade goes to the panel's edges, past its margin.
    let shaded = block.with_min_x(clip.left()).with_max_x(clip.right());
    let painter = ui.painter_at(clip.with_min_y(space.top()).with_max_y(space.bottom()));
    painter.add(shade(shaded, sizes.fade));
    let origin = block.min.to_vec2() + sizes.margin;
    for Placed { look, galley, at } in placed {
        let at = at + origin;
        let colour = match look {
            Look::Name => Color32::WHITE,
            Look::Detail => ui.visuals().text_color(),
            Look::Tag(fill, text) => {
                let tag = egui::Rect::from_min_size(at, galley.size()).expand2(TAG_PADDING);
                painter.rect_filled(tag, 2.0, *fill);
                *text
            }
        };
        painter.galley(at, galley, colour);
    }
    let id = ui.make_persistent_id("shot details");
    let response = ui.interact(block.intersect(space), id, egui::Sense::hover());
    response.widget_info(|| {
        let texts: Vec<&str> = parts.iter().map(|part| part.text.as_str()).collect();
        let label = format!("Shot details: {}", texts.join(", "));
        egui::WidgetInfo::labeled(egui::Role::Label, true, label)
    });
}

/// Lays the parts out in lines `width` wide, and gives the height of them all.
fn place<'a>(
    ui: &egui::Ui,
    parts: &'a [Part],
    width: f32,
    sizes: &Sizes,
) -> (Vec<Placed<'a>>, f32) {
    let regular = sizes.style.resolve(ui.style());
    let bold = FontId::new(regular.size, look::bold());
    let (line, gap) = (ui.text_style_height(&sizes.style), sizes.gap);
    let mut at = egui::Pos2::ZERO;
    let mut placed = Vec::new();
    for Part { text, look } in parts {
        let (font, padding) = match look {
            Look::Name => (&bold, 0.0),
            Look::Detail => (&regular, 0.0),
            Look::Tag(..) => (&bold, TAG_PADDING.x),
        };
        // Its digits can change without moving what's after it (D-110).
        let slot = slots::fit(ui, text, font) + 2.0 * padding;
        if at.x > 0.0 && at.x + slot > width {
            at = egui::pos2(0.0, at.y + line + gap.y);
        }
        let room = (width - 2.0 * padding).max(0.0);
        let galley = egui::WidgetText::from(egui::RichText::new(text).font(font.clone()))
            .into_galley(
                ui,
                Some(egui::TextWrapMode::Truncate),
                room,
                sizes.style.clone(),
            );
        let left = match look {
            Look::Tag(..) => width - padding - galley.size().x,
            _ => at.x,
        };
        placed.push(Placed {
            look,
            galley,
            at: egui::pos2(left, at.y),
        });
        at.x += slot + gap.x;
    }
    (placed, at.y + line)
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
