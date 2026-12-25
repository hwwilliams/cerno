//! Cerno's logo in the top bar: the C and its dot, without the icon's square (D-96).
//!
//! It's drawn as shapes, so its edges are as sharp at any display scale. The numbers are those of
//! `assets/logo/svg/cerno-mark-on-dark.svg`.

use eframe::egui::{self, emath::GuiRounding};

use crate::look;

/// How wide and high it is, in points.
const SIZE: f32 = 20.0;

/// The side of the SVG's square, which has the logo's centre in its middle.
const SVG_SIDE: f32 = 58.0;
/// The C, as the middle of its line and that line's width.
const C_RADIUS: f32 = 20.25;
const C_WIDTH: f32 = 13.5;
/// How far each end of the C is from the middle of its opening, seen from the centre.
const C_OPENING: f32 = 40.0;
const DOT_RADIUS: f32 = 6.0;

/// Adds the logo to `ui`.
pub fn show(ui: &mut egui::Ui) {
    let (rect, response) = ui.allocate_exact_size(egui::Vec2::splat(SIZE), egui::Sense::hover());
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, "Cerno"));
    let painter = ui.painter();
    // On a whole pixel, so that both sides of the C look the same.
    let centre = rect.center().round_to_pixels(ui.pixels_per_point());
    let scale = SIZE / SVG_SIDE;
    let ink = egui::Stroke::new(C_WIDTH * scale, ui.visuals().text_color());
    let c = c_line().map(|at| centre + scale * at).collect();
    painter.add(egui::Shape::line(c, ink));
    painter.circle_filled(centre, DOT_RADIUS * scale, look::HERE);
}

/// The middle of the C's line, from its lower end around to its upper one, in the SVG's units from
/// the centre.
fn c_line() -> impl Iterator<Item = egui::Vec2> {
    // Enough that its corners don't show, even on a large display scale.
    const PARTS: u8 = 64;
    (0..=PARTS).map(|i| {
        let turned = f32::from(i) / f32::from(PARTS);
        let angle = egui::lerp(C_OPENING..=360.0 - C_OPENING, turned);
        C_RADIUS * egui::Vec2::angled(angle.to_radians())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    #[test]
    fn it_has_the_shape_of_the_logos_file() {
        let svg = include_str!("../../../assets/logo/svg/cerno-mark-on-dark.svg");
        let c = format!("A{C_RADIUS} {C_RADIUS} 0 1 0 65.5 63\"");
        for part in [
            format!("viewBox=\"21 21 {SVG_SIDE} {SVG_SIDE}\""),
            format!("d=\"M65.5 37 {c}"),
            format!("stroke-width=\"{C_WIDTH}\""),
            format!("<circle cx=\"50\" cy=\"50\" r=\"{DOT_RADIUS}\" fill=\"#3B8EF5\""),
        ] {
            assert!(svg.contains(&part), "{part} isn't in {svg}");
        }
        assert_eq!(look::HERE, egui::Color32::from_rgb(0x3b, 0x8e, 0xf5));
        let points: Vec<_> = c_line().map(|at| at + egui::Vec2::splat(50.0)).collect();
        let ends = [points[0], points[points.len() - 1]];
        for (end, in_svg) in ends.into_iter().zip([[65.5, 63.0], [65.5, 37.0]]) {
            assert!((end - egui::Vec2::from(in_svg)).length() < 0.05, "{end}");
        }
        // It goes around the left, so the opening is on the right.
        assert!((points[points.len() / 2] - egui::vec2(50.0 - C_RADIUS, 50.0)).length() < 0.01);
    }

    #[test]
    fn its_edges_are_sharp_at_each_display_scale() {
        let _turn = crate::graphics_turn::wait();
        for scale in [1.0, 1.25, 2.0] {
            let mut harness = Harness::builder()
                .with_size([60.0, 60.0])
                .with_pixels_per_point(scale)
                .build_ui(|ui| {
                    look::apply(ui.ctx());
                    show(ui);
                });
            harness.run();
            let rect = harness.get_by_label("Cerno").rect() * scale;
            let image = harness.render().unwrap();
            let row = rect.center().y as u32;
            let pixels: Vec<_> = (rect.left() as u32..rect.right() as u32)
                .map(|x| image.get_pixel(x, row).0)
                .collect();
            // From left to right: the C's two edges, then the dot's two.
            let close = |a: [u8; 4], b: [u8; 4]| a.iter().zip(b).all(|(&a, b)| a.abs_diff(b) <= 3);
            let visuals = &harness.ctx.global_style().visuals;
            let plain = [visuals.panel_fill, visuals.text_color(), look::HERE];
            let plain = plain.map(|colour| colour.to_array());
            let is_plain = |&pixel: &[u8; 4]| plain.iter().any(|&colour| close(pixel, colour));
            let blurred: Vec<_> = pixels
                .split(is_plain)
                .filter(|run| !run.is_empty())
                .collect();
            // An edge is spread over the two pixels it's nearest to at most. A picture made for a
            // scale of 1 and enlarged spreads each over four or more.
            assert!(blurred.len() <= 4, "at {scale}: {pixels:?}");
            assert!(
                blurred.iter().all(|edge| edge.len() <= 2),
                "at {scale}: {pixels:?}"
            );
            for colour in &plain {
                assert!(
                    pixels.iter().any(|&pixel| close(pixel, *colour)),
                    "at {scale}: {pixels:?}"
                );
            }
        }
    }
}
