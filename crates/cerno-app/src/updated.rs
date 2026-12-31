//! The message at the first start after an update (D-174).

use cerno_update::Version;
use eframe::egui;

use crate::notice;

/// The page of this version's release on GitHub, which starts with what changed in it (D-172).
pub(crate) const RELEASE_PAGE: &str = concat!(
    env!("CARGO_PKG_REPOSITORY"),
    "/releases/tag/v",
    env!("CARGO_PKG_VERSION")
);

/// The button that opens that page, and the one that only closes the message.
pub const WHATS_NEW: &str = "What's new";
pub const CLOSE: &str = "Close";

/// The message, until it's closed.
#[derive(Default)]
pub struct Updated {
    is_open: bool,
}

impl Updated {
    /// The message for the first start after an update.
    pub fn new() -> Updated {
        Updated { is_open: true }
    }

    /// Draws the message near the bottom of the window until it's closed, and gives the room it
    /// takes there, which the messages go above. What's new closes it too.
    pub fn show(&mut self, ctx: &egui::Context) -> f32 {
        if !self.is_open {
            return 0.0;
        }
        let ((whats_new, close), room) = notice::bar(ctx, "updated", |ui| {
            let label = ui.label(format!("Updated to {}", Version::current()));
            notice::announce(ctx, &label);
            ui.horizontal(|ui| (ui.button(WHATS_NEW).clicked(), ui.button(CLOSE).clicked()))
                .inner
        });
        if whats_new {
            ctx.open_url(egui::OpenUrl::new_tab(RELEASE_PAGE));
        }
        self.is_open = !whats_new && !close;
        room
    }
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;
    use crate::look;

    /// The message in a window of `size`.
    fn window(size: [f32; 2]) -> Harness<'static, Updated> {
        let mut looks = false;
        crate::one_device::builder().with_size(size).build_ui_state(
            move |ui, updated: &mut Updated| {
                // The typeface is ready from the frame after.
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                updated.show(ui.ctx());
            },
            Updated::new(),
        )
    }

    #[test]
    fn whats_new_opens_the_page_of_this_version_and_closes_the_message() {
        let mut harness = window([700.0, 500.0]);
        harness.run_ok();
        harness.get_by_label(&format!("Updated to {}", Version::current()));
        harness.get_by_label(WHATS_NEW).click();
        harness.step();
        let commands = &harness.output().platform_output.commands;
        let page = format!(
            "https://github.com/hwwilliams/cerno/releases/tag/v{}",
            Version::current()
        );
        assert!(
            commands.iter().any(
                |command| matches!(command, egui::OutputCommand::OpenUrl(open) if open.url == page)
            ),
            "{commands:?}"
        );
        assert!(!harness.state().is_open);
    }

    #[test]
    fn it_fits_a_small_window() {
        let size = [300.0, 220.0];
        let mut harness = window(size);
        let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
        harness.run_ok();
        for button in [WHATS_NEW, CLOSE] {
            assert!(window.contains_rect(harness.get_by_label(button).rect()));
        }
    }
}
