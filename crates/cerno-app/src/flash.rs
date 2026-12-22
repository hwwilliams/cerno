//! The mark just made, shown for a moment in the middle of the picture. The next photo has taken its
//! place by then, and full view has no thumbnails, so this is what shows that a key worked.

use cerno_core::{Mark, MoveTarget};
use eframe::egui;

use crate::{list, look};

/// How long it stays, in seconds, and then how long it takes to fade out.
const STAYS: f64 = 0.55;
const FADE: f64 = 0.35;

/// The space between its edges and its text.
const PADDING: egui::Vec2 = egui::vec2(20.0, 10.0);

const FONT_SIZE: f32 = 17.0;

/// The mark shown, when there is one.
#[derive(Default)]
pub struct Flash {
    shown: Option<Shown>,
    /// How many there have been. A screen reader takes each one as new, even with the same text.
    count: u64,
}

struct Shown {
    text: String,
    /// The mark's colour, and that of the text on it.
    colours: (egui::Color32, egui::Color32),
    /// When it's gone, in egui's time.
    until: f64,
}

impl Flash {
    /// Shows `mark` from `now` on, or that the mark was cleared.
    pub fn set(&mut self, mark: Option<&Mark>, targets: &[MoveTarget], now: f64) {
        let (text, colours) = match mark {
            None => ("Mark cleared".to_owned(), (look::CLEARED, look::ON_CLEARED)),
            Some(mark) => match list::tag_texts(mark, targets).and_then(|mut texts| texts.next()) {
                Some(target) => (target, (look::MOVE, look::ON_MOVE)),
                None => ("Delete".to_owned(), (look::DELETE, look::ON_DELETE)),
            },
        };
        self.count += 1;
        self.shown = Some(Shown {
            text,
            colours,
            until: now + STAYS + FADE,
        });
    }

    /// Takes it away, once its mark has been taken back.
    pub fn clear(&mut self) {
        self.shown = None;
    }

    /// Draws it in the middle of `picture`, over what's there. It takes no clicks.
    pub fn show(&mut self, ui: &egui::Ui, picture: egui::Rect) {
        let Some(shown) = &self.shown else {
            return;
        };
        let left = shown.until - ui.input(|i| i.time);
        let opacity = (left / FADE).min(1.0) as f32;
        if opacity <= 0.0 {
            self.shown = None;
            return;
        }
        let (fill, colour) = shown.colours;
        let room = (picture.width() - 2.0 * PADDING.x).max(0.0);
        // A name too long for the picture is cut at its end.
        let wrap = Some(egui::TextWrapMode::Truncate);
        let text = egui::WidgetText::from(look::bold_text(&shown.text).size(FONT_SIZE));
        let text = text.into_galley(ui, wrap, room, egui::TextStyle::Body);
        let mut painter = ui.painter().with_clip_rect(picture);
        painter.set_opacity(opacity);
        let rect = egui::Rect::from_center_size(picture.center(), text.size() + 2.0 * PADDING);
        painter.rect_filled(rect, rect.height() / 2.0, fill);
        painter.galley(rect.min + PADDING, text, colour);
        let id = egui::Id::unique("flash").with(self.count);
        let info = || egui::WidgetInfo::labeled(egui::Role::Label, true, &shown.text);
        ui.interact(rect, id, egui::Sense::empty())
            .widget_info(info);
        // A screen reader says it, though nothing has the focus.
        ui.ctx().accesskit_node_builder(id, |node| {
            node.set_live(egui::accesskit::Live::Polite);
        });
        // Wakes for the fade, if nothing else does first.
        ui.ctx()
            .request_repaint_after_secs((left - FADE).max(0.0) as f32);
    }
}
