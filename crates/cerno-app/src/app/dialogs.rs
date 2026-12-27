//! The dialogs over the window, and when one is open.

use cerno_core::{
    Scanned,
    system_info::{self, CacheUse, Latest},
};
use eframe::egui;

use super::{App, RESTART};
use crate::apply_dialog::Window;
use crate::export_dialog;
use crate::installing::Offer;
use crate::key_list::COMMAND_Z;
use crate::list;
use crate::look;
use crate::other_apps::Action;
use crate::photo_menu::{Entry, Picked};
use crate::run;
use crate::show::Choice;
use crate::task::Task;
use crate::update_dialog::Asked;

impl App {
    /// Copies Cerno's version and the system's details once Settings › About asks (D-162). The
    /// screens are read again, since one may have been plugged in. The cache is counted on a thread
    /// of its own, and the text is copied when that ends.
    pub(super) fn copy_system_info(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(gathered) = self.copying.as_mut().and_then(Task::poll) {
            self.copying = None;
            match gathered {
                Ok(text) => {
                    ctx.copy_text(text);
                    self.notice.say("Copied the system info.");
                }
                Err(_) => self.notice.warn("Can't gather the system info."),
            }
        }
        if !std::mem::take(&mut self.settings.copy_asked) || self.copying.is_some() {
            return;
        }
        let system = self.system.get_or_insert_with(|| {
            let commit = crate::system_info::commit();
            Latest::new(system_info::Details::gather(commit, None))
        });
        if let Some(window) = frame.winit_window() {
            let monitors = window.available_monitors();
            system.set_screens(monitors.map(|monitor| monitor.scale_factor()).collect());
        }
        let system = system.clone();
        let cache = self.settings.cache();
        let limit = self.settings.in_use.cache_limit();
        self.copying = Some(Task::start(ctx, "system info", move || {
            if let Some(cache) = cache {
                system.set_cache(CacheUse::count(&cache, limit));
            }
            system.text()
        }));
    }

    /// Draws Settings, the key list or a photo's menu over the window when it's open, and any
    /// message over that. A cache that starts empty fills again with the thumbnails on screen and
    /// the folder's shot details, and has no last photos (D-104).
    pub(super) fn show_dialogs(&mut self, ctx: &egui::Context) {
        self.settings.update_line = self.updates.line().cloned();
        let photo = self.settings.is_open().then(|| self.photo_recipe());
        self.settings.photo = photo.flatten();
        let emptied = self.settings.show(ctx);
        // Any other save leaves what F did (D-98).
        if let Some(shows) = self.settings.focus_saved.take() {
            self.show_focus = shows;
        }
        // Later crash reports and log files have the cache's new limit, and its size once emptied.
        let saved = std::mem::take(&mut self.settings.saved);
        self.settings_unread &= !saved;
        if let Some(system) = self.system.as_ref().filter(|_| saved || emptied) {
            let limit = self.settings.in_use.cache_limit();
            system.set_cache_limit(limit);
            if emptied {
                system.set_cache(CacheUse {
                    size: Some(0),
                    limit,
                });
            }
        }
        if std::mem::take(&mut self.settings.logs_asked)
            && let Some(folder) = self.settings.log_folder.clone()
        {
            self.other_apps.start(ctx, Action::OpenFolder, folder);
        }
        if std::mem::take(&mut self.settings.check_asked) {
            self.updates.check_now(ctx);
        }
        if emptied {
            self.thumbs.clear();
            self.details.clear();
            self.want_all_details();
            self.last_photos.clear();
            self.current.forget_last();
            ctx.request_repaint();
        }
        // After Settings, so a save shows at once.
        self.picture.sharpen_raws(self.settings.in_use.sharpen_raws);
        self.key_list.show(ctx);
        self.show_update_dialog(ctx);
        self.updated.show_dialog(ctx);
        self.show_mark_dialogs(ctx);
        self.show_export(ctx);
        if let Some(Picked { entry, file, photo }) = self.menu.show(ctx) {
            match entry {
                Entry::Copy => {
                    let turned = self.marks.when_written();
                    (self.copy_image).start(ctx, (photo, file), turned, &mut self.notice);
                }
                Entry::OtherApp(action) => self.other_apps.start(ctx, action, file),
            }
        }
        // These have buttons and stay until they're closed, so they wait until crop mode or border mode ends
        // (D-113). A short message shows over the bar.
        let crop_bar = self.crop_mode.as_ref().map(|mode| mode.bar_at);
        let border_bar = self.border_mode.as_ref().map(|mode| mode.bar_at);
        // In side by side, it shows over the captions in full view, which has no other room off the photos.
        let captions = self.compare.as_ref().filter(|_| self.full_view);
        let captions = captions.map(|compare| compare.bar_at);
        if let Some(bar_at) = crop_bar.or(border_bar).or(captions) {
            return self.notice.show(ctx, 0.0, bar_at);
        }
        let (report, mut room) = self.crash_warning.show(ctx);
        if let Some(report) = report {
            self.other_apps.start(ctx, Action::ShowInFolder, report);
        }
        // The two never show at once, so a small window has room for the one there is.
        if room == 0.0 {
            room = self.updated.show_message(ctx);
        }
        self.notice.show(ctx, room, None);
    }

    /// Draws the update dialog when it's open, and takes in an install that has ended.
    fn show_update_dialog(&mut self, ctx: &egui::Context) {
        self.installing.poll();
        let state = self.installing.state();
        match self.update_dialog.show(ctx, &self.offer, state) {
            Some(Asked::Install) => {
                if let (Offer::Install(installer), Some(release)) =
                    (&self.offer, self.update_dialog.release())
                {
                    self.installing.start(ctx, installer, release);
                }
            }
            Some(Asked::Stop) => self.installing.stop(),
            None => {}
        }
    }

