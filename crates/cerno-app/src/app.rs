//! The window: the title bar, the folder tree on the left, the photo list, and the status bar.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use cerno_core::{Cache, Folder, Scan};
use eframe::egui::{self, collapsing_header::CollapsingState};

use crate::list::{self, Row};
use crate::thumbs::{Thumb, Thumbs};

/// The storage key for the top folder, so Cerno reopens it at the next start (D-77).
pub const LAST_FOLDER: &str = "last_folder";

/// While a scan streams in, the list is rebuilt at most this often, so a big tree doesn't keep
/// the window busy rebuilding.
const REBUILD_EVERY: Duration = Duration::from_millis(100);

/// The box each row's thumbnail fits in, the shape of a 3:2 photo.
const THUMB_BOX: egui::Vec2 = egui::vec2(72.0, 48.0);

/// The space around a row's thumbnail.
const ROW_MARGIN: f32 = 4.0;

pub struct App {
    ctx: egui::Context,
    scan: Option<Scan>,
    /// The top folder of the tree.
    root: Option<PathBuf>,
    /// The folder picked in the tree. The list shows it and its subfolders (D-31).
    selected: Option<PathBuf>,
    rows: Vec<Row>,
    /// The photo picked in the list, by its row's key, so it stays picked as the list fills in.
    current: Option<PathBuf>,
    /// Where the picked photo sits in `rows`.
    current_index: Option<usize>,
    /// The scan sent something the list doesn't show yet.
    stale: bool,
    /// Another folder was picked, so the list must be rebuilt at once.
    picked_folder: bool,
    /// When the list was last rebuilt.
    built_at: Option<Instant>,
    /// The window title last sent, so it is only sent when it changes.
    window_title: String,
    /// The top folder last written to storage.
    saved_root: Option<PathBuf>,
    /// Counts the folders opened and picked. Each one gets a new scroll area id, so it starts
    /// at the top even when it was shown, and scrolled, before.
    opens: u64,
    picks: u64,
    thumbs: Thumbs,
}

impl App {
    /// Opens the window on `folder`, keeping thumbnails in `cache`. Without one, thumbnails are
    /// made each time they're shown.
    pub fn new(ctx: &egui::Context, folder: Option<PathBuf>, cache: Option<Cache>) -> App {
        let mut app = App {
            ctx: ctx.clone(),
            scan: None,
            root: None,
            selected: None,
            rows: Vec::new(),
            current: None,
            current_index: None,
            stale: false,
            picked_folder: false,
            built_at: None,
            window_title: String::new(),
            saved_root: None,
            opens: 0,
            picks: 0,
            thumbs: Thumbs::new(ctx, cache, THUMB_BOX.x),
        };
        if let Some(folder) = folder {
            app.open(folder);
        }
        app
    }

    /// Makes `folder` the top of the tree and starts scanning it. A scan already running stops.
    pub fn open(&mut self, folder: PathBuf) {
        let wake = self.ctx.clone();
        self.scan = Some(Scan::start(folder.clone(), move || wake.request_repaint()));
        self.selected = Some(folder.clone());
        self.root = Some(folder);
        self.rows.clear();
        self.current = None;
        self.current_index = None;
        self.stale = false;
        self.picked_folder = true;
        self.built_at = None;
        self.opens += 1;
        self.picks += 1;
        self.thumbs.clear();
    }

    /// Takes in what the scan has sent, and rebuilds the list when something changed. While the
    /// scan runs, rebuilds wait until `REBUILD_EVERY` has passed since the last one.
    fn refresh(&mut self) {
        let Some(scan) = &mut self.scan else {
            return;
        };
        if scan.poll() {
            self.stale = true;
        }
        if !self.stale && !self.picked_folder {
            return;
        }
        let since = self.built_at.map_or(REBUILD_EVERY, |t| t.elapsed());
        if !rebuild_now(self.picked_folder, scan.scanned().is_done(), since) {
            self.ctx.request_repaint_after(REBUILD_EVERY - since);
            return;
        }
        if let Some(selected) = &self.selected {
            self.rows = list::rows(scan.scanned(), selected);
        }
        self.current_index = self
            .current
            .as_ref()
            .and_then(|key| self.rows.iter().position(|r| &r.key == key));
        self.stale = false;
        self.picked_folder = false;
        self.built_at = Some(Instant::now());
    }

