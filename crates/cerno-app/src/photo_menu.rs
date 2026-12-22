//! A photo's right-click menu, which opens its files in another app or shows them in their folder
//! (D-102).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;

use cerno_core::Photo;
use eframe::egui::{self, containers::menu::menu_style};

use crate::{look, other_apps};

/// The widest a file's name gets before it goes on to another line.
const WIDTH: f32 = 280.0;

/// The space around the text of an entry, and of the name over them.
const PADDING: egui::Vec2 = egui::vec2(8.0, 4.0);

/// What an entry does with its file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    ShowInFolder,
}

impl Action {
    const ALL: [Action; 2] = [Action::Open, Action::ShowInFolder];

    fn label(self) -> &'static str {
        match self {
            Action::Open => "Open with the default app",
            Action::ShowInFolder => "Show in folder",
        }
    }

    fn run(self, file: &Path) -> io::Result<()> {
        match self {
            Action::Open => other_apps::open(file),
            Action::ShowInFolder => other_apps::show_in_folder(file),
        }
    }
}

/// Does an action with a file. It may take as long as the other app stays open.
type Run = dyn Fn(Action, &Path) -> io::Result<()> + Send + Sync;

/// The menu, open or closed. It's drawn apart from the photo it was opened on, so it stays as it is
/// when that photo moves or scrolls away.
pub struct PhotoMenu {
    open: Option<Open>,
    /// How many times it has opened. Each time is a new popup to egui, so the click that opens it
    /// on another photo doesn't close it too.
    opens: u64,
    run: Arc<Run>,
}

struct Open {
    files: Vec<PathBuf>,
    at: egui::Pos2,
}

impl Default for PhotoMenu {
    fn default() -> PhotoMenu {
        PhotoMenu::with_run(Action::run)
    }
}

impl PhotoMenu {
    /// A menu whose entries call `run`. Tests give their own, so no other app opens.
    pub(crate) fn with_run(
        run: impl Fn(Action, &Path) -> io::Result<()> + Send + Sync + 'static,
    ) -> PhotoMenu {
        PhotoMenu {
            open: None,
            opens: 0,
            run: Arc::new(run),
        }
    }

    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    /// Opens it for `photo`, with its corner at `at`.
    pub fn open(&mut self, ctx: &egui::Context, photo: &Photo, at: egui::Pos2) {
        let files = photo.raf().into_iter().chain(photo.jpg());
        self.open = Some(Open {
            files: files.map(Path::to_path_buf).collect(),
            at,
        });
        self.opens += 1;
        // A control in the window would still take Enter.
        ctx.memory_mut(|memory| {
            if let Some(id) = memory.focused() {
                memory.surrender_focus(id);
            }
        });
    }

    /// Draws it when it's open. An entry that's picked runs in the background, and Cerno doesn't
    /// wait for it.
    pub fn show(&mut self, ctx: &egui::Context) {
        let Some(Open { files, at }) = &self.open else {
            return;
        };
        let mut open = true;
        let mut picked = None;
        let id = egui::Id::unique("photo menu").with(self.opens);
        egui::Popup::new(id, ctx.clone(), *at, egui::LayerId::background())
            .kind(egui::PopupKind::Menu)
            .layout(egui::Layout::top_down_justified(egui::Align::Min))
            .style(style)
            .accessible_name("Photo menu")
            .open_bool(&mut open)
            .show(|ui| {
                ui.set_max_width(WIDTH);
                for (i, file) in files.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    if let Some(action) = entries(ui, file) {
                        picked = Some((action, file.clone()));
                    }
                }
            });
        if let Some((action, file)) = picked {
            self.start(action, file);
            open = false;
        }
        if !open {
            self.open = None;
        }
    }

    fn start(&self, action: Action, file: PathBuf) {
        let run = self.run.clone();
        // Nothing waits for this thread, so closing Cerno doesn't wait for the other app.
        thread::Builder::new()
            .name("other app".into())
            .spawn(move || {
                if let Err(e) = run(action, &file) {
                    eprintln!("cerno: can't open {}: {e}", file.display());
                }
            })
            .expect("a thread for another app");
    }
}

/// The name of `file` and its entries. Gives the one that was picked.
fn entries(ui: &mut egui::Ui, file: &Path) -> Option<Action> {
    let name = file
        .file_name()
        .unwrap_or(file.as_os_str())
        .to_string_lossy();
    // Wrapped, not cut short, since the extension at the end tells a pair's two files apart.
    let heading = egui::Label::new(egui::RichText::new(&*name).weak()).wrap();
    egui::Frame::NONE
        .inner_margin(PADDING)
        .show(ui, |ui| ui.add(heading));
    let mut picked = None;
    for action in Action::ALL {
        let entry = ui.button(action.label());
        look::name_for_readers(&entry, format!("{}: {name}", action.label()));
        if entry.clicked() {
            picked = Some(action);
        }
    }
    picked
}

/// egui's style for a menu, with more room, and the outline that shows the keyboard focus.
fn style(style: &mut egui::Style) {
    let focus = style.visuals.widgets.active.bg_stroke;
    menu_style(style);
    style.visuals.widgets.active.bg_stroke = focus;
    style.spacing.button_padding = PADDING;
}