    /// What the button at the right end of the status bar says, once a newer version is found
    /// (D-134). None while there's no newer version.
    pub(super) fn update_text(&self) -> Option<String> {
        if self.installing.is_done() {
            return Some(RESTART.to_owned());
        }
        let newer = self.updates.newer()?;
        Some(format!("Update to {}", newer.release.version))
    }

    /// The status bar's update button opens the update dialog. Once the newer version is in place,
    /// it restarts Cerno on it, closing the way closing the window does. Then main starts the new
    /// version on the same folder.
    pub(super) fn update_clicked(&mut self, ctx: &egui::Context) {
        if self.installing.is_done() {
            self.restart.ask(self.root.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if let Some(newer) = self.updates.newer() {
            self.update_dialog.open(newer.clone());
        }
    }

    /// Draws the Apply marks or the Clear marks dialog when one is open. Once the marks have been applied,
    /// the photos that went are let go of, the folders are read again, and a message says how it went.
    pub(super) fn show_mark_dialogs(&mut self, ctx: &egui::Context) {
        let (Some(scan), Some(root)) = (&self.scan, &self.root) else {
            return;
        };
        let scanned = scan.scanned();
        let window = Window {
            shown: &self.rows,
            in_view: self.show.photos(),
            all: &|| list::rows(scanned, root),
            built_at: self.built_at,
            looking: self.looking(scanned),
            filter: self.show.picked().map(Choice::label),
            root,
            marks: &mut self.marks,
            targets: &self.settings.in_use.targets,
        };
        // The dialog asks for those there are now.
        self.all_marks |= self.apply.is_open() || self.clear.is_open();
        if self.clear.is_open() {
            if let Some(cleared) = self.clear.show(ctx, window) {
                let marks = run::count(cleared, "mark");
                self.notice
                    .say(format!("{marks} cleared. {COMMAND_Z} brings them back."));
            }
            return;
        }
        let outcome = (self.apply).show(ctx, window, &mut self.thumbs, &mut self.menu);
        let Some(outcome) = outcome else {
            return;
        };
        match outcome {
            Ok((outcome, still_marked)) => {
                if let Some(done) = outcome.done(still_marked) {
                    // The problems are warnings, which the log keeps too (D-150).
                    log::info!("{done}");
                    self.notice.say(done);
                }
                for problem in outcome.problems() {
                    self.notice.warn(problem);
                }
                self.marks.let_go(&outcome.gone);
                // Now, and also where the system can't tell what changes.
                scan.read_again(outcome.folders.into_iter().collect());
            }
            Err(_) => {
                self.notice.warn("Applying the marks stopped partway.");
                // It isn't known which photos went, so everything is read afresh.
                self.open(root.clone());
            }
        }
    }

    /// Shows `text` in place of the photos, and logs it the first time it shows (D-150).
    pub(super) fn warning_page(&self, ui: &mut egui::Ui, text: String) {
        look::warning_page(ui, &text);
        let mut logged = self.page_logged.borrow_mut();
        if logged.as_deref() != Some(text.as_str()) {
            log::warn!("{text}");
            *logged = Some(text);
        }
    }

    /// What a dialog says while the scan may still find photos. None once it can't. It's also said while
    /// capture times come in, since they still sort the photos again.
    fn looking(&self, scanned: &Scanned) -> Option<&'static str> {
        list::progress(scanned.is_listed(), scanned.is_done())
            .or(self.stale.then_some("Looking for photos…"))
    }

    /// Draws the Export dialog when it's open. Once an export has ended, a message says how it went, and
    /// the folders it saved files in are read again.
    fn show_export(&mut self, ctx: &egui::Context) {
        match self.export.poll() {
            Some(Ok(outcome)) => {
                if let Some(done) = outcome.done() {
                    log::info!("{done}");
                    self.notice.say(done);
                }
                for problem in outcome.problems() {
                    self.notice.warn(problem);
                }
                if let Some(scan) = &self.scan {
                    scan.read_again(outcome.folders.into_iter().collect());
                }
            }
            Some(Err(_)) => self.notice.warn("The export stopped partway."),
            None => {}
        }
        let (Some(scan), Some(root), true) = (&self.scan, &self.root, self.export.is_open()) else {
            return;
        };
        let scanned = scan.scanned();
        let window = export_dialog::Window {
            current: self.current.index().and_then(|i| self.rows.get(i)),
            show: &self.show,
            selection: &self.selection,
            marks: &self.marks,
            details: &self.details,
            settings: &self.settings.in_use,
            looking: self.looking(scanned),
            scanned,
            root,
            export_folder: &self.export_folder.1,
        };
        self.export.show(ctx, &window);
    }

    /// What a folder waiting to open waits for, if anything (D-142).
    pub(super) fn busy(&self) -> Option<&'static str> {
        if self.apply.is_running() {
            Some("the marks are applied")
        } else if self.export.is_running() {
            Some("the export ends")
        } else if self.settings.has_changes()
            || self.settings.shows_problem()
            || self.apply.has_changes()
            || self.export.has_changes()
        {
            Some("this dialog closes")
        } else {
            None
        }
    }

    /// Closes every dialog and the photo's menu, for a folder that waited to open. None has unsaved
    /// changes by then. The update dialog stays open while an update runs (D-142).
    pub(super) fn close_dialogs(&mut self) {
        self.settings.close();
        self.key_list.close();
        self.apply.close();
        self.clear.close();
        self.export.close();
        self.update_dialog.close(self.installing.state());
        self.updated.close_dialog();
        self.menu.close();
    }
}