    /// Whether a scan is still running.
    pub fn is_scanning(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| !s.scanned().is_done())
    }

    fn select_folder(&mut self, folder: PathBuf) {
        if self.selected.as_ref() != Some(&folder) {
            self.selected = Some(folder);
            self.current = None;
            self.current_index = None;
            self.picked_folder = true;
            self.picks += 1;
        }
    }

    /// The top folder, once its scan has read it. Only a folder that opened is saved.
    fn opened_root(&self) -> Option<&Path> {
        self.scan.as_ref()?.scanned().tree()?;
        self.root.as_deref()
    }

    fn selected_folder(&self) -> Option<&Folder> {
        let tree = self.scan.as_ref()?.scanned().tree()?;
        tree.find(self.selected.as_deref()?)
    }

    fn current_row(&self) -> Option<&Row> {
        self.rows.get(self.current_index?)
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Open folder").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.open(folder);
            }
            if let (Some(path), Some(folder)) = (&self.selected, self.selected_folder()) {
                let text = list::title(path, folder.total_photos(), folder.total_subfolders());
                ui.label(text);
            } else if let Some(path) = &self.selected {
                ui.label(path.display().to_string());
            }
        });
    }

    fn status_bar(&self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            match self.current_row() {
                Some(row) => ui.label(list::status(row)),
                None => ui.weak("No photo selected"),
            };
            let progress = self.scan.as_ref().and_then(|s| {
                let scanned = s.scanned();
                list::progress(scanned.is_listed(), scanned.is_done())
            });
            if let Some(text) = progress {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spinner();
                    ui.weak(text);
                });
            }
        });
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        let Some(tree) = self.scan.as_ref().and_then(|s| s.scanned().tree()) else {
            return;
        };
        let mut picked = None;
        egui::ScrollArea::vertical()
            .id_salt(("tree", self.opens))
            .show(ui, |ui| {
                // Long folder names are cut short, so they don't widen the panel.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                folder_row(ui, tree, true, self.selected.as_deref(), &mut picked);
            });
        if let Some(folder) = picked {
            self.select_folder(folder);
            // Draw this frame again, so the list doesn't show the old folder's photos for a frame.
            ui.ctx().request_discard("a folder was picked");
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        let Some(scan) = &self.scan else {
            ui.centered_and_justified(|ui| ui.weak("Open a folder to start."));
            return;
        };
        let scanned = scan.scanned();
        if let Some(e) = scanned.error() {
            let path = self.root.as_deref().unwrap_or(Path::new(""));
            ui.centered_and_justified(|ui| ui.label(format!("Can't open {}: {e}", path.display())));
            return;
        }
        if let Some(e) = self.selected_folder().and_then(Folder::error) {
            let path = self.selected.as_deref().unwrap_or(Path::new(""));
            ui.centered_and_justified(|ui| ui.label(format!("Can't read {}: {e}", path.display())));
            return;
        }
        if self.rows.is_empty() {
            let text = if scanned.is_listed() {
                "No photos in this folder."
            } else {
                "Listing folders…"
            };
            ui.centered_and_justified(|ui| ui.weak(text));
            return;
        }
        let row_height = THUMB_BOX.y + 2.0 * ROW_MARGIN;
        let mut picked = None;
        let (rows, thumbs, current) = (&self.rows, &mut self.thumbs, self.current_index);
        egui::ScrollArea::vertical()
            .id_salt(("list", self.picks))
            .auto_shrink(false)
            .show_rows(ui, row_height, rows.len(), |ui, range| {
                // Only the rows on screen get thumbnails (D-33).
                thumbs.want(
                    rows[range.clone()]
                        .iter()
                        .map(|r| (r.key.as_path(), &r.photo)),
                );
                for (row, i) in rows[range.clone()].iter().zip(range) {
                    if photo_row(ui, row, row_height, current == Some(i), thumbs).clicked() {
                        picked = Some(i);
                    }
                }
            });
        if let Some(i) = picked {
            self.current = Some(self.rows[i].key.clone());
            self.current_index = Some(i);
        }
    }

    /// The OS window title: the selected folder's name.
    fn update_window_title(&mut self, ctx: &egui::Context) {
        let title = match &self.selected {
            Some(path) => format!("{} – Cerno", display_name(path)),
            None => "Cerno".to_string(),
        };
        if title != self.window_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.window_title = title;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        self.refresh();
        self.thumbs.poll();
        // Write a newly opened top folder at once, so a crash doesn't lose it.
        if self.opened_root().is_some()
            && self.saved_root != self.root
            && let Some(storage) = frame.storage_mut()
        {
            self.save(storage);
            storage.flush();
        }
        self.update_window_title(&ui.ctx().clone());
        egui::Panel::top("title").show(ui, |ui| self.title_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        egui::Panel::left("tree")
            .resizable(true)
            .default_size(250.0)
            .min_size(200.0)
            .max_size(500.0)
            .show(ui, |ui| self.tree(ui));
        egui::CentralPanel::default().show(ui, |ui| self.list(ui));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        let Some(root) = self.opened_root().map(Path::to_path_buf) else {
            return;
        };
        match root.to_str() {
            Some(text) => storage.set_string(LAST_FOLDER, text.to_owned()),
            // Storage holds text, so a name that isn't UTF-8 can't be kept. Forget the older
            // folder rather than reopen the wrong one.
            None => storage.remove_string(LAST_FOLDER),
        }
        self.saved_root = Some(root);
    }
}

