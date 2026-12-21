//! The window: the title bar, the folder tree on the left, the photo list, and the status bar.

use std::path::{Path, PathBuf};

use cerno_core::{Folder, Scan};
use eframe::egui::{self, collapsing_header::CollapsingState};

use crate::list::{self, Row};

/// The storage key for the top folder, so Cerno reopens it at the next start (D-77).
pub const LAST_FOLDER: &str = "last_folder";

pub struct App {
    scan: Option<Scan>,
    /// The top folder of the tree.
    root: Option<PathBuf>,
    /// The folder picked in the tree. The list shows it and its subfolders (D-31).
    selected: Option<PathBuf>,
    rows: Vec<Row>,
    /// The photo picked in the list, by its row's key, so it stays picked as the list fills in.
    current: Option<PathBuf>,
    /// The list needs rebuilding: the scan sent something, or another folder was picked.
    stale: bool,
    /// The window title last sent, so it is only sent when it changes.
    window_title: String,
    /// The top folder last written to storage.
    saved_root: Option<PathBuf>,
}

impl App {
    pub fn new(ctx: &egui::Context, folder: Option<PathBuf>) -> App {
        let mut app = App {
            scan: None,
            root: None,
            selected: None,
            rows: Vec::new(),
            current: None,
            stale: false,
            window_title: String::new(),
            saved_root: None,
        };
        if let Some(folder) = folder {
            app.open(ctx, folder);
        }
        app
    }

    /// Makes `folder` the top of the tree and starts scanning it. A scan already running stops.
    pub fn open(&mut self, ctx: &egui::Context, folder: PathBuf) {
        let wake = ctx.clone();
        self.scan = Some(Scan::start(folder.clone(), move || wake.request_repaint()));
        self.selected = Some(folder.clone());
        self.root = Some(folder);
        self.rows.clear();
        self.current = None;
        self.stale = true;
    }

    /// Takes in what the scan has sent, and rebuilds the list only when something changed.
    fn refresh(&mut self) {
        let Some(scan) = &mut self.scan else {
            return;
        };
        if scan.poll() {
            self.stale = true;
        }
        if self.stale {
            if let Some(selected) = &self.selected {
                self.rows = list::rows(scan.scanned(), selected);
            }
            self.stale = false;
        }
    }

