//! What every dialog shares: its frame, the shade behind it, and the space it leaves to the window's
//! edges.

use eframe::egui;

use crate::look;

/// The space between a dialog's edges and what's in it.
const MARGIN: i8 = 14;

/// The least space between a dialog and the window's edges.
const AROUND: f32 = 16.0;

/// An open dialog's frame.
#[derive(Default)]
pub struct Dialog {
    /// The size last drawn at.
    size: egui::Vec2,
}

/// The most space that what's in a dialog can have.
pub fn room(ctx: &egui::Context) -> egui::Vec2 {
    let edges = egui::Vec2::splat(2.0 * (AROUND + f32::from(MARGIN)));
    (ctx.content_rect().size() - edges).max(egui::Vec2::ZERO)
}

impl Dialog {
    /// Draws the dialog called `name`, with `contents` in it, over everything drawn before.
    pub fn show<T>(
        &mut self,
        ctx: &egui::Context,
        name: &str,
        contents: impl FnOnce(&mut egui::Ui) -> T,
    ) -> egui::ModalResponse<T> {
        let modal = egui::Modal::new(egui::Id::unique(name))
            .backdrop_color(look::BEHIND_DIALOG)
            .frame(egui::Frame::popup(&ctx.global_style()).inner_margin(MARGIN))
            .show(ctx, contents);
        let size = modal.response.rect.size();
        if size != self.size {
            // egui centres the dialog by its size in the last frame, so it takes another one.
            self.size = size;
            ctx.request_repaint();
        }
        modal
    }
}