/// One row of the photo list: the thumbnail, then the name, kind and subfolder. Long text is cut
/// short, so every row has the same height.
fn photo_row(
    ui: &mut egui::Ui,
    row: &Row,
    height: f32,
    on: bool,
    thumbs: &mut Thumbs,
) -> egui::Response {
    let mut text = format!("{}  ·  {}", row.name, list::kind_label(row.kind));
    if let Some(sub) = &row.subfolder {
        text.push_str(&format!("  ·  {}", sub.display()));
    }
    let size = egui::vec2(ui.available_width(), height);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, &text));
    if !ui.is_rect_visible(rect) {
        return response;
    }
    // Drawn as egui draws a selectable label.
    let visuals = ui.style().interact_selectable(&response, on);
    if on || response.hovered() || response.has_focus() {
        ui.painter().rect(
            rect,
            visuals.corner_radius,
            visuals.weak_bg_fill,
            visuals.bg_stroke,
            egui::StrokeKind::Inside,
        );
    }
    let frame = egui::Rect::from_min_size(rect.min + egui::Vec2::splat(ROW_MARGIN), THUMB_BOX);
    match thumbs.get(&row.key) {
        Thumb::Ready(texture) => {
            // Fitted inside the box, so a portrait photo stands upright in the middle of it.
            let picture = texture.resolution_vec2();
            let scale = (THUMB_BOX.x / picture.x).min(THUMB_BOX.y / picture.y);
            let fitted = egui::Rect::from_center_size(frame.center(), picture * scale);
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            ui.painter()
                .image(texture.id(), fitted, whole, egui::Color32::WHITE);
        }
        Thumb::Loading => {
            ui.painter()
                .rect_filled(frame, 2.0, ui.visuals().faint_bg_color);
        }
        Thumb::Failed => {
            ui.painter().rect_stroke(
                frame,
                2.0,
                ui.visuals().widgets.noninteractive.bg_stroke,
                egui::StrokeKind::Inside,
            );
        }
    }
    let left = frame.right() + 2.0 * ROW_MARGIN;
    let galley = egui::WidgetText::from(text).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        (rect.right() - left - ROW_MARGIN).max(0.0),
        egui::TextStyle::Body,
    );
    let top = rect.center().y - galley.size().y / 2.0;
    ui.painter()
        .galley(egui::pos2(left, top), galley, visuals.text_color());
    response
}