    /// Whether a scan is still running.
    pub fn is_scanning(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| !s.scanned().is_done())
    }

    fn select_folder(&mut self, folder: PathBuf) {
        if self.selected.as_ref() != Some(&folder) {
            self.selected = Some(folder);
            self.current = None;
            self.stale = true;
        }
    }

    fn selected_folder(&self) -> Option<&Folder> {
        let tree = self.scan.as_ref()?.scanned().tree()?;
        tree.find(self.selected.as_deref()?)
    }

    fn current_row(&self) -> Option<&Row> {
        let key = self.current.as_ref()?;
        self.rows.iter().find(|r| &r.key == key)
    }

    fn title_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            if ui.button("Open folder").clicked()
                && let Some(folder) = rfd::FileDialog::new().pick_folder()
            {
                self.open(ui.ctx(), folder);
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
            let progress = self.scan.as_ref().and_then(|s| list::progress(s.scanned()));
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
        egui::ScrollArea::vertical().show(ui, |ui| {
            folder_row(ui, tree, true, self.selected.as_deref(), &mut picked);
        });
        if let Some(folder) = picked {
            self.select_folder(folder);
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
        if self.rows.is_empty() {
            let text = if scanned.is_listed() {
                "No photos in this folder."
            } else {
                "Listing folders…"
            };
            ui.centered_and_justified(|ui| ui.weak(text));
            return;
        }
        let row_height = ui.text_style_height(&egui::TextStyle::Body) + ui.spacing().item_spacing.y;
        let mut picked = None;
        egui::ScrollArea::vertical().auto_shrink(false).show_rows(
            ui,
            row_height,
            self.rows.len(),
            |ui, range| {
                for row in &self.rows[range] {
                    let mut text = format!("{}  ·  {}", row.name, list::kind_label(row.kind));
                    if let Some(sub) = &row.subfolder {
                        text.push_str(&format!("  ·  {}", sub.display()));
                    }
                    let on = self.current.as_ref() == Some(&row.key);
                    if ui.selectable_label(on, text).clicked() {
                        picked = Some(row.key.clone());
                    }
                }
            },
        );
        if picked.is_some() {
            self.current = picked;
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
        // Write a newly opened top folder at once, so a crash doesn't lose it.
        if self.saved_root != self.root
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
            .show(ui, |ui| self.tree(ui));
        egui::CentralPanel::default().show(ui, |ui| self.list(ui));
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Some(root) = self.root.as_ref().and_then(|p| p.to_str()) {
            storage.set_string(LAST_FOLDER, root.to_owned());
        }
        self.saved_root.clone_from(&self.root);
    }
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
    let row = |ui: &mut egui::Ui, picked: &mut Option<PathBuf>| {
        let on = selected == Some(folder.path());
        if ui
            .selectable_label(on, display_name(folder.path()))
            .clicked()
        {
            *picked = Some(folder.path().to_path_buf());
        }
        let count = folder.total_photos();
        if count > 0 {
            ui.weak(count.to_string());
        }
        if let Some(e) = folder.error() {
            ui.label("⚠")
                .on_hover_text(format!("Can't read this folder: {e}"));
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
        let mut app = App::new(&egui::Context::default(), Some(tmp.path().to_path_buf()));
        settle(&mut app);
        let mut names = names(&app);
        names.sort();
        assert_eq!(names, ["a", "b", "c"]);
        assert_eq!(app.selected_folder().unwrap().total_subfolders(), 2);
    }

    #[test]
    fn picking_a_subfolder_narrows_the_list_and_clears_the_photo() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
        let mut app = App::new(&egui::Context::default(), Some(tmp.path().to_path_buf()));
        settle(&mut app);
        app.current = Some(app.rows[0].key.clone());
        app.select_folder(tmp.path().join("x/y"));
        app.refresh();
        assert_eq!(names(&app), ["c"]);
        assert!(app.current_row().is_none());
    }

    #[test]
    fn the_picked_photo_stays_picked_when_the_list_is_rebuilt() {
        let tmp = shoot(&["a.jpg", "x/b.jpg"]);
        let mut app = App::new(&egui::Context::default(), Some(tmp.path().to_path_buf()));
        settle(&mut app);
        let key = tmp.path().join("x/b.jpg");
        app.current = Some(key.clone());
        app.stale = true;
        app.refresh();
        assert_eq!(app.current_row().unwrap().key, key);
    }

    #[test]
    fn opening_another_folder_starts_over() {
        let first = shoot(&["a.jpg"]);
        let second = shoot(&["b.jpg", "c.jpg"]);
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, Some(first.path().to_path_buf()));
        settle(&mut app);
        app.current = Some(app.rows[0].key.clone());
        app.open(&ctx, second.path().to_path_buf());
        settle(&mut app);
        assert_eq!(names(&app), ["b", "c"]);
        assert!(app.current.is_none());
        assert_eq!(app.root.as_deref(), Some(second.path()));
    }

    #[test]
    fn a_missing_folder_shows_its_error() {
        let tmp = tempfile::tempdir().unwrap();
        let mut app = App::new(&egui::Context::default(), Some(tmp.path().join("gone")));
        settle(&mut app);
        assert!(app.scan.as_ref().unwrap().scanned().error().is_some());
        assert!(app.rows.is_empty());
    }

    #[test]
    fn a_folder_with_no_name_shows_its_path() {
        assert_eq!(display_name(Path::new("/")), "/");
        assert_eq!(display_name(Path::new("/shoots/a")), "a");
    }
}
