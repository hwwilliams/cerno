//! The cells of the grid that are in view, for the speed tests.

use cerno_app::app::App;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

/// How many of the cells in view have their thumbnail, and how many cells are in view. A cell is
/// found by `label`, a part of its label. None when no thumbnail shows.
pub fn thumbnail_coverage(harness: &Harness<'_, App>, label: &str) -> Option<(usize, usize)> {
    let cells = harness.query_all_by_label_contains(label);
    let cells: Vec<_> = cells.map(|cell| cell.rect()).collect();
    let thumbnails = harness.output().shapes.iter().filter_map(|paint| {
        let egui::Shape::Mesh(mesh) = &paint.shape else {
            return None;
        };
        let bounds = mesh.calc_bounds();
        let is_in_a_cell = cells.iter().any(|cell| cell.contains_rect(bounds));
        let is_picture = mesh.texture_id != egui::TextureId::default();
        (is_picture && is_in_a_cell).then_some((bounds, paint.clip_rect))
    });
    let thumbnails: Vec<_> = thumbnails.collect();
    // The grid also has cells past its edge, which don't show.
    let (_, grid) = thumbnails.first()?;
    let (mut loaded, mut visible) = (0, 0);
    for cell in cells {
        if cell.intersect(*grid).is_positive() {
            visible += 1;
            loaded += usize::from(thumbnails.iter().any(|(b, _)| cell.contains_rect(*b)));
        }
    }
    Some((loaded, visible))
}