/// Whether to rebuild the list now, `since` the last rebuild. A picked folder or a finished scan
/// shows at once. Otherwise rebuilds wait for `REBUILD_EVERY`.
fn rebuild_now(picked_folder: bool, scan_done: bool, since: Duration) -> bool {
    picked_folder || scan_done || since >= REBUILD_EVERY
}

/// One folder in the tree with its count, which includes its subfolders (D-31), then its
/// subfolders under it. The top folder starts open.
fn folder_row(
    ui: &mut egui::Ui,
    folder: &Folder,
    top: bool,
    selected: Option<&Path>,
    picked: &mut Option<PathBuf>,
) {
    let row =
        |ui: &mut egui::Ui, picked: &mut Option<PathBuf>| {
            // The count and the read error are laid out first and keep their full width. The name
            // gets the rest and is cut short to fit.
            let extend = Some(egui::TextWrapMode::Extend);
            let count = folder.total_photos();
            let count =
                (count > 0).then(|| {
                    egui::WidgetText::from(egui::RichText::new(count.to_string()).weak())
                        .into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body)
                });
            let error = folder.error().map(|e| {
                let text = egui::RichText::new("can't read").color(ui.visuals().warn_fg_color);
                let galley = egui::WidgetText::from(text).into_galley(
                    ui,
                    extend,
                    f32::INFINITY,
                    egui::TextStyle::Body,
                );
                (galley, e.to_string())
            });
            let gap = ui.spacing().item_spacing.x;
            let tail: f32 = count
                .iter()
                .chain(error.iter().map(|(g, _)| g))
                .map(|g| g.size().x + gap)
                .sum();
            let on = selected == Some(folder.path());
            let name = ui
                .scope(|ui| {
                    ui.set_max_width((ui.available_width() - tail).max(40.0));
                    ui.selectable_label(on, display_name(folder.path()))
                })
                .inner;
            if name.clicked() {
                *picked = Some(folder.path().to_path_buf());
            }
            if let Some(count) = count {
                ui.add(egui::Label::new(count));
            }
            if let Some((galley, why)) = error {
                ui.add(egui::Label::new(galley)).on_hover_text(why);
            }
        };
    if folder.children().is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().icon_width + ui.spacing().item_spacing.x);
            row(ui, picked);
        });
        return;
    }
    let id = ui.make_persistent_id(folder.path());
    CollapsingState::load_with_default_open(ui.ctx(), id, top)
        .show_header(ui, |ui| row(ui, picked))
        .body(|ui| {
            for child in folder.children() {
                folder_row(ui, child, false, selected, picked);
            }
        });
}

