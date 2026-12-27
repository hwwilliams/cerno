//! Clipped highlights: the pixels of a picture whose red, green and blue are all at full
//! brightness (D-100).
//!
//! A picture's texture has these pixels see-through, and `SeeThrough::paint` puts a colour under
//! it. White gives the picture as it is, and red shows what's clipped. So switching between them
//! loads nothing again, and a picture takes the same memory and time either way.

use eframe::egui::{self, Color32};

use crate::look;

/// The picture as a texture's pixels, with the clipped ones see-through.
pub fn see_through(size: [usize; 2], rgb: &[u8]) -> egui::ColorImage {
    let pixels = rgb.as_chunks().0.iter().map(|&[r, g, b]| {
        if r & g & b == u8::MAX {
            Color32::TRANSPARENT
        } else {
            Color32::from_rgb(r, g, b)
        }
    });
    egui::ColorImage::new(size, pixels.collect())
}

/// The texture of a picture made by `see_through`. Its clipped pixels need a colour under them, so
/// it has a `paint` of its own.
pub struct SeeThrough<'a>(pub(crate) &'a egui::TextureHandle);

impl SeeThrough<'_> {
    pub fn resolution(&self) -> [usize; 2] {
        self.0.resolution()
    }

    pub fn resolution_vec2(&self) -> egui::Vec2 {
        self.0.resolution_vec2()
    }

    /// Paints the picture over all of `rect`: as it is, or when `show_clipped` is on, with its
    /// clipped pixels in red.
    pub fn paint(&self, painter: &egui::Painter, rect: egui::Rect, show_clipped: bool) {
        let under = if show_clipped {
            look::CLIPPED
        } else {
            Color32::WHITE
        };
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        self.paint_under(painter, rect, under);
        painter.image(self.0.id(), rect, whole, Color32::WHITE);
    }

    /// Paints a `part` of the picture as it is over all of `rect`. The part goes from (0, 0) at the
    /// picture's top left to (1, 1) at its bottom right. Nothing around the part shows at its edges.
    pub fn paint_part(&self, painter: &egui::Painter, rect: egui::Rect, part: egui::Rect) {
        // A picture drawn bigger blends a pixel's outer half with its neighbour. So that half of the part's
        // outermost pixels gets the colour in their middle, and the rest is where it is without this.
        let half = egui::Vec2::splat(0.5) / self.0.resolution_vec2();
        let stops = [0, 1].map(|axis| {
            let (from, to) = (part.min[axis], part.max[axis]);
            let middle = (from + to) / 2.0;
            let inside = [
                if from > 0.0 {
                    (from + half[axis]).min(middle)
                } else {
                    from
                },
                if to < 1.0 {
                    (to - half[axis]).max(middle)
                } else {
                    to
                },
            ];
            let at = |on: f32| egui::remap(on, from..=to, rect.min[axis]..=rect.max[axis]);
            [
                (rect.min[axis], inside[0]),
                (at(inside[0]), inside[0]),
                (at(inside[1]), inside[1]),
                (rect.max[axis], inside[1]),
            ]
        });
        self.paint_under(painter, rect, Color32::WHITE);
        let mut mesh = egui::Mesh::with_texture(self.0.id());
        for (top, bottom) in stops[1].into_iter().zip(stops[1].into_iter().skip(1)) {
            for (left, right) in stops[0].into_iter().zip(stops[0].into_iter().skip(1)) {
                let corners =
                    |x: (f32, f32), y: (f32, f32)| [egui::pos2(x.0, y.0), egui::pos2(x.1, y.1)];
                let [min, uv_min] = corners(left, top);
                let [max, uv_max] = corners(right, bottom);
                let to = egui::Rect { min, max };
                if to.is_positive() {
                    let uv = egui::Rect {
                        min: uv_min,
                        max: uv_max,
                    };
                    mesh.add_rect_with_uv(to, uv, Color32::WHITE);
                }
            }
        }
        painter.add(mesh);
    }

    /// Paints what shows through the picture's clipped pixels.
    fn paint_under(&self, painter: &egui::Painter, rect: egui::Rect, under: Color32) {
        // A mesh, like the picture's own. egui softens the edges of a filled rect, which would
        // show around the picture.
        let mut mesh = egui::Mesh::default();
        mesh.add_colored_rect(rect, under);
        painter.add(mesh);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_pixel_with_every_colour_at_full_brightness_is_see_through() {
        let pixels = [
            [255, 255, 255],
            [255, 255, 254],
            [254, 255, 255],
            [255, 0, 255],
            [0, 0, 0],
            [255, 255, 255],
        ];
        let image = see_through([3, 2], pixels.as_flattened());
        assert_eq!(image.resolution(), [3, 2]);
        let expected = pixels.map(|[r, g, b]| match [r, g, b] {
            [255, 255, 255] => Color32::TRANSPARENT,
            _ => Color32::from_rgb(r, g, b),
        });
        assert_eq!(image.pixels(), expected);
    }

    /// Renders `image` in a small window, painted by `paint`.
    fn rendered(
        image: egui::ColorImage,
        paint: impl Fn(&egui::Painter, &egui::TextureHandle),
    ) -> Vec<[u8; 4]> {
        let mut texture = None;
        let mut harness = crate::one_device::builder()
            .with_size([100.0, 80.0])
            .build_ui(move |ui| {
                let texture = texture.get_or_insert_with(|| {
                    let options = egui::TextureOptions::LINEAR;
                    ui.ctx().load_texture("picture", image.clone(), options)
                });
                paint(ui.painter(), texture);
            });
        let image = harness.render().unwrap();
        image.pixels().map(|pixel| pixel.0).collect()
    }

    #[test]
    fn with_clipped_off_the_picture_looks_as_it_is() {
        // Two blown patches, one of them along the picture's own edge.
        let size = [40, 30];
        let rgb: Vec<u8> = (0..size[0] * size[1])
            .flat_map(|i| match (i % size[0], i / size[0]) {
                (0..12, 0..9) | (20..23, 10..25) => [255; 3],
                (x, y) => [(x * 7) as u8, (y * 9) as u8, ((x * y) % 256) as u8],
            })
            .collect();
        // Shrunk, at its own size, and zoomed in, none of them on whole pixels.
        for scale in [0.6, 1.0, 1.9] {
            let at = egui::pos2(10.3, 8.6);
            let rect = egui::Rect::from_min_size(at, egui::vec2(40.0, 30.0) * scale);
            let opaque = egui::ColorImage::from_rgb(size, &rgb);
            let plain = rendered(opaque, |painter, texture| {
                let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                painter.image(texture.id(), rect, whole, Color32::WHITE);
            });
            let now = rendered(see_through(size, &rgb), |painter, texture| {
                SeeThrough(texture).paint(painter, rect, false);
            });
            let off = (plain.iter().flatten().zip(now.iter().flatten()))
                .map(|(a, b)| a.abs_diff(*b))
                .max();
            // Rounding where a clipped pixel blends into the next one.
            assert!(off <= Some(1), "off by {off:?} at {scale}");
            assert!(plain.contains(&[255; 4]), "the test has blown pixels");
        }
    }
}
