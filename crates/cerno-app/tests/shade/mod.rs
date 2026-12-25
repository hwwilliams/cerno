//! How far a dialog has faded in, for the window tests and the dialogs' speed test.

use cerno_app::app::App;
use cerno_app::look;
use eframe::egui;
use egui_kittest::Harness;

/// How much of the shade behind a dialog shows, from 0 to 1. A dialog fades in with its shade.
pub fn shade(harness: &Harness<'_, App>) -> f32 {
    let window = harness.ctx.content_rect();
    let shades = harness.output().shapes.iter();
    let shades = shades.filter_map(|paint| match &paint.shape {
        egui::Shape::Rect(rect) if rect.rect == window => Some(rect.fill.a()),
        _ => None,
    });
    // The window's own background is as big, and isn't see-through.
    let shade = shades.filter(|&alpha| alpha < u8::MAX).max();
    f32::from(shade.unwrap_or(0)) / f32::from(look::BEHIND_DIALOG.a())
}
