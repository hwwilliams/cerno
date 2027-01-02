//! Folders asked for from outside: the folder picker, a later start, or a drop on the window.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cerno_core::instance::Request;
use eframe::egui;

use super::{App, Waiting, display_name, real_path};
use crate::look;

/// How long the window waits to get the focus after a later start asked it to come to the front. It then
/// asks for attention.
const FOCUS_WAIT: Duration = Duration::from_millis(200);

impl App {
    /// Asks for a folder with the system's picker, and opens the one picked. An Enter that pressed the
    /// button is spent, or it would open full view on the folder too.
    pub(super) fn pick_folder(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if let Some(folder) = (self.settings.pick_folder)(None) {
            self.open_picked(folder);
        }
    }

    /// Opens a folder picked with Open folder. It takes the place of one waiting to open (D-142).
    pub(super) fn open_picked(&mut self, folder: PathBuf) {
        self.requests.take();
        if let Some(said) = self.waiting.take().and_then(|waiting| waiting.said) {
            self.notice.withdraw(&said);
        }
        self.open_at(folder, None);
    }

    /// Takes a request from a later start (D-140). The window comes to the front, and the folder opens
    /// once nothing keeps it waiting (D-142). It runs while the window is hidden too.
    pub(super) fn take_requests(&mut self, ctx: &egui::Context) {
        // This frame is the last one, so what has arrived stays for `close_requests` to keep (#491).
        if ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        let now = Instant::now();
        if let Some(request) = self.requests.take() {
            // The system leaves a window that's minimized where it is.
            if ctx.input(|i| i.viewport().minimized == Some(true)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            }
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            self.asked_front = Some(now);
            match request {
                Request::Open(path) if self.other_apps.gave(&path) => {
                    self.say_its_the_default(&path)
                }
                Request::Open(path) => self.wait_to_open(path),
                Request::Front => {}
            }
        }
        self.ask_for_attention(ctx, now);
        let Some(waiting) = &self.waiting else {
            return;
        };
        if let Some(until) = self.busy() {
            // Said again when what it waits for changes.
            let text = format!("{} opens once {until}.", display_name(&waiting.folder));
            if waiting.said.as_deref() != Some(text.as_str()) {
                self.notice.say(text.clone());
                if let Some(waiting) = &mut self.waiting {
                    waiting.said = Some(text);
                }
            }
            return;
        }
        let Some(Waiting {
            folder,
            photo,
            said,
        }) = self.waiting.take()
        else {
            return;
        };
        if let Some(said) = said {
            self.notice.withdraw(&said);
        }
        self.close_dialogs();
        self.full_view = false;
        self.fit();
        self.open_at(folder, photo);
    }

    /// Closes the mailbox, for a window that is closing, and leaves in it the folder or photo still
    /// to open.
    pub(super) fn close_requests(&mut self) {
        let taken = self.waiting.take().map(|w| w.photo.unwrap_or(w.folder));
        // A path that came back from another app stays unopened (D-176).
        self.requests
            .close(taken, |path| !self.other_apps.gave(path));
    }

    /// Says why `path`, which was to open in another app, came back to Cerno. The window stays as it is
    /// (D-176).
    fn say_its_the_default(&mut self, path: &Path) {
        // A photo's link is asked about first, so a drive that stopped keeps nothing waiting.
        let folder = !cerno_core::is_file(path) && path.is_dir();
        self.notice.warn(match folder {
            true => format!(
                "Cerno is the default app for folders, so no file manager opened {}.",
                path.display()
            ),
            false => format!(
                "Cerno is the default app for {}, so no other app opened it.",
                display_name(path)
            ),
        });
    }

    /// Makes `path` the folder to open once nothing keeps it waiting (D-142). A file stands for its
    /// folder, and a photo is shown once the folder opens (D-161).
    fn wait_to_open(&mut self, path: PathBuf) {
        let (folder, photo) = folder_and_photo(path);
        self.waiting = Some(Waiting {
            folder,
            photo,
            said: None,
        });
    }

    /// Opens the first thing dropped on the window, as a folder from a later start does but without
    /// coming to the front (D-161). Only `ui` calls this, since `logic` sees the last frame's drops
    /// again while the window is hidden.
    pub(super) fn take_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.wait_to_open(path);
        }
    }

    /// While something is dragged over the window, says which folder a drop opens (D-161).
    pub(super) fn drop_hint(&mut self, ctx: &egui::Context) {
        let hovered = ctx.input(|i| i.raw.hovered_files.first().and_then(|f| f.path.clone()));
        let Some(path) = hovered else {
            self.hint = None;
            return;
        };
        let is_new = self.hint.as_ref().is_none_or(|(was, _)| *was != path);
        if is_new {
            let folder = folder_of_file(&path).unwrap_or(&path);
            let text = format!("Drop to open {}", display_name(folder));
            self.hint = Some((path, text));
        }
        let Some((_, text)) = &self.hint else {
            return;
        };
        let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop hint"));
        ctx.layer_painter(layer)
            .rect_filled(ctx.content_rect(), 0.0, look::BEHIND_DIALOG);
        // An area keeps the size it had, so a new text is measured first.
        egui::Area::new(egui::Id::unique("drop hint text"))
            .sizing_pass(is_new)
            .order(egui::Order::Tooltip)
            .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
            .interactable(false)
            .show(ctx, |ui| {
                let frame = egui::Frame::popup(ui.style()).inner_margin(crate::dialog::MARGIN);
                frame.show(ui, |ui| ui.heading(text));
            });
    }

    /// Where the desktop doesn't let a window come to the front by itself, as on Wayland, the window asks
    /// for attention instead, and the desktop marks it (D-153).
    fn ask_for_attention(&mut self, ctx: &egui::Context, now: Instant) {
        let Some(asked) = self.asked_front else {
            return;
        };
        let waited = now.duration_since(asked);
        if ctx.input(|i| i.focused) {
            self.asked_front = None;
        } else if waited >= FOCUS_WAIT {
            let attention = egui::UserAttentionType::Informational;
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(attention));
            self.asked_front = None;
        } else {
            ctx.request_repaint_after(FOCUS_WAIT - waited);
        }
    }
}

/// The folder a file dropped on the window or sent by the system stands for (D-161). None for a
/// folder, or a path that isn't there, which open as they are.
pub(super) fn folder_of_file(path: &Path) -> Option<&Path> {
    path.parent().filter(|_| cerno_core::is_file(path))
}

/// The folder that `path` opens, and the key of the photo shown in it, which only a photo gives
/// (D-161). Links are resolved first, as for a path given on the command line. The key is the photo's JPEG when it has one, so a RAF's JPEG is looked for.
pub(super) fn folder_and_photo(path: PathBuf) -> (PathBuf, Option<PathBuf>) {
    let path = real_path(&path).unwrap_or(path);
    let Some(folder) = folder_of_file(&path).map(Path::to_path_buf) else {
        return (path, None);
    };
    // A JPEG is always its photo's key, so the folder isn't listed for one.
    let alone = cerno_core::pair([path.clone()]);
    if alone.first().is_some_and(|photo| photo.jpg().is_some()) {
        return (folder, Some(path));
    }
    let entries = std::fs::read_dir(&folder).into_iter().flatten().flatten();
    let same_name = entries
        .map(|entry| entry.path())
        .filter(|file| file.file_stem() == path.file_stem());
    let photo = cerno_core::pair(same_name)
        .into_iter()
        .find(|photo| photo.files().any(|file| file == path))
        .and_then(|photo| photo.key().map(Path::to_path_buf));
    (folder, photo)
}