/// A folder's own name, or the whole path for a folder that has none, such as `/`.
fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::Storage;
    use std::fs::{self, File};
    use std::time::{Duration, Instant};

    fn shoot(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for rel in files {
            let path = tmp.path().join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            File::create(path).unwrap();
        }
        tmp
    }

    /// Refreshes the app until its scan ends, as frames would.
    fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.scan.as_ref().unwrap().scanned().is_done() {
            assert!(Instant::now() < deadline, "the scan never ended");
            app.refresh();
            std::thread::sleep(Duration::from_millis(1));
        }
        app.refresh();
    }

    fn names(app: &App) -> Vec<&str> {
        app.rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn opening_a_folder_lists_it_and_its_subfolders() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        let mut names = names(&app);
        names.sort_unstable();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(app.selected_folder().unwrap().total_subfolders(), 2);
    }

    #[test]
    fn picking_a_subfolder_narrows_the_list_and_clears_the_photo() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        app.current = Some(app.rows[0].key.clone());
        app.current_index = Some(0);
        app.select_folder(tmp.path().join("x/y"));
        app.refresh();
        assert_eq!(names(&app), ["c"]);
        assert!(app.current_row().is_none());
    }

    #[test]
    fn the_picked_photo_stays_picked_when_the_list_is_rebuilt() {
        let tmp = shoot(&["a.jpg", "x/b.jpg"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        let key = tmp.path().join("x/b.jpg");
        app.current = Some(key.clone());
        // Reverse the rows, as new capture times can, so the photo moves.
        app.rows.reverse();
        app.picked_folder = true;
        app.refresh();
        assert_eq!(app.current_row().unwrap().key, key);
    }

    #[test]
    fn opening_another_folder_starts_over() {
        let first = shoot(&["a.jpg"]);
        let second = shoot(&["b.jpg", "c.jpg"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(first.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        app.current = Some(app.rows[0].key.clone());
        app.open(second.path().to_path_buf());
        settle(&mut app);
        assert_eq!(names(&app), ["b", "c"]);
        assert!(app.current.is_none());
        assert_eq!(app.root.as_deref(), Some(second.path()));
    }

    #[test]
    fn a_missing_folder_shows_its_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().join("gone")),
            None,
        );
        settle(&mut app);
        assert!(app.scan.as_ref().unwrap().scanned().error().is_some());
        assert!(app.rows.is_empty());
    }

    /// Storage held in memory, standing in for eframe's file.
    #[derive(Default)]
    struct Memory(std::collections::HashMap<String, String>);

    impl eframe::Storage for Memory {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn saves_the_top_folder_once_it_opens() {
        let tmp = shoot(&["a.jpg"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        let mut storage = Memory::default();
        settle(&mut app);
        eframe::App::save(&mut app, &mut storage);
        let saved = storage.get_string(LAST_FOLDER);
        assert_eq!(saved.as_deref(), tmp.path().to_str());
    }

    #[test]
    fn a_folder_that_fails_to_open_keeps_the_saved_one() {
        let tmp = tempfile::tempdir().unwrap();
        let mut storage = Memory::default();
        storage.set_string(LAST_FOLDER, "/shoots/good".into());
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().join("typo")),
            None,
        );
        settle(&mut app);
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(
            storage.get_string(LAST_FOLDER).as_deref(),
            Some("/shoots/good")
        );
    }

    // macOS file systems refuse names that aren't UTF-8, so only Linux can make this folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_top_folder_that_isnt_utf8_forgets_the_older_one() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        let odd = tmp.path().join(std::ffi::OsStr::from_bytes(b"shoot\xff"));
        fs::create_dir(&odd).unwrap();
        let mut storage = Memory::default();
        storage.set_string(LAST_FOLDER, "/shoots/older".into());
        let mut app = App::new(&egui::Context::default(), Some(odd), None);
        settle(&mut app);
        eframe::App::save(&mut app, &mut storage);
        assert_eq!(storage.get_string(LAST_FOLDER), None);
    }

    #[test]
    fn the_window_title_names_the_picked_folder() {
        let tmp = shoot(&["a.jpg", "x/b.jpg"]);
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, None, None);
        app.update_window_title(&ctx);
        assert_eq!(app.window_title, "Cerno");
        app.open(tmp.path().to_path_buf());
        settle(&mut app);
        app.select_folder(tmp.path().join("x"));
        app.update_window_title(&ctx);
        assert_eq!(app.window_title, "x – Cerno");
    }

    #[test]
    fn rebuilds_wait_their_turn_only_while_scanning() {
        let soon = REBUILD_EVERY / 2;
        assert!(!rebuild_now(false, false, soon));
        assert!(rebuild_now(false, false, REBUILD_EVERY));
        assert!(
            rebuild_now(true, false, soon),
            "a picked folder shows at once"
        );
        assert!(
            rebuild_now(false, true, soon),
            "a finished scan shows at once"
        );
    }

    #[test]
    fn a_folder_with_no_name_shows_its_path() {
        assert_eq!(display_name(Path::new("/")), "/");
        assert_eq!(display_name(Path::new("/shoots/a")), "a");
    }
}
