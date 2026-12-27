//! The window: the top bar, the folder tree on the left, the browser view, and the status bar.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use cerno_core::border::{BorderWords, WordChoices};
use cerno_core::{
    Border, Cache, Change, DeleteMark, ExportFolder, Folder, Kind, Mark, MoveTarget, Photo,
    SavedCrop, Scan, Scanned, Settings, Size, Turn, orient_point,
};
use eframe::egui::{self, collapsing_header::CollapsingState, emath::GuiRounding};

use crate::apply_dialog::{ApplyDialog, Window};
use crate::border_mode::{self, BorderMode};
use crate::border_preview;
use crate::browse::{self, Current, Layout, Move};
use crate::bursts::{Bursts, Line, Place};
use crate::clear_dialog::ClearDialog;
use crate::compare::Compare;
use crate::copy_image::CopyImage;
use crate::crash_warning::CrashWarning;
use crate::crop;
use crate::crop_mode::{self, BarButton, CropMode, ToSave};
use crate::details::Details;
use crate::dialog;
use crate::export_dialog::{self, ExportDialog};
use crate::filter_list::{self, Pressed};
use crate::flash::Flash;
use crate::focus;
use crate::installing::{Installing, Offer, Restart};
use crate::key_list::{COMMAND_Z, KeyList};
use crate::last_photos::LastPhotos;
use crate::list::{self, Row, TagTexts};
use crate::logo;
use crate::look;
use crate::mark_keys::{self, MarkKeys};
use crate::marks::{self, Finished, Given, HeldKeys, MarkKey, Marks, ToUndo};
use crate::notice::Notice;
use crate::other_apps::{Action, OtherApps};
use crate::overlay::{self, Tag};
use crate::photo_menu::{Entry, PhotoMenu, Picked};
use crate::photo_notes::{self, DOT, Widths as NoteWidths};
use crate::picture::{self, Picture, Shown, Wanted};
use crate::run::{self, Places};
use crate::selection::Selection;
use crate::settings_dialog::recipes::{CurrentPhoto, PhotoRecipe};
use crate::settings_dialog::{Section, SettingsDialog};
use crate::show::{Choice, Filter, Show};
use crate::slots::{self, Slots};
use crate::task::Task;
use crate::thumbs::{Thumb, Thumbs};
use crate::tools::{self, Tool};
use crate::update::{Checker, Updates};
use crate::update_dialog::{Asked, UpdateDialog};
use crate::updated::Updated;
use crate::zoom::Zoom;
use crate::zoom_level;
use cerno_core::crash::{Ending, Marker};
use cerno_core::instance::{Mailbox, Request};
use cerno_core::log_file::Homes;
use cerno_core::system_info::{self, CacheUse, Latest};

/// The storage key for the last folder, to start on it again. It's there only while the switch for that
/// in Settings is on (D-77).
const LAST_FOLDER: &str = "last_folder";

/// The storage key for how far down that folder's tree was scrolled (#308).
const TREE_AT: &str = "last_folder_tree_at";

/// The storage key for the border last saved, which a new one starts from.
const LAST_BORDER: &str = "last_border";

/// How much larger each size is that border mode loads the picture in.
const PICTURE_STEP: f32 = 1.25;

/// The storage key for the section Settings showed last, so it opens there again (D-54).
pub const LAST_SECTION: &str = "last_settings_section";

/// While a scan streams in, or another app copies photos in, the list is rebuilt at most this often.
/// In a big tree it's less often, so the window isn't kept busy rebuilding.
const REBUILD_EVERY: Duration = Duration::from_millis(100);

/// How long the window waits to get the focus after a later start asked it to come to the front. It then
/// asks for attention.
const FOCUS_WAIT: Duration = Duration::from_millis(200);

/// How long a mark key may read the selected photos' sidecars, which holds up the window.
const MARKS_READ_FOR: Duration = Duration::from_millis(100);

/// The long side thumbnails are loaded at, in points. Every layout draws them this size or
/// smaller, so they share one set.
const THUMB_LONG: f32 = 240.0;

/// The box each thumbnail in the strip fits in, the shape of a 3:2 photo.
const STRIP_BOX: egui::Vec2 = egui::vec2(138.0, 92.0);

/// The space around a thumbnail.
const CELL_MARGIN: f32 = 4.0;

/// The space between a thumbnail and the line under it. The current photo's outline takes 4 points
/// of it.
const LINE_ABOVE: f32 = 6.0;

/// The space under that line, which keeps it nearer its own photo than the next row's.
const LINE_BELOW: f32 = 8.0;

/// How far under that line the one that a burst's frames share is, and how thick it is.
const BURST_LINE: (f32, f32) = (3.0, 2.0);

/// The space between the parts of the line under a thumbnail.
const LINE_GAP: f32 = 6.0;

/// The space at each end of a move target's tag.
const TAG_PADDING: f32 = 5.0;

/// The size of the warning sign in place of a thumbnail that can't be made.
const FAILED_SIGN: f32 = 28.0;

/// The space between a photo and the outline around it.
const OUTLINE_GAP: f32 = 1.0;

/// The least width of a cell in the grid. The cells widen to fill each row.
const GRID_CELL_WIDTH: f32 = 150.0;

/// The smallest the window gets, in points. The top bar's buttons fit in it (D-177).
pub const MIN_SIZE: [f32; 2] = [720.0, 480.0];

/// The space over and under the buttons in the top bar.
const TOP_BAR_MARGIN: i8 = 7;

/// The status bar's update button, once the newer version is in place.
pub const RESTART: &str = "Restart to update";

/// What the buttons that open a folder say.
const OPEN_FOLDER: &str = "Open folder";

/// The widest that the current filter's name shows in the top bar and the status bar.
const FILTER_MAX: f32 = 200.0;

/// The least width of a text that gives way to others in a bar, which shows that it's cut short.
const CUT_MIN: f32 = 16.0;

/// Where the top bar has less room than this for the path and the filter, the number of photos shows without
/// its word.
const COUNT_WORD_MIN: f32 = 200.0;

/// How high the button in the middle of a window with no folder is, and the space at each end of its
/// name.
const START_HEIGHT: f32 = 40.0;
const START_PADDING: f32 = 22.0;

/// The space between that button and the line under it.
const START_GAP: f32 = 12.0;

/// The line under that button, where the window takes drops.
const DROP_LINE: &str = "You can also drop a folder on this window.";

/// The most of the space over the preview that the Show section takes. The tree gets the rest.
const SHOW_SECTION_MAX: f32 = 0.6;

/// The least width of the export's progress bar in the status bar.
const EXPORT_BAR: f32 = 160.0;

/// The export's Stop button once it has been pressed, which is its widest.
const STOPPING: &str = "Stopping…";

/// The space at each side of the mark keys in the status bar, besides the one between any two parts of
/// it.
const AROUND_KEYS: f32 = 8.0;

/// How long full view's "Exit full view" button and the pointer stay after the mouse last moved
/// (D-62).
const HIDE_AFTER: f64 = 2.0;

/// About how long the dashes are in the outline of the other side's photo, in side by side.
const DASH: f32 = 6.0;

/// Shown in place of the photos of a folder that was there before.
const FOLDER_GONE: &str = "This folder isn't there any more.";

/// What a key does.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Act {
    Move(Move),
    /// U: the next unmarked photo, or with Shift the previous one.
    Unmarked {
        back: bool,
        /// The key is held down from before.
        repeat: bool,
    },
    /// X, 1–9 and 0.
    Mark(MarkKey),
    /// Ctrl+Z, or Cmd+Z on a Mac.
    Undo,
    Turn(Turn),
    /// G: the strip or the grid.
    Layout,
    /// Enter: into or out of full view.
    FullView,
    /// Z: fit or 100%.
    Zoom,
    /// Shift+Z: 100% centred on the focus point. Without one, it does what Z does (D-98).
    ZoomToFocus,
    /// Esc, when zoomed: back to fit.
    Fit,
    /// Esc, with photos selected: selects none.
    Deselect,
    /// H: the clipped highlights in red, or as they are.
    Clipped,
    /// S: two photos side by side, or back to one.
    Compare,
    /// Tab, in side by side: the other side becomes active.
    Side,
    /// I: the shot details over the picture, or none.
    Details,
    /// F: the square on the focus point, or none.
    FocusPoint,
    /// C: crop mode, or in it, the next kind of crop (D-53).
    Crop,
    /// A button of the crop bar, or its key.
    CropBar(BarButton),
    /// B: border mode, or out of it.
    Border,
    /// A button at the end of the border bar, or its key.
    BorderBar(border_mode::BarButton),
    /// Opens a dialog, which takes the keys after this one.
    Open(Dialog),
}

/// U, from when it's pressed until it's let go.
#[derive(Default)]
struct HeldU {
    /// Shift was down when it was pressed. Letting go of Shift first doesn't turn it round.
    back: bool,
    /// It found no more photos, and a message said so.
    ended: bool,
}

/// A dialog that a key opens over the window.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Dialog {
    /// Comma.
    Settings,
    /// ?
    KeyList,
    /// Ctrl+Enter, or Cmd+Enter on a Mac.
    Apply,
    /// E.
    Export,
}

pub struct App {
    ctx: egui::Context,
    scan: Option<Scan>,
    /// The top folder of the tree.
    root: Option<PathBuf>,
    /// The folder picked in the tree. The browser view shows it and its subfolders (D-31).
    selected: Option<PathBuf>,
    /// The home folders, which the top bar's path shows as `~`.
    homes: Homes,
    /// The photos shown, in order: those of the folder picked that the filter lets through. What
    /// acts on the photos in view acts on these (D-38). One marked since the filter was picked may
    /// not match it any more.
    rows: Vec<Row>,
    /// Every photo of the folder picked, and the filter.
    show: Show,
    /// The widths that the photos' notes need in the status bar, once it's drawn for these rows.
    note_widths: Option<NoteWidths>,
    current: Current,
    /// The photos selected with Ctrl/Cmd+click, of those shown.
    selection: Selection,
    layout: Layout,
    /// How many cells fit across the grid, as last drawn. ↑ and ↓ move this many photos.
    columns: usize,
    /// A key moved the current photo, or switched the layout, so the view scrolls to show it.
    reveal: bool,
    /// The rows were rebuilt with the current photo in another place, so the view goes straight
    /// to it.
    jump: bool,
    /// The strip or the grid shows the current photo, or is on its way to it. False once it was
    /// scrolled away.
    in_view: bool,
    /// Full view shows the current photo alone, filling the window.
    full_view: bool,
    /// How the picture is zoomed, in full view and side by side. It stays as photos change, so they compare at the
    /// same zoom.
    zoom: Zoom,
    /// The keys of the photos on screen, and the shape of each when its picture last loaded.
    seen_shapes: Vec<(PathBuf, picture::Shape)>,
    /// Side by side, while it's on (D-26). It stays under crop mode and border mode, which show the active
    /// side's photo alone.
    compare: Option<Compare>,
    /// Z was pressed at fit, for full view or side by side to zoom about the mouse once it's laid out.
    zoom_key: bool,
    /// Crop mode is on, for the current photo (D-25). The picture zooms as in full view, also in the
    /// browser view.
    crop_mode: Option<CropMode>,
    /// Border mode on the current photo (D-56). It's never on together with crop mode.
    border_mode: Option<BorderMode>,
    /// The border that Save was last pressed for, which a new one starts from. None until the first time.
    last_border: Option<Border>,
    /// The last border that a sidecar got, which is there after a restart.
    kept_border: Option<Border>,
    /// A button of the border bar whose key came right after one for the bar's slider. It acts once the
    /// slider has moved.
    after_bar: Option<border_mode::BarButton>,
    /// The picture shows its clipped highlights in red (D-100). It stays as photos change.
    show_clipped: bool,
    /// The shot details show over the picture. It stays as photos change.
    show_details: bool,
    /// The square on the focus point shows, as Settings says at the start and F changes since (D-98). It
    /// stays as photos change.
    show_focus: bool,
    /// When the mouse last moved, in egui's time, so full view can hide the pointer a while
    /// after.
    moved_at: f64,
    /// When the Full view button was last clicked, in egui's time. The second click of a double-click
    /// on it lands on the picture, and does nothing there.
    opened_at: f64,
    /// The pointer was on full view's "Exit full view" button last frame.
    exit_hovered: bool,
    /// The scan sent something the view doesn't show yet.
    stale: bool,
    /// The keys of the photos whose files changed since the rows were built. They load again once the
    /// rows have them as they are now.
    changed: HashSet<PathBuf>,
    /// Another folder was picked, so the rows must be rebuilt at once.
    picked_folder: bool,
    /// When the rows were last rebuilt.
    built_at: Option<Instant>,
    /// How long the next rebuild waits after that.
    rebuild_after: Duration,
    /// The window title last sent, so it is only sent when it changes.
    window_title: String,
    /// Counts the folders opened, and the folders and filters picked. The scroll areas start afresh
    /// when theirs goes up, so none opens scrolled to where it was left.
    opens: u64,
    picks: u64,
    /// The tree still has to bring the selected folder's row into view, as undo can pick one whose
    /// parents are closed.
    reveal_folder: bool,
    /// How far down the tree is scrolled, as last drawn.
    tree_at: f32,
    /// The furthest down it could be scrolled then.
    tree_room: f32,
    /// How far down the tree was when Cerno last closed on this folder, until it's scrolled there again.
    tree_left_at: Option<f32>,
    /// The last folder and how far down its tree was, until the first folder opens.
    last_tree: Option<(PathBuf, f32)>,
    /// Cerno opened this folder by itself, as the last one.
    opened_last: bool,
    /// The settings file couldn't be read, so what Settings says about the last folder is unknown.
    settings_unread: bool,
    thumbs: Thumbs,
    picture: Picture,
    /// The photo whose picture has been on screen, or that has none to show. A held key waits for
    /// it to be the current one.
    drawn: Option<PathBuf>,
    marks: Marks,
    details: Details,
    bursts: Bursts,
    /// The version of the details that the bursts were found with, and whether they have edited copies.
    /// None when the photos changed since.
    bursts_found: Option<(u64, bool)>,
    last_photos: LastPhotos,
    settings: SettingsDialog,
    key_list: KeyList,
    apply: ApplyDialog,
    clear: ClearDialog,
    export: ExportDialog,
    /// What `more_marked` gave last, and what it was worked out from.
    more_marked: Option<((u64, Option<Instant>), bool)>,
    /// The marks in every folder are read as photos come and go, since Apply marks or Clear marks was
    /// opened.
    all_marks: bool,
    notice: Notice,
    /// What was last said about changes that can't be seen.
    unwatched: String,
    /// The warning that says how the last Cerno ended (D-159).
    crash_warning: CrashWarning,
    /// This Cerno's marker, which a normal close marks closed (D-156).
    marker: Option<Arc<Marker>>,
    flash: Flash,
    held_keys: HeldKeys,
    /// The keys pressed after a click in the same frame, which act in the next one (#469).
    later_keys: Vec<egui::Event>,
    held_u: HeldU,
    /// Opens on a right-click on a photo (D-102).
    menu: PhotoMenu,
    other_apps: OtherApps,
    copy_image: CopyImage,
    /// The export folder set in Settings, whose photos the folders above it leave out (D-31), and the
    /// folder as Settings wrote it then.
    export_folder: (String, ExportFolder),
    /// What's known about newer versions of Cerno (D-134).
    updates: Updates,
    /// What the update dialog offers this copy of Cerno.
    offer: Offer,
    installing: Installing,
    update_dialog: UpdateDialog,
    updated: Updated,
    restart: Restart,
    /// What later starts ask of this window (D-140).
    requests: Mailbox,
    /// A folder or a photo from a later start or dropped on the window, which opens once nothing keeps it
    /// waiting (D-142, D-161).
    waiting: Option<Waiting>,
    /// The window takes drops, which winit doesn't give on Wayland (D-161).
    takes_drops: bool,
    /// The path dragged over the window and the hint for it, so the hint looks at the disk once a
    /// drag (D-161).
    hint: Option<(PathBuf, String)>,
    /// When the window was asked to come to the front. It asks for attention if it doesn't have the
    /// focus soon after. egui's own time stands still while the window is hidden.
    asked_front: Option<Instant>,
    /// The last warning page logged, so one that shows for many frames is logged once.
    page_logged: RefCell<Option<String>>,
    /// Cerno's version and the system's details, which Settings › About copies (D-162). They're
    /// gathered at the first copy when `main` hasn't given them.
    system: Option<Latest>,
    /// Gathers them for a copy, with what the cache holds.
    copying: Option<Task<String>>,
    /// Says in the log that Cerno closed. Last, so the lines that the fields above log as they go
    /// come before it.
    _closing: Closing,
}

/// Writes the log's last line, and waits for it to reach the disk, when the window goes. On macOS
/// Cmd+Q ends Cerno without returning to `main`, so this can't wait for that.
struct Closing;

impl Drop for Closing {
    fn drop(&mut self) {
        log::info!("Closed");
        log::logger().flush();
    }
}

/// Set by a test to make the next frame panic, as a bug in the window would (D-154).
#[cfg(test)]
pub(crate) static PANIC_IN_WINDOW: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

/// A folder from a later start or dropped on the window, while something keeps it waiting.
struct Waiting {
    folder: PathBuf,
    /// The key of the photo shown once the folder opens, when it was a photo that came (D-161, D-176).
    photo: Option<PathBuf>,
    /// The message that said what it waits for, as last shown.
    said: Option<String>,
}

impl App {
    /// Opens the window on the folder at `path`, or on the folder of the photo there, at that photo
    /// (D-176). Thumbnails are kept in `cache`. Without one, they're made each time they're shown.
    /// Settings can't be saved until `with_settings` says where.
    pub fn new(ctx: &egui::Context, path: Option<PathBuf>, cache: Option<Arc<Cache>>) -> App {
        look::apply(ctx);
        let mut app = App {
            ctx: ctx.clone(),
            scan: None,
            root: None,
            selected: None,
            homes: Homes::default(),
            rows: Vec::new(),
            show: Show::default(),
            note_widths: None,
            current: Current::default(),
            selection: Selection::default(),
            layout: Layout::default(),
            columns: 1,
            reveal: false,
            jump: false,
            in_view: true,
            full_view: false,
            zoom: Zoom::default(),
            seen_shapes: Vec::new(),
            compare: None,
            zoom_key: false,
            crop_mode: None,
            border_mode: None,
            last_border: None,
            kept_border: None,
            after_bar: None,
            show_clipped: false,
            show_details: true,
            show_focus: Settings::default().show_focus_point,
            moved_at: 0.0,
            opened_at: f64::NEG_INFINITY,
            exit_hovered: false,
            stale: false,
            changed: HashSet::new(),
            picked_folder: false,
            built_at: None,
            rebuild_after: REBUILD_EVERY,
            window_title: String::new(),
            opens: 0,
            picks: 0,
            reveal_folder: false,
            tree_at: 0.0,
            tree_room: 0.0,
            tree_left_at: None,
            last_tree: None,
            opened_last: false,
            settings_unread: false,
            thumbs: Thumbs::new(ctx, cache.clone(), THUMB_LONG),
            picture: Picture::new(ctx),
            drawn: None,
            marks: Marks::new(ctx),
            details: Details::new(ctx, cache.clone()),
            bursts: Bursts::default(),
            bursts_found: None,
            last_photos: LastPhotos::new(ctx, cache.clone()),
            settings: SettingsDialog::new(cache),
            key_list: KeyList::default(),
            apply: ApplyDialog::default(),
            clear: ClearDialog::default(),
            export: ExportDialog::default(),
            more_marked: None,
            all_marks: false,
            notice: Notice::default(),
            unwatched: String::new(),
            crash_warning: CrashWarning::default(),
            marker: None,
            flash: Flash::default(),
            held_keys: HeldKeys::default(),
            later_keys: Vec::new(),
            held_u: HeldU::default(),
            menu: PhotoMenu::default(),
            other_apps: OtherApps::default(),
            copy_image: CopyImage::default(),
            export_folder: (String::new(), ExportFolder::None),
            updates: Updates::default(),
            offer: Offer::ReleasePage,
            installing: Installing::default(),
            update_dialog: UpdateDialog::default(),
            updated: Updated::default(),
            restart: Restart::default(),
            requests: Mailbox::default(),
            waiting: None,
            takes_drops: true,
            hint: None,
            asked_front: None,
            page_logged: RefCell::default(),
            system: None,
            copying: None,
            _closing: Closing,
        };
        // eframe saves a layer for each message, hint and tooltip that egui ever drew, and nothing here
        // needs them after a start (#296). It saves the scroll positions too, which belong to the folder
        // that was open then. `with_last_folder` brings back the tree's (#308).
        ctx.memory_mut(|memory| {
            memory.reset_areas();
            memory.data.remove_by_type::<egui::scroll_area::State>();
        });
        if let Some(path) = path {
            // `main` has resolved the path of a folder, so it opens as it is.
            let (folder, photo) = match path.is_file() {
                true => folder_and_photo(path),
                false => (path, None),
            };
            app.open_at(folder, photo);
        }
        app
    }

    /// Uses `settings`, which came from `file`. Saves go there too. Settings opens on the section
    /// `storage` last held, and what the last update check found comes from there too.
    pub fn with_settings(
        mut self,
        file: Option<PathBuf>,
        settings: Settings,
        storage: Option<&dyn eframe::Storage>,
    ) -> App {
        self.settings.file = file;
        self.show_focus = settings.show_focus_point;
        self.settings.in_use = settings;
        if let Some(key) = storage.and_then(|s| s.get_string(LAST_SECTION)) {
            self.settings.section = Section::from_key(&key);
        }
        if let Some(storage) = storage {
            // One that can't be read counts as none.
            let border = storage.get_string(LAST_BORDER);
            self.last_border = border.and_then(|line| Border::from_line(&line));
            self.kept_border = self.last_border;
            self.updates.load(storage);
        }
        self
    }

    /// Checks for newer versions with `checker` (D-134). Without it, Cerno never goes online, so a
    /// test never reaches GitHub.
    pub fn with_checker(mut self, checker: Checker) -> App {
        self.updates.set_checker(checker);
        self
    }

    /// Offers `offer` in the update dialog, and leaves word of a restart in `restart` (D-135).
    pub fn with_install(mut self, offer: Offer, restart: Restart) -> App {
        self.offer = offer;
        self.restart = restart;
        self
    }

    /// Says that Cerno was updated, for the first start after that (D-174).
    pub fn after_update(mut self) -> App {
        self.updated = Updated::new();
        self
    }

    /// Leaves out the check for a newer version at start. Check now still works.
    pub fn without_check_at_start(mut self) -> App {
        self.updates.skip_check_at_start();
        self
    }

    /// Says that the settings file couldn't be read. The switches in it are unknown then, so there's no
    /// check for a newer version at start (D-134), and the last folder stays saved (D-77).
    pub fn with_unread_settings(mut self) -> App {
        self.updates.skip_check_at_start();
        self.settings_unread = true;
        self
    }

    /// Says where deleted photos go, and which folder a move target's `~/` stands for. Without it, no
    /// photo can be deleted, so a test never fills the user's own trash.
    pub fn with_places(mut self, places: Places) -> App {
        self.apply.places = places;
        self
    }

    /// Shows each of `homes` as `~` in the top bar's path. Without it, every path shows whole.
    pub fn with_homes(mut self, homes: Homes) -> App {
        self.homes = homes;
        self
    }

    /// Takes what later starts ask from `requests` (D-140).
    pub fn with_requests(mut self, requests: Mailbox) -> App {
        self.requests = requests;
        self
    }

    /// Starts on the last folder that `storage` has, when Settings says so and no other folder was given
    /// or asked for (D-77). When that's the folder that opens, given or not, its tree goes back to where
    /// it was left (#308). Call it after `with_settings` and `with_requests`.
    pub fn with_last_folder(mut self, storage: Option<&dyn eframe::Storage>) -> App {
        let get = |key| storage.and_then(|storage| storage.get_string(key));
        let last = get(LAST_FOLDER).filter(|_| self.settings.in_use.open_last_folder);
        let Some(last) = last.map(PathBuf::from) else {
            return self;
        };
        let at = get(TREE_AT).and_then(|at| at.parse().ok());
        let at = at.filter(|at: &f32| at.is_finite()).unwrap_or(0.0);
        if self.root.as_ref() == Some(&last) {
            self.tree_left_at = Some(at);
        } else if self.root.is_none() {
            self.last_tree = Some((last.clone(), at));
            if !self.requests.holds_folder() {
                log::info!("Opening the last folder, {}", last.display());
                self.open(last);
                self.opened_last = true;
            }
        }
        self
    }

    /// Says whether the window takes drops. Where it doesn't, nothing on screen offers it.
    pub fn with_drops(mut self, takes_drops: bool) -> App {
        self.takes_drops = takes_drops;
        self
    }

    /// Shows `folder` when Show logs in Settings › About is clicked (D-147). With none, the button
    /// is off, since Cerno runs without a log file.
    pub fn with_log_folder(mut self, folder: Option<PathBuf>) -> App {
        self.settings.log_folder = folder;
        self
    }

    /// Warns how the last Cerno ended, when that wasn't a normal close, and marks `marker` closed
    /// when this window closes normally (D-156 to D-159).
    pub fn with_crashes(mut self, last: Option<Ending>, marker: Option<Arc<Marker>>) -> App {
        self.crash_warning = CrashWarning::new(last);
        self.marker = marker;
        self
    }

    /// Copies `details` when Copy system info in Settings › About is clicked (D-162). The crash
    /// reports and the log share them.
    pub fn with_details(mut self, details: Latest) -> App {
        self.system = Some(details);
        self
    }

    /// Opens `folder`, at `photo` when that's given, which is the photo's key (D-161).
    fn open_at(&mut self, folder: PathBuf, photo: Option<PathBuf>) {
        match &photo {
            Some(photo) => log::info!("Opening {} at {}", folder.display(), photo.display()),
            None => log::info!("Opening {}", folder.display()),
        }
        self.open(folder);
        if let Some(photo) = photo {
            // Shown whatever its mark, until another filter is picked.
            self.show.keep(&photo);
            self.current.start_at(Some(photo));
        }
    }

    /// Makes `folder` the top of the tree and starts scanning it. What other apps change in it later
    /// shows too (D-103). A scan already running stops.
    pub fn open(&mut self, folder: PathBuf) {
        let wake = self.ctx.clone();
        self.scan = Some(Scan::watch(folder.clone(), move || wake.request_repaint()));
        self.show_folder(folder.clone());
        (self.tree_at, self.tree_room) = (0.0, 0.0);
        let last = self.last_tree.take().filter(|(last, _)| *last == folder);
        self.tree_left_at = last.map(|(_, at)| at);
        self.root = Some(folder);
        self.opened_last = false;
        self.all_marks = false;
        self.stale = false;
        // The cache may still have what was made before these changed.
        for key in self.changed.drain() {
            self.thumbs.renew(&key);
            self.details.renew(&key);
        }
        self.built_at = None;
        self.opens += 1;
        self.thumbs.clear();
        self.picture.clear();
        self.marks.clear();
        self.details.clear();
        self.bursts = Bursts::default();
    }

    /// Takes in what the scan has sent, and rebuilds the list when something changed. Rebuilds wait
    /// their turn after the last one.
    fn refresh(&mut self) {
        self.update_export_folder();
        let Some(scan) = &mut self.scan else {
            return;
        };
        let was_done = scan.scanned().is_done();
        if scan.poll() {
            self.stale = true;
        }
        if self.opened_last
            && let Some(e) = scan.scanned().error()
        {
            // It's gone, or can't be read. The user didn't ask for it, so there's no error (D-77).
            log::info!("Can't open the last folder: {e}");
            (self.scan, self.root, self.selected) = (None, None, None);
            return;
        }
        // By the photo's key, the newest of each. Whole strings hash faster than paths.
        let mut changes: HashMap<OsString, Change> = HashMap::new();
        for mut change in scan.take_changes() {
            let Some(key) = change.photo.key().map(OsString::from) else {
                continue;
            };
            change.files |= changes.get(&key).is_some_and(|before| before.files);
            changes.insert(key, change);
        }
        if !changes.is_empty() {
            let files = changes.iter().filter(|(_, change)| change.files);
            self.changed
                .extend(files.map(|(key, _)| PathBuf::from(key)));
            // The rows aren't built again for a sidecar, and one may have another now.
            for row in self.show.photos_mut().iter_mut().chain(&mut self.rows) {
                if let Some(change) = changes.get(row.key.as_os_str())
                    && !change.files
                {
                    row.photo = change.photo.clone();
                }
            }
            // One whose files changed may be another photo with the same name, which has a mark of its
            // own. In view, it keeps the old one until that's read. Out of view, the old one would only
            // mislead the filter.
            for row in self.show.photos() {
                if let Some(change) = changes.remove(row.key.as_os_str()) {
                    self.marks.renew(row.key.clone(), change.photo);
                }
            }
            let mut others = Vec::new();
            for (key, change) in changes {
                if change.files {
                    others.push(PathBuf::from(key));
                } else {
                    self.marks.renew(key.into(), change.photo);
                }
            }
            self.marks.forget(&others);
        }
        if let Some(why) = scan.take_unwatched() {
            // The last one may say otherwise about trying again.
            let text = list::unwatched(&why);
            self.notice.warn_again(&mut self.unwatched, text);
        }
        if !self.stale && !self.picked_folder {
            return;
        }
        let wait = (self.built_at).map_or(Duration::ZERO, |built| {
            self.rebuild_after.saturating_sub(built.elapsed())
        });
        let done = scan.scanned().is_done();
        if !rebuild_now(self.picked_folder, done && !was_done, wait) {
            self.ctx.request_repaint_after(wait);
            return;
        }
        let began = Instant::now();
        if let Some(selected) = &self.selected {
            let export = &self.export_folder.1;
            let gone =
                self.show
                    .set_photos(list::rows_leaving_out(scan.scanned(), selected, export));
            self.marks.forget(&gone);
            self.note_widths = None;
        }
        for key in self.changed.drain() {
            self.thumbs.renew(&key);
            self.picture.renew(&key);
            self.details.renew(&key);
            self.export.renew(&key);
        }
        self.marks.want(self.show.photos());
        if self.all_marks
            && let Some(root) = &self.root
        {
            self.marks.want(&list::rows(scan.scanned(), root));
        }
        self.want_all_details();
        self.bursts_found = None;
        self.stale = false;
        self.picked_folder = false;
        self.update_rows();
        self.built_at = Some(Instant::now());
        self.rebuild_after = REBUILD_EVERY.max(4 * began.elapsed());
    }

    /// Takes in the export folder set in Settings. When it's another, the photos are taken in from the
    /// scan again, since another folder's photos are left out now (D-31).
    fn update_export_folder(&mut self) {
        let folder = &self.settings.in_use.export_folder;
        if self.export_folder.0 == *folder {
            return;
        }
        self.export_folder = (folder.clone(), ExportFolder::new(folder, list::home()));
        self.picked_folder = true;
    }

    /// Asks for the shot details of every photo in the folder.
    fn want_all_details(&mut self) {
        let photos = self.show.photos().iter();
        (self.details).want_all(photos.map(|row| (row.key.as_path(), &row.photo)));
    }

    /// Finds the folder's bursts again when its photos, their numbers or the setting for edited copies
    /// changed (D-99, D-131).
    fn update_bursts(&mut self) {
        let copies = self.settings.in_use.copies_in_bursts;
        let version = Some((self.details.version(), copies));
        if self.bursts_found == version {
            return;
        }
        if let Some(folder) = self.selected_folder() {
            let frame = |key: &Path| self.details.frame(key);
            self.bursts = Bursts::find(folder, &frame, copies, &self.bursts);
            self.bursts_found = version;
        }
    }

    /// Brings the photos shown up to date with the folder's photos, their marks and the filter.
    fn update_rows(&mut self) {
        let targets = &self.settings.in_use.targets;
        if let Some(rows) = self.show.update(&self.marks, targets) {
            let before = self.current.index();
            let old = self.current.key().map(Path::to_path_buf);
            let same = self.current.rebuilt(&self.rows, &rows);
            self.selection.rebuilt(&self.rows, &rows);
            let old_other = self.other().map(|i| self.rows[i].key.clone());
            let compare = self.compare.as_mut();
            let has_other = compare.map(|compare| compare.rebuilt(&self.rows, &rows));
            self.rows = rows;
            if has_other == Some(true)
                && let Some(old) = old_other
                && let Some(row) = self.other().and_then(|i| self.rows.get(i))
            {
                rename(&mut self.seen_shapes, &old, &row.key);
            }
            // A photo that got or lost its JPEG has another key. It's still zoomed as it was, and is
            // still the one last viewed.
            if let (Some(old), Some(key)) = (old, self.current.key())
                && same
                && old != key
            {
                rename(&mut self.seen_shapes, &old, key);
                if let Some(folder) = &self.selected
                    && self.last_photos.get(folder) == Some(&old)
                {
                    self.last_photos.set(folder, key);
                }
            }
            // When one side's photo has gone, the other one shows alone.
            if let Some(has_other) = has_other {
                if let Some(other) = self.other().filter(|_| has_other && !same) {
                    self.current.pick(&self.rows, other);
                }
                if !has_other || !same || self.other() == self.current.index() {
                    self.stop_comparing();
                }
            }
            // The photo may have come into the rows only now, or moved as the scan sorts them. The
            // view stays with it, unless it was scrolled away.
            self.jump |= self.in_view && self.current.index() != before;
            if self.rows.is_empty() {
                // Nothing shows a picture, so nothing else lets go of the last one's.
                self.picture.want(&[], 0);
            }
        }
        if !self.is_scanning() && !self.stale && self.show.is_settled() {
            self.current.stay();
        }
    }

    fn changing(&self) -> Changing<'_> {
        Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        }
    }

    /// Shows only the photos that `filter` lets through. The current photo stays when it's one of
    /// them. Otherwise the first of them is current. No photo stays selected.
    fn pick_filter(&mut self, filter: Filter) {
        if *self.show.filter() == filter {
            return;
        }
        // Ended at once, so a key pressed in this frame doesn't mark the photo that takes a side.
        self.stop_comparing();
        self.show.pick(filter);
        self.selection.clear();
        self.current.start_over();
        self.in_view = true;
        self.picks += 1;
        self.update_rows();
    }

    /// The photos shown, in order.
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Whether a scan is still running.
    pub fn is_scanning(&self) -> bool {
        self.scan.as_ref().is_some_and(|s| !s.scanned().is_done())
    }

    /// Whether the shot details of every photo in the folder have been read.
    pub fn has_all_details(&self) -> bool {
        // Until the next frame, another folder's photos aren't in the view yet.
        let is_shown = !self.is_scanning() && !self.picked_folder;
        let mut photos = self.show.photos().iter();
        is_shown && photos.all(|row| self.details.is_done(&row.key))
    }

    fn select_folder(&mut self, folder: PathBuf) {
        if self.selected.as_ref() != Some(&folder) {
            self.show_folder(folder);
        }
    }

    /// Shows `folder` from the photo last viewed in it (D-104), once its rows are built. No photo
    /// stays selected.
    fn show_folder(&mut self, folder: PathBuf) {
        self.stop_comparing();
        // Gone at once, so a key pressed in this frame doesn't pick one of the last folder's photos.
        self.rows.clear();
        self.selection.clear();
        self.show.start_over();
        let last = self.last_photos.get(&folder).map(Path::to_path_buf);
        self.current.start_at(last);
        self.selected = Some(folder);
        self.in_view = true;
        self.drawn = None;
        self.picked_folder = true;
        self.picks += 1;
        self.reveal_folder = false;
    }

    /// Keeps the photo picked in this frame as the last one viewed in its folder (D-104).
    fn keep_viewed(&mut self) {
        if let (Some(photo), Some(folder)) = (self.current.take_viewed(), &self.selected) {
            self.last_photos.set(folder, photo);
        }
    }

    /// The top folder, once its scan has read it. Only a folder that opened is saved.
    fn opened_root(&self) -> Option<&Path> {
        self.scan.as_ref()?.scanned().tree()?;
        self.root.as_deref()
    }

    /// What storage should have as the last folder: the open one, or `Some(None)` for none while the
    /// switch is off (D-77). None when what it has stays, since no folder is open or the switch is
    /// unknown.
    fn folder_to_save(&self) -> Option<Option<&str>> {
        if !self.settings.in_use.open_last_folder {
            return (!self.settings_unread).then_some(None);
        }
        // Storage holds text, so a name that isn't UTF-8 can't be kept. The older folder is removed
        // then, rather than opened in its place.
        self.opened_root().map(Path::to_str)
    }

    /// Writes the last folder to the disk when `storage` has another one than it should. A crash then
    /// doesn't lose a newly opened folder, or keep one after the switch went off.
    fn update_last_folder(&self, storage: &mut dyn eframe::Storage) {
        let is_stale = (self.folder_to_save())
            .is_some_and(|last| last != storage.get_string(LAST_FOLDER).as_deref());
        if is_stale {
            self.save_last_folder(storage);
            storage.flush();
        }
    }

    /// Writes the border last kept to the disk when `storage` has another, so a crash doesn't lose it.
    fn update_last_border(&self, storage: &mut dyn eframe::Storage) {
        let Some(last) = self.kept_border.map(|border| border.to_line()) else {
            return;
        };
        if storage.get_string(LAST_BORDER).as_ref() != Some(&last) {
            storage.set_string(LAST_BORDER, last);
            storage.flush();
        }
    }

    /// Saves the open folder and how far down its tree is, or removes what was saved.
    fn save_last_folder(&self, storage: &mut dyn eframe::Storage) {
        match self.folder_to_save() {
            Some(Some(folder)) => {
                storage.set_string(LAST_FOLDER, folder.to_owned());
                let at = self.tree_left_at.unwrap_or(self.tree_at);
                storage.set_string(TREE_AT, at.to_string());
            }
            Some(None) => {
                for key in [LAST_FOLDER, TREE_AT] {
                    // Only when it's there, since eframe writes the file again after each removal.
                    if storage.get_string(key).is_some() {
                        storage.remove_string(key);
                    }
                }
            }
            None => {}
        }
    }

    fn selected_folder(&self) -> Option<&Folder> {
        let tree = self.scan.as_ref()?.scanned().tree()?;
        tree.find(self.selected.as_deref()?)
    }

    /// Whether the folder shown was there and isn't any more. The top folder stays in the tree then,
    /// and says why it can't be read.
    fn is_folder_gone(&self) -> bool {
        let is_listed = (self.scan.as_ref()).is_some_and(|scan| scan.scanned().is_listed());
        is_listed
            && self.selected_folder().is_none_or(|folder| {
                // A file has taken the place of a folder when it's the second.
                let gone = [io::ErrorKind::NotFound, io::ErrorKind::NotADirectory];
                (folder.error()).is_some_and(|e| gone.contains(&e.kind()))
            })
    }

    fn current_row(&self) -> Option<&Row> {
        self.rows.get(self.current.index()?)
    }

    /// The top bar: the logo, Open folder, the folder's path, and the buttons that do what a key does.
    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let mut clicked = None;
        ui.spacing_mut().interact_size.y = tools::HEIGHT;
        ui.horizontal(|ui| {
            logo::show(ui);
            if ui.button(OPEN_FOLDER).clicked() {
                self.act_on_later_keys(ui.ctx());
                self.pick_folder(ui.ctx());
            }
            // The buttons keep their width and their place, and the path gets the rest.
            let gap = ui.spacing().item_spacing.x;
            let spacing = tools::spacing(ui);
            let room = (ui.available_width() - tools::width(ui, spacing) - gap).max(0.0);
            let size = egui::vec2(room, ui.available_height());
            let left = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(size, left, |ui| {
                ui.set_min_width(room);
                self.path(ui);
            });
            let state = tools::State {
                layout: self.layout,
                has_folder: self.scan.is_some(),
                editing: self.editing(),
                comparing: self.compare.is_some(),
            };
            clicked = tools::show(ui, spacing, state);
        });
        if clicked.is_some() {
            // Enter pressed the button, so it isn't for the view too.
            ui.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        }
        let act = match clicked {
            Some(Tool::Layout(layout)) if layout == self.layout => return,
            Some(Tool::Layout(_)) => Act::Layout,
            Some(Tool::FullView) => {
                self.opened_at = ui.input(|i| i.time);
                Act::FullView
            }
            Some(Tool::Compare) => Act::Compare,
            Some(Tool::Crop) => Act::Crop,
            Some(Tool::Border) => Act::Border,
            Some(Tool::Export) => Act::Open(Dialog::Export),
            Some(Tool::Settings) => Act::Open(Dialog::Settings),
            Some(Tool::Keys) => Act::Open(Dialog::KeyList),
            None => return,
        };
        self.act(act, &ui.ctx().clone());
        // The bar was drawn as it was before.
        ui.ctx()
            .request_discard("a button in the top bar was clicked");
    }

    /// The path of the folder picked, with its counts and the filter. The home folder shows as `~`, and
    /// the path is cut short to fit.
    fn path(&self, ui: &mut egui::Ui) {
        let Some(path) = &self.selected else {
            return;
        };
        let export = &self.export_folder.1;
        let counts = self.selected_folder().map(|folder| {
            let subfolders = folder.subfolders_in_view(export);
            (folder.photos_in_view(export), subfolders)
        });
        let text = |path: String| {
            let text = match counts {
                Some((photos, subfolders)) => list::title(&path, photos, subfolders),
                None => path,
            };
            egui::RichText::new(text).weak()
        };
        let whole = || text(path.display().to_string());
        let short = self.homes.short(path).map(text);
        // The filter's name keeps its width, and the folder's text gets the rest. In a very narrow
        // window, the name is cut short too, and the count always shows.
        let gap = ui.spacing().item_spacing.x;
        let count = match ui.available_width() < COUNT_WORD_MIN {
            true => format!("({})", self.rows.len()),
            false => format!("({})", list::photos(self.rows.len())),
        };
        let count = one_line(ui, count, f32::INFINITY);
        let room = ui.available_width() - count.size().x - CUT_MIN - 2.0 * gap;
        let name = self.filter_name(ui, room);
        let filter: Vec<_> = (name.into_iter())
            .flat_map(|name| [name, count.clone()])
            .collect();
        let kept: f32 = filter.iter().map(|text| text.size().x + gap).sum();
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - kept).max(CUT_MIN));
            match short {
                Some(short) => {
                    // egui's own tooltip for a text that's cut short would show the `~`.
                    let label = egui::Label::new(short).truncate();
                    let response = ui.add(label.show_tooltip_when_elided(false));
                    // Like `on_hover_text`, but the whole path is only put together when the
                    // tooltip shows or a screen reader is on.
                    let describe =
                        |node: &mut egui::accesskit::Node| node.set_description(whole().text());
                    ui.ctx().accesskit_node_builder(response.id, describe);
                    response.on_hover_ui(|ui| {
                        ui.set_max_width(ui.spacing().tooltip_width);
                        ui.label(whole());
                    })
                }
                None => ui.add(egui::Label::new(whole()).truncate()),
            }
        });
        for text in filter {
            ui.label(text);
        }
    }

    /// The current filter for the top bar and the status bar, such as "Show: 1 Picks", or None when
    /// every photo shows. A long name is cut short, and so is one wider than `room`.
    fn filter_name(&self, ui: &egui::Ui, room: f32) -> Option<Arc<egui::Galley>> {
        let text = format!("Show: {}", self.show.picked()?.label());
        Some(one_line(ui, text, room.clamp(0.0, FILTER_MAX)))
    }

    /// The current photo's place among the photos in view, such as "31 of 48".
    fn place(&self) -> Option<String> {
        (self.current.index()).map(|i| list::place(i + 1, self.rows.len()))
    }

    /// The longest that `place` gets in the folder, whatever the filter shows.
    fn longest_place(&self) -> String {
        let photos = self.show.photos().len();
        list::place(photos, photos)
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let font = egui::TextStyle::Body.resolve(ui.style());
        // Of the hidden photos too, so the notes stay put while a filter's photos come in.
        let widths =
            (self.note_widths).get_or_insert_with(|| NoteWidths::new(ui, self.show.photos()));
        let progress = self.scan.as_ref().and_then(|s| {
            let scanned = s.scanned();
            list::progress(scanned.is_listed(), scanned.is_done())
        });
        let counts = list::mark_counts(self.rows.iter().filter_map(|r| self.marks.get(&r.key)));
        let targets = &self.settings.in_use.targets;
        let mut marks = (self.show.photos().iter()).filter_map(|r| self.marks.get(&r.key));
        let has_unlit = marks.any(|mark| mark_keys::lit(Some(mark), targets).is_none());
        let notes = widths.with(ui, &self.bursts, has_unlit);
        let row = self.current_row();
        let mark = row.and_then(|row| self.marks.get(&row.key));
        // None until its sidecar has been read, so 0 never stands for a mark that isn't known.
        let known = row.is_some_and(|row| self.marks.is_known(&row.key));
        let lit = mark_keys::lit(mark, targets).filter(|_| known);
        let photos = self.show.photos().len();
        // Each of these parts of the bar is a dot and a text, with a gap after each.
        let dot = slots::fit(ui, DOT, &font);
        let part = |text: f32| text + dot + 2.0 * ui.spacing().item_spacing.x;
        // At its widest, so selecting another photo doesn't change the keys.
        let selected_room = if self.selection.is_empty() {
            0.0
        } else {
            part(job_width(ui, count_status(ui, &[(photos, SELECTED_WORD)])))
        };
        let filter_room =
            (self.filter_name(ui, FILTER_MAX)).map_or(0.0, |name| part(name.size().x));
        let exporting = self.export.progress();
        // At its widest for the export's count, so the keys don't change as it goes on.
        let export_room = exporting.map_or(0.0, |(_, total, _)| export_width(ui, total));
        let parts = selected_room + export_room;
        // As wide for every photo, and with a filter on. So the keys stay put.
        let place_slot = (photos > 0).then(|| slots::fit(ui, &self.longest_place(), &font));
        let place = self.place();
        let mut clicked = None;
        let mut stop_export = false;
        let update_text = self.update_text();
        let mut update_clicked = false;
        let line = |ui: &mut egui::Ui| {
            if let Some(text) = &update_text {
                // With an id of its own, so it never takes the keyboard focus from the window.
                let button = ui.push_id("update", |ui| ui.button(text));
                update_clicked = button.inner.clicked();
            }
            // For every photo in the folder, so a new count of those shown doesn't change the keys.
            let room = room_beside_counts(ui, photos, parts);
            let gap = ui.spacing().item_spacing.x + AROUND_KEYS;
            let place_room = place_slot.map_or(0.0, |slot| slot + gap);
            let keys_beside = |place_room: f32| {
                let lit_only = room - filter_room - place_room;
                let room = mark_keys::Room {
                    named: lit_only - notes.room(),
                    short: lit_only - notes.least(),
                    lit_only,
                };
                MarkKeys::new(ui, targets, &room)
            };
            // The place comes before the keys' names and before the keys that aren't lit. The filter's
            // name gives way to the place, and to the narrowest of the keys (D-179).
            let mut keys = keys_beside(place_room);
            let has_place = keys.width + place_room <= room;
            if !has_place {
                keys = keys_beside(0.0);
            }
            if let Some(slot) = place_slot.filter(|_| has_place) {
                show_place(ui, place.as_deref(), slot, font);
                ui.add_space(AROUND_KEYS);
            }
            // The keys themselves do nothing in crop mode and border mode.
            let is_on = row.is_some() && !self.is_editing();
            clicked = mark_keys::show(ui, &keys, lit, is_on);
            ui.add_space(AROUND_KEYS);
            // Whether a part is shown, for the dot after it.
            let mut shown = !counts.is_empty();
            if shown {
                ui.label(count_status(ui, &counts));
            }
            let count = self.selection.len();
            if count > 0 {
                if shown {
                    ui.weak("·");
                }
                ui.label(count_status(ui, &[(count, SELECTED_WORD)]));
                shown = true;
            }
            if self.show.picked().is_some() && shown {
                ui.weak("·");
            }
            // It gives way in a narrow window, where the top bar still has it. The export doesn't.
            let room = ui.available_width() - CUT_MIN - ui.spacing().item_spacing.x - export_room;
            if let Some(filter) = self.filter_name(ui, room) {
                ui.label(filter);
            }
            if let Some(text) = progress {
                ui.spinner();
                ui.weak(text);
            }
            if let Some(progress) = exporting {
                stop_export = export_part(ui, progress);
            }
            // The photo's notes get the rest of the line, and are cut short to fit.
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                let Some(row) = row else {
                    ui.weak("No photo selected");
                    return;
                };
                // The lit key says it for the other marks.
                let unlit = mark.filter(|_| lit.is_none());
                photo_notes::show(ui, row, self.bursts.place(&row.key), unlit, notes);
            });
        };
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), line);
        });
        if stop_export {
            self.export.stop();
        }
        if update_clicked {
            self.update_clicked(ui.ctx());
        }
        if let Some(key) = clicked {
            self.mark(key);
            ui.ctx().request_discard("a mark key was clicked");
        }
    }

    /// The left panel: the folder tree, the Show section under it, and in the grid layout, the current
    /// photo's picture under both.
    fn side(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_rect_before_wrap();
        // It keeps its space when the filter shows no photo, so the filters stay where they are.
        let has_photos = !self.show.photos().is_empty();
        // Crop mode shows the picture in place of the grid.
        let has_preview = self.layout == Layout::Grid && !self.is_editing();
        let preview = (has_preview && has_photos).then(|| {
            let height = (space.width() * 2.0 / 3.0)
                .min(space.height() / 2.0)
                .max(0.0);
            space.with_min_y(space.bottom() - height)
        });
        let gap = ui.spacing().item_spacing.y;
        let above = match preview {
            Some(preview) => space.with_max_y((preview.top() - gap).max(space.top())),
            None => space,
        };
        // Left out of a window too short for one filter.
        let most = above.height() * SHOW_SECTION_MAX;
        let has_filters = most >= filter_list::LEAST_HEIGHT;
        // The button gives way next. Its key still works.
        let has_button = most >= filter_list::LEAST_HEIGHT + filter_list::BUTTONS_HEIGHT;
        let buttons = if has_button {
            filter_list::BUTTONS_HEIGHT
        } else {
            0.0
        };
        let height = if has_filters {
            (filter_list::height(self.show.choices().len()) + buttons).min(most)
        } else {
            0.0
        };
        let filters = above.with_min_y(above.bottom() - height);
        let tree = above.with_max_y((filters.top() - gap).max(above.top()));
        // In a scope either way, so the tree keeps its scroll and open folders when the preview
        // comes and goes.
        ui.scope_builder(egui::UiBuilder::new().max_rect(tree), |ui| self.tree(ui));
        if has_filters {
            // Its rows take the panel's whole width, and don't hold the panel at that width.
            let (filters, button) = filters.split_top_bottom_at_y(filters.bottom() - buttons);
            let filters = egui::UiBuilder::new().id_salt("filters").max_rect(filters);
            self.filters(&mut ui.new_child(filters));
            if has_button {
                let button = egui::UiBuilder::new().id_salt("apply").max_rect(button);
                self.mark_buttons(&mut ui.new_child(button));
            }
        }
        if let Some(preview) = preview {
            // To the panel's edges, past its margin.
            let around = ui.clip_rect().with_min_y(above.bottom());
            ui.painter().rect_filled(around, 0.0, look::VIEW);
            self.pictures(ui, preview);
        }
    }

    fn tree(&mut self, ui: &mut egui::Ui) {
        let Some(scanned) = self.scan.as_ref().map(Scan::scanned) else {
            return;
        };
        let Some(tree) = scanned.tree() else {
            return;
        };
        let mut picked = None;
        start_afresh(ui, "tree", self.opens);
        let mut area = egui::ScrollArea::vertical()
            .id_salt("tree")
            // Never taller than its space, so it stays off the preview under it.
            .min_scrolled_height(0.0);
        // Once the user does something in the tree, it stays where it is.
        let space = ui.available_rect_before_wrap();
        let is_pressed = ui.input(|i| {
            i.pointer.any_pressed()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|at| space.contains(at))
        });
        if is_pressed || ui.memory(|memory| memory.focused().is_some()) {
            self.tree_left_at = None;
        }
        // Until enough folders are listed, the tree is too short to go back to where it was left.
        let room = self.tree_room;
        let back = (self.tree_left_at).take_if(|at| scanned.is_listed() || *at <= room);
        if let Some(at) = back {
            forget_scroll(ui, "tree");
            area = area.vertical_scroll_offset(at);
        }
        let shown = area.show(ui, |ui| {
            // Long folder names are cut short, so they don't widen the panel.
            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
            // The arrows are dimmer than the names, which take their own colour back.
            let dim = ui.visuals().weak_text_color();
            ui.visuals_mut().widgets.inactive.fg_stroke.color = dim;
            let show = &mut self.reveal_folder;
            let (selected, export) = (self.selected.as_deref(), &self.export_folder.1);
            dialog::follow_focus(ui, |ui| {
                folder_row(ui, tree, true, (selected, export), show, &mut picked);
            });
        });
        self.tree_at = shown.state.clamped_offset().y;
        self.tree_room = shown.content_size.y - shown.inner_rect.height();
        if self.tree_at > 0.0 {
            // It's back there, or the user has scrolled it meanwhile.
            self.tree_left_at = None;
        }
        if back.is_some_and(|at| at != self.tree_at) {
            // The window has more room than it had, so the tree ends above that place.
            ui.ctx()
                .request_discard("the tree was scrolled past its end");
        }
        if let Some(folder) = picked {
            self.act_on_later_keys(ui.ctx());
            self.select_folder(folder);
            // Draw this frame again, so the view doesn't show the old folder's photos for a frame.
            ui.ctx().request_discard("a folder was picked");
        }
    }

    /// The buttons under the filters, which open the plan and the Clear marks dialog.
    fn mark_buttons(&mut self, ui: &mut egui::Ui) {
        let marks = &self.marks;
        let marked = self.rows.iter().filter(|r| marks.get(&r.key).is_some());
        let marked = marked.count();
        let on = marked > 0 || self.more_marked();
        match filter_list::buttons(ui, marked, on, !self.is_editing()) {
            Some(Pressed::Apply) => self.apply.open(),
            Some(Pressed::Clear) => self.clear.open(),
            None => {}
        }
    }

    /// Whether the plan could have a photo besides those shown: one in another folder, or one whose mark
    /// hasn't been read.
    fn more_marked(&mut self) -> bool {
        let (Some(scan), Some(selected)) = (&self.scan, &self.selected) else {
            return false;
        };
        let from = (self.marks.version(), self.built_at);
        if let Some((last, more)) = self.more_marked
            && last == from
        {
            return more;
        }
        let scanned = scan.scanned();
        // A scan that failed is done, though it never listed the folders.
        let listing = !(scanned.is_listed() || scanned.is_done());
        let more = listing
            || (scanned.tree()).is_some_and(|tree| {
                may_have_more(tree, (selected, &self.export_folder.1), &self.marks)
            });
        self.more_marked = Some((from, more));
        more
    }

    /// The Show section.
    fn filters(&mut self, ui: &mut egui::Ui) {
        let picked = filter_list::show(ui, self.show.choices(), self.show.filter());
        if let Some(filter) = picked {
            self.act_on_later_keys(ui.ctx());
            self.pick_filter(filter);
            // Draw this frame again, so the bars drawn before this name the new filter.
            ui.ctx().request_discard("a filter was picked");
        }
    }

    /// The browser view, in the strip layout or the grid (D-13).
    fn browser(&mut self, ui: &mut egui::Ui) {
        // Kept for every layout, so ↑/↓ pressed with the G that opens the grid move a whole row.
        self.columns = browse::columns(ui.available_width(), GRID_CELL_WIDTH);
        // Read here, once this frame's width is known, so a ↓ pressed while the window resizes
        // moves by the new row. The panels drawn before this are drawn again to match.
        if self.keys(&ui.ctx().clone()) {
            ui.ctx().request_discard("a key acted");
        }
        // Enter opened full view, which draws in the frame's next pass.
        if self.full_view {
            return;
        }
        let Some(scan) = &self.scan else {
            self.start_page(ui);
            return;
        };
        let scanned = scan.scanned();
        if let Some(e) = scanned.error() {
            let path = self.root.as_deref().unwrap_or(Path::new(""));
            self.warning_page(ui, format!("Can't open {}: {e}", path.display()));
            return;
        }
        if let Some(e) = self.selected_folder().and_then(Folder::error)
            && !self.is_folder_gone()
        {
            let path = self.selected.as_deref().unwrap_or(Path::new(""));
            self.warning_page(ui, format!("Can't read {}: {e}", path.display()));
            return;
        }
        if self.rows.is_empty() {
            let text = if !scanned.is_listed() {
                "Listing folders…".to_owned()
            } else if self.is_folder_gone() {
                FOLDER_GONE.to_owned()
            } else {
                let why = self.show.why_empty();
                why.unwrap_or_else(|| "No photos in this folder.".to_owned())
            };
            in_the_middle(ui, text);
            return;
        }
        if self.edit_view(ui) {
            return;
        }
        if self.layout == Layout::Grid {
            self.grid(ui);
            return;
        }
        // The current photo's picture, with a strip of thumbnails under it.
        let space = ui.available_rect_before_wrap();
        let strip_height = cell_height(ui, STRIP_BOX.y) + ui.spacing().scroll.allocated_width();
        // Kept inside the space, so a short window squeezes the picture to nothing first.
        let strip = space.with_min_y((space.bottom() - strip_height).max(space.top()));
        let picture =
            space.with_max_y((strip.top() - ui.spacing().item_spacing.y).max(space.top()));
        self.pictures(ui, picture);
        // To the panel's edges, past its margin.
        let film = ui.clip_rect().with_min_y(picture.bottom());
        ui.painter().rect_filled(film, 0.0, look::FILM);
        ui.scope_builder(egui::UiBuilder::new().max_rect(strip), |ui| self.strip(ui));
    }

    /// What a window with no folder shows: a button in its middle that opens one (D-77), and where the
    /// window takes drops, a line under it that says so.
    fn start_page(&mut self, ui: &mut egui::Ui) {
        let space = ui.available_rect_before_wrap();
        ui.spacing_mut().button_padding.x = START_PADDING;
        let width = look::button_width(ui, look::bold_text(OPEN_FOLDER));
        let button = egui::Rect::from_center_size(space.center(), egui::vec2(width, START_HEIGHT));
        let button = button.round_ui();
        let clicked = ui.put(button, look::finish_button(OPEN_FOLDER)).clicked();
        if self.takes_drops {
            let line = space.with_min_y(button.bottom() + START_GAP);
            ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| {
                ui.vertical_centered(|ui| ui.weak(DROP_LINE));
            });
        }
        if clicked {
            self.pick_folder(ui.ctx());
            // Draw this frame again, so the button doesn't show for a frame once a folder is open.
            ui.ctx().request_discard("a folder may be open now");
        }
    }

    /// The browser view's picture in `rect`, or both in side by side.
    fn pictures(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        if self.compare.is_some() {
            self.compare_view(ui, rect);
        } else {
            self.picture(ui, rect);
        }
    }

    /// The current photo's picture, fit to `rect`. The thumbnail stands in while it loads. It never
    /// shows clipped highlights: it's shrunk and compressed again, so it clips in other places.
    fn picture(&mut self, ui: &mut egui::Ui, rect: egui::Rect) {
        // Too small to show anything, as in a window squeezed short or narrow.
        if self.current_row().is_none() || rect.width() < 1.0 || rect.height() < 1.0 {
            self.drawn = self.current.key().map(Path::to_path_buf);
            return;
        }
        self.want_near(rect, ui.ctx().pixels_per_point());
        let Some((index, row)) = (self.current.index()).and_then(|i| Some((i, self.rows.get(i)?)))
        else {
            return;
        };
        let shown = picture_of(&self.picture, self.changing(), &row.key, &row.photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| row.key.clone());
        let label = shown.label(&row.name);
        // Not `Sense::click()`, which takes keyboard focus too.
        let response = ui.allocate_rect(rect, egui::Sense::CLICK);
        self.menu.open_on(&response, &row.photo);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        match shown {
            Shown::Ready(texture) => {
                let ppp = ui.ctx().pixels_per_point();
                let fitted = Zoom::default().rect(texture.resolution_vec2(), rect, ppp);
                texture.paint(ui.painter(), fitted, self.show_clipped);
                self.crop_outline(ui, index, rect, fitted);
                self.focus_square(ui, index, rect, fitted);
            }
            Shown::Loading => {
                if let Thumb::Ready(texture) = self.thumbs.get(&row.key) {
                    paint_fitted(ui, texture, rect, egui::Color32::WHITE);
                }
            }
            Shown::Failed => look::warn_in(ui, rect, &label),
        }
        self.overlay(ui, rect);
        self.flash.show(ui, rect);
    }

    /// Where the camera focused on the photo at `index`, as parts of the width and height of its picture.
    /// None until both its details and its picture have loaded, and when there's no focus point.
    fn focus_point(&self, index: usize) -> Option<egui::Vec2> {
        let key = &self.rows.get(index)?.key;
        let stored = self.details.get(key)?.focus?;
        let upright = orient_point(stored, self.picture.orientation(key)?);
        Some(upright.map(|part| part as f32).into())
    }

    /// Whether the current photo is known to have no focus point, rather than still loading.
    fn has_no_focus_point(&self) -> bool {
        self.current_row().is_none_or(|Row { key, .. }| {
            let focus = self.details.get(key).and_then(|details| details.focus);
            !self.changed.contains(key) && self.details.is_done(key) && focus.is_none()
        })
    }

    /// Whether the current photo turned or changed, and its picture or details are still the ones from
    /// before.
    pub fn is_outdated(&self) -> bool {
        self.current.key().is_some_and(|key| {
            self.changed.contains(key)
                || self.marks.is_turning(key)
                || self.picture.is_outdated(key)
                || !self.details.is_done(key)
        })
    }

    /// The size of the current photo at 100%, or until that's known, of its loaded picture. None when
    /// there's no picture to zoom.
    fn picture_size(&self) -> Option<egui::Vec2> {
        self.size_of(&self.current_row()?.key)
    }

    /// The same, for the photo with this `key`.
    fn size_of(&self, key: &Path) -> Option<egui::Vec2> {
        if let Some((w, h)) = self.picture.full(key) {
            return Some(egui::vec2(w as f32, h as f32));
        }
        match self.picture.get(key) {
            Shown::Ready(texture) => Some(texture.resolution_vec2()),
            _ => None,
        }
    }

    /// Whether the picture is zoomed, or will be once it's laid out. A photo with no size stays as it is.
    fn zoomed(&self) -> bool {
        !self.zoom.is_fit() || self.zoom_key && self.can_zoom()
    }

    /// Whether there's a picture to zoom, on either side in side by side.
    fn can_zoom(&self) -> bool {
        let other = self.beside().and_then(|i| self.rows.get(i));
        self.picture_size().is_some() || other.is_some_and(|row| self.size_of(&row.key).is_some())
    }

    /// Back to fit.
    fn fit(&mut self) {
        self.zoom.fit();
        self.zoom_key = false;
    }

    /// A small square where the camera focused, on the picture of the photo at `index`, unless it's turned
    /// off (D-98). The picture is drawn in `picture`, and shows in `space`.
    fn focus_square(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        space: egui::Rect,
        picture: egui::Rect,
    ) {
        if let Some(at) = self.focus_point(index).filter(|_| self.show_focus) {
            focus::show(ui, space, picture.lerp_inside(at));
        }
    }

    /// The outline of the saved crop of the photo at `index`, while the shot details show. The picture is
    /// drawn in `picture`, and shows in `space`. A tilted crop has none, since Cerno doesn't apply it
    /// (D-184).
    fn crop_outline(
        &self,
        ui: &mut egui::Ui,
        index: usize,
        space: egui::Rect,
        picture: egui::Rect,
    ) {
        let Some(row) = self.rows.get(index).filter(|_| self.show_details) else {
            return;
        };
        let crop = self.marks.applied_crop(&row.key);
        // The way the picture on screen is turned, so the two match while a turn is on its way.
        if let (Some(crop), Some(orientation)) = (crop, self.picture.orientation(&row.key)) {
            crop::show(ui, space, picture, crop.upright(orientation));
        }
    }

    /// The current photo and its recipe settings, for Settings to list. Details from before the photo
    /// changed don't count.
    fn photo_recipe(&self) -> Option<CurrentPhoto> {
        let row = self.current_row()?;
        let recipe = if self.changed.contains(&row.key) || !self.details.is_done(&row.key) {
            PhotoRecipe::Loading
        } else {
            let details = self.details.get(&row.key);
            let recipe = details.and_then(|details| details.recipe.clone());
            recipe.map_or(PhotoRecipe::None, |recipe| PhotoRecipe::Read(recipe.into()))
        };
        Some(CurrentPhoto {
            name: row.name.clone(),
            recipe,
        })
    }

    /// The current photo's shot details, over the bottom of its picture in `space`, unless I has turned
    /// them off. Full view has no status bar, so the photo's mark and its place in the view are there
    /// too.
    fn overlay(&self, ui: &mut egui::Ui, space: egui::Rect) {
        let Some(row) = self.current_row().filter(|_| self.show_details) else {
            return;
        };
        let settings = &self.settings.in_use;
        let details = self.details.get(&row.key);
        let texts = list::overlay(row, details, settings);
        let mark = (self.marks.get(&row.key)).filter(|_| self.full_view);
        let tag = mark.map(|mark| Tag::new(mark, &settings.targets));
        let place = (self.full_view.then(|| self.place()).flatten()).map(|text| overlay::Place {
            text,
            longest: self.longest_place(),
        });
        overlay::show(ui, space, &texts, tag, place);
    }

    /// While an export runs in full view, a bar under the picture with its count and Stop, which the
    /// status bar holds outside full view. It covers none of the picture (D-158).
    fn export_bar(&mut self, ui: &mut egui::Ui) {
        let Some(progress) = self.export.progress() else {
            return;
        };
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        let stop = egui::Panel::bottom("export").show(ui, |ui| {
            ui.with_layout(from_right, |ui| export_part(ui, progress))
                .inner
        });
        if stop.inner {
            self.export.stop();
        }
    }

    /// Full view: the current photo alone, filling the window, fit or zoomed.
    fn full_view(&mut self, ui: &mut egui::Ui) {
        if self.keys(&ui.ctx().clone()) {
            ui.ctx().request_discard("a key acted");
        }
        if !self.full_view {
            return;
        }
        if self.edit_view(ui) {
            return;
        }
        let space = ui.max_rect();
        if self.compare.is_some() {
            self.compare_view(ui, space);
            // No button to leave with, since it would cover a photo (D-113).
            self.exit_hovered = false;
            self.fade_with_pointer(ui, space);
            return;
        }
        let Some((index, row)) = (self.current.index()).and_then(|i| Some((i, self.rows.get(i)?)))
        else {
            let text = if self.is_folder_gone() {
                FOLDER_GONE.to_owned()
            } else {
                let why = self.show.why_empty();
                why.unwrap_or_else(|| "No photo to show.".to_owned())
            };
            ui.scope_builder(egui::UiBuilder::new().max_rect(space), |ui| {
                in_the_middle(ui, text);
            });
            if self.exit_button(ui, space) {
                self.leave_full_view(ui);
            }
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        let ppp = ui.ctx().pixels_per_point();
        let response = ui.interact(
            space,
            ui.make_persistent_id("full view"),
            egui::Sense::click_and_drag(),
        );
        self.menu.open_on(&response, &photo);
        // The middle button pans in every mode, and the left one wherever it doesn't do something else
        // (D-36).
        let buttons = [egui::PointerButton::Primary, egui::PointerButton::Middle];
        let size = self.zoom_with(ui, &response, space, &buttons);
        // At fit, a click on the left or right quarter steps to the previous or next photo, and a
        // double-click in the middle leaves full view. Zoomed, the left button only pans.
        let across = response
            .interact_pointer_pos()
            .map(|at| (at.x - space.left()) / space.width());
        let since = ui.input(|i| i.time) - self.opened_at;
        let clickable = self.zoom.is_fit() && since >= double_click_delay(ui);
        if response.clicked() && clickable {
            let step = match across {
                Some(x) if x < 0.25 => Some(Move::Previous),
                Some(x) if x > 0.75 => Some(Move::Next),
                _ => None,
            };
            if let Some(step) = step {
                self.act_on_later_keys(ui.ctx());
                self.current.go(&self.rows, step, 1, self.other());
                ui.ctx().request_discard("a click stepped to another photo");
                return;
            }
        }
        if response.double_clicked()
            && clickable
            && across.is_some_and(|x| (0.25..=0.75).contains(&x))
        {
            self.leave_full_view(ui);
            return;
        }
        let rect = size.map_or(space, |size| self.zoom.rect(size, space, ppp));
        // Too small to show anything, as in a window squeezed short or narrow.
        let room = space.size().min_elem().min(rect.size().max_elem()) * ppp >= 1.0;
        if room {
            self.want_near(space, ppp);
        }
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!room || !matches!(shown, Shown::Loading)).then(|| key.clone());
        let label = shown.label(&name);
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        // While the picture loads, the thumbnail shows at fit.
        let zoomed_to = (self.zoom.scale()).filter(|_| matches!(shown, Shown::Ready(_)));
        let painter = ui.painter().with_clip_rect(space);
        match shown {
            Shown::Ready(texture) => {
                texture.paint(&painter, rect, self.show_clipped);
                self.crop_outline(ui, index, space, rect);
                self.focus_square(ui, index, space, rect);
            }
            Shown::Loading => {
                self.stand_in(ui, &key, &photo, rect);
            }
            Shown::Failed => look::warn_in(ui, space, &label),
        }
        self.overlay(ui, space);
        if let Some(scale) = zoomed_to {
            zoom_level::show(ui, space, scale);
        }
        self.flash.show(ui, space);
        // Last, so it's drawn over the picture, and a click on it goes to it.
        if self.exit_button(ui, space) {
            self.leave_full_view(ui);
        }
    }

    /// Draws the photo's thumbnail at fit in `rect`, while its picture loads.
    fn stand_in(&mut self, ui: &egui::Ui, key: &Path, photo: &Photo, rect: egui::Rect) {
        // Asked for here too, since a photo stepped to in full view may never have been on screen in the
        // browser.
        self.thumbs.want(std::iter::once((key, photo)));
        if let Thumb::Ready(texture) = self.thumbs.get(key) {
            paint_fitted(ui, texture, rect, egui::Color32::WHITE);
        }
    }

    /// Zooms the picture in `space` with Z, the mouse wheel and a pinch, and pans it with a drag of one of
    /// these `buttons`. `response` is that of the space. Gives the photo's size at 100%, when there's a
    /// picture to zoom.
    fn zoom_with(
        &mut self,
        ui: &egui::Ui,
        response: &egui::Response,
        space: egui::Rect,
        buttons: &[egui::PointerButton],
    ) -> Option<egui::Vec2> {
        // Z zooms the photo shown now, or none, so it can't wait and zoom the next.
        let zoom_key = std::mem::take(&mut self.zoom_key);
        let size = self.picture_size()?;
        let ppp = ui.ctx().pixels_per_point();
        let pointer = response.hover_pos().unwrap_or(space.center());
        if zoom_key {
            self.zoom.toggle(size, space, ppp, pointer);
        }
        let hand = hand_on(ui, response, buttons);
        self.zoom.pan(hand.pan, size, space, ppp);
        if hand.zoom != 1.0 {
            self.zoom.scroll(hand.zoom, size, space, ppp, pointer);
        }
        Some(size)
    }

    /// Crop mode, in the browser view and in full view: the whole photo with the crop's box, and the crop
    /// bar under it, in place of the strip or the grid (D-113). Nothing else is drawn over the photo.
    fn crop_view(&mut self, ui: &mut egui::Ui) {
        // To the panel's edges, past its margin.
        let (view, around_bar, bar) = crop_mode::split(ui, ui.clip_rect());
        let space = view.shrink(crop_mode::AROUND.min(view.size().min_elem() / 2.0));
        let Some(row) = self.current_row() else {
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        // Not `Sense::click_and_drag()`, which takes keyboard focus too.
        let sense = egui::Sense::CLICK | egui::Sense::DRAG;
        let response = ui.interact(view, ui.make_persistent_id("crop view"), sense);
        self.menu.open_on(&response, &photo);
        let size = self.zoom_with(ui, &response, space, &[egui::PointerButton::Middle]);
        let ppp = ui.ctx().pixels_per_point();
        let rect = size.map_or(space, |size| self.zoom.rect(size, space, ppp));
        // Too small to show anything, as in a window squeezed short or narrow.
        if space.size().min_elem() * ppp >= 1.0 {
            self.want_near(space, ppp);
        }
        let saved = self.marks.applied_crop(&key);
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| key.clone());
        let is_ready = matches!(shown, Shown::Ready(_));
        let label = match shown {
            Shown::Ready(_) => format!("Picture of {name}"),
            _ => format!("Loading the picture of {name}"),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        match shown {
            Shown::Ready(texture) => {
                let painter = ui.painter().with_clip_rect(view);
                texture.paint(&painter, rect, false);
            }
            // A picture that failed ends crop mode in the next frame (`check_crop_mode`).
            Shown::Loading | Shown::Failed => {
                self.stand_in(ui, &key, &photo, space);
            }
        }
        let shape = self.picture.shape(&key).filter(|_| is_ready);
        let darkness = self.settings.in_use.crop_darkness;
        let zoom = self.zoom.scale().filter(|_| is_ready);
        let Some(mode) = &mut self.crop_mode else {
            return;
        };
        mode.bar_at = Some(around_bar.y_range());
        if let Some(shape) = shape {
            mode.lay_out(shape, saved);
            mode.drag(ui, &response, rect);
            mode.show(ui, view, rect, darkness);
        }
        ui.painter()
            .rect_filled(around_bar, 0.0, ui.visuals().panel_fill);
        let area = egui::ScrollArea::vertical().id_salt("crop bar");
        let bar = egui::UiBuilder::new().max_rect(bar);
        let pressed = ui.scope_builder(bar, |ui| {
            area.show(ui, |ui| mode.bar(ui, self.marks.crop(&key), zoom))
                .inner
        });
        if let Some(pressed) = pressed.inner {
            self.act(Act::CropBar(pressed), &ui.ctx().clone());
            ui.ctx()
                .request_discard("a button in the crop bar was clicked");
        }
    }

    /// Starts crop mode on the current photo, or in it, goes on to the next kind of crop. A photo that
    /// can't be cropped gets a message that says why. So does one with a tilted crop, which Cerno leaves
    /// as it is (D-184).
    fn crop_key(&mut self, ctx: &egui::Context) {
        if let Some(mode) = &mut self.crop_mode {
            mode.step();
            // To see where the new box is.
            self.fit();
            return;
        }
        let Some(index) = self.row_to_edit("cropped", "crop") else {
            return;
        };
        let row = &self.rows[index];
        if self.marks.crop(&row.key) == Some(SavedCrop::Tilted) {
            return self.notice.warn(tilted_crop(&row.photo));
        }
        self.crop_mode = Some(CropMode::new(&row.key));
        self.started_editing(index, ctx);
    }

    /// The index of the current photo, for a mode to open on it. None when the mode can't, with a message that
    /// says why: the photo can't be `done`, or Cerno can't `edit` it, such as "cropped" and "crop".
    fn row_to_edit(&mut self, done: &str, edit: &str) -> Option<usize> {
        let index = self.current.index()?;
        let row = self.rows.get(index)?;
        if !row.can_be_marked() {
            self.refuse(index, done);
            return None;
        }
        // Read now if it hasn't been, so what's saved shows.
        self.marks.read_now(row);
        // Read once more for the reason it can't be.
        if let Some(Err(_)) = self.marks.known(&row.key)
            && let Err(error) = self.marks.read_again(row)
        {
            let name = row.photo.base().to_string_lossy();
            self.notice.warn(format!("Can't {edit} {name}: {error}"));
            return None;
        }
        self.can_go_on(edit).then_some(index)
    }

    /// Readies the window for the mode that has opened on the photo at `index`.
    fn started_editing(&mut self, index: usize, ctx: &egui::Context) {
        self.fit();
        // It stays current, even as a scan brings in photos before it.
        self.current.pick(&self.rows, index);
        // Enter saves, unless the user moves the focus to a button of the bar.
        give_up_focus(ctx);
    }

    /// Whether the mode on the current photo can go on. It can't when the picture failed, and a message says
    /// so, since Cerno can't `edit` the photo then.
    fn can_go_on(&mut self, edit: &str) -> bool {
        let Some(row) = self.current_row().filter(|row| row.can_be_marked()) else {
            return false;
        };
        let has_failed = matches!(self.picture.get(&row.key), Shown::Failed);
        if has_failed && !self.changed.contains(&row.key) {
            let name = row.photo.base().to_string_lossy();
            let text = format!("Can't {edit} {name}: its picture can't be shown.");
            self.notice.warn(text);
            return false;
        }
        true
    }

    /// Does what a button of the crop bar does.
    fn crop_bar(&mut self, pressed: BarButton, ctx: &egui::Context) {
        let Some(row) = self.current.index().and_then(|i| self.rows.get(i)) else {
            return;
        };
        // A filter picked in this frame can have changed the current photo already.
        let Some(mode) = (self.crop_mode.as_mut()).filter(|mode| mode.is_on(&row.key)) else {
            return;
        };
        let crop = self.marks.crop(&row.key);
        let saved = crop.and_then(SavedCrop::applied);
        let is_removable = crop.is_some_and(SavedCrop::is_removable);
        match pressed {
            BarButton::Kind(kind) => {
                mode.pick(kind);
                return self.fit();
            }
            BarButton::Save => {
                match mode.to_save(saved) {
                    None => return self.notice.say("The picture is still loading."),
                    Some(ToSave::NoBox) => self.notice.say("No crop drawn."),
                    Some(ToSave::Same) => self.notice.say("The crop hasn't changed."),
                    Some(ToSave::Whole) if is_removable => self.marks.set_crop(row, None),
                    Some(ToSave::Whole) => {
                        self.notice
                            .say("No crop saved, since the whole photo is in it.");
                    }
                    // `poll_marks` says when it's saved.
                    Some(ToSave::Crop(crop)) => self.marks.set_crop(row, Some(crop)),
                }
            }
            BarButton::Cancel => {}
            // Its button isn't there.
            BarButton::Remove if !is_removable => return,
            BarButton::Remove => self.marks.set_crop(row, None),
        }
        self.leave_crop_mode(ctx);
    }

    fn leave_crop_mode(&mut self, ctx: &egui::Context) {
        self.crop_mode = None;
        self.fit();
        // In full view, the way out shows at first.
        self.moved_at = ctx.input(|i| i.time);
    }

    /// Ends crop mode when its photo isn't the current one any more, turns out to have no picture, or gets a
    /// tilted crop from another app. The changes made in it are dropped, as with Cancel. Otherwise the box
    /// takes in the crop that's saved now.
    fn check_crop_mode(&mut self, ctx: &egui::Context) {
        let Some(mode) = &self.crop_mode else {
            return;
        };
        let is_on = self.current_row().is_some_and(|row| mode.is_on(&row.key));
        let can_go_on = is_on && self.can_go_on("crop");
        let Some(row) = self.current_row().filter(|_| can_go_on) else {
            return self.leave_crop_mode(ctx);
        };
        if self.marks.crop(&row.key) == Some(SavedCrop::Tilted) {
            let text = tilted_crop(&row.photo);
            self.notice.warn(text);
            return self.leave_crop_mode(ctx);
        }
        let saved = self.marks.applied_crop(&row.key);
        if let Some(mode) = &mut self.crop_mode {
            mode.take_saved(saved);
        }
    }

    /// Border mode, in the browser view and in full view: the photo inside its border as export makes it, and
    /// the border bar under it, in place of the strip or the grid (D-113). Nothing else is drawn over the
    /// photo.
    fn border_view(&mut self, ui: &mut egui::Ui) {
        let Some(row) = self.current_row() else {
            return;
        };
        let (key, photo, name) = (row.key.clone(), row.photo.clone(), row.name.clone());
        let photos = self.to_border().count();
        let Some(mode) = &self.border_mode else {
            return;
        };
        // To the panel's edges, past its margin.
        let (view, around_bar, bar) = mode.split(ui, ui.clip_rect(), photos);
        let space = view.shrink(border_mode::AROUND.min(view.size().min_elem() / 2.0));
        // The photo and its border together, for the size that the picture is loaded in.
        let photo_long = mode.preview.photo_long();
        let border = mode.border();
        let response = ui.interact(
            view,
            ui.make_persistent_id("border view"),
            egui::Sense::CLICK,
        );
        self.menu.open_on(&response, &photo);
        let ppp = ui.ctx().pixels_per_point();
        let has_room = space.size().min_elem() * ppp >= 1.0;
        let crop = self.marks.applied_crop(&key);
        let shape = self.picture.shape(&key);
        let kept = shape.map(|shape| crop_mode::kept(crop, shape));
        if has_room {
            let scale = (photo_long.zip(kept))
                .map(|(long, (size, _))| long as f32 / size.0.max(size.1) as f32)
                .map(|scale| {
                    let full = shape.map_or(0, |((width, height), _)| width.max(height));
                    let preview = self.picture.preview(&key);
                    stepped(scale, preview.map(|preview| preview as f32 / full as f32))
                });
            self.want_near_with(space, ppp, scale);
        }
        // Not until its details are there, or the border would show without its text first.
        let words = self.details.is_done(&key).then(|| {
            let choices = WordChoices::from_settings(&self.settings.in_use);
            let details = self.details.get(&key).cloned().unwrap_or_default();
            let name = photo.base().to_string_lossy();
            BorderWords::new(border.text, &details, &name, &choices)
        });
        let shown = picture_of(&self.picture, self.changing(), &key, &photo);
        self.drawn = (!matches!(shown, Shown::Loading)).then(|| key.clone());
        let label = match shown {
            Shown::Ready(_) => format!("Picture of {name}"),
            _ => format!("Loading the picture of {name}"),
        };
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
        let Some(mode) = &mut self.border_mode else {
            return;
        };
        match (shown, kept) {
            (Shown::Ready(texture), Some((size, part))) if has_room => {
                if let Some(words) = words {
                    let wanted = border_preview::Wanted {
                        border,
                        words,
                        photo: size,
                        within: [space.width(), space.height()].map(|side| (side * ppp) as u32),
                    };
                    mode.preview.update(ui.ctx(), &wanted);
                }
                let painter = ui.painter().with_clip_rect(view);
                if let Some(whole) = mode.preview.show(&painter, space, &texture, part)
                    && let Some((width, height)) = mode.preview.full()
                {
                    let id = ui.make_persistent_id("photo and border");
                    let whole = ui.interact(whole, id, egui::Sense::hover());
                    let label = format!("Photo and border, {width} × {height} pixels");
                    whole
                        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &label));
                } else {
                    let size = egui::vec2(size.0 as f32, size.1 as f32);
                    texture.paint_part(&painter, self.zoom.rect(size, space, ppp), part);
                }
            }
            // A picture that failed ends border mode in the next frame (`check_border_mode`).
            _ => self.stand_in(ui, &key, &photo, space),
        }
        let has_saved = self.marks.border(&key).is_some();
        let Some(mode) = &mut self.border_mode else {
            return;
        };
        mode.bar_at = Some(around_bar.y_range());
        ui.painter()
            .rect_filled(around_bar, 0.0, ui.visuals().panel_fill);
        let bar = egui::UiBuilder::new().max_rect(bar);
        let pressed = ui.scope_builder(bar, |ui| mode.bar(ui, has_saved, photos));
        if let Some(pressed) = self.after_bar.take().or(pressed.inner) {
            self.act(Act::BorderBar(pressed), &ui.ctx().clone());
            ui.ctx()
                .request_discard("a button in the border bar was clicked");
        }
    }

    /// The photos that Save gives the border in border mode: the current one, which shows it, and the
    /// selected ones (D-57). Those that can't have one are left out.
    fn to_border(&self) -> impl Iterator<Item = &Row> {
        let current = self.current.index();
        let is_in = move |i, row: &Row| Some(i) == current || self.selection.contains(&row.key);
        let rows = self.rows.iter().enumerate();
        // Most often there's no selection to look through all the photos for.
        let (skip, take) = match current {
            Some(i) if self.selection.is_empty() => (i, 1),
            _ => (0, usize::MAX),
        };
        rows.skip(skip)
            .take(take)
            .filter(move |(i, row)| is_in(*i, row) && row.can_be_marked())
            .map(|(_, row)| row)
    }

    /// Starts border mode on the current photo, or leaves it as Cancel does. A photo that can't have a border
    /// gets a message that says why.
    fn border_key(&mut self, ctx: &egui::Context) {
        if self.border_mode.is_some() {
            return self.leave_border_mode(ctx);
        }
        let Some(index) = self.row_to_edit("given a border", "add a border to") else {
            return;
        };
        let row = &self.rows[index];
        let saved = self.marks.border(&row.key);
        let new = self.last_border.unwrap_or_default();
        self.border_mode = Some(BorderMode::new(&row.key, saved, new));
        self.started_editing(index, ctx);
    }

    /// Does what a button at the end of the border bar does.
    fn border_bar(&mut self, pressed: border_mode::BarButton, ctx: &egui::Context) {
        let Some(row) = self.current.index().and_then(|i| self.rows.get(i)) else {
            return;
        };
        // A filter picked in this frame can have changed the current photo already.
        let Some(mode) = (self.border_mode.as_ref()).filter(|mode| mode.is_on(&row.key)) else {
            return;
        };
        let saved = self.marks.border(&row.key);
        match pressed {
            border_mode::BarButton::Save => {
                let border = mode.border();
                let rows: Vec<_> = self.to_border().cloned().collect();
                let selected = self.selection.len();
                let has_current = self.selection.contains(&row.key);
                let left_out = (selected + usize::from(!has_current)) - rows.len();
                if rows.len() == 1 && saved == Some(border) {
                    let text = "The border hasn't changed.".to_owned();
                    self.notice
                        .say(text + &Given::Border(None).left_out(left_out));
                } else {
                    self.last_border = Some(border);
                    // `poll_marks` says when it's saved.
                    self.marks.set_borders(&rows, Some(border), left_out);
                }
            }
            border_mode::BarButton::Cancel => {}
            // Its button isn't there.
            border_mode::BarButton::Remove if saved.is_none() => return,
            border_mode::BarButton::Remove => self.marks.set_borders([row], None, 0),
        }
        self.leave_border_mode(ctx);
    }

    fn leave_border_mode(&mut self, ctx: &egui::Context) {
        self.border_mode = None;
        // In full view, the way out shows at first.
        self.moved_at = ctx.input(|i| i.time);
    }

    /// Ends border mode when its photo isn't the current one any more or turns out to have no picture. The
    /// changes made in it are dropped, as with Cancel. Otherwise the mode takes in the border that's saved now.
    fn check_border_mode(&mut self, ctx: &egui::Context) {
        let Some(mode) = &self.border_mode else {
            return;
        };
        let is_on = self.current_row().is_some_and(|row| mode.is_on(&row.key));
        let can_go_on = is_on && self.can_go_on("add a border to");
        let Some(row) = self.current_row().filter(|_| can_go_on) else {
            return self.leave_border_mode(ctx);
        };
        let saved = self.marks.border(&row.key);
        if let Some(mode) = &mut self.border_mode {
            mode.take_saved(saved);
        }
    }

    /// Asks for the picture of the current photo, shown in `space`, and of those that may show
    /// next. When it's zoomed, the one on each side loads at the same zoom. The others load at fit (D-107).
    /// In side by side, the other side's photo comes right after the current one.
    fn want_near(&mut self, space: egui::Rect, ppp: f32) {
        self.want_near_with(space, ppp, None);
    }

    /// Does what `want_near` does, with the current photo at `scale` of 100% when that's given.
    fn want_near_with(&mut self, space: egui::Rect, ppp: f32, scale: Option<f32>) {
        // In pixels, not points, so the picture is sharp on a high-density screen.
        let fit = Size {
            within: [space.width(), space.height()].map(|side| (side * ppp).ceil() as u32),
            scale: 1.0,
        };
        // Zoomed past 100%, no bigger than at 100%, which is all the detail there is.
        let at_scale = |scale: f32| Size {
            within: [u32::MAX; 2],
            scale: scale.min(1.0),
        };
        let other = self.other();
        // The other one stays loaded while a mode shows the current photo alone.
        let beside = self.beside();
        let zoomed = |key| {
            // Side by side, a photo that fits larger than the zoom shows at fit.
            let size = beside.and_then(|_| self.size_of(key));
            let scale = size.map_or(self.zoom.scale(), |size| {
                self.zoom.scale_in(size, space, ppp)
            });
            scale.map_or(fit, at_scale)
        };
        let near = self.current.near(self.rows.len(), other);
        let mut near: Vec<_> = near
            .map(|(i, steps)| {
                let Row { key, photo, .. } = &self.rows[i];
                let size = match steps {
                    // The current photo loads at fit first, since that shows soonest.
                    0 if self.picture.full(key).is_none() => fit,
                    0 => scale.map_or_else(|| zoomed(key), at_scale),
                    1 => zoomed(key),
                    _ => fit,
                };
                Wanted { key, photo, size }
            })
            .collect();
        if let Some(Row { key, photo, .. }) = other.and_then(|i| self.rows.get(i)) {
            let size = match beside {
                Some(_) if self.picture.full(key).is_some() => zoomed(key),
                _ => fit,
            };
            near.insert(near.len().min(1), Wanted { key, photo, size });
        }
        self.picture.want(&near, 1 + usize::from(beside.is_some()));
    }

    /// Back to the browser view, which scrolls to the photo full view was on.
    fn leave_full_view(&mut self, ui: &egui::Ui) {
        self.act_on_later_keys(ui.ctx());
        self.full_view = false;
        self.zoom.fit();
        self.reveal = true;
        ui.ctx().request_discard("full view closed");
    }

    /// Full view's "Exit full view" button, in its top left corner. It fades out with the
    /// pointer two seconds after the mouse last moved, and stays while the pointer is on it
    /// (D-62). Gives whether it was clicked.
    fn exit_button(&mut self, ui: &mut egui::Ui, space: egui::Rect) -> bool {
        let opacity = self.fade_with_pointer(ui, space);
        self.exit_hovered = false;
        if opacity <= 0.0 {
            return false;
        }
        let corner =
            egui::Rect::from_min_size(space.min, egui::vec2(space.width(), 40.0)).shrink(8.0);
        let button = ui
            .scope_builder(egui::UiBuilder::new().max_rect(corner), |ui| {
                ui.set_opacity(opacity);
                ui.button("Exit full view")
            })
            .inner;
        self.exit_hovered = button.hovered();
        button.clicked()
    }

    /// Hides the pointer over full view's `space` two seconds after the mouse last moved (D-62). Gives how
    /// much of the button that goes with it shows, from 0 to 1.
    fn fade_with_pointer(&mut self, ui: &egui::Ui, space: egui::Rect) -> f32 {
        let now = ui.input(|i| i.time);
        // A move counts by its event: the pointer's delta stays zero for the first move after
        // the pointer comes into the window, since there is no earlier position.
        let moved = ui.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::PointerMoved(_)))
                || i.pointer.any_pressed()
                || i.smooth_scroll_delta != egui::Vec2::ZERO
                || i.zoom_delta() != 1.0
        });
        // The pointer resting on the button keeps it, though nothing moves.
        if moved || self.exit_hovered {
            self.moved_at = now;
        }
        let shown = now - self.moved_at < HIDE_AFTER;
        let opacity =
            ui.ctx()
                .animate_bool_with_time(ui.make_persistent_id("exit shown"), shown, 0.25);
        if opacity <= 0.0 {
            // A dialog, over full view, needs the pointer, and so does the export's bar under the
            // picture (D-158).
            let pointer = ui.input(|i| i.pointer.hover_pos());
            let under = pointer.is_some_and(|at| !space.contains(at));
            if !self.dialog_open() && !under {
                ui.ctx().set_cursor_icon(egui::CursorIcon::None);
            }
        } else if !self.exit_hovered && shown {
            // Wakes to hide them, if nothing else does first.
            ui.ctx()
                .request_repaint_after_secs((HIDE_AFTER - (now - self.moved_at)) as f32);
        }
        opacity
    }

    /// The strip of thumbnails, one for each photo in view. Only those on screen are drawn and
    /// loaded (D-33). A key that moves the current photo scrolls it into view.
    fn strip(&mut self, ui: &mut egui::Ui) {
        let cell = egui::vec2(
            STRIP_BOX.x + 2.0 * CELL_MARGIN,
            cell_height(ui, STRIP_BOX.y),
        );
        let reveal = std::mem::take(&mut self.reveal);
        let jump = std::mem::take(&mut self.jump);
        let mut picked = None;
        let (current, other) = (self.current.index(), self.other());
        let (rows, thumbs, marks) = (&self.rows, &mut self.thumbs, &self.marks);
        let changing = Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        };
        let bursts = &self.bursts;
        let settings = &self.settings.in_use;
        let selection = &self.selection;
        let in_view = &mut self.in_view;
        // The mouse wheel scrolls the strip sideways, without Shift.
        ui.style_mut().always_scroll_the_only_direction = true;
        let salt = "strip";
        start_afresh(ui, salt, self.picks);
        let mut area = egui::ScrollArea::horizontal()
            .id_salt(salt)
            .auto_shrink(false);
        if jump && let Some(i) = current {
            forget_scroll(ui, salt);
            let whole = cell.x * rows.len() as f32;
            let offset = centred(i as f32 * cell.x, cell.x, ui.available_width(), whole);
            area = area.horizontal_scroll_offset(offset);
        }
        area.show_viewport(ui, |ui, viewport| {
            ui.set_width(cell.x * rows.len() as f32);
            ui.set_height(cell.y);
            let origin = ui.max_rect().min;
            let at = |i: usize| origin + egui::vec2(i as f32 * cell.x, 0.0);
            if reveal && let Some(i) = current {
                ui.scroll_to_rect(egui::Rect::from_min_size(at(i), cell), None);
            }
            let shown =
                current.is_some_and(|i| ui.is_rect_visible(egui::Rect::from_min_size(at(i), cell)));
            *in_view = still_in_view(ui, *in_view || reveal, shown);
            // One cell past the right edge too, as egui's `show_rows` does, so its thumbnail
            // is loading before it scrolls into view.
            let first = ((viewport.min.x / cell.x).floor().max(0.0) as usize).min(rows.len());
            let end = ((viewport.max.x / cell.x).ceil().max(0.0) as usize + 1).min(rows.len());
            let shown = &rows[first..end];
            // The other side shows its thumbnail while its picture loads.
            let beside = other.filter(|i| !(first..end).contains(i));
            let beside = beside.and_then(|i| rows.get(i));
            let wanted = shown.iter().chain(beside);
            thumbs.want(wanted.map(|r| (r.key.as_path(), &r.photo)));
            ui.skip_ahead_auto_ids(first);
            for (row, i) in shown.iter().zip(first..) {
                let rect = egui::Rect::from_min_size(at(i), cell);
                let photo = Cell {
                    row,
                    mark: marks.get(&row.key),
                    cropped: marks.applied_crop(&row.key).is_some(),
                    bordered: marks.border(&row.key).is_some(),
                    burst: bursts.shown(rows, i),
                    on: current == Some(i),
                    beside: other == Some(i),
                    selected: selection.contains(&row.key),
                };
                let thumb = thumb_of(thumbs, changing, row);
                let response = photo_cell(ui, rect, photo, settings, thumb);
                if response.clicked() {
                    picked = Some(i);
                }
                self.menu.open_on(&response, &row.photo);
            }
        });
        if let Some(i) = picked {
            self.click_photo(ui, i);
        }
    }

    /// The grid: rows of thumbnails, as many to a row as fit. Only the rows on
    /// screen are drawn and loaded (D-33). A key that moves the current photo scrolls it into
    /// view.
    fn grid(&mut self, ui: &mut egui::Ui) {
        let width = ui.available_width();
        // Too narrow to show anything, as in a window squeezed narrow.
        if width < 1.0 {
            return;
        }
        ui.painter().rect_filled(ui.clip_rect(), 0.0, look::FILM);
        let columns = self.columns;
        let cell_width = (width / columns as f32).floor();
        let thumb_height = ((cell_width - 2.0 * CELL_MARGIN).max(0.0) * 2.0 / 3.0).round();
        let cell = egui::vec2(cell_width, cell_height(ui, thumb_height));
        let reveal = std::mem::take(&mut self.reveal);
        let jump = std::mem::take(&mut self.jump);
        let mut picked = None;
        let (current, other) = (self.current.index(), self.other());
        let (rows, thumbs, marks) = (&self.rows, &mut self.thumbs, &self.marks);
        let changing = Changing {
            scan: self.scan.as_ref(),
            changed: &self.changed,
        };
        let bursts = &self.bursts;
        let settings = &self.settings.in_use;
        let selection = &self.selection;
        let in_view = &mut self.in_view;
        let lines = rows.len().div_ceil(columns);
        let salt = "grid";
        start_afresh(ui, salt, self.picks);
        let mut area = egui::ScrollArea::vertical()
            .id_salt(salt)
            .auto_shrink(false);
        if jump && let Some(i) = current {
            forget_scroll(ui, salt);
            let (top, whole) = ((i / columns) as f32 * cell.y, lines as f32 * cell.y);
            let offset = centred(top, cell.y, ui.available_height(), whole);
            area = area.vertical_scroll_offset(offset);
        }
        area.show_viewport(ui, |ui, viewport| {
            ui.set_height(cell.y * lines as f32);
            let origin = ui.max_rect().min;
            let at = |i: usize| {
                let (line, column) = (i / columns, i % columns);
                origin + egui::vec2(column as f32 * cell.x, line as f32 * cell.y)
            };
            if reveal && let Some(i) = current {
                ui.scroll_to_rect(egui::Rect::from_min_size(at(i), cell), None);
            }
            let shown =
                current.is_some_and(|i| ui.is_rect_visible(egui::Rect::from_min_size(at(i), cell)));
            *in_view = still_in_view(ui, *in_view || reveal, shown);
            let first_line = (viewport.min.y / cell.y).floor().max(0.0) as usize;
            let end_line = (viewport.max.y / cell.y).ceil().max(0.0) as usize + 1;
            let first = (first_line * columns).min(rows.len());
            let end = (end_line * columns).min(rows.len());
            let shown = &rows[first..end];
            // The other side shows its thumbnail while its picture loads.
            let beside = other.filter(|i| !(first..end).contains(i));
            let beside = beside.and_then(|i| rows.get(i));
            let wanted = shown.iter().chain(beside);
            thumbs.want(wanted.map(|r| (r.key.as_path(), &r.photo)));
            ui.skip_ahead_auto_ids(first);
            for (row, i) in shown.iter().zip(first..) {
                let rect = egui::Rect::from_min_size(at(i), cell);
                let photo = Cell {
                    row,
                    mark: marks.get(&row.key),
                    cropped: marks.applied_crop(&row.key).is_some(),
                    bordered: marks.border(&row.key).is_some(),
                    burst: bursts.shown(rows, i),
                    on: current == Some(i),
                    beside: other == Some(i),
                    selected: selection.contains(&row.key),
                };
                let thumb = thumb_of(thumbs, changing, row);
                let response = photo_cell(ui, rect, photo, settings, thumb);
                if response.clicked() {
                    picked = Some(i);
                }
                self.menu.open_on(&response, &row.photo);
            }
        });
        if let Some(i) = picked {
            self.click_photo(ui, i);
        }
    }

    /// A click on photo `i` in the strip or the grid makes it current and selects no photo. With
    /// Ctrl or Cmd, it selects the photo, or takes it out of the selection, and the current photo
    /// stays where it is. In side by side, a click on the other side's photo makes that side active.
    fn click_photo(&mut self, ui: &egui::Ui, i: usize) {
        if ui.input(click_modifiers).command {
            self.selection.toggle(&self.rows[i].key);
        } else {
            self.selection.clear();
            self.go_to(i);
            self.in_view = true;
        }
    }

    /// Whether something over the window has the keys: a dialog, or a photo's menu.
    fn dialog_open(&self) -> bool {
        self.settings.is_open()
            || self.key_list.is_open()
            || self.apply.is_open()
            || self.clear.is_open()
            || self.export.is_open()
            || self.menu.is_open()
            || self.update_dialog.is_open()
            || self.updated.is_dialog_open()
    }

    /// Whether the keys act on the photos. A dialog takes them while it's open, and so does a text
    /// field with the focus.
    fn has_keys(&self, ctx: &egui::Context) -> bool {
        !self.dialog_open() && !ctx.text_edit_focused()
    }

    /// Whether Enter with `modifiers` is a key of the window, rather than a click on the control with
    /// the focus. Alone, it switches full view, which has nothing to show with no folder open. With
    /// Ctrl or Cmd, it opens Apply marks. In crop mode and border mode, a control with the focus keeps
    /// Enter, and `keys` saves with it when there's none.
    fn takes_enter(&self, modifiers: egui::Modifiers) -> bool {
        modifiers.is_none() && self.scan.is_some() && !self.is_editing()
            || modifiers.matches_exact(egui::Modifiers::COMMAND)
    }

    /// Keeps the order of a click and the keys pressed in the same frame, since a click acts only as what
    /// was clicked is drawn. The keys pressed before it act here. Those pressed after it wait for the next
    /// frame, so they act on the photo that was clicked.
    fn order_keys(&mut self, ctx: &egui::Context) {
        // Once for each event, or a key let go of and pressed again in one frame would count as let go. Even
        // when the keys go elsewhere, or one let go of then would stay down.
        ctx.input_mut(|input| self.held_keys.update(input));
        // The frame's second pass is no later frame, and has no events of its own.
        if ctx.current_pass_index() == 0 {
            let later = std::mem::take(&mut self.later_keys);
            ctx.input_mut(|input| drop(input.events.splice(0..0, later)));
        }
        if !self.has_keys(ctx) {
            return;
        }
        // Side by side has Tab. Any other Tab has moved egui's focus already.
        let has_sides = self.beside().is_some();
        let waits = |event: &mut egui::Event| match event {
            egui::Event::Key { key, modifiers, .. } if *key == egui::Key::Tab => {
                has_sides && modifiers.is_none()
            }
            egui::Event::Key { .. } => true,
            egui::Event::Text(_) => true,
            _ => false,
        };
        let later = ctx.input_mut(|input| {
            let click = |events: &[egui::Event]| events.iter().rposition(is_click);
            let first = input.events.iter().position(is_click)?;
            let last = click(&input.events)?;
            // egui gives only the last click, so nothing tells which photo a key between two was for.
            input.events.extract_if(first..last, waits).for_each(drop);
            let click = click(&input.events)?;
            Some(input.events.extract_if(click.., waits).collect())
        });
        let Some(later) = later else {
            return;
        };
        self.later_keys = later;
        self.keys(ctx);
        if self.later_keys.iter().any(moves_focus) {
            // As in `keys`, which sees them too late for that.
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
    }

    /// Acts on the keys pressed after this frame's click too. Call it before the click brings in photos that
    /// weren't on screen when the keys were pressed. In crop mode and border mode, the keys go on waiting,
    /// and they go with the mode when the click ends it.
    fn act_on_later_keys(&mut self, ctx: &egui::Context) {
        if self.is_editing() {
            return;
        }
        let later = std::mem::take(&mut self.later_keys);
        ctx.input_mut(|input| input.events.extend(later));
        self.keys(ctx);
    }

    /// Acts on the keys pressed this frame, in the order they were pressed: the moves of the
    /// current photo (D-24), the marks (D-28), the turns (D-105), G, which switches the layout
    /// (D-13), and those that change how the picture shows. A move's key, held down, acts once for
    /// each repeat. In the strip and in full view, a repeat steps only once the current photo's
    /// picture has been on screen, so a held key goes as fast as the pictures load (D-107). Only
    /// keys pressed without Shift, Alt, Ctrl or Cmd count, so those stay free for other commands.
    /// The exceptions are ? and U, which count with Shift too, [ and ], which count with Option on a
    /// Mac, Shift+Z, and Z and Enter, which count with Ctrl or Cmd. Tab counts only in side by side, and
    /// moves the keyboard focus elsewhere. None acts while a dialog is open. In crop mode and border mode,
    /// only the keys in `edit_key` act. With no folder open, Enter is for the control with the focus. Gives
    /// whether any key acted.
    fn keys(&mut self, ctx: &egui::Context) -> bool {
        if !self.has_keys(ctx) {
            return false;
        }
        // Taken out of the input, so each key acts before the next is looked at.
        let mut events = ctx.input_mut(|input| std::mem::take(&mut input.events));
        let mut acted = false;
        let mut arrows = false;
        let mut has_switched = false;
        // An arrow has gone to the border bar's slider, which moves once the bar is drawn.
        let mut has_slid = false;
        events.retain(|event| {
            let egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                repeat,
                modifiers,
            } = event
            else {
                return true;
            };
            // Shift+Z is a key of its own, and many keyboards need Shift to type a ?. With U, Shift
            // turns the way back.
            let shift = *modifiers == egui::Modifiers::SHIFT;
            let shifts = matches!(key, egui::Key::Questionmark | egui::Key::U | egui::Key::Z);
            let plain = modifiers.is_none()
                || shift && shifts
                || marks::typed_with_option(*key, *modifiers);
            let command = modifiers.matches_exact(egui::Modifiers::COMMAND);
            let undo = *key == egui::Key::Z && command;
            let apply = *key == egui::Key::Enter && command;
            // A key pressed after the one that opens a dialog is for the dialog.
            if self.dialog_open() || !plain && !undo && !apply {
                return true;
            }
            let has_focus = ctx.memory(|memory| memory.focused().is_some());
            let is_on_slider = (self.border_mode.as_ref()).is_some_and(BorderMode::is_on_slider);
            if *key == egui::Key::Enter && !self.takes_enter(*modifiers) {
                // A slider does nothing with it.
                if !self.is_editing() || has_focus && !is_on_slider {
                    return true;
                }
            }
            // Held down, these act once, rather than back and forth, or past fit and out.
            let once = |act| (!*repeat).then_some(act);
            if self.is_editing() {
                let act = self.edit_key(*key, *modifiers);
                // Not ?, for the same reason as below.
                let is_list = *key == egui::Key::Questionmark;
                if let Some(Act::BorderBar(button)) = act
                    && has_slid
                {
                    self.after_bar = Some(button);
                    acted = true;
                } else if let Some(act) = act.filter(|_| is_list || !*repeat) {
                    self.act(act, ctx);
                    acted = true;
                }
                let is_arrow = Move::for_key(*key, Layout::Grid).is_some();
                // These move the slider with the focus.
                if matches!(key, egui::Key::ArrowLeft | egui::Key::ArrowRight) && is_on_slider {
                    has_slid = true;
                    return true;
                }
                arrows |= is_arrow;
                // Every other key of the window does nothing in these modes. These two are egui's.
                return matches!(key, egui::Key::Tab | egui::Key::Space);
            }
            if *key == egui::Key::U && !*repeat {
                self.held_u.back = shift;
            }
            let (full_view, layout) = (self.full_view, self.layout);
            // Full view's keys, held down, are still full view's, though they act once.
            let comparing = self.compare.is_some();
            let can_zoom = full_view || comparing;
            let held = can_zoom && matches!(key, egui::Key::Z | egui::Key::Escape);
            let is_side = comparing && *key == egui::Key::Tab;
            arrows |= is_side;
            has_switched |= is_side;
            let mark = MarkKey::for_key(*key, *physical_key);
            let act = match key {
                _ if undo => once(Act::Undo),
                _ if apply => once(Act::Open(Dialog::Apply)),
                _ if let Some(mark) = mark => once(Act::Mark(mark)),
                egui::Key::U => Some(Act::Unmarked {
                    back: self.held_u.back,
                    repeat: *repeat,
                }),
                egui::Key::G if !full_view => once(Act::Layout),
                egui::Key::Enter => once(Act::FullView),
                egui::Key::H => once(Act::Clipped),
                egui::Key::I => once(Act::Details),
                egui::Key::F => once(Act::FocusPoint),
                egui::Key::C => once(Act::Crop),
                egui::Key::B => once(Act::Border),
                egui::Key::OpenBracket => once(Act::Turn(Turn::Left)),
                egui::Key::CloseBracket => once(Act::Turn(Turn::Right)),
                egui::Key::Comma => once(Act::Open(Dialog::Settings)),
                egui::Key::E => once(Act::Open(Dialog::Export)),
                // Not `once`. With Shift let go first, the key comes up as a /, so egui takes
                // the next ? for a repeat.
                egui::Key::Questionmark => Some(Act::Open(Dialog::KeyList)),
                egui::Key::S => once(Act::Compare),
                egui::Key::Tab if comparing => once(Act::Side),
                egui::Key::Z if can_zoom && modifiers.shift => once(Act::ZoomToFocus),
                egui::Key::Z if can_zoom => once(Act::Zoom),
                // Esc leaves zoom, then side by side, then the selection, then full view.
                egui::Key::Escape if self.zoomed() => once(Act::Fit),
                egui::Key::Escape if comparing => once(Act::Compare),
                egui::Key::Escape if !self.selection.is_empty() => once(Act::Deselect),
                egui::Key::Escape if full_view => once(Act::FullView),
                // ↑ and ↓ have no rows to move through in full view.
                _ if full_view => Move::for_key(*key, Layout::Strip).map(Act::Move),
                _ => Move::for_key(*key, layout).map(Act::Move),
            };
            // Whether the current photo's picture has been on screen. That of a photo stepped to
            // now hasn't.
            let drawn = self.current.key() == self.drawn.as_deref();
            let waits = *repeat && !drawn && (full_view || layout == Layout::Strip);
            if waits && matches!(act, Some(Act::Move(_) | Act::Unmarked { .. })) {
                // Still the view's key, though it doesn't act.
                return false;
            }
            let consumed = act.is_some()
                || held
                || is_side
                || mark.is_some()
                || matches!(
                    key,
                    egui::Key::G
                        | egui::Key::S
                        | egui::Key::Enter
                        | egui::Key::H
                        | egui::Key::I
                        | egui::Key::F
                        | egui::Key::C
                        | egui::Key::B
                        | egui::Key::OpenBracket
                        | egui::Key::CloseBracket
                );
            if let Some(act) = act {
                self.act(act, ctx);
                acted = true;
            }
            !consumed
        });
        ctx.input_mut(|input| input.events = events);
        if has_switched {
            // Pressed in the same frame as S, Tab has moved the focus already.
            give_up_focus(ctx);
        }
        if acted || arrows {
            // egui moves keyboard focus with the arrow keys too. Here they move the photo instead.
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        acted
    }

    /// The button of the mode that's on, crop mode or border mode.
    fn editing(&self) -> Option<Tool> {
        match (&self.crop_mode, &self.border_mode) {
            (Some(_), _) => Some(Tool::Crop),
            (_, Some(_)) => Some(Tool::Border),
            _ => None,
        }
    }

    fn is_editing(&self) -> bool {
        self.editing().is_some()
    }

    /// Shows crop mode or border mode, and gives whether one is on.
    fn edit_view(&mut self, ui: &mut egui::Ui) -> bool {
        match self.editing() {
            Some(Tool::Crop) => self.crop_view(ui),
            Some(_) => self.border_view(ui),
            None => return false,
        }
        true
    }

    /// What `key` does in crop mode and in border mode. The keys that would change the photo, its mark, its
    /// turn or the view do nothing there.
    fn edit_key(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Act> {
        let command = modifiers.command;
        Some(match key {
            egui::Key::Enter if command => Act::Open(Dialog::Apply),
            egui::Key::Z if command => return None,
            egui::Key::Comma => Act::Open(Dialog::Settings),
            egui::Key::E => Act::Open(Dialog::Export),
            egui::Key::Questionmark => Act::Open(Dialog::KeyList),
            _ => match &self.border_mode {
                Some(mode) => return border_mode_key(mode, key),
                None => return self.crop_mode_key(key, modifiers),
            },
        })
    }

    fn crop_mode_key(&self, key: egui::Key, modifiers: egui::Modifiers) -> Option<Act> {
        Some(match key {
            egui::Key::C => Act::Crop,
            egui::Key::Enter => Act::CropBar(BarButton::Save),
            // Esc leaves zoom first.
            egui::Key::Escape if self.zoomed() => Act::Fit,
            egui::Key::Escape => Act::CropBar(BarButton::Cancel),
            egui::Key::Backspace => Act::CropBar(BarButton::Remove),
            egui::Key::Z if modifiers.shift => Act::ZoomToFocus,
            egui::Key::Z => Act::Zoom,
            _ => return None,
        })
    }

    /// Does what one key does.
    fn act(&mut self, act: Act, ctx: &egui::Context) {
        // A key that leaves the photo where it is still brings it back into view. Opening a dialog
        // leaves the view as it is, and so do H, I, F, C and B, which change only the picture, and Esc
        // when it only selects no photo. U moves the view only when it finds a photo. A mark key can leave
        // the current photo out (`mark`).
        self.reveal |= !matches!(
            act,
            Act::Open(_)
                | Act::Clipped
                | Act::Details
                | Act::FocusPoint
                | Act::Crop
                | Act::Border
                | Act::Deselect
                | Act::Mark(_)
                | Act::Unmarked { .. }
        );
        match act {
            // With no folder there's nothing to show, apply or export.
            Act::FullView | Act::Open(Dialog::Apply | Dialog::Export) if self.scan.is_none() => {}
            // The current photo stays current, and the new layout scrolls to it.
            Act::Layout => self.layout = self.layout.toggled(),
            Act::FullView => {
                self.full_view = !self.full_view;
                // Opened on this photo, so the scan can't put another in its place.
                if self.full_view
                    && let Some(i) = self.current.index()
                {
                    self.current.pick(&self.rows, i);
                }
                self.fit();
                // The way out shows at first.
                self.moved_at = ctx.input(|i| i.time);
            }
            Act::ZoomToFocus
                if !self.is_outdated()
                    && let Some(at) = self.current.index().and_then(|i| self.focus_point(i)) =>
            {
                self.zoom.centre_on(at.to_pos2());
                let compare = self.beside().and(self.compare.as_ref());
                if let Some(frame) = compare.and_then(|compare| compare.frame)
                    && let Some(size) = self.picture_size()
                {
                    self.zoom.reframe(size, frame);
                }
                self.zoom_key = false;
            }
            // Its details or its picture, or those since it turned or changed, are still to come, so
            // there's nowhere to zoom to yet.
            Act::ZoomToFocus if !self.has_no_focus_point() => {}
            Act::Unmarked { back, repeat } => {
                self.held_u.ended &= repeat;
                if !self.held_u.ended {
                    self.go_to_unmarked(back);
                }
            }
            Act::Mark(key) => self.mark(key),
            Act::Undo => self.undo(),
            Act::Turn(turn) => self.turn(turn),
            Act::Zoom | Act::ZoomToFocus if self.zoomed() => self.fit(),
            Act::Zoom | Act::ZoomToFocus => self.zoom_key = self.can_zoom(),
            Act::Fit => self.fit(),
            Act::Deselect => self.selection.clear(),
            Act::Compare => self.compare_key(),
            Act::Side => self.switch_sides(),
            Act::Clipped => self.show_clipped = !self.show_clipped,
            Act::Details => self.show_details = !self.show_details,
            Act::FocusPoint => self.show_focus = !self.show_focus,
            Act::Crop => self.crop_key(ctx),
            Act::CropBar(pressed) => self.crop_bar(pressed, ctx),
            Act::Border => self.border_key(ctx),
            Act::BorderBar(pressed) => self.border_bar(pressed, ctx),
            Act::Open(Dialog::Settings) => self.settings.open(),
            Act::Open(Dialog::KeyList) => self.key_list.open(),
            Act::Open(Dialog::Apply) => self.apply.open(),
            Act::Open(Dialog::Export) => self.export.open(),
            Act::Move(step) => {
                let columns = if self.layout == Layout::Grid && !self.full_view {
                    self.columns
                } else {
                    1
                };
                self.current.go(&self.rows, step, columns, self.other());
            }
        }
    }

    /// Goes to the next unmarked photo in view, or the previous one when `back`. With none that way,
    /// the view stays, and a message says so (D-101). A mark that hasn't come in yet is read now, so
    /// no marked photo passes for an unmarked one, and the next key acts on the photo gone to. One
    /// that can't be read doesn't count as unmarked, as in the filter. A duplicate (D-86)
    /// and a view-only file (D-180) are passed over, since they can't be marked.
    fn go_to_unmarked(&mut self, back: bool) {
        if self.rows.is_empty() {
            return;
        }
        let other = self.other().map(|i| &self.rows[i].key);
        let has_other = other.is_some();
        let unmarked = |row: &Row| {
            row.can_be_marked()
                && other != Some(&row.key)
                && self.marks.read_now(row).is_none()
                && self.marks.is_known(&row.key)
        };
        if self.current.seek(&self.rows, back, unmarked) {
            self.reveal = true;
            return;
        }
        let way = if back { "before" } else { "after" };
        // The Unmarked filter shows a photo only once its mark has been read.
        let waiting = *self.show.filter() == Filter::Unmarked && self.show.is_reading();
        let no = if has_other { "No other" } else { "No" };
        let text = if waiting || self.is_scanning() {
            format!("{no} unmarked photo {way} this one yet. Cerno is still reading the folder.")
        } else {
            format!("{no} unmarked photo {way} this one.")
        };
        self.notice.say(text);
        self.held_u.ended = true;
    }

    /// Whether a mark goes to the selected photos, rather than to the current one (D-190). In full view, the
    /// selection can't be seen. In side by side, the active side's photo gets it.
    fn acts_on_selected(&self) -> bool {
        !self.selection.is_empty() && !self.full_view && self.compare.is_none()
    }

    /// Marks the photos that `key` acts on for what it stands for: the selected ones, or else the current one.
    fn mark(&mut self, key: MarkKey) {
        let on_selected = self.acts_on_selected();
        // The selected photos stay in view, wherever the current one is.
        self.reveal |= !on_selected;
        if self.current_row().is_none() {
            return;
        }
        let settings = &self.settings.in_use;
        let mark = match key {
            MarkKey::Clear => None,
            MarkKey::Delete => Some(Mark::Delete),
            MarkKey::Target(i) if settings.targets[i].is_empty() => {
                let text = format!("Move target {} isn't set. Press , to open Settings.", i + 1);
                return self.notice.say(text);
            }
            // One typed into the settings file by hand.
            MarkKey::Target(i) if settings.target_problem(i, list::home()).is_some() => {
                let n = i + 1;
                let text = format!("Move target {n} can't be used. Press , to correct it.");
                return self.notice.warn(text);
            }
            MarkKey::Target(i) => Some(Mark::Move(settings.targets[i].folder.clone())),
        };
        if on_selected {
            self.mark_selected(mark);
        } else {
            self.mark_current(mark);
        }
    }

    /// Gives the current photo `mark`, or none, and goes on to the next photo when Settings say so (D-18).
    /// When the photo has the mark already, it's cleared, and the photo stays current (D-28). The picture
    /// shows the mark for a moment.
    fn mark_current(&mut self, mark: Option<Mark>) {
        let Some(index) = self.current.index() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if !row.can_be_marked() && mark.is_some() {
            return self.refuse(index, "marked");
        }
        let now = self.marks.read_now(row);
        let mark = mark.filter(|mark| !is_mark(now.as_ref(), Some(mark)));
        if mark == now {
            // There's no mark to clear, or there's one that can't be read.
            if let Err(error) = marks::try_read(&row.photo) {
                let name = row.photo.base().to_string_lossy();
                let text = format!("Can't read the mark of {name}: {error}");
                self.notice.warn(text);
            }
            return;
        }
        let settings = &self.settings.in_use;
        let time = self.ctx.input(|i| i.time);
        self.flash.set(mark.as_ref(), &settings.targets, time);
        let marked = mark.is_some();
        self.marks.set(row, mark);
        if marked && settings.go_to_next {
            self.current.go(&self.rows, Move::Next, 1, self.other());
        } else {
            // It stays current, even as a scan brings in photos before it.
            self.current.pick(&self.rows, index);
        }
    }

    /// Gives the selected photos `mark`, or none (D-190). When each of them has the mark already, it's cleared
    /// from all of them. `poll_marks` says how many changed, so the picture, which may be of another photo,
    /// shows no mark. A mark goes on to the photo after the last of them when Settings say so (D-191).
    fn mark_selected(&mut self, mark: Option<Mark>) {
        let is_in = |(_, row): &(usize, &Row)| self.selection.contains(&row.key);
        let selected: Vec<_> = self.rows.iter().enumerate().filter(is_in).collect();
        let Some(&(last, _)) = selected.last() else {
            return;
        };
        let rows = selected.iter().map(|&(_, row)| row);
        let rows: Vec<&Row> = rows.filter(|row| row.can_be_marked()).collect();
        let left_out = selected.len() - rows.len();
        if rows.is_empty() {
            return match left_out {
                1 => self.refuse(last, "marked"),
                _ => self
                    .notice
                    .warn("None of the selected files can be marked."),
            };
        }
        // None for one that hasn't been read yet.
        let has = |marks: &Marks, row: &Row, mark: Option<&Mark>| {
            let now = marks.known(&row.key)?;
            Some(now.is_ok_and(|now| is_mark(now, mark)))
        };
        // Mostly they've all been read by now. The ones that haven't are read here, when each of the others has
        // the mark. When that takes too long, they all get the mark, which changes none that has it.
        let until = Instant::now() + MARKS_READ_FOR;
        let mut all_have = |mark: &Mark| {
            let mark = Some(mark);
            (rows.iter()).all(|row| has(&self.marks, row, mark) != Some(false))
                && (rows.iter()).all(|row| {
                    Instant::now() < until && is_mark(self.marks.read_now(row).as_ref(), mark)
                })
        };
        let mark = mark.filter(|mark| !all_have(mark));
        // One that hasn't been read is written too, and the worker finds out what it had.
        let change = |row: &&Row| has(&self.marks, row, mark.as_ref()) != Some(true);
        let change: Vec<&Row> = rows.into_iter().filter(change).collect();
        if change.is_empty() {
            let text = marks_changed(None, 0, &[]) + &Given::Mark(None).left_out(left_out);
            return self.notice.say(text);
        }
        let marked = mark.is_some();
        self.flash.clear();
        self.marks.set_selected(change, mark, left_out);
        if marked && self.settings.in_use.go_to_next {
            self.go_on_after(last);
        } else if let Some(index) = self.current.index() {
            // It stays current, even as a scan brings in photos before it.
            self.current.pick(&self.rows, index);
        }
    }

    /// Goes to the photo after the one at `last`, the last of the selected photos, and selects none (D-191).
    fn go_on_after(&mut self, last: usize) {
        self.current.pick(&self.rows, last);
        self.current.go(&self.rows, Move::Next, 1, None);
        self.selection.clear();
        self.reveal = true;
    }

    /// Turns the current photo 90°, and stays on it (D-105). It shows once the sidecar has it.
    fn turn(&mut self, turn: Turn) {
        let Some(index) = self.current.index() else {
            return;
        };
        let Some(row) = self.rows.get(index) else {
            return;
        };
        if !row.can_be_marked() {
            return self.refuse(index, "turned");
        }
        self.marks.turn(row, turn);
        // It stays current, even as a scan brings in photos before it.
        self.current.pick(&self.rows, index);
    }

    /// Says why the photo of the row at `index`, a duplicate or a view-only file, can't be `done`.
    fn refuse(&mut self, index: usize, done: &str) {
        let row = &self.rows[index];
        let name = display_name(&row.key);
        let text = match row.kind {
            Kind::ViewOnly(format) => format!(
                "Cerno only shows {} files, and can't mark, turn, crop or export them.",
                format.name()
            ),
            _ => "Another file here has the same name, and they would share a sidecar.".to_owned(),
        };
        self.notice.warn(format!("{name} can't be {done}. {text}"));
    }

    /// Takes back the last mark, and goes back to its photo. One that isn't in view has its own folder
    /// picked in the tree. One that the filter hides shows until another filter or folder is picked.
    fn undo(&mut self) {
        match self.marks.to_undo() {
            None => self.notice.say("Nothing to undo."),
            Some(ToUndo::Mark(row)) => {
                let row = row.clone();
                let now = self.go_back_to(&row, &[]);
                self.marks
                    .undo(|_| now.clone().unwrap_or_else(|| row.clone()));
                self.flash.clear();
                self.notice.say("Mark undone.");
            }
            Some(ToUndo::Selected(rows)) => {
                let rows: Vec<Row> = rows.into_iter().cloned().collect();
                self.go_back_to_one_of(&rows);
                self.undo_all();
                self.notice.say("Marks undone.");
            }
            // Its photos may be in several folders, so the view stays where it is (D-132).
            Some(ToUndo::Clearing) => {
                self.undo_all();
                // Not counted, as some may still come back from the clearing unchanged.
                self.notice.say("Cleared marks restored.");
            }
        }
    }

    /// Takes back the last step, which was made on more than one photo.
    fn undo_all(&mut self) {
        let all = self.every_row();
        // Each one may have got, lost or changed its JPEG since, and then its row has another key.
        let find = browse::FindAgain::new(&all);
        self.marks.undo(|was| find.row(was).unwrap_or(was).clone());
        self.flash.clear();
    }

    /// The rows of every photo found so far, in all the folders.
    fn every_row(&self) -> Vec<Row> {
        match (&self.scan, &self.root) {
            (Some(scan), Some(root)) => list::rows(scan.scanned(), root),
            _ => Vec::new(),
        }
    }

    /// Goes back to one of the photos whose rows these were, and shows those that the filter hides. The
    /// current photo stays when it's one of them. Otherwise it goes to the last one still in the folder, or to the
    /// last one still in any folder.
    fn go_back_to_one_of(&mut self, rows: &[Row]) {
        let Some(last) = rows.last() else {
            return;
        };
        let find = browse::FindAgain::new(self.show.photos());
        let here: Vec<&Row> = rows.iter().filter_map(|row| find.row(row)).collect();
        let current = here
            .iter()
            .find(|row| Some(row.key.as_path()) == self.current.key());
        let to = match current.or(here.last()) {
            Some(row) => (*row).clone(),
            None => {
                let all = self.every_row();
                let find = browse::FindAgain::new(&all);
                let left = rows.iter().rev().find_map(|row| find.row(row));
                left.unwrap_or(last).clone()
            }
        };
        self.go_back_to(&to, rows);
    }

    /// Goes back to the photo whose row this was, for undo, and shows it and the others of its `group` that
    /// the filter hides. Gives the row it has now, when it's still there.
    fn go_back_to(&mut self, row: &Row, group: &[Row]) -> Option<Row> {
        // It may have got, lost or changed its JPEG since, and then its row has another key.
        let row_now = |show: &Show| {
            let photos = show.photos();
            let found = browse::find_again(photos, row);
            Some(photos[found.or_else(|| browse::row_of(photos, &row.key))?].clone())
        };
        let mut now = row_now(&self.show);
        if now.is_none()
            && let Some(folder) = row.key.parent()
        {
            // One picked earlier in this frame is still the last viewed in the folder it leaves.
            self.keep_viewed();
            self.select_folder(folder.to_path_buf());
            self.show.keep(&row.key);
            self.current.start_at(Some(row.key.clone()));
            self.reveal_folder = true;
            // Takes in the folder's photos now, for the next key and for scrolling to this one.
            self.picked_folder = true;
            self.refresh();
            now = row_now(&self.show);
        }
        if let Some(now) = &now {
            self.show.keep(&now.key);
            let find = browse::FindAgain::new(self.show.photos());
            let others = group.iter().filter_map(|row| find.row(row));
            let others: Vec<PathBuf> = others.map(|row| row.key.clone()).collect();
            others.iter().for_each(|key| self.show.keep(key));
            self.update_rows();
            if let Some(i) = self.rows.iter().position(|r| r.key == now.key) {
                self.go_to(i);
            }
        }
        now
    }

    /// Takes in the marks read, has turned photos load again, and says what couldn't be written.
    fn poll_marks(&mut self) {
        for failed in self.marks.poll() {
            self.notice.warn(failed.to_string());
        }
        for crop in self.marks.take_cropped() {
            self.notice.say(match crop {
                Some(_) => "Crop saved. Export applies it.",
                None => "Crop removed.",
            });
        }
        for finished in self.marks.take_finished() {
            let Finished {
                given,
                photos,
                left_out,
            } = finished;
            let left_out = given.left_out(left_out);
            let text = match given {
                Given::Border(border) => {
                    self.kept_border = border.or(self.kept_border);
                    border_saved(border, photos)
                }
                Given::Mark(mark) => {
                    let targets = &self.settings.in_use.targets;
                    marks_changed(mark.as_ref(), photos, targets)
                }
            };
            self.notice.say(text + &left_out);
        }
        for key in self.marks.take_turned() {
            self.picture.renew(&key);
            self.thumbs.renew(&key);
        }
    }

    /// Takes in the pictures loaded. When a photo on screen comes back turned or in another size, zoomed,
    /// it would show another part of it, so it fits again.
    fn poll_picture(&mut self) {
        self.picture.poll();
        let other = self.beside().and_then(|i| self.rows.get(i));
        let on_screen = [self.current.key(), other.map(|row| row.key.as_path())];
        let mut shapes = Vec::with_capacity(2);
        for key in on_screen.into_iter().flatten() {
            let seen = self.seen_shapes.iter().find(|(seen, _)| seen == key);
            let before = seen.map(|&(_, shape)| shape);
            // One from before may be another photo's, which had this name.
            let now = self.picture.shape(key);
            let now = now.filter(|_| !self.picture.is_outdated(key));
            if before.is_some() && now.is_some() && before != now {
                self.zoom.fit();
            }
            shapes.extend(now.or(before).map(|shape| (key.to_path_buf(), shape)));
        }
        self.seen_shapes = shapes;
    }

    /// Copies Cerno's version and the system's details once Settings › About asks (D-162). The
    /// screens are read again, since one may have been plugged in. The cache is counted on a thread
    /// of its own, and the text is copied when that ends.
    fn copy_system_info(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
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
    fn show_dialogs(&mut self, ctx: &egui::Context) {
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
    fn update_text(&self) -> Option<String> {
        if self.installing.is_done() {
            return Some(RESTART.to_owned());
        }
        let newer = self.updates.newer()?;
        Some(format!("Update to {}", newer.release.version))
    }

    /// The status bar's update button opens the update dialog. Once the newer version is in place,
    /// it restarts Cerno on it, closing the way closing the window does. Then main starts the new
    /// version on the same folder.
    fn update_clicked(&mut self, ctx: &egui::Context) {
        if self.installing.is_done() {
            self.restart.ask(self.root.clone());
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if let Some(newer) = self.updates.newer() {
            self.update_dialog.open(newer.clone());
        }
    }

    /// Draws the Apply marks or the Clear marks dialog when one is open. Once the marks have been applied,
    /// the photos that went are let go of, the folders are read again, and a message says how it went.
    fn show_mark_dialogs(&mut self, ctx: &egui::Context) {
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
    fn warning_page(&self, ui: &mut egui::Ui, text: String) {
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

impl App {
    /// Asks for a folder with the system's picker, and opens the one picked. An Enter that pressed the
    /// button is spent, or it would open full view on the folder too.
    fn pick_folder(&mut self, ctx: &egui::Context) {
        ctx.input_mut(|input| input.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
        if let Some(folder) = (self.settings.pick_folder)(None) {
            self.open_picked(folder);
        }
    }

    /// Opens a folder picked with Open folder. It takes the place of one waiting to open (D-142).
    fn open_picked(&mut self, folder: PathBuf) {
        self.requests.take();
        if let Some(said) = self.waiting.take().and_then(|waiting| waiting.said) {
            self.notice.withdraw(&said);
        }
        self.open_at(folder, None);
    }

    /// Takes a request from a later start (D-140). The window comes to the front, and the folder opens
    /// once nothing keeps it waiting (D-142). It runs while the window is hidden too.
    fn take_requests(&mut self, ctx: &egui::Context) {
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

    /// Says why `path`, which was to open in another app, came back to Cerno. The window stays as it is
    /// (D-176).
    fn say_its_the_default(&mut self, path: &Path) {
        self.notice.warn(match path.is_dir() {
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
    fn take_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()));
        if let Some(path) = dropped {
            self.wait_to_open(path);
            ctx.request_repaint();
        }
    }

    /// What comes last in each frame, in full view too: the dialogs, and over them the hint for a drop.
    fn end_frame(&mut self, ctx: &egui::Context) {
        self.keep_viewed();
        self.show_dialogs(ctx);
        self.drop_hint(ctx);
        if !self.later_keys.is_empty() {
            ctx.request_repaint();
        }
    }

    /// While something is dragged over the window, says which folder a drop opens (D-161).
    fn drop_hint(&mut self, ctx: &egui::Context) {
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

    /// What a folder waiting to open waits for, if anything (D-142).
    fn busy(&self) -> Option<&'static str> {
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
    fn close_dialogs(&mut self) {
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

impl Drop for App {
    fn drop(&mut self) {
        // A later start then waits for this Cerno to end, rather than hand it a folder no window opens.
        self.requests.close();
        // The pictures and thumbnails being made are waited for below.
        cerno_core::svg::stop_helpers();
        // First, since what's dropped before the dialog waits for its own threads, and photos would go
        // on being moved meanwhile.
        self.apply.stop();
        // A download stops, and a file being put in place is finished.
        self.installing.finish();
        self.export.stop();
        // No frame comes to hear that the cache starts empty now, and a photo viewed meanwhile may
        // have been written to it since.
        if self.settings.finish() {
            self.last_photos.clear();
        }
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.take_requests(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        #[cfg(test)]
        if PANIC_IN_WINDOW.swap(false, std::sync::atomic::Ordering::Relaxed) {
            panic!("set off on purpose in the window by a test");
        }
        self.take_drops(&ui.ctx().clone());
        // First, so the rows are built once with all that came in, and a picture from before a turn is
        // left out.
        self.poll_marks();
        if !(self.show.filter()).is_offered(&self.settings.in_use.targets) {
            // Its target was changed or removed in Settings.
            self.pick_filter(Filter::All);
        }
        self.refresh();
        self.update_rows();
        self.thumbs.poll();
        self.poll_picture();
        let was_editing = self.is_editing();
        self.check_crop_mode(&ui.ctx().clone());
        self.check_border_mode(&ui.ctx().clone());
        if was_editing && !self.is_editing() {
            // They were pressed for the mode, and not for the photo shown now.
            self.later_keys.clear();
        }
        self.copy_system_info(ui.ctx(), frame);
        self.copy_image.poll(ui.ctx(), &mut self.notice);
        for failure in self.other_apps.poll() {
            self.notice.warn(failure);
        }
        self.details.poll();
        self.update_bursts();
        let check = self.settings.in_use.check_for_updates;
        self.updates.update(ui.ctx(), check);
        // The photos on screen first.
        let near = self.current.near(self.rows.len(), self.other());
        let mut near: Vec<_> = near.map(|(i, _)| i).collect();
        if let Some(other) = self.other() {
            near.insert(near.len().min(1), other);
        }
        let near = near.into_iter();
        let near = near.map(|i| (self.rows[i].key.as_path(), &self.rows[i].photo));
        self.details.want(near);
        if let Some(storage) = frame.storage_mut() {
            self.update_last_folder(storage);
            self.update_last_border(storage);
        }
        self.update_window_title(&ui.ctx().clone());
        let ctx = ui.ctx().clone();
        let in_full_view = self.full_view;
        self.order_keys(&ctx);
        if self.full_view != in_full_view {
            // This pass still draws what was clicked, so the click isn't lost.
            ctx.request_discard("a key opened or closed full view");
        }
        // egui also takes Enter as a click on the widget with keyboard focus, such as Open folder, so
        // that widget gives up its focus first when the key is the window's.
        let enter = ctx.input(|i| {
            i.events.iter().any(|e| {
                matches!(e, egui::Event::Key { key: egui::Key::Enter, pressed: true, modifiers, .. }
                    if self.takes_enter(*modifiers))
            })
        });
        if enter && self.has_keys(&ctx) {
            give_up_focus(&ctx);
        }
        // egui moves the focus on with Tab as the bars are drawn, before `keys` switches sides with it.
        let has_tab = self.beside().is_some() && self.has_keys(&ctx);
        if has_tab && ctx.input(|i| i.modifiers.is_none() && i.key_pressed(egui::Key::Tab)) {
            ctx.memory_mut(|memory| memory.move_focus(egui::FocusDirection::None));
        }
        if in_full_view {
            self.export_bar(ui);
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(look::VIEW))
                .show(ui, |ui| self.full_view(ui));
            self.end_frame(&ctx);
            return;
        }
        let mut bar = egui::Frame::side_top_panel(ui.style());
        bar.inner_margin.top = TOP_BAR_MARGIN;
        bar.inner_margin.bottom = TOP_BAR_MARGIN;
        egui::Panel::top("title")
            .frame(bar)
            .show(ui, |ui| self.top_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| self.status_bar(ui));
        // With no folder there's nothing to show in it, and the button is then in the window's middle.
        if self.scan.is_some() {
            egui::Panel::left("tree")
                .resizable(true)
                .default_size(250.0)
                .min_size(200.0)
                .max_size(500.0)
                .show(ui, |ui| self.side(ui));
        }
        let around = egui::Frame::central_panel(ui.style()).fill(look::VIEW);
        egui::CentralPanel::default()
            .frame(around)
            .show(ui, |ui| self.browser(ui));
        self.end_frame(&ctx);
    }

    /// eframe calls this when the window closes, and on macOS when the system quits Cerno, as at a
    /// logout. A panic that isn't caught ends Cerno before it (D-157).
    fn on_exit(&mut self) {
        if let Some(marker) = &self.marker {
            marker.finish();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(LAST_SECTION, self.settings.section.key().to_owned());
        self.updates.save(storage);
        self.save_last_folder(storage);
        self.update_last_border(storage);
    }
}

/// Whether the left button came up, which ends a click or a drag.
fn is_click(event: &egui::Event) -> bool {
    matches!(
        event,
        egui::Event::PointerButton {
            button: egui::PointerButton::Primary,
            pressed: false,
            ..
        }
    )
}

/// Whether egui moves the keyboard focus with this key.
fn moves_focus(event: &egui::Event) -> bool {
    let egui::Event::Key { key, .. } = event else {
        return false;
    };
    matches!(
        key,
        egui::Key::Tab
            | egui::Key::ArrowUp
            | egui::Key::ArrowDown
            | egui::Key::ArrowLeft
            | egui::Key::ArrowRight
    )
}

/// The keys held down as the click in this frame came up. Those of the frame can differ, when a key
/// was let go of in the same frame. A click from a screen reader has no button, and gets those.
fn click_modifiers(input: &egui::InputState) -> egui::Modifiers {
    match input.events.iter().rfind(|event| is_click(event)) {
        Some(egui::Event::PointerButton { modifiers, .. }) => *modifiers,
        _ => input.modifiers,
    }
}

/// After the number of photos selected, in the status bar.
const SELECTED_WORD: &str = "selected";

/// The current photo's `place` in the view, at the right of a slot `slot` wide. The slot stays empty
/// while the filter shows no photo.
fn show_place(ui: &mut egui::Ui, place: Option<&str>, slot: f32, font: egui::FontId) {
    // As high as the keys beside it, so their texts are on one line.
    let size = egui::vec2(slot, mark_keys::HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
    let Some(place) = place else {
        return;
    };
    let colour = ui.visuals().weak_text_color();
    let right = egui::Align2::RIGHT_CENTER;
    ui.painter()
        .text(rect.right_center(), right, place, font, colour);
    let label = list::place_label(place);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
}

/// The export's Stop button and its progress bar, from the right, for the export's
/// `(done, total, stopping)`. Gives whether Stop was clicked.
fn export_part(ui: &mut egui::Ui, (done, total, stopping): (usize, usize, bool)) -> bool {
    // With an id of its own, so it never takes the keyboard focus from the window.
    let stop = ui.push_id("stop export", |ui| {
        let text = if stopping { STOPPING } else { "Stop" };
        ui.add_enabled(!stopping, egui::Button::new(text))
    });
    let share = done as f32 / total.max(1) as f32;
    let text = format!("Exporting {done} of {total}");
    let bar = egui::ProgressBar::new(share).text(text);
    ui.add(bar.desired_width(export_bar_width(ui, total)));
    stop.inner.clicked()
}

/// The width of the export's progress bar, for an export of `total` photos. It fits the text at its
/// widest, with the bar's margin on each side.
fn export_bar_width(ui: &egui::Ui, total: usize) -> f32 {
    let text = format!("Exporting {total} of {total}");
    let margins = 2.0 * ui.spacing().item_spacing.x;
    (look::text_width(ui, text, egui::TextStyle::Button) + margins).max(EXPORT_BAR)
}

/// The width that the export's Stop button and progress bar take in the status bar, for an export
/// of `total` photos, with the gaps after them.
fn export_width(ui: &egui::Ui, total: usize) -> f32 {
    let gaps = 2.0 * ui.spacing().item_spacing.x;
    look::button_width(ui, STOPPING) + export_bar_width(ui, total) + gaps
}

/// The room the status bar has for the mark keys, the photo's place and the filter's name. It's what the
/// mark counts leave at their widest for this many `photos`, less the room that the other `parts` shown
/// take. So the keys stay as they are while stepping and marking.
fn room_beside_counts(ui: &egui::Ui, photos: usize, parts: f32) -> f32 {
    let counts = job_width(ui, count_status(ui, &list::counts(photos, photos)));
    let gaps = 2.0 * ui.spacing().item_spacing.x + AROUND_KEYS;
    ui.available_width() - counts - parts - gaps
}

/// How wide `job` is, laid out on one line.
fn job_width(ui: &egui::Ui, job: egui::text::LayoutJob) -> f32 {
    ui.fonts_mut(|fonts| fonts.layout_job(job)).size().x
}

/// The status bar's mark counts, such as "3 to delete · 5 to move".
fn count_status(ui: &egui::Ui, counts: &[(usize, &str)]) -> egui::text::LayoutJob {
    let font = egui::TextStyle::Body.resolve(ui.style());
    let (colour, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let mut line = Slots::new(ui);
    for (i, &(n, what)) in counts.iter().enumerate() {
        if i > 0 {
            line.text(DOT, &font, weak);
        }
        line.number(n, &font, colour);
        line.text(&format!(" {what}"), &font, colour);
    }
    line.finish()
}

/// The height of a cell whose thumbnail fits in a box `thumb_height` high: that box, the line under
/// it and the space around them.
fn cell_height(ui: &egui::Ui, thumb_height: f32) -> f32 {
    let line = ui.text_style_height(&egui::TextStyle::Small);
    CELL_MARGIN + thumb_height + LINE_ABOVE + line + LINE_BELOW
}

/// Drops what egui keeps about the scroll area with `salt`, so that it stays at the offset it's
/// given next. Otherwise a scroll that's still on its way carries on, and an offset past the end of
/// the last frame's content springs back.
fn forget_scroll(ui: &egui::Ui, salt: &str) {
    let id = ui.make_persistent_id(egui::IdSalt::new(salt));
    egui::scroll_area::State::default().store(ui.ctx(), id);
}

/// Drops what egui keeps about the scroll area with `salt` when `count` went up since the area was last
/// drawn. A new id for each count would do the same, but egui keeps each id until Cerno closes. The
/// first count has nothing to drop, since a start does that.
fn start_afresh(ui: &egui::Ui, salt: &str, count: u64) {
    let id = ui.make_persistent_id(egui::IdSalt::new(salt));
    let last = ui.data_mut(|data| std::mem::replace(data.get_temp_mut_or(id, 1), count));
    if last != count {
        forget_scroll(ui, salt);
    }
}

/// Whether the view still shows the current photo, or is on its way to it. `was` is the answer for
/// the last frame, and `shown` says that the photo is on screen in this one.
fn still_in_view(ui: &egui::Ui, was: bool, shown: bool) -> bool {
    // A scroll that a key started has none of these.
    let scrolling = ui.input(|i| i.smooth_scroll_delta != egui::Vec2::ZERO || i.pointer.any_down());
    shown || was && !scrolling
}

/// How far to scroll a view `room` long, for the cell that starts at `start` to be in its middle, or
/// as near as the ends of the `whole` content let it.
fn centred(start: f32, cell: f32, room: f32, whole: f32) -> f32 {
    (start - (room - cell) / 2.0).min(whole - room).max(0.0)
}

/// What a cell in the strip or the grid shows.
#[derive(Clone, Copy)]
struct Cell<'a> {
    row: &'a Row,
    mark: Option<&'a Mark>,
    /// It has a crop that Cerno applies.
    cropped: bool,
    bordered: bool,
    /// Its place in its burst, and the line it shares with the frames beside it.
    burst: Option<(Place, Line)>,
    /// It's the current photo.
    on: bool,
    /// It's the other side's photo, in side by side.
    beside: bool,
    /// It's one of the photos selected.
    selected: bool,
}

impl Cell<'_> {
    fn edits(&self) -> &'static str {
        match (self.cropped, self.bordered) {
            (true, true) => "  ·  Cropped  ·  With a border",
            (true, false) => "  ·  Cropped",
            (false, true) => "  ·  With a border",
            (false, false) => "",
        }
    }
}

/// One photo's cell in the strip or the grid: its thumbnail fitted in the middle, and a line under
/// it (D-111). Its label names the photo, its kind, its subfolder and its place in its burst, and
/// says whether it's selected, for screen readers.
fn photo_cell(
    ui: &mut egui::Ui,
    rect: egui::Rect,
    cell: Cell<'_>,
    settings: &Settings,
    thumb: Thumb,
) -> egui::Response {
    let Cell {
        row,
        mark,
        burst,
        on,
        beside,
        selected,
        ..
    } = cell;
    // Not `Sense::click()`, which takes keyboard focus too. The arrow keys move the current photo,
    // and a focused one would look like a second current one.
    let response = ui.allocate_rect(rect, egui::Sense::CLICK);
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::Role::Button, ui.is_enabled(), on, label(cell))
    });
    if !ui.is_rect_visible(rect) {
        return response;
    }
    let inside = rect.shrink(CELL_MARGIN);
    let line = inside.with_max_y(rect.bottom() - LINE_BELOW);
    let line = line.with_min_y(line.bottom() - ui.text_style_height(&egui::TextStyle::Small));
    let frame = inside.with_max_y(line.top() - LINE_ABOVE);
    let tag = mark.and_then(|mark| list::short_tag_texts(mark, &settings.targets));
    photo_line(ui, line, cell, tag);
    if let Some((_, shared)) = burst {
        burst_line(ui, rect, shared);
    }
    // The photo itself, which the outline and the delete mark go on. A portrait photo is narrower
    // than the box.
    let mut photo = frame;
    let mut failed_sign = None;
    match thumb {
        Thumb::Ready(texture) => {
            // A photo marked for delete shows dimmed.
            let tint = match mark {
                Some(Mark::Delete) => look::DIMMED,
                _ => egui::Color32::WHITE,
            };
            photo = paint_fitted(ui, texture, frame, tint);
        }
        // A box squeezed to nothing.
        _ if !frame.is_positive() => {}
        Thumb::Loading => {
            ui.painter()
                .rect_filled(frame, 2.0, ui.visuals().faint_bg_color);
        }
        Thumb::Failed => {
            ui.painter().rect_stroke(
                frame,
                2.0,
                egui::Stroke::new(1.0, look::EDGE),
                egui::StrokeKind::Inside,
            );
            let side = frame.size().min_elem().min(FAILED_SIGN);
            let side = egui::Vec2::splat(side);
            failed_sign = Some(egui::Rect::from_center_size(frame.center(), side));
        }
    }
    // Around the photo itself, with a gap that keeps it apart from the photo's own colours
    // (D-119). Each ring's width and colour, from the photo out. They fit in the cell's margin.
    let rings: &[(f32, egui::Color32)] = match (on || beside, selected) {
        (true, true) => &[(2.0, look::HERE), (1.0, look::SELECTED)],
        (true, false) => &[(3.0, look::HERE)],
        (false, true) => &[(2.0, look::SELECTED)],
        (false, false) if response.hovered() => &[(1.0, look::EDGE)],
        (false, false) => &[],
    };
    if photo.is_positive() {
        let mut edge = photo.expand(OUTLINE_GAP);
        for &(width, colour) in rings {
            let stroke = egui::Stroke::new(width, colour);
            // The other side's photo has a dashed one.
            if beside && colour == look::HERE {
                dashed_outline(ui, edge.expand(width / 2.0), stroke);
            } else {
                ui.painter()
                    .rect_stroke(edge, 0.0, stroke, egui::StrokeKind::Outside);
            }
            edge = edge.expand(width);
        }
    }
    if mark == Some(&Mark::Delete) && photo.is_positive() {
        match settings.delete_mark {
            DeleteMark::Dot => delete_dot(ui, photo),
            DeleteMark::Cross => delete_cross(ui, photo),
        }
    }
    // Over the cross, which meets in the same place.
    if let Some(sign) = failed_sign {
        look::warning_sign(ui.painter(), sign);
    }
    // The line has only the target's key, so its name is here.
    let about = || {
        let target = mark.and_then(|mark| list::tag_texts(mark, &settings.targets)?.next());
        let target = target.map_or(String::new(), |target| format!("  ·  {target}"));
        format!("{}{target}{}", row.name, cell.edits())
    };
    // `on_hover_text` would make the text for every thumbnail on every frame.
    ui.ctx()
        .accesskit_node_builder(response.id, |node| node.set_description(about()));
    response.on_hover_ui(|ui| {
        // A mark made while it shows makes it longer.
        ui.set_max_width(ui.spacing().tooltip_width);
        ui.label(about());
    })
}

/// The line under a thumbnail (D-111): the end of the photo's name, the badges of its kind, crop and border,
/// and at the right the first of the `tag` texts that fits.
fn photo_line(ui: &egui::Ui, line: egui::Rect, cell: Cell<'_>, tag: Option<TagTexts<'_>>) {
    let Cell {
        row,
        cropped,
        bordered,
        on,
        ..
    } = cell;
    // What a cell in a tiny window has no room for is cut off. A tag keeps room for its colour, which
    // shows the mark even with no text.
    let kept = tag.as_ref().map_or(0.0, |_| 2.0 * TAG_PADDING + LINE_GAP);
    let painter = ui.painter_at(line.with_max_x(line.right() - kept));
    let font = egui::TextStyle::Small.resolve(ui.style());
    let (text, weak) = (ui.visuals().text_color(), ui.visuals().weak_text_color());
    let write = |left: f32, part: &str, colour| {
        let at = egui::pos2(left, line.top());
        let written = painter.text(at, egui::Align2::LEFT_TOP, part, font.clone(), colour);
        written.right() + LINE_GAP
    };
    let number = if on { text } else { weak };
    let mut left = write(line.left(), list::name_end(&row.name), number);
    if let Some(badge) = list::kind_badge(row.kind) {
        left = write(left, badge, weak);
    }
    if cropped {
        crop::badge(&painter, line, left, weak);
        left += crop::badge_width(line.height()) + LINE_GAP;
    }
    if bordered {
        crop::border_badge(&painter, line, left, weak);
        left += crop::BORDER_BADGE_WIDTH + LINE_GAP;
    }
    let Some(tag) = tag else {
        return;
    };
    let room = line.right() - left - 2.0 * TAG_PADDING;
    // With no room for any of them, the tag has no text.
    let text = look::first_that_fits(ui, tag, room, &egui::TextStyle::Small);
    let width = text.as_ref().map_or(0.0, |text| text.size().x) + 2.0 * TAG_PADDING;
    let fill = line.with_min_x(line.right() - width);
    let painter = ui.painter_at(line);
    painter.rect_filled(fill, 2.0, look::MOVE);
    if let Some(text) = text {
        let at = fill.min + egui::vec2(TAG_PADDING, 0.0);
        painter.galley(at, text, look::ON_MOVE);
    }
}

/// The line that the frames of a burst share (D-99), at the bottom of the cell in `rect`. It reaches the
/// edge of the cell on a side where the burst goes on, so the lines of two cells are one.
fn burst_line(ui: &egui::Ui, rect: egui::Rect, line: Line) {
    let end = |goes_on: bool| if goes_on { 0.0 } else { CELL_MARGIN };
    let (gap, thickness) = BURST_LINE;
    let top = rect.bottom() - LINE_BELOW + gap;
    let line = egui::Rect::from_min_max(
        egui::pos2(rect.left() + end(line.before), top),
        egui::pos2(rect.right() - end(line.after), top + thickness),
    );
    let line = line.round_to_pixels(ui.pixels_per_point());
    ui.painter().rect_filled(line, 0.0, look::BURST);
}

/// The mark on a photo marked for delete: a red dot with a cross and a thin white ring, in the top
/// right corner of `photo` (D-111). Drawn as lines, since the fonts have no such sign.
fn delete_dot(ui: &egui::Ui, photo: egui::Rect) {
    // The dot and its inset are 22 points across. On a photo too thin for that, such as a
    // panorama, all of it shrinks to fit the shorter side, so it stays on the photo.
    let scale = (photo.size().min_elem() / 22.0).min(1.0);
    let (radius, inset) = (9.0 * scale, 2.0 * scale);
    let centre = photo.right_top() + egui::vec2(-radius - inset, radius + inset);
    let painter = ui.painter();
    painter.circle_filled(centre, radius, look::DELETE);
    // The ring makes the dot stand out on a red photo too.
    let ring = egui::Stroke::new(1.5 * scale, look::ON_DELETE);
    painter.circle_stroke(centre, radius + ring.width / 2.0, ring);
    let stroke = egui::Stroke::new(2.0 * scale, look::ON_DELETE);
    let d = radius * 0.45;
    for arm in [egui::vec2(d, d), egui::vec2(d, -d)] {
        painter.line_segment([centre - arm, centre + arm], stroke);
    }
}

/// The other mark on a photo marked for delete: a red cross over all of `photo` (D-111), of two
/// slightly bent strokes with a dark edge.
fn delete_cross(ui: &egui::Ui, photo: egui::Rect) {
    // Where each stroke starts, the point it bends towards and where it ends, as parts of the photo.
    const STROKES: [[(f32, f32); 3]; 2] = [
        [(0.07, 0.09), (0.55, 0.47), (0.93, 0.93)],
        [(0.93, 0.07), (0.44, 0.55), (0.06, 0.91)],
    ];
    // Thinner on a photo too thin for it, such as a panorama, but never too faint to see.
    let width = (photo.size().min_elem() * 0.08).clamp(1.0, 4.0);
    let painter = ui.painter();
    // The edge of both first, so neither cuts through the other's red.
    for (width, colour) in [(width * 1.5, look::CROSS_EDGE), (width, look::DELETE_CROSS)] {
        for stroke in STROKES {
            let points = stroke.map(|(x, y)| photo.min + egui::vec2(x, y) * photo.size());
            painter.add(egui::epaint::QuadraticBezierShape::from_points_stroke(
                points,
                false,
                egui::Color32::TRANSPARENT,
                egui::Stroke::new(width, colour),
            ));
            for end in [points[0], points[2]] {
                painter.circle_filled(end, width / 2.0, colour);
            }
        }
    }
}

/// A photo's name, kind, subfolder, place in its burst, mark, crop, border and selection, as a screen
/// reader says them.
fn label(cell: Cell<'_>) -> String {
    let Cell {
        row,
        mark,
        burst,
        beside,
        selected,
        ..
    } = cell;
    let mut text = format!("{}  ·  {}", row.name, list::kind_label(row.kind));
    if let Some(sub) = &row.subfolder {
        text.push_str(&format!("  ·  {}", sub.display()));
    }
    if let Some((place, _)) = burst {
        text.push_str(&format!("  ·  {}", place.label()));
    }
    if let Some(mark) = mark {
        text.push_str(&format!("  ·  {}", list::mark_label(mark)));
    }
    text.push_str(cell.edits());
    if beside {
        text.push_str("  ·  On the other side");
    }
    if selected {
        text.push_str("  ·  Selected");
    }
    text
}

/// Paints `texture` as big as fits in `frame`, in the middle of it, so a portrait photo stands
/// upright with space either side. Gives the rect it painted.
pub(crate) fn paint_fitted(
    ui: &egui::Ui,
    texture: &egui::TextureHandle,
    frame: egui::Rect,
    tint: egui::Color32,
) -> egui::Rect {
    let size = texture.resolution_vec2();
    if !frame.is_positive() || size.min_elem() <= 0.0 {
        return frame;
    }
    let scale = (frame.width() / size.x).min(frame.height() / size.y);
    let fitted = egui::Rect::from_center_size(frame.center(), size * scale);
    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
    ui.painter().image(texture.id(), fitted, whole, tint);
    fitted
}

/// Whether to rebuild the rows now, with `wait` to go until it's their turn. A picked folder shows at
/// once, and so does a scan that has just finished.
fn rebuild_now(picked_folder: bool, just_done: bool, wait: Duration) -> bool {
    picked_folder || just_done || wait.is_zero()
}

/// What tells whether a photo's files are still changing.
#[derive(Clone, Copy)]
struct Changing<'a> {
    scan: Option<&'a Scan>,
    changed: &'a HashSet<PathBuf>,
}

impl Changing<'_> {
    /// Whether another app may still be writing the photo, or it's about to load again. Then it's no
    /// wonder when it can't be shown.
    fn has(self, key: &Path, photo: &Photo) -> bool {
        self.changed.contains(key)
            || (self.scan).is_some_and(|scan| scan.scanned().is_unsettled(photo))
    }
}

/// What to show for a photo's picture. One whose files are changing isn't said to have failed.
fn picture_of<'a>(
    picture: &'a Picture,
    changing: Changing<'_>,
    key: &Path,
    photo: &Photo,
) -> Shown<'a> {
    match picture.get(key) {
        Shown::Failed if changing.has(key, photo) => Shown::Loading,
        shown => shown,
    }
}

/// What the mouse or the trackpad does to a picture in one frame.
struct Hand {
    /// How far to move it.
    pan: egui::Vec2,
    /// What to multiply its zoom by.
    zoom: f32,
}

/// What the wheel, a pinch and a drag with one of these `buttons` do on `response`.
fn hand_on(ui: &egui::Ui, response: &egui::Response, buttons: &[egui::PointerButton]) -> Hand {
    let mut hand = Hand {
        pan: egui::Vec2::ZERO,
        zoom: 1.0,
    };
    if response.hovered() {
        // A pinch gives its own factor, as does scrolling with Ctrl or Cmd held (D-122).
        let (scroll, zoom, source) =
            ui.input(|i| (i.smooth_scroll_delta, i.zoom_delta(), i.scroll_source()));
        hand.zoom = zoom;
        if let Some(egui::MouseWheelSource::Trackpad | egui::MouseWheelSource::Momentum) = source {
            // Two fingers moved across a Mac's trackpad, and the glide after them, move
            // the photo. A Magic Mouse gives the same. Only macOS tells them from a wheel.
            hand.pan = scroll;
        } else {
            // A notch of a wheel, about 50 points, zooms by about a fifth.
            hand.zoom *= 2f32.powf(scroll.y / 200.0);
        }
    }
    if buttons.iter().any(|&button| response.dragged_by(button)) {
        hand.pan += response.drag_delta();
    }
    hand
}

/// The longest time between the two clicks of a double-click, in seconds.
fn double_click_delay(ui: &egui::Ui) -> f64 {
    ui.options(|options| options.input_options.max_double_click_delay)
}

/// A dashed outline along `edge`, with a corner of the line at each corner.
fn dashed_outline(ui: &egui::Ui, edge: egui::Rect, stroke: egui::Stroke) {
    let half = stroke.width / 2.0;
    let sides = [
        (edge.left_top(), edge.right_top(), egui::vec2(half, 0.0)),
        (edge.right_top(), edge.right_bottom(), egui::vec2(0.0, half)),
        (
            edge.right_bottom(),
            edge.left_bottom(),
            egui::vec2(-half, 0.0),
        ),
        (edge.left_bottom(), edge.left_top(), egui::vec2(0.0, -half)),
    ];
    for (from, to, past) in sides {
        let (from, to) = (from - past, to + past);
        // An odd number of dashes and gaps as long, so each side starts and ends with a dash.
        let length = (to - from).length();
        let parts = 2.0 * (length / (2.0 * DASH)).round().max(1.0) + 1.0;
        let dash = length / parts;
        let line = egui::Shape::dashed_line(&[from, to], stroke, dash, dash);
        ui.painter().extend(line);
    }
}

/// What to show for a photo's thumbnail, as `picture_of` does for its picture.
fn thumb_of<'a>(thumbs: &'a mut Thumbs, changing: Changing<'_>, row: &Row) -> Thumb<'a> {
    match thumbs.get(&row.key) {
        Thumb::Failed if changing.has(&row.key, &row.photo) => Thumb::Loading,
        thumb => thumb,
    }
}

/// Whether `folder` has a photo that the plan could have besides those shown: one whose mark hasn't been
/// read, or a marked one outside the view of `selected`. The view leaves out the photos in the `export`
/// folders under `selected` (D-31).
fn may_have_more(
    folder: &Folder,
    (selected, export): (&Path, &ExportFolder),
    marks: &Marks,
) -> bool {
    more_in(folder, (selected, export), marks, false)
}

/// What `may_have_more` gives for `folder`, which is `left_out` of the view when a folder above it is.
fn more_in(
    folder: &Folder,
    (selected, export): (&Path, &ExportFolder),
    marks: &Marks,
    left_out: bool,
) -> bool {
    let path = folder.path();
    let left_out = left_out || path != selected && path.starts_with(selected) && export.is(path);
    let outside = left_out || !path.starts_with(selected);
    let counts = |photo: &Photo| {
        photo.key().is_some_and(|key| match marks.known(key) {
            None => true,
            Some(mark) => outside && matches!(mark, Ok(Some(_))),
        })
    };
    folder.photos().iter().any(counts)
        || (folder.children().iter())
            .any(|child| more_in(child, (selected, export), marks, left_out))
}

/// One folder in the tree with its count, which includes its subfolders but not the `export` folders
/// in them (D-31), then its subfolders under it. The top folder starts open. The `selected` folder's
/// row is lit, with a blue bar on its left (D-119). `show` opens the folders it's in and scrolls to
/// it, until the whole row is in view.
fn folder_row(
    ui: &mut egui::Ui,
    folder: &Folder,
    top: bool,
    (selected, export): (Option<&Path>, &ExportFolder),
    show: &mut bool,
    picked: &mut Option<PathBuf>,
) {
    let on = selected == Some(folder.path());
    // Keeps a place under the row's text, for the light that's drawn once its height is known.
    let under = ui.painter().add(egui::Shape::Noop);
    let row =
        |ui: &mut egui::Ui, picked: &mut Option<PathBuf>| {
            // The count and the read error are laid out first and keep their full width. The name
            // gets the rest and is cut short to fit.
            let extend = Some(egui::TextWrapMode::Extend);
            let count = folder.photos_in_view(export);
            let count =
                (count > 0).then(|| {
                    egui::WidgetText::from(egui::RichText::new(count.to_string()).weak())
                        .into_galley(ui, extend, f32::INFINITY, egui::TextStyle::Body)
                });
            let error = folder.error().map(|e| {
                let warning = look::Warning::new(ui, "can't read", f32::INFINITY);
                (warning, e.to_string())
            });
            let gap = ui.spacing().item_spacing.x;
            let tail: f32 = (count.iter().map(|c| c.size()))
                .chain(error.iter().map(|(warning, _)| warning.size()))
                .map(|size| size.x + gap)
                .sum();
            let name = ui
                .scope(|ui| {
                    ui.set_max_width((ui.available_width() - tail).max(40.0));
                    // The whole row is lit instead.
                    ui.visuals_mut().selection.bg_fill = egui::Color32::TRANSPARENT;
                    let text = ui.visuals().text_color();
                    ui.visuals_mut().widgets.inactive.fg_stroke.color = text;
                    let mut name = egui::RichText::new(display_name(folder.path()));
                    if on {
                        name = name.family(look::bold());
                    }
                    ui.selectable_label(on, name)
                })
                .inner;
            if name.clicked() {
                *picked = Some(folder.path().to_path_buf());
            }
            if let Some(count) = count {
                ui.add(egui::Label::new(count));
            }
            if let Some((warning, why)) = error {
                warning.show(ui).on_hover_text(why);
            }
        };
    let shown = if folder.children().is_empty() {
        ui.horizontal(|ui| {
            ui.add_space(ui.spacing().icon_width + ui.spacing().item_spacing.x);
            row(ui, picked);
        })
    } else {
        let id = ui.make_persistent_id(folder.path());
        let mut state = CollapsingState::load_with_default_open(ui.ctx(), id, top);
        if *show && !on && selected.is_some_and(|s| s.starts_with(folder.path())) {
            state.set_open(true);
        }
        let (arrow, header, _) = state.show_header(ui, |ui| row(ui, picked)).body(|ui| {
            for child in folder.children() {
                folder_row(ui, child, false, (selected, export), show, picked);
            }
        });
        // egui's own arrow looks the same with keyboard focus as without.
        if arrow.has_focus() {
            let outline = egui::Stroke::new(2.0, look::HERE);
            let kind = egui::StrokeKind::Outside;
            ui.painter().rect_stroke(arrow.rect, 2.0, outline, kind);
        }
        header
    };
    if on {
        // Across the whole panel, past its margin.
        let light = look::current_row(ui.clip_rect().x_range(), shown.response.rect.y_range());
        ui.painter().set(under, light);
        if *show {
            // While a folder it's in opens, the row is cut off, or isn't in its place yet.
            let (row, seen) = (shown.response.rect.y_range(), ui.clip_rect().y_range());
            *show = !(seen.contains(row.min) && seen.contains(row.max));
            if *show {
                shown.response.scroll_to_me(None);
            }
        }
    }
}

/// Why the photo can't be cropped, when its crop is tilted (D-184).
fn tilted_crop(photo: &Photo) -> String {
    let name = photo.base().to_string_lossy();
    format!(
        "Can't crop {name}: another app tilted its crop, and Cerno leaves a tilted crop as it is."
    )
}

/// The scale to load a picture at that shows at `scale`. It goes up in steps, so the picture isn't loaded
/// again for each step of a border's width. `preview` is the scale of the preview in the photo's RAF. While
/// that's enough, it isn't passed, since the raw looks different and an export of this size doesn't use it.
fn stepped(scale: f32, preview: Option<f32>) -> f32 {
    let step = PICTURE_STEP.powf(scale.log(PICTURE_STEP).ceil());
    match preview {
        Some(preview) if scale <= preview => step.min(preview),
        _ => step,
    }
}

/// The message for a `border` that was saved to `photos` photos, or removed.
fn border_saved(border: Option<Border>, photos: usize) -> String {
    match (border, photos) {
        (None, _) => "Border removed.".to_owned(),
        (Some(_), 1) => "Border saved. Export adds it.".to_owned(),
        (Some(_), photos) => format!("Border saved to {photos} photos. Export adds it."),
    }
}

/// Whether `now` is the same mark as `mark`, or neither is there. A move is the same when it goes to the same
/// folder, however that's written.
fn is_mark(now: Option<&Mark>, mark: Option<&Mark>) -> bool {
    match (now, mark) {
        (Some(Mark::Move(now)), Some(Mark::Move(mark))) => list::same_folder(now, mark),
        _ => now == mark,
    }
}

/// The message for a key that gave the selected photos `mark`, or cleared their marks. `photos` is how many
/// of them it changed.
fn marks_changed(mark: Option<&Mark>, photos: usize, targets: &[MoveTarget]) -> String {
    let count = list::photos(photos);
    let Some(mark) = mark else {
        return match photos {
            0 => "None of the selected photos has a mark.".to_owned(),
            1 => format!("Mark cleared from {count}."),
            _ => format!("Marks cleared from {count}."),
        };
    };
    if photos == 0 {
        return "The selected photos already have this mark.".to_owned();
    }
    match list::tag_texts(mark, targets).and_then(|mut texts| texts.next()) {
        Some(target) => format!("{count} marked for {target}."),
        None => format!("{count} {}.", list::mark_label(mark)),
    }
}

/// What `key` does in border `mode`, which has no zoom.
fn border_mode_key(mode: &BorderMode, key: egui::Key) -> Option<Act> {
    use border_mode::BarButton;
    Some(match key {
        egui::Key::B => Act::Border,
        egui::Key::Enter => Act::BorderBar(BarButton::Save),
        // It leaves the field for the colour's code first.
        egui::Key::Escape if mode.was_typing() => return None,
        egui::Key::Escape => Act::BorderBar(BarButton::Cancel),
        egui::Key::Backspace => Act::BorderBar(BarButton::Remove),
        _ => return None,
    })
}

/// Gives the photo with the key `old` its new `key` in `shapes`.
fn rename(shapes: &mut [(PathBuf, picture::Shape)], old: &Path, key: &Path) {
    for (seen, _) in shapes {
        if seen == old {
            *seen = key.to_path_buf();
        }
    }
}

/// Takes the keyboard focus from the control that has it.
fn give_up_focus(ctx: &egui::Context) {
    ctx.memory_mut(|memory| {
        if let Some(id) = memory.focused() {
            memory.surrender_focus(id);
        }
    });
}

/// Shows `text` in the middle of `ui`. One that wraps is centred too, rather than stretched to both
/// sides.
fn in_the_middle(ui: &mut egui::Ui, text: String) {
    let middle =
        egui::Layout::centered_and_justified(egui::Direction::TopDown).with_cross_justify(false);
    ui.with_layout(middle, |ui| ui.weak(text));
}

/// `text` in the body font on one line, cut short past `max`.
fn one_line(ui: &egui::Ui, text: String, max: f32) -> Arc<egui::Galley> {
    let truncate = Some(egui::TextWrapMode::Truncate);
    egui::WidgetText::from(text).into_galley(ui, truncate, max, egui::TextStyle::Body)
}

/// The folder a file dropped on the window or sent by the system stands for (D-161). None for a
/// folder, or a path that isn't there, which open as they are.
fn folder_of_file(path: &Path) -> Option<&Path> {
    path.parent().filter(|_| path.is_file())
}

/// `path` with its links resolved, so the tree and the title show real names. A link to a file keeps its
/// own name, since the scan lists it in the folder that holds the link (D-75).
pub fn real_path(path: &Path) -> std::io::Result<PathBuf> {
    match (path.parent(), path.file_name()) {
        (Some(folder), Some(name)) if path.is_symlink() && path.is_file() => {
            // The parent of a bare name is "", which stands for the current folder.
            Ok(folder.join(".").canonicalize()?.join(name))
        }
        _ => path.canonicalize(),
    }
}

/// The folder that `path` opens, and the key of the photo shown in it, which only a photo gives
/// (D-161). Links are resolved first, as for a path given on the command line. The key is the photo's JPEG when it has one, so a RAF's JPEG is looked for.
fn folder_and_photo(path: PathBuf) -> (PathBuf, Option<PathBuf>) {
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

/// A file's or a folder's own name, or the whole path for a folder that has none, such as `/`.
pub(crate) fn display_name(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

#[cfg(test)]
mod props;
mod side_by_side;

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::Storage;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};
    use std::fs::{self, File};
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use cerno_core::system_info::{Details, Latest};

    use crate::installing::State;
    use crate::other_apps::Action;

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
    pub(super) fn settle(app: &mut App) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !app.scan.as_ref().unwrap().scanned().is_done() {
            assert!(Instant::now() < deadline, "the scan never ended");
            app.refresh();
            std::thread::sleep(Duration::from_millis(1));
        }
        app.refresh();
    }

    #[test]
    fn a_photo_whose_mark_isnt_read_may_be_one_for_the_plan() {
        let tmp = shoot(&["a.jpg", "day1/b.jpg", "day2/c.jpg"]);
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
        settle(&mut app);
        let scan = app.scan.as_ref().unwrap();
        let tree = scan.scanned().tree().unwrap();
        let rows = list::rows(scan.scanned(), tmp.path());
        let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
        let mut marks = Marks::new(&ctx);
        let none = &ExportFolder::None;
        let more = |selected: &Path, marks: &Marks| may_have_more(tree, (selected, none), marks);
        // Nothing is read, wherever the photo is.
        assert!(more(tmp.path(), &marks) && more(&day1, &marks));
        cerno_core::write_mark(&rows.last().unwrap().photo, Some(&Mark::Delete)).unwrap();
        for row in &rows {
            assert!(more(tmp.path(), &marks));
            marks.read_now(row);
        }
        // Only the one in day2 has a mark, which counts when that folder isn't the one shown.
        assert!(!more(tmp.path(), &marks));
        assert!(more(&day1, &marks));
        assert!(!more(&day2, &marks));
    }

    #[test]
    fn a_marked_copy_in_the_export_folder_may_be_one_for_the_plan_from_the_folders_above() {
        let tmp = shoot(&["a.jpg", "export/a_share.jpg"]);
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
        settle(&mut app);
        let scan = app.scan.as_ref().unwrap();
        let tree = scan.scanned().tree().unwrap();
        let rows = list::rows(scan.scanned(), tmp.path());
        let mut marks = Marks::new(&ctx);
        let copy = rows.iter().find(|row| row.name == "a_share").unwrap();
        cerno_core::write_mark(&copy.photo, Some(&Mark::Delete)).unwrap();
        for row in &rows {
            marks.read_now(row);
        }
        let export = ExportFolder::new("./export", None);
        let in_export = tmp.path().join("export");
        // The view of the top folder leaves the copy out, so its mark is one in another folder.
        assert!(may_have_more(tree, (tmp.path(), &export), &marks));
        assert!(!may_have_more(
            tree,
            (tmp.path(), &ExportFolder::None),
            &marks
        ));
        // In the export folder's own view, it shows.
        assert!(!may_have_more(tree, (&in_export, &export), &marks));
    }

    #[test]
    fn photos_and_marks_that_come_to_another_folder_are_read_after_the_plan_was_open() {
        let tmp = shoot(&["day1/b.jpg", "day2/c.jpg"]);
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
        settle(&mut app);
        app.select_folder(tmp.path().join("day1"));
        app.refresh();
        // As the plan does when it opens.
        let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path());
        for row in &rows {
            app.marks.read_now(row);
        }
        app.all_marks = true;
        assert!(!app.more_marked());
        let wait = |app: &mut App, what: &str, done: &dyn Fn(&mut App) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(20);
            while !done(app) {
                assert!(Instant::now() < deadline, "{what} never came");
                std::thread::sleep(Duration::from_millis(1));
                app.refresh();
                app.marks.poll();
            }
        };
        let new = tmp.path().join("day2/d.jpg");
        std::fs::copy(tmp.path().join("day2/c.jpg"), &new).unwrap();
        let folders = vec![tmp.path().join("day2")];
        app.scan.as_ref().unwrap().read_again(folders);
        wait(&mut app, "the new photo", &|app| app.marks.is_known(&new));
        assert!(!app.more_marked());
        cerno_core::write_mark(&rows[1].photo, Some(&Mark::Delete)).unwrap();
        wait(&mut app, "the new mark", &App::more_marked);
    }

    fn names(app: &App) -> Vec<&str> {
        app.rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn u_reads_the_marks_that_havent_come_in_yet() {
        let (_tmp, mut app) = open_jpegs(4);
        for row in &app.rows[1..3] {
            cerno_core::write_mark(&row.photo, Some(&Mark::Delete)).unwrap();
        }
        // Nothing asks for them again until the rows are rebuilt.
        app.marks.clear();
        app.go_to_unmarked(false);
        assert_eq!(app.current.index(), Some(3));
        app.marks.clear();
        app.go_to_unmarked(true);
        assert_eq!(app.current.index(), Some(0));
    }

    #[test]
    fn u_says_that_the_unmarked_filter_may_still_let_a_photo_in() {
        for (filter, text) in [
            (Filter::All, "No unmarked photo after this one."),
            (
                Filter::Unmarked,
                "No unmarked photo after this one yet. Cerno is still reading the folder.",
            ),
        ] {
            let (_tmp, mut app) = open_jpegs(1);
            read_marks(&mut app);
            app.pick_filter(filter);
            // Nothing asks for them again until the rows are rebuilt.
            app.marks.clear();
            let mut harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            harness.input_mut().events.push(key_down(egui::Key::U));
            harness.run_steps(2);
            harness.get_by_label(text);
        }
    }

    #[test]
    fn u_goes_through_the_photos_the_filter_shows() {
        let (_tmp, mut app) = deletes_shown();
        app.go_to_unmarked(false);
        assert_eq!(shown(&app), "Bce", "d and f are hidden");
        // One whose mark changed stays in view.
        app.current.pick(&app.rows, 2);
        app.mark(MarkKey::Clear);
        app.current.pick(&app.rows, 0);
        app.go_to_unmarked(false);
        assert_eq!(shown(&app), "bcE");
    }

    #[test]
    fn u_says_that_a_scan_may_still_find_an_unmarked_photo() {
        let (tmp, app) = open_jpegs(1);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        // It has ended only once a frame has taken in what it sent.
        app.scan = Some(Scan::start(tmp.path().to_path_buf(), || {}));
        app.go_to_unmarked(false);
        // A message shows from the frame after its first.
        harness.run_steps(2);
        harness.get_by_label(
            "No unmarked photo after this one yet. Cerno is still reading the folder.",
        );
    }

    #[test]
    fn a_change_seen_just_before_a_folder_is_opened_again_still_goes_past_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("open");
        std::fs::create_dir(&root).unwrap();
        // Both have the same size and time.
        let mut jpegs = [(30, 20), (20, 30)].map(|(w, h)| crate::thumbs::tests::jpeg(w, h));
        let len = jpegs[0].len().max(jpegs[1].len());
        let key = root.join("a.jpg");
        let mut put = |i: usize| {
            jpegs[i].resize(len, 0);
            std::fs::write(&key, &jpegs[i]).unwrap();
            let file = std::fs::File::options().write(true).open(&key).unwrap();
            file.set_modified(std::time::SystemTime::UNIX_EPOCH)
                .unwrap();
        };
        put(0);
        let cache = Arc::new(Cache::new(
            &tmp.path().join("cache"),
            cerno_core::DEFAULT_LIMIT,
        ));
        let ctx = egui::Context::default();
        let mut app = App::new(&ctx, Some(root.clone()), Some(cache));
        let shape = |app: &mut App| {
            settle(app);
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                app.thumbs.poll();
                let photos = app.rows.iter().map(|row| (row.key.as_path(), &row.photo));
                app.thumbs.want(photos);
                if let Thumb::Ready(texture) = app.thumbs.get(&key) {
                    return texture.resolution();
                }
                assert!(Instant::now() < deadline, "the thumbnail never came");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        assert_eq!(shape(&mut app), [30, 20]);
        put(1);
        app.changed.insert(key.clone());
        app.open(root);
        assert_eq!(shape(&mut app), [20, 30]);
    }

    #[test]
    fn the_photo_last_viewed_is_kept_by_its_new_name_when_its_jpeg_changes() {
        let tmp = shoot(&["a.jpg", "b.jpg", "b.raf"]);
        let root = tmp.path().to_path_buf();
        let mut app = App::new(&egui::Context::default(), Some(root.clone()), None);
        settle(&mut app);
        app.current.pick(&app.rows, 1);
        app.keep_viewed();
        assert_eq!(app.last_photos.get(&root), Some(&*root.join("b.jpg")));
        let jpeg = root.join("b.jpeg");
        std::fs::rename(root.join("b.jpg"), &jpeg).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while app.current.key() != Some(&jpeg) {
            assert!(Instant::now() < deadline, "the new JPEG never came");
            app.refresh();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(app.last_photos.get(&root), Some(&*jpeg));
    }

    #[test]
    fn a_photo_stays_zoomed_when_its_jpeg_takes_a_duplicates_name() {
        let tmp = shoot(&["a.raf"]);
        let root = tmp.path().to_path_buf();
        let [jpeg, duplicate] = ["a.jpeg", "a.jpg"].map(|name| root.join(name));
        fs::write(&jpeg, crate::thumbs::tests::jpeg(400, 300)).unwrap();
        fs::write(&duplicate, crate::thumbs::tests::jpeg(200, 100)).unwrap();
        let mut app = App::new(&egui::Context::default(), Some(root), None);
        settle(&mut app);
        let deadline = Instant::now() + Duration::from_secs(20);
        let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
        let load = |app: &mut App, keys: &[&PathBuf]| {
            while keys
                .iter()
                .any(|key| app.picture.full(key).is_none() || app.picture.is_outdated(key))
            {
                assert!(Instant::now() < deadline, "the pictures never came");
                std::thread::sleep(Duration::from_millis(1));
                app.poll_picture();
                app.want_near(space, 1.0);
            }
        };
        // The duplicate's picture is loaded beforehand, as its neighbour.
        load(&mut app, &[&jpeg, &duplicate]);
        assert_eq!(app.current.key(), Some(&*jpeg));
        let size = egui::vec2(400.0, 300.0);
        app.zoom.toggle(size, space, 1.0, space.center());
        fs::rename(&jpeg, &duplicate).unwrap();
        while app.current.key() != Some(&*duplicate) {
            assert!(Instant::now() < deadline, "the new JPEG never came");
            app.refresh();
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(app.picture.is_outdated(&duplicate));
        app.poll_picture();
        assert!(!app.zoom.is_fit());
        load(&mut app, &[&duplicate]);
        assert_eq!(app.picture.full(&duplicate), Some((400, 300)));
        assert!(!app.zoom.is_fit());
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
    fn the_export_folder_set_in_settings_is_left_out_of_the_folders_above_it() {
        let tmp = shoot(&[
            "a.jpg",
            "export/a_share.jpg",
            "x/b.jpg",
            "x/export/b_share.jpg",
        ]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        let mut shown = names(&app);
        shown.sort_unstable();
        assert_eq!(shown, ["a", "b"]);
        // Another export folder in Settings shows the copies in the old one.
        app.settings.in_use.export_folder = "./x".into();
        app.refresh();
        let mut shown = names(&app);
        shown.sort_unstable();
        assert_eq!(shown, ["a", "a_share"]);
        app.select_folder(tmp.path().join("x"));
        app.refresh();
        let mut shown = names(&app);
        shown.sort_unstable();
        assert_eq!(shown, ["b", "b_share"]);
    }

    /// The window's app on photos a to f, of which b, c and e are marked for delete. Target 1 is
    /// `./picks`. The filter is on Delete.
    fn deletes_shown() -> (tempfile::TempDir, App) {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg", "f.jpg"]);
        mark_deletes(tmp.path(), &["b", "c", "e"]);
        let mut app = with_picks(tmp.path());
        app.pick_filter(Filter::Delete);
        read_marks(&mut app);
        (tmp, app)
    }

    /// Marks these JPEGs of `folder` for delete, before the window opens it.
    fn mark_deletes(folder: &Path, names: &[&str]) {
        for name in names {
            let photo = cerno_core::pair([folder.join(format!("{name}.jpg"))]).remove(0);
            cerno_core::write_mark(&photo, Some(&Mark::Delete)).unwrap();
        }
    }

    /// The window's app on `folder`, with `./picks` as target 1.
    fn with_picks(folder: &Path) -> App {
        let mut settings = Settings::default();
        settings.targets[0].folder = "./picks".into();
        let app = App::new(&egui::Context::default(), Some(folder.to_path_buf()), None);
        let mut app = app.with_settings(None, settings, None);
        settle(&mut app);
        app
    }

    /// Gives the photo a sidecar with no mark that can't be written to.
    fn make_read_only(row: &Row) {
        crate::marks::tests::write_other_sidecar(row);
        let sidecar = row.key.with_extension("xmp");
        let mut permissions = fs::metadata(&sidecar).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&sidecar, permissions).unwrap();
    }

    /// Takes in marks, as frames would, until `done`.
    fn poll_marks_until(app: &mut App, done: impl Fn(&App) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(app) {
            assert!(Instant::now() < deadline, "the marks never came");
            std::thread::sleep(Duration::from_millis(1));
            app.poll_marks();
            app.update_rows();
        }
    }

    pub(super) fn read_marks(app: &mut App) {
        poll_marks_until(app, |app| !app.show.is_reading());
    }

    /// The names of the photos shown, with the current one's in capitals.
    pub(super) fn shown(app: &App) -> String {
        let current = app.current.index();
        let names = names(app).into_iter().enumerate();
        let name = |(i, name): (usize, &str)| match current == Some(i) {
            true => name.to_uppercase(),
            false => name.to_owned(),
        };
        names.map(name).collect()
    }

    #[test]
    fn with_a_filter_on_a_marked_photo_stays_and_the_next_one_is_the_next_shown() {
        let (_tmp, mut app) = deletes_shown();
        assert_eq!(shown(&app), "Bce");
        for (key, expected) in [
            (MarkKey::Target(0), "bCe"),
            (MarkKey::Clear, "bCe"),
            (MarkKey::Delete, "bcE"),
            (MarkKey::Clear, "bcE"),
        ] {
            app.mark(key);
            app.update_rows();
            assert_eq!(shown(&app), expected, "after {key:?}");
        }
        app.pick_filter(Filter::Target("./picks".into()));
        assert_eq!(shown(&app), "B");
        // The photo on screen stays on screen.
        app.pick_filter(Filter::All);
        assert_eq!(shown(&app), "aBcdef");
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "Adef");
    }

    /// The window with the plan open, once its button says `apply`.
    fn plan_open(app: App, apply: &str) -> Harness<'static, App> {
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        step_until(&mut harness, |harness| {
            harness.query_by_label(apply).is_some()
        });
        harness
    }

    fn step_until(harness: &mut Harness<'_, App>, done: impl Fn(&Harness<'_, App>) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !done(harness) {
            assert!(Instant::now() < deadline, "it never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    /// The window waits for its other threads as it closes, and no photo may go meanwhile.
    #[test]
    fn closing_the_window_keeps_the_photos_that_are_left() {
        let (tmp, app) = deletes_shown();
        let app = app.with_places(Places {
            trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
            home: None,
        });
        let files = || {
            let files = fs::read_dir(tmp.path()).unwrap().map(|e| e.unwrap().path());
            let mut files: Vec<_> = files.map(|f| (fs::read(&f).unwrap(), f)).collect();
            files.sort();
            files
        };
        let before = files();
        let mut harness = plan_open(app, "Apply 3 marks");
        let (tell, written) = mpsc::channel();
        let (say, stopped_first) = mpsc::channel();
        let ctx = harness.ctx.clone();
        let app = harness.state_mut();
        let stopping = app.apply.start_once(&ctx, written);
        // It lasts until the run is told to stop, and only then may the first photo go.
        app.details.keep_busy(move || {
            let deadline = Instant::now() + Duration::from_secs(5);
            while !stopping() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            say.send(stopping()).unwrap();
            tell.send(()).unwrap();
        });
        drop(harness);
        assert!(stopped_first.recv().unwrap());
        // The sidecars hold the marks.
        assert_eq!(files(), before);
    }

    /// A window on three photos, all selected, that exports them with each photo held at a gate
    /// (`ExportRun::start_gated`). It gives the window once the export has started, and then the
    /// gate's other end. Taken in that order, the gate's end is dropped first, so a failed test lets
    /// the export end.
    fn held_export() -> (
        tempfile::TempDir,
        Harness<'static, App>,
        mpsc::SyncSender<()>,
    ) {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a", "b", "c"] {
            let jpeg = crate::thumbs::tests::jpeg(48, 32);
            fs::write(tmp.path().join(format!("{name}.jpg")), jpeg).unwrap();
        }
        let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        let mut app = app.with_settings(None, Settings::default(), None);
        settle(&mut app);
        select_all(&mut app);
        let mut harness = crate::one_device::builder()
            .with_size([1000.0, 800.0])
            .build_eframe(|cc| styled(cc, app));
        let (word, gate) = mpsc::sync_channel(0);
        harness.state_mut().export.gate = Some(gate);
        harness.key_press(egui::Key::E);
        step_until(&mut harness, |h| {
            h.query_by_label("Export 3 photos").is_some()
        });
        // Once it has come to rest, as a click on a button that moves misses it.
        harness.run();
        harness.get_by_label("Export 3 photos").click();
        step_until(&mut harness, |h| {
            h.query_by_label("Exporting 0 of 3").is_some()
        });
        (tmp, harness, word)
    }

    /// Presses Stop while the first photo is at the gate, and lets it go on. Stop finishes it.
    fn stop_at_the_first(harness: &mut Harness<'_, App>, word: &mpsc::SyncSender<()>) {
        // The first photo has come to the gate, so it's past the point where Stop would keep it.
        word.send(()).unwrap();
        harness.get_by_label("Stop").click();
        step_until(harness, |h| h.query_by_label("Stopping…").is_some());
        let stopping = harness.get_by_label("Stopping…");
        assert!(stopping.accesskit_node().is_disabled());
        word.send(()).unwrap();
        let done = "Stopped. Exported 1 of 3 photos to ./export.";
        step_until(harness, |h| h.query_by_label(done).is_some());
        assert!(harness.query_by_label_contains("Exporting").is_none());
    }

    /// The export runs behind the window, with its progress and a Stop button in the status bar.
    #[test]
    fn the_status_bar_shows_the_exports_progress_and_stop_finishes_the_photo_its_at() {
        let (tmp, mut harness, word) = held_export();
        stop_at_the_first(&mut harness, &word);
        let exported = fs::read_dir(tmp.path().join("export")).unwrap().count();
        assert_eq!(exported, 1);
    }

    /// Full view has no status bar, so a bar of its own shows the export, under the picture (D-158).
    #[test]
    fn full_view_shows_the_exports_progress_and_stop_while_it_runs() {
        let (_tmp, mut harness, word) = held_export();
        let open_folder = |h: &Harness<'_, App>| h.query_by_label("Open folder").is_some();
        assert!(open_folder(&harness));
        harness.key_press(egui::Key::Enter);
        step_until(&mut harness, |h| h.state().full_view && !open_folder(h));
        let bar = harness.get_by_label("Exporting 0 of 3").rect();
        let window = harness.ctx.content_rect();
        assert!(
            bar.bottom() <= window.bottom() && bar.top() > window.bottom() - 60.0,
            "{bar:?}"
        );
        let picture = harness.get_by_role(egui::accesskit::Role::Image).rect();
        assert!(picture.bottom() <= bar.top(), "{picture:?} {bar:?}");
        let place = harness.get_by_label("Photo 1 of 3").rect();
        assert!(place.bottom() <= bar.top(), "{place:?} {bar:?}");
        // The pointer hides when it rests on the picture, but not on Stop (D-62).
        let rests = |harness: &mut Harness<'_, App>| {
            let frames = ((HIDE_AFTER + 0.5) / harness.ctx.input(|i| i.stable_dt) as f64) as usize;
            harness.run_steps(frames);
            harness.output().platform_output.cursor_icon != egui::CursorIcon::None
        };
        harness.get_by_label("Stop").hover();
        assert!(rests(&mut harness), "the pointer hid on Stop");
        harness.get_by_role(egui::accesskit::Role::Image).hover();
        assert!(!rests(&mut harness), "the pointer stayed on the picture");
        stop_at_the_first(&mut harness, &word);
        assert!(harness.state().full_view);
    }

    #[test]
    fn stop_keeps_the_photos_that_are_left_and_nothing_else_closes_the_dialog() {
        let (tmp, app) = deletes_shown();
        let app = app.with_places(Places {
            trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
            home: None,
        });
        let mut harness = plan_open(app, "Apply 3 marks");
        let (tell, written) = std::sync::mpsc::channel();
        let ctx = harness.ctx.clone();
        let _ = harness.state_mut().apply.start_once(&ctx, written);
        harness.step();
        harness.get_by_label("0 of 3");
        // A second Enter doesn't press Stop.
        for key in [egui::Key::Enter, egui::Key::Escape] {
            harness.key_press(key);
            harness.step();
            harness.step();
            assert!(harness.state().apply.is_open());
        }
        let is_on = |harness: &Harness<'_, App>| {
            !(harness.get_by_label("Stop").accesskit_node()).is_disabled()
        };
        assert!(is_on(&harness));
        harness.get_by_label("Stop").click();
        harness.step();
        harness.step();
        assert!(!is_on(&harness));
        tell.send(()).unwrap();
        step_until(&mut harness, |harness| !harness.state().apply.is_open());
        assert!(!tmp.path().join("Trash").exists());
        step_until(&mut harness, |harness| {
            let said = harness.query_by_label("Stopped. No marks were applied.");
            said.is_some()
        });
        step_until(&mut harness, |harness| shown(harness.state()) == "Bce");
    }

    /// The window with the plan open on the folder `x`, which has one photo to trash. The top folder
    /// has `a.jpg`, which is marked too and isn't in the plan.
    fn plan_open_beside_a_mark() -> (tempfile::TempDir, Harness<'static, App>) {
        let tmp = shoot(&["a.jpg", "x/b.jpg"]);
        mark_deletes(tmp.path(), &["a", "x/b"]);
        let mut app = with_picks(tmp.path()).with_places(Places {
            trash: Some(cerno_core::Trash::in_folder(tmp.path().join(".trash"))),
            home: None,
        });
        app.select_folder(tmp.path().join("x"));
        let mut harness = plan_open(app, "Include marks in other folders (1)");
        step_until(&mut harness, |harness| is_apply_on(harness, "Apply 1 mark"));
        (tmp, harness)
    }

    /// Applies the marks, and does `meanwhile` before they're written. Gives what the window then says.
    fn done_after(
        harness: &mut Harness<'_, App>,
        meanwhile: impl FnOnce(&mut Harness<'_, App>),
    ) -> String {
        let (tell, written) = mpsc::channel();
        let ctx = harness.ctx.clone();
        let _ = harness.state_mut().apply.start_once(&ctx, written);
        meanwhile(harness);
        tell.send(()).unwrap();
        step_until(harness, |harness| {
            harness.query_by_label_contains("Done: ").is_some()
        });
        let done = harness.get_by_label_contains("Done: ");
        done.accesskit_node().value().unwrap()
    }

    #[test]
    fn a_mark_read_again_as_the_marks_are_applied_still_counts_as_left() {
        let (tmp, mut harness) = plan_open_beside_a_mark();
        // As when the system says that something happened to it.
        let done = done_after(&mut harness, |harness| {
            let a = tmp.path().join("a.jpg");
            harness.state_mut().marks.forget(&[a]);
        });
        assert_eq!(done, "Done: 1 to the trash (1 file). 1 still marked.");
    }

    #[test]
    fn a_mark_taken_off_as_the_marks_are_applied_doesnt_count_as_left() {
        let (tmp, mut harness) = plan_open_beside_a_mark();
        let done = done_after(&mut harness, |harness| {
            let app = harness.state_mut();
            let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path());
            let a = rows.iter().find(|row| row.name == "a").unwrap();
            app.marks.set(a, None);
            harness.step();
            // Its mark is read again, and isn't known when Apply ends.
            harness.state_mut().marks.forget([&a.key]);
        });
        assert_eq!(done, "Done: 1 to the trash (1 file).");
    }

    #[test]
    fn a_marked_photo_that_goes_as_the_marks_are_applied_doesnt_count_as_left() {
        let (tmp, mut harness) = plan_open_beside_a_mark();
        let done = done_after(&mut harness, |harness| {
            fs::remove_file(tmp.path().join("a.jpg")).unwrap();
            step_until(harness, |harness| {
                let scan = harness.state().scan.as_ref().unwrap();
                list::rows(scan.scanned(), tmp.path()).len() == 1
            });
        });
        assert_eq!(done, "Done: 1 to the trash (1 file).");
    }

    /// The window with the plan open on `x/b.jpg` and, from another folder, `a.jpg`. Both go to the
    /// trash.
    fn plan_open_with_others() -> (tempfile::TempDir, Harness<'static, App>) {
        let (tmp, mut harness) = plan_open_beside_a_mark();
        harness.run();
        (harness.get_by_label("Include marks in other folders (1)")).click();
        step_until(&mut harness, |harness| {
            is_apply_on(harness, "Apply 2 marks")
        });
        harness.run();
        (tmp, harness)
    }

    fn is_apply_on(harness: &Harness<'_, App>, apply: &str) -> bool {
        let button = harness.query_by_label(apply);
        button.is_some_and(|button| !button.accesskit_node().is_disabled())
    }

    /// Where the Apply marks dialog and its Apply button are.
    fn plan_and_apply(harness: &Harness<'_, App>) -> (egui::Rect, egui::Rect) {
        let dialog = crate::dialog::rect(&harness.ctx, "apply marks");
        (dialog, harness.get_by_label("Apply 2 marks").rect())
    }

    /// The plan with `a.jpg` and `b.jpg` beside each other in it, both to delete.
    fn plan_open_with_two() -> (tempfile::TempDir, Harness<'static, App>) {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a", "b"]);
        let mut harness = plan_open(with_picks(tmp.path()), "Apply 2 marks");
        step_until(&mut harness, |harness| {
            is_apply_on(harness, "Apply 2 marks")
        });
        harness.run();
        (tmp, harness)
    }

    /// Hears what the menu's entries ask for. No other app opens.
    fn hear_menu(app: &mut App) -> mpsc::Receiver<(Action, PathBuf)> {
        let (send, asked) = mpsc::channel();
        app.other_apps = OtherApps::with_run(move |action, file| {
            send.send((action, file.to_path_buf())).unwrap();
            Ok(())
        });
        asked
    }

    #[test]
    fn a_photo_in_the_plan_has_its_menu_and_the_plan_stays_as_it_was() {
        let (tmp, mut harness) = plan_open_with_two();
        let asked = hear_menu(harness.state_mut());
        assert!(has_keyboard(&harness, "Apply 2 marks"));
        let is_as_before = |harness: &Harness<'_, App>| {
            assert!(!harness.state().menu.is_open());
            assert!(harness.state().apply.is_open() && !harness.state().apply.is_running());
            assert!(!harness.state().apply.has_changes());
            assert!(has_keyboard(harness, "Apply 2 marks"));
        };
        // More than once, since egui remembers which of its layers was on top.
        for _ in 0..3 {
            let photo = harness.get_by_label("b").rect().center();
            right_click(&mut harness, photo);
            harness.get_by_label("Show in folder: b.jpg").click();
            harness.run();
            let expected = (Action::ShowInFolder, tmp.path().join("b.jpg"));
            assert_eq!(picked(&asked), expected);
            is_as_before(&harness);

            // Enter picks an entry, and never presses Apply.
            click_with(&mut harness, photo, egui::PointerButton::Secondary);
            harness.key_press(egui::Key::Enter);
            harness.run();
            assert!(harness.state().menu.is_open());
            assert!(!harness.state().apply.is_running());
            for _ in 0..2 {
                harness.key_press(egui::Key::ArrowDown);
                harness.run();
            }
            harness.key_press(egui::Key::Enter);
            harness.run();
            assert_eq!(picked(&asked).0, Action::Open);
            is_as_before(&harness);

            // Esc closes the menu alone, and so does a click on another photo or outside the plan.
            right_click(&mut harness, photo);
            harness.key_press(egui::Key::Escape);
            harness.run();
            is_as_before(&harness);
            let other = harness.get_by_label("a").rect().center();
            for at in [other, egui::pos2(3.0, 3.0)] {
                right_click(&mut harness, photo);
                assert!(harness.state().menu.is_open());
                click_with(&mut harness, at, egui::PointerButton::Primary);
                harness.run();
                is_as_before(&harness);
            }
        }
        assert!(asked.try_recv().is_err());
        assert!(tmp.path().join("a.jpg").exists());
    }

    #[test]
    fn a_key_right_after_the_right_click_never_reaches_the_plan() {
        for key in [egui::Key::Enter, egui::Key::Space, egui::Key::Escape] {
            for (before, on_photo) in [(0, false), (1, false), (2, false), (0, true), (1, true)] {
                let (_tmp, mut harness) = plan_open_with_two();
                if on_photo {
                    harness.get_by_label("b").focus();
                    harness.run();
                    assert!(has_keyboard(&harness, "b"));
                }
                let at = harness.get_by_label("b").rect().center();
                harness.event(egui::Event::PointerMoved(at));
                harness.step();
                // A frame for each, as with a real mouse. The press puts the plan above the menu's cover.
                for pressed in [true, false] {
                    harness.input_mut().events.push(egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Secondary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    });
                    harness.step();
                }
                for _ in 0..before {
                    harness.step();
                }
                harness.key_press(key);
                harness.step();
                harness.run();
                let app = harness.state();
                let case = format!("{key:?} after {before} more frames, {on_photo}");
                assert!(app.apply.is_open() && !app.apply.is_running(), "{case}");
                assert!(!app.apply.has_changes(), "{case}");
                // Esc closes the menu, and the photo that had the keyboard gets it back.
                assert_eq!(app.menu.is_open(), key != egui::Key::Escape, "{case}");
                harness.key_press(egui::Key::Escape);
                if key != egui::Key::Escape {
                    harness.run();
                    let focused = if on_photo { "b" } else { "Apply 2 marks" };
                    assert!(has_keyboard(&harness, focused), "{case}");
                }
            }
        }
    }

    #[test]
    fn a_right_click_beside_the_plan_doesnt_move_its_menu_to_a_photo_behind() {
        let (_tmp, mut harness) = plan_open_with_two();
        let photo = harness.get_by_label("b").rect().center();
        right_click(&mut harness, photo);
        // The strip is behind the plan, and under the menu's cover.
        let strip = harness.get_by_label_contains("b  ·  JPG only").rect();
        let behind = strip.left_bottom() + egui::vec2(4.0, -4.0);
        let (plan, _) = plan_and_apply(&harness);
        assert!(!plan.contains(behind), "{plan:?} covers {behind:?}");
        right_click(&mut harness, behind);
        assert!(!harness.state().menu.is_open());
        assert!(harness.state().apply.is_open());
        // Another photo in the plan does take it.
        for name in ["b", "a"] {
            let photo = harness.get_by_label(name).rect().center();
            right_click(&mut harness, photo);
            harness.get_by_label(&format!("Show in folder: {name}.jpg"));
        }
    }

    /// Lets go of the mark of `a.jpg`, as when the system says that something happened to the photo.
    /// Until `read_afresh`, it isn't read.
    fn let_go_of_a(tmp: &Path, harness: &mut Harness<'_, App>) {
        harness.state_mut().marks.forget(&[tmp.join("a.jpg")]);
        // A few more, since egui centres a dialog by its size in the frame before.
        harness.run_steps(4);
        assert!(!harness.state().marks.is_known(&tmp.join("a.jpg")));
    }

    /// Has the marks let go of read again.
    fn read_afresh(harness: &mut Harness<'_, App>) {
        rebuild_next(harness);
        // "Reading marks…" shows from the next frame on.
        harness.step();
        step_until(harness, |harness| {
            harness.query_by_label("Reading marks…").is_none()
        });
        harness.run();
    }

    #[test]
    fn apply_stays_in_its_place_while_a_mark_is_read_again() {
        let (tmp, mut harness) = plan_open_with_others();
        let before = plan_and_apply(&harness);
        let_go_of_a(tmp.path(), &mut harness);
        // A click where Apply was does nothing.
        click_with(
            &mut harness,
            before.1.center(),
            egui::PointerButton::Primary,
        );
        harness.run_steps(4);
        assert!(harness.state().apply.is_open());
        assert!(!harness.state().apply.is_running());
        assert!(!is_apply_on(&harness, "Apply 2 marks"));
        assert_eq!(plan_and_apply(&harness), before);
        assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("x/b.jpg").exists());

        read_afresh(&mut harness);
        assert_eq!(plan_and_apply(&harness), before);
        click_with(
            &mut harness,
            before.1.center(),
            egui::PointerButton::Primary,
        );
        step_until(&mut harness, |harness| {
            let done = harness.query_by_label("Done: 2 to the trash (2 files).");
            done.is_some()
        });
    }

    /// Presses the mouse at `at`, has the mark of `a.jpg` read again, and lets go. In between, the
    /// dialog says that it's reading.
    fn press_as_a_mark_is_read_again(tmp: &Path, harness: &mut Harness<'_, App>, at: egui::Pos2) {
        let mouse = |harness: &mut Harness<'_, App>, pressed| {
            harness.input_mut().events.push(egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
            harness.step();
        };
        harness.hover_at(at);
        harness.step();
        mouse(harness, true);
        let a = tmp.join("a.jpg");
        harness.state_mut().marks.forget([&a]);
        harness.step();
        assert!(harness.query_by_label("Reading marks…").is_some());
        let app = harness.state_mut();
        let rows = list::rows(app.scan.as_ref().unwrap().scanned(), tmp);
        let row = rows.iter().find(|row| row.key == a).unwrap();
        app.marks.read_now(row);
        // The button is on again, and the mouse is let go on it.
        mouse(harness, false);
    }

    #[test]
    fn a_press_on_apply_doesnt_apply_a_plan_that_was_read_again_before_its_let_go() {
        let (tmp, mut harness) = plan_open_with_others();
        let at = plan_and_apply(&harness).1.center();
        press_as_a_mark_is_read_again(tmp.path(), &mut harness, at);
        assert!(is_apply_on(&harness, "Apply 2 marks"));
        assert!(!harness.state().apply.is_running());
        // A click of its own applies the plan.
        click_with(&mut harness, at, egui::PointerButton::Primary);
        assert!(harness.state().apply.is_running());
    }

    #[test]
    fn a_click_outside_closes_the_plan_while_a_mark_is_read_again() {
        for left_out in [false, true] {
            let (tmp, mut harness) = plan_open_with_others();
            if left_out {
                harness.get_by_label("a").click();
                harness.run();
            }
            let_go_of_a(tmp.path(), &mut harness);
            let outside = egui::pos2(5.0, 300.0);
            click_with(&mut harness, outside, egui::PointerButton::Primary);
            harness.run_steps(4);
            assert_eq!(harness.state().apply.is_open(), left_out);
        }
    }

    /// Whether the keyboard focus is on the button that says `label`.
    fn has_keyboard(harness: &Harness<'_, App>, label: &str) -> bool {
        harness.get_by_label(label).accesskit_node().is_focused()
    }

    #[test]
    fn enter_leaves_the_plan_open_while_a_mark_is_read_again() {
        // `a` is left out, or both are. Apply is off then, so Back has the keyboard from before. `b` is
        // further down than the list shows, so its group is unticked.
        let group = "Move to the trash, x, 1 photo, 1 file";
        for (left_out, apply) in [(&["a"][..], "Apply 1 mark"), (&["a", group], "Apply")] {
            let (tmp, mut harness) = plan_open_with_others();
            for name in left_out {
                harness.get_by_label(name).click();
                harness.run();
            }
            let on = left_out.len() == 1;
            let has_it = if on { apply } else { "Back" };
            assert!(has_keyboard(&harness, has_it));
            // Enter comes in the frame that lets go of the mark, and again later.
            harness
                .state_mut()
                .marks
                .forget(&[tmp.path().join("a.jpg")]);
            for _ in 0..2 {
                let enter = [true, false].map(|pressed| key_event(egui::Key::Enter, pressed));
                harness.input_mut().events.extend(enter);
                harness.run_steps(4);
                assert!(harness.state().apply.is_open());
                assert!(!harness.state().apply.is_running());
            }

            read_afresh(&mut harness);
            assert!(harness.state().apply.has_changes());
            assert_eq!(is_apply_on(&harness, apply), on);
            assert!(has_keyboard(&harness, has_it));
            harness.key_press(egui::Key::Enter);
            harness.step();
            step_until(&mut harness, |harness| !harness.state().apply.is_open());
            // What was left out stays.
            assert!(tmp.path().join("a.jpg").exists());
            assert_eq!(tmp.path().join("x/b.jpg").exists(), !on);
        }
    }

    #[test]
    fn enter_leaves_the_plan_open_while_an_unmarked_photo_is_read_again() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["b"]);
        let mut harness = plan_open(with_picks(tmp.path()), "Apply 1 mark");
        step_until(&mut harness, |harness| is_apply_on(harness, "Apply 1 mark"));
        let_go_of_a(tmp.path(), &mut harness);
        assert!(!is_apply_on(&harness, "Apply 1 mark"));
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(harness.state().apply.is_open());
        assert!(!harness.state().apply.is_running());
    }

    #[test]
    fn back_keeps_the_keyboard_that_the_user_gave_it_as_a_mark_is_read_again() {
        for meanwhile in [false, true] {
            let (tmp, mut harness) = plan_open_with_others();
            if !meanwhile {
                harness.get_by_label("Back").focus();
                harness.run();
            }
            let_go_of_a(tmp.path(), &mut harness);
            if meanwhile {
                harness.get_by_label("Back").focus();
                harness.run_steps(4);
            }
            assert!(has_keyboard(&harness, "Back"));
            read_afresh(&mut harness);
            // On Apply, the Enter that was meant for Back would trash the photos.
            assert!(is_apply_on(&harness, "Apply 2 marks"));
            assert!(has_keyboard(&harness, "Back"));
            let_go_of_a(tmp.path(), &mut harness);
            harness.key_press(egui::Key::Enter);
            harness.run_steps(4);
            assert!(!harness.state().apply.is_open());
        }
    }

    #[test]
    fn a_click_in_the_plan_leaves_the_keyboard_on_back() {
        for reading in [false, true] {
            for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
                let case = format!("{button:?}, reading: {reading}");
                let (tmp, mut harness) = plan_open_with_two();
                if reading {
                    let_go_of_a(tmp.path(), &mut harness);
                }
                harness.get_by_label("Back").focus();
                harness.run_steps(4);
                let photo = harness.get_by_label("b").rect().center();
                click_with(&mut harness, photo, button);
                harness.run_steps(4);
                if button == egui::PointerButton::Primary {
                    assert!(harness.state().apply.has_changes(), "{case}");
                } else {
                    // The keyboard is the menu's until it closes.
                    assert!(harness.state().menu.is_open(), "{case}");
                    assert!(!has_keyboard(&harness, "Back"), "{case}");
                    harness.key_press(egui::Key::Escape);
                    harness.run_steps(4);
                    assert!(!harness.state().menu.is_open(), "{case}");
                }
                assert!(has_keyboard(&harness, "Back"), "{case}");
                if reading {
                    read_afresh(&mut harness);
                    assert!(has_keyboard(&harness, "Back"), "{case}");
                }
                harness.key_press(egui::Key::Enter);
                harness.run_steps(4);
                let apply = &harness.state().apply;
                assert!(!apply.is_open() && !apply.is_running(), "{case}");
                assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("b.jpg").exists());
            }
        }
    }

    #[test]
    fn a_click_in_clear_marks_leaves_the_keyboard_on_cancel() {
        let (tmp, mut harness) = clear_open_on_two(false);
        harness.get_by_label("Cancel").focus();
        harness.run();
        for button in [egui::PointerButton::Primary, egui::PointerButton::Secondary] {
            harness
                .get_by_label(&clears("2 marks"))
                .click_button(button);
            harness.run();
            assert!(has_keyboard(&harness, "Cancel"), "{button:?}");
        }
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(!harness.state().clear.is_open());
        assert!(tmp.path().join("a.xmp").exists() && tmp.path().join("b.xmp").exists());
    }

    #[test]
    fn back_and_esc_close_the_plan_while_a_mark_is_read_again() {
        for esc in [false, true] {
            let (tmp, mut harness) = plan_open_with_others();
            harness.get_by_label("a").click();
            harness.run();
            let_go_of_a(tmp.path(), &mut harness);
            if esc {
                harness.key_press(egui::Key::Escape);
            } else {
                let back = harness.get_by_label("Back").rect().center();
                click_with(&mut harness, back, egui::PointerButton::Primary);
            }
            harness.run_steps(4);
            assert!(!harness.state().apply.is_open());
            assert!(tmp.path().join("a.jpg").exists() && tmp.path().join("x/b.jpg").exists());
        }
    }

    #[test]
    fn ticking_the_marks_in_other_folders_moves_neither_the_plan_nor_its_buttons() {
        let others: Vec<String> = (0..24).map(|i| format!("y{}/{i:02}", i % 3)).collect();
        let names = others.iter().map(|name| format!("{name}.jpg"));
        let names: Vec<String> = names
            .chain(["x/b.jpg", "z/c.jpg"].map(str::to_owned))
            .collect();
        let tmp = shoot(&names.iter().map(String::as_str).collect::<Vec<_>>());
        mark_deletes(
            tmp.path(),
            &others.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let b = cerno_core::pair([tmp.path().join("x/b.jpg")]).remove(0);
        cerno_core::write_mark(&b, Some(&Mark::Move("./picks".into()))).unwrap();
        // The longest name of a filter that fits in one line only while the box isn't ticked.
        let name = "Photos to print for the family album";
        for (size, filter, here) in [
            ([1000.0, 800.0], false, true),
            ([1000.0, 800.0], true, true),
            ([1000.0, 800.0], false, false),
            (MIN_SIZE, true, true),
        ] {
            let mut app = with_picks(tmp.path());
            app.settings.in_use.targets[0].name = name.into();
            app.select_folder(tmp.path().join(if here { "x" } else { "z" }));
            if filter {
                app.pick_filter(Filter::Target(list::full("./picks").into_owned()));
            }
            read_marks(&mut app);
            let (tick, before) = match here {
                true => ("Include marks in other folders (24)", "Apply 1 mark"),
                false => ("Include marks in other folders (25)", "Apply"),
            };
            let mut harness = plan_open(app, tick);
            harness.set_size(size.into());
            harness.run();
            let places = |harness: &Harness<'_, App>, apply: &str| {
                let dialog = crate::dialog::rect(&harness.ctx, "apply marks");
                let buttons = ["Back", apply].map(|label| harness.get_by_label(label).rect());
                let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
                assert!(window.contains_rect(dialog), "{dialog:?}");
                assert!(buttons.iter().all(|button| dialog.contains_rect(*button)));
                (dialog, buttons)
            };
            let start = places(&harness, before);
            for apply in ["Apply 25 marks", before] {
                harness.get_by_label(tick).click();
                harness.run();
                assert_eq!(places(&harness, apply), start, "{size:?} {filter} {here}");
            }
        }
    }

    #[test]
    fn the_plan_gets_as_high_as_its_photos_need_when_the_box_was_ticked_before_they_were_read() {
        let names: Vec<String> = (0..14).map(|i| format!("x/{i:02}")).collect();
        let others: Vec<String> = (0..14).map(|i| format!("w/{i:02}")).collect();
        let all: Vec<&str> = names.iter().chain(&others).map(String::as_str).collect();
        let tmp = shoot(
            &all.iter()
                .map(|n| format!("{n}.jpg"))
                .collect::<Vec<_>>()
                .iter()
                .map(String::as_str)
                .collect::<Vec<_>>(),
        );
        mark_deletes(tmp.path(), &all);
        let tick = "Include marks in other folders (14)";
        let heights = [false, true].map(|early| {
            let mut app = with_picks(tmp.path());
            app.select_folder(tmp.path().join("x"));
            read_marks(&mut app);
            let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
            harness.set_size(egui::vec2(1000.0, 800.0));
            harness.run();
            let keys: Vec<_> = names
                .iter()
                .map(|n| tmp.path().join(format!("{n}.jpg")))
                .collect();
            harness.state_mut().marks.forget(&keys);
            harness.state_mut().apply.open();
            harness.step();
            harness.state_mut().marks.forget(&keys);
            harness.run_steps(4);
            if early {
                harness.get_by_label(tick).click();
                harness.run_steps(4);
            }
            read_afresh(&mut harness);
            let before = crate::dialog::rect(&harness.ctx, "apply marks");
            harness.get_by_label(tick).click();
            harness.run();
            assert_eq!(crate::dialog::rect(&harness.ctx, "apply marks"), before);
            // Three rows of photos.
            assert!(before.height() > 3.0 * 88.0, "{early}: {before:?}");
            before
        });
        assert_eq!(heights[0], heights[1]);
    }

    #[test]
    fn the_plan_leaves_no_room_for_other_folders_that_turn_out_to_have_no_marks() {
        let tmp = shoot(&["w/a.jpg", "x/b.jpg"]);
        let mut app = with_picks(tmp.path());
        app.select_folder(tmp.path().join("x"));
        read_marks(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.run();
        let height = |harness: &mut Harness<'_, App>| {
            harness.run_steps(4);
            crate::dialog::rect(&harness.ctx, "apply marks").height()
        };
        harness.state_mut().apply.open();
        let before = height(&mut harness);
        harness.key_press(egui::Key::Escape);
        harness.run();
        let a = tmp.path().join("w/a.jpg");
        harness.state_mut().marks.forget([&a]);
        harness.state_mut().apply.open();
        harness.step();
        harness.state_mut().marks.forget([&a]);
        assert!(height(&mut harness) > before);
        rebuild_next(&mut harness);
        step_until(&mut harness, |harness| {
            let none = harness.query_by_label("Include marks in other folders (0)");
            none.is_some()
        });
        assert_eq!(height(&mut harness), before);
    }

    /// The window on `a.jpg` and `b.jpg`, both marked for delete, once `open` has opened a dialog. The
    /// mark of `a.jpg` isn't read yet, and stays so until `read_afresh`.
    fn opened_before_a_is_read(
        open: impl Fn(&mut App),
    ) -> (tempfile::TempDir, Harness<'static, App>) {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a", "b"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.run();
        let a = tmp.path().join("a.jpg");
        harness.state_mut().marks.forget([&a]);
        open(harness.state_mut());
        harness.step();
        let_go_of_a(tmp.path(), &mut harness);
        assert!(harness.query_by_label("Reading marks…").is_some());
        (tmp, harness)
    }

    #[test]
    fn enter_leaves_the_plan_open_until_the_marks_are_read() {
        let (tmp, mut harness) = opened_before_a_is_read(|app| app.apply.open());
        harness.get_by_label("b").click();
        harness.run_steps(4);
        for _ in 0..2 {
            harness.key_press(egui::Key::Enter);
            harness.run_steps(4);
            assert!(harness.state().apply.is_open() && !harness.state().apply.is_running());
            assert!(harness.state().apply.has_changes());
        }
        read_afresh(&mut harness);
        assert!(harness.state().apply.has_changes());
        assert!(has_keyboard(&harness, "Apply 1 mark"));
        assert!(tmp.path().join("a.jpg").exists());
    }

    #[test]
    fn enter_leaves_clear_marks_open_until_the_marks_are_read() {
        let (tmp, mut harness) = opened_before_a_is_read(|app| app.clear.open());
        for again in [false, true] {
            if again {
                let_go_of_a(tmp.path(), &mut harness);
            }
            harness.key_press(egui::Key::Enter);
            harness.run_steps(4);
            assert!(harness.state().clear.is_open(), "{again}");
            read_afresh(&mut harness);
            assert!(is_clear_on(&harness) && clear_button(&harness).accesskit_node().is_focused());
        }
        assert!(tmp.path().join("a.xmp").exists() && tmp.path().join("b.xmp").exists());
    }

    #[test]
    fn enter_presses_the_button_that_leaves_once_the_user_moved_the_keyboard_there() {
        let (_tmp, mut plan) = opened_before_a_is_read(|app| app.apply.open());
        let (_other, mut clear) = opened_before_a_is_read(|app| app.clear.open());
        for (harness, label) in [(&mut plan, "Back"), (&mut clear, "Cancel")] {
            harness.get_by_label(label).focus();
            harness.run_steps(4);
            assert!(has_keyboard(harness, label));
            harness.key_press(egui::Key::Enter);
            harness.run_steps(4);
            assert!(!harness.state().apply.is_open() && !harness.state().clear.is_open());
        }
    }

    #[test]
    fn enter_goes_neither_to_cancel_nor_to_the_button_that_opened_clear_marks() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a", "b"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.run();
        harness.get_by_label("Clear all").focus();
        harness.run();
        let a = tmp.path().join("a.jpg");
        harness.state_mut().marks.forget([&a]);
        harness.key_press(egui::Key::Space);
        harness.run_steps(2);
        let_go_of_a(tmp.path(), &mut harness);
        assert!(harness.state().clear.is_open());
        // The button behind the dialog doesn't have the keyboard any more.
        assert_eq!(harness.ctx.memory(egui::Memory::focused), None);
        harness.key_press(egui::Key::Enter);
        harness.run_steps(4);
        assert!(harness.state().clear.is_open());
    }

    #[test]
    fn the_second_click_of_a_double_click_on_apply_doesnt_stop_it() {
        let (tmp, mut harness) = plan_open_with_others();
        // Two frames of a test are half a second apart.
        (harness.ctx).options_mut(|options| options.input_options.max_double_click_delay = 2.0);
        // Stop comes in the same corner.
        let at = plan_and_apply(&harness).1.right_center() - egui::vec2(8.0, 0.0);
        // The first click comes while Apply is off, so that the test says when the marks are written.
        harness
            .state_mut()
            .marks
            .forget(&[tmp.path().join("a.jpg")]);
        click_with(&mut harness, at, egui::PointerButton::Primary);
        assert!(!harness.state().apply.is_running());
        let ctx = harness.ctx.clone();
        let (tell, written) = mpsc::channel();
        let stopping = harness.state_mut().apply.start_once(&ctx, written);
        harness.step();
        assert!(harness.get_by_label("Stop").rect().contains(at));
        click_with(&mut harness, at, egui::PointerButton::Primary);
        assert!(!stopping());
        // A click of its own stops it.
        harness.run_steps(60);
        click_with(&mut harness, at, egui::PointerButton::Primary);
        assert!(stopping());
        drop(tell);
    }

    /// Whether the window sent `command` in its last frame.
    fn sent(harness: &Harness<'_, App>, command: &egui::ViewportCommand) -> bool {
        let viewports = harness.output().viewport_output.values();
        viewports.flat_map(|v| &v.commands).any(|c| c == command)
    }

    /// `app` in a window that takes what later starts ask from the mailbox it gives. The folder's
    /// scan ends first, since its spinner keeps the window drawing and `run` would give up.
    fn taking_requests(mut app: App) -> (Mailbox, Harness<'static, App>) {
        if app.scan.is_some() {
            settle(&mut app);
        }
        let mailbox = Mailbox::default();
        let app = app.with_requests(mailbox.clone());
        let mut harness = crate::one_device::builder()
            .with_size([1000.0, 800.0])
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        (mailbox, harness)
    }

    /// Whether the window is open on `folder`, by its real path. The Mac's temporary folders are
    /// under a link, which a folder from a later start or a drop resolves.
    fn is_open_on(harness: &Harness<'_, App>, folder: &Path) -> bool {
        let real = |path: &Path| fs::canonicalize(path).ok();
        harness.state().root.as_deref().and_then(real) == real(folder)
    }

    #[test]
    fn a_folder_from_a_later_start_opens_at_once_and_closes_a_dialog_without_changes() {
        let (first, second) = (shoot(&["a.jpg"]), shoot(&["b.jpg", "c.jpg"]));
        let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        let (mailbox, mut harness) = taking_requests(app);
        harness.state_mut().key_list.open();
        harness.state_mut().full_view = true;
        harness.run_steps(4);
        mailbox.put(Request::Open(second.path().into()));
        harness.step();
        assert!(sent(&harness, &egui::ViewportCommand::Focus));
        assert!(is_open_on(&harness, second.path()));
        assert!(!harness.state().key_list.is_open());
        assert!(!harness.state().full_view);
        step_until(&mut harness, |h| names(h.state()) == ["b", "c"]);
    }

    /// Where the window doesn't get the focus, as on Wayland, it asks for attention (D-153).
    #[test]
    fn a_window_that_doesnt_come_to_the_front_asks_for_attention() {
        let app = App::new(&egui::Context::default(), None, None);
        let (mailbox, mut harness) = taking_requests(app);
        let attention =
            egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Informational);
        let asked = |harness: &mut Harness<'_, App>| {
            mailbox.put(Request::Front);
            harness.step();
            assert!(sent(harness, &egui::ViewportCommand::Focus));
            (0..60).any(|_| {
                std::thread::sleep(Duration::from_millis(10));
                harness.step();
                sent(harness, &attention)
            })
        };
        assert!(!asked(&mut harness));
        harness.input_mut().focused = false;
        assert!(asked(&mut harness));
        assert!(harness.state().root.is_none());
    }

    /// The plan for deleting b, c and e, open in a window that takes what later starts ask from the
    /// mailbox it gives.
    fn plan_taking_requests() -> (tempfile::TempDir, Mailbox, Harness<'static, App>) {
        let (tmp, app) = deletes_shown();
        let app = app.with_places(Places {
            trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
            home: None,
        });
        let mailbox = Mailbox::default();
        let harness = plan_open(app.with_requests(mailbox.clone()), "Apply 3 marks");
        (tmp, mailbox, harness)
    }

    /// Sends a request to open `folder`, and checks that it waits with the message that ends `until`.
    fn opens_later(harness: &mut Harness<'_, App>, mailbox: &Mailbox, folder: &Path, until: &str) {
        let before = harness.state().root.clone();
        mailbox.put(Request::Open(folder.into()));
        harness.step();
        harness.step();
        assert_eq!(harness.state().root, before);
        let name = display_name(folder);
        harness.get_by_label(&format!("{name} opens once {until}."));
    }

    #[test]
    fn a_folder_from_a_later_start_waits_for_the_marks_to_be_applied() {
        let (_tmp, mailbox, mut harness) = plan_taking_requests();
        let second = shoot(&["z.jpg"]);
        let (tell, written) = mpsc::channel();
        let ctx = harness.ctx.clone();
        let _ = harness.state_mut().apply.start_once(&ctx, written);
        harness.step();
        opens_later(
            &mut harness,
            &mailbox,
            second.path(),
            "the marks are applied",
        );
        assert!(harness.state().apply.is_open());
        tell.send(()).unwrap();
        step_until(&mut harness, |h| is_open_on(h, second.path()));
        assert!(!harness.state().apply.is_open());
    }

    #[test]
    fn a_folder_from_a_later_start_waits_for_a_dialog_with_changes_to_close() {
        let (tmp, mailbox, mut harness) = plan_taking_requests();
        let second = shoot(&["z.jpg"]);
        harness.get_by_label("c").click();
        harness.run();
        opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
        assert!(harness.state().apply.is_open());
        harness.get_by_label("Back").click();
        step_until(&mut harness, |h| is_open_on(h, second.path()));
        // Nothing was applied.
        assert!(tmp.path().join("b.jpg").exists());
    }

    #[test]
    fn a_folder_from_a_later_start_waits_for_settings_with_changes_or_a_problem() {
        let (first, second) = (shoot(&["a.jpg"]), shoot(&["z.jpg"]));
        let file = first.path().join("settings.toml");
        let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        let app = app.with_settings(Some(file), Settings::default(), None);
        let (mailbox, mut harness) = taking_requests(app);
        harness.key_press(egui::Key::Comma);
        harness.run_steps(4);
        // Unchanged, it closes.
        mailbox.put(Request::Open(second.path().into()));
        harness.step();
        assert!(is_open_on(&harness, second.path()));
        assert!(!harness.state().settings.is_open());

        harness.key_press(egui::Key::Comma);
        harness.run_steps(4);
        harness.get_by_label("A red cross over the photo").click();
        harness.run_steps(4);
        opens_later(&mut harness, &mailbox, first.path(), "this dialog closes");
        harness.get_by_label("Cancel").click();
        step_until(&mut harness, |h| is_open_on(h, first.path()));

        // A problem the dialog shows keeps it open too, here that there's no file to save to.
        harness.state_mut().settings.file = None;
        harness.key_press(egui::Key::Comma);
        harness.run_steps(4);
        opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
        harness.get_by_label("Cancel").click();
        step_until(&mut harness, |h| is_open_on(h, second.path()));
    }

    #[test]
    fn a_folder_from_a_later_start_waits_for_export_choices_and_the_last_one_opens() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = crate::thumbs::tests::jpeg(48, 32);
        fs::write(tmp.path().join("a.jpg"), jpeg).unwrap();
        let (second, third) = (shoot(&["y.jpg"]), shoot(&["z.jpg"]));
        let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        let app = app.with_settings(None, Settings::default(), None);
        let (mailbox, mut harness) = taking_requests(app);
        harness.key_press(egui::Key::E);
        step_until(&mut harness, |h| {
            h.query_by_label_contains("Custom").is_some()
        });
        harness.run();
        harness.get_by_label_contains("Custom").click();
        harness.run_steps(4);
        assert!(harness.state().export.has_changes());
        opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
        // A newer folder takes its place, and says so.
        opens_later(&mut harness, &mailbox, third.path(), "this dialog closes");
        harness.get_by_label("Cancel").click();
        step_until(&mut harness, |h| is_open_on(h, third.path()));
        // The message went with the wait.
        assert!(harness.query_by_label_contains("opens once").is_none());
    }

    /// A file dropped on the window in a test.
    #[derive(Debug)]
    struct Dropped(PathBuf);

    impl egui::DroppedFile for Dropped {
        fn path(&self) -> &Path {
            &self.0
        }

        fn bytes(&self) -> Result<Vec<u8>, String> {
            Err("a test's drop isn't read".to_owned())
        }
    }

    /// Drops `paths` on the window together.
    fn drop_on(harness: &mut Harness<'_, App>, paths: &[&Path]) {
        harness.input_mut().dropped_files = (paths.iter())
            .map(|path| Arc::new(Dropped(path.to_path_buf())) as egui::DroppedFileHandle)
            .collect();
        harness.step();
    }

    /// Whether the window shows `photo`, by its real path, as `is_open_on` goes by.
    fn shows(harness: &Harness<'_, App>, photo: &Path) -> bool {
        let real = fs::canonicalize(photo).ok();
        let row = harness.state().current_row();
        row.is_some_and(|row| row.photo.jpg().map(Path::to_path_buf) == real)
    }

    #[test]
    fn a_dropped_file_stands_for_its_folder_and_only_a_photo_is_shown() {
        let tmp = shoot(&["a.jpg", "a.RAF", "notes.txt", "day1/b.jpg"]);
        // The temporary folder may itself be under a link, as on the Mac.
        let here = &fs::canonicalize(tmp.path()).unwrap();
        let photo = |name: &str| folder_and_photo(here.join(name));
        assert_eq!(photo("day1"), (here.join("day1"), None));
        assert_eq!(photo("a.jpg"), (here.into(), Some(here.join("a.jpg"))));
        // A photo goes by its JPEG.
        assert_eq!(photo("a.RAF"), (here.into(), Some(here.join("a.jpg"))));
        assert_eq!(photo("notes.txt"), (here.into(), None));
        // One that isn't there is left for the folder's own message.
        assert_eq!(photo("gone.jpg"), (here.join("gone.jpg"), None));
        // A link goes by the real name.
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(here.join("day1"), here.join("today")).unwrap();
            assert_eq!(photo("today"), (here.join("day1"), None));
            let b = here.join("day1/b.jpg");
            assert_eq!(photo("today/b.jpg"), (here.join("day1"), Some(b)));
            // A link to a photo is a photo of the folder that holds it (D-75).
            let pick = here.join("pick.jpg");
            std::os::unix::fs::symlink(here.join("day1/b.jpg"), &pick).unwrap();
            assert_eq!(photo("pick.jpg"), (here.into(), Some(pick)));
        }
    }

    #[test]
    fn the_first_folder_dropped_on_the_window_opens_and_the_window_stays_where_it_is() {
        let (first, second, third) = (shoot(&["a.jpg"]), shoot(&["b.jpg"]), shoot(&["c.jpg"]));
        let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        let (_mailbox, mut harness) = taking_requests(app);
        drop_on(&mut harness, &[second.path(), third.path()]);
        step_until(&mut harness, |h| is_open_on(h, second.path()));
        assert!(harness.state().asked_front.is_none());
        // A drop the next frames see no more doesn't open it again.
        let opens = harness.state().opens;
        harness.run_steps(4);
        assert_eq!(harness.state().opens, opens);
    }

    #[test]
    fn a_dropped_photo_or_one_the_system_sends_opens_its_folder_at_that_photo() {
        let (first, second) = (shoot(&["a.jpg"]), shoot(&["x.jpg", "y.jpg", "z.jpg"]));
        let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        let (mailbox, mut harness) = taking_requests(app);
        let y = second.path().join("y.jpg");
        drop_on(&mut harness, &[&y]);
        step_until(&mut harness, |h| shows(h, &y));
        assert!(is_open_on(&harness, second.path()));

        // Whatever its mark, while a filter would leave it out.
        harness.state_mut().pick_filter(Filter::Delete);
        let x = second.path().join("x.jpg");
        drop_on(&mut harness, &[&x]);
        step_until(&mut harness, |h| shows(h, &x));
        harness.state_mut().pick_filter(Filter::All);

        // As the Mac sends a photo given to `open -a Cerno` (D-160).
        let a = first.path().join("a.jpg");
        mailbox.put(Request::Open(a.clone()));
        step_until(&mut harness, |h| shows(h, &a));
    }

    /// As when a photo is opened from the file manager while Cerno is closed (D-176).
    #[test]
    fn a_start_on_a_photo_opens_its_folder_at_that_photo_in_the_browser_view() {
        let tmp = shoot(&["a.jpg", "Été #1 100%.jpg", "z.jpg", "z.raf"]);
        let other = shoot(&["b.jpg"]);
        // The last folder doesn't open in its place (D-77).
        let storage = saved(other.path(), "0");
        for (given, shown) in [("Été #1 100%.jpg", "Été #1 100%.jpg"), ("z.raf", "z.jpg")] {
            let given = tmp.path().join(given);
            let mut harness = started(&storage, &last_folder(true), Some(&given));
            let shown = tmp.path().join(shown);
            step_until(&mut harness, |h| shows(h, &shown));
            assert!(is_open_on(&harness, tmp.path()));
            assert!(!harness.state().full_view);
        }
    }

    #[test]
    fn a_folder_dropped_on_the_window_waits_for_a_dialog_with_changes_to_close() {
        let (_tmp, _mailbox, mut harness) = plan_taking_requests();
        let second = shoot(&["z.jpg"]);
        harness.get_by_label("c").click();
        harness.run();
        let before = harness.state().root.clone();
        drop_on(&mut harness, &[second.path()]);
        harness.run_steps(2);
        assert_eq!(harness.state().root, before);
        let name = display_name(second.path());
        harness.get_by_label(&format!("{name} opens once this dialog closes."));
        harness.get_by_label("Back").click();
        step_until(&mut harness, |h| is_open_on(h, second.path()));
    }

    #[test]
    fn a_hint_names_the_folder_a_drop_would_open() {
        let (first, second) = (shoot(&["a.jpg"]), shoot(&["z.jpg"]));
        let app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        let (_mailbox, mut harness) = taking_requests(app);
        let hint = format!("Drop to open {}", display_name(second.path()));
        let photo = second.path().join("z.jpg");
        harness.input_mut().hovered_files = vec![egui::HoveredFile {
            path: Some(photo),
            ..Default::default()
        }];
        // A new area shows from its second frame.
        harness.run_steps(2);
        let one_line = harness.get_by_label(&hint).rect().height();
        // A longer name than before gets the room it needs.
        let long = tempfile::Builder::new()
            .prefix("Wedding 2026-06 Hollis and Park, ")
            .tempdir()
            .unwrap();
        harness.input_mut().hovered_files[0].path = Some(long.path().into());
        harness.run_steps(2);
        let hint = format!("Drop to open {}", display_name(long.path()));
        assert_eq!(harness.get_by_label(&hint).rect().height(), one_line);
        // egui keeps nothing more for each name (#296).
        let layers = |h: &Harness<'_, App>| h.ctx.memory(|memory| memory.layer_ids().len());
        let before = layers(&harness);
        for name in ["Another", "And another"] {
            harness.input_mut().hovered_files[0].path = Some(long.path().join(name));
            harness.run_steps(2);
        }
        assert_eq!(layers(&harness), before);
        harness.get_by_label("Drop to open And another");
        // It goes when the drag leaves the window.
        harness.input_mut().hovered_files.clear();
        harness.run_steps(2);
        assert!(harness.query_by_label_contains("Drop to open").is_none());
    }

    /// The process may take a while to end after the window, and a later start waits for it (D-141).
    #[test]
    fn a_closed_window_takes_no_more_requests() {
        let mailbox = Mailbox::default();
        let app = App::new(&egui::Context::default(), None, None).with_requests(mailbox.clone());
        drop(app);
        assert!(!mailbox.put(Request::Front));
    }

    /// A folder picked with Open folder comes after the one that waits, so it stays.
    #[test]
    fn a_folder_picked_while_one_from_a_later_start_waits_takes_its_place() {
        let (_tmp, mailbox, mut harness) = plan_taking_requests();
        let (second, picked) = (shoot(&["y.jpg"]), shoot(&["z.jpg"]));
        harness.get_by_label("c").click();
        harness.run();
        opens_later(&mut harness, &mailbox, second.path(), "this dialog closes");
        harness.get_by_label("Back").click();
        harness.state_mut().open_picked(picked.path().into());
        harness.run_steps(4);
        assert!(is_open_on(&harness, picked.path()));
        assert!(harness.query_by_label_contains("opens once").is_none());
    }

    #[test]
    fn a_folder_from_a_later_start_waits_for_the_export_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        for name in ["a", "b"] {
            let jpeg = crate::thumbs::tests::jpeg(48, 32);
            fs::write(tmp.path().join(format!("{name}.jpg")), jpeg).unwrap();
        }
        let second = shoot(&["z.jpg"]);
        let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        let mut app = app.with_settings(None, Settings::default(), None);
        settle(&mut app);
        select_all(&mut app);
        let (mailbox, mut harness) = taking_requests(app);
        // After the window, so that it's dropped first and a failed test lets the export end.
        let (word, gate) = mpsc::sync_channel(0);
        harness.state_mut().export.gate = Some(gate);
        harness.key_press(egui::Key::E);
        step_until(&mut harness, |h| {
            h.query_by_label("Export 2 photos").is_some()
        });
        harness.run();
        harness.get_by_label("Export 2 photos").click();
        step_until(&mut harness, |h| h.state().export.is_running());
        opens_later(&mut harness, &mailbox, second.path(), "the export ends");
        // Each photo goes past the gate once it's closed.
        drop(word);
        step_until(&mut harness, |h| is_open_on(h, second.path()));
        let exported = fs::read_dir(tmp.path().join("export")).unwrap().count();
        assert_eq!(exported, 2);
    }

    #[test]
    fn a_mark_another_app_changed_isnt_applied_and_shows_after_that() {
        let tmp = shoot(&["a.jpg"]);
        mark_deletes(tmp.path(), &["a"]);
        let mut app = with_picks(tmp.path()).with_places(Places {
            trash: Some(cerno_core::Trash::in_folder(tmp.path().join("Trash"))),
            home: None,
        });
        read_marks(&mut app);
        let mut harness = plan_open(app, "Apply 1 mark");
        // The plan is made by now, and nothing has gone yet.
        let (tell, written) = std::sync::mpsc::channel();
        let ctx = harness.ctx.clone();
        let _ = harness.state_mut().apply.start_once(&ctx, written);
        let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
        cerno_core::write_mark(&a, Some(&Mark::Move("./picks".into()))).unwrap();
        tell.send(()).unwrap();
        step_until(&mut harness, |harness| {
            let problem = "Can't apply the mark of a: its mark has changed";
            harness.query_by_label(problem).is_some()
        });
        assert!(tmp.path().join("a.jpg").exists());
        assert!(!tmp.path().join("Trash").exists());
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Enter);
        step_until(&mut harness, |harness| {
            let group = "Move to Target 1, ./picks, 1 photo, 1 file";
            harness.query_by_label(group).is_some()
        });
    }

    #[test]
    fn a_border_badge_follows_the_crop_badge_in_the_strip_and_grid() {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
        for name in ["a", "b"] {
            let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
            cerno_core::write_border(&photo, Some(cerno_core::Border::default())).unwrap();
        }
        for name in ["a", "c"] {
            let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
            cerno_core::write_crop(&photo, cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0])).unwrap();
        }
        let mut app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        settle(&mut app);
        read_marks(&mut app);
        let mut harness = crate::one_device::builder()
            .with_size([1000.0, 800.0])
            .build_eframe(|cc| styled(cc, app));
        for layout in [Layout::Strip, Layout::Grid] {
            if layout == Layout::Grid {
                harness.key_press(egui::Key::G);
            }
            for (name, edits, cropped, bordered) in [
                ("a", "  ·  Cropped  ·  With a border", true, true),
                ("b", "  ·  With a border", false, true),
                ("c", "  ·  Cropped", true, false),
                ("d", "", false, false),
            ] {
                let label = format!("{name}  ·  JPG only{edits}");
                step_until(&mut harness, |h| {
                    h.state().layout == layout && h.query_by_label(&label).is_some()
                });
                let node = harness.get_by_label(&label);
                let cell = node.rect();
                let area = cell.with_min_y(cell.bottom() - LINE_BELOW - 16.0);
                let (mut crop_right, mut border_left) = (None, None);
                for clipped in &harness.output().shapes {
                    match &clipped.shape {
                        egui::Shape::Path(path)
                            if path.stroke.width == 1.25
                                && path.points.iter().all(|&at| area.contains(at)) =>
                        {
                            let right = path.visual_bounding_rect().right();
                            crop_right =
                                Some(crop_right.map_or(right, |edge: f32| edge.max(right)));
                        }
                        egui::Shape::Rect(rect)
                            if rect.stroke.width == 2.0
                                && (rect.rect.size() - egui::Vec2::splat(10.0)).length() < 0.01
                                && area.contains_rect(rect.rect) =>
                        {
                            border_left = Some(rect.rect.left());
                        }
                        _ => {}
                    }
                }
                assert_eq!(crop_right.is_some(), cropped, "{label}");
                assert_eq!(border_left.is_some(), bordered, "{label}");
                if let (Some(crop_right), Some(border_left)) = (crop_right, border_left) {
                    assert!(crop_right < border_left);
                }
                node.hover();
                let tip = format!("{name}{edits}");
                step_until(&mut harness, |h| h.query_by_label(&tip).is_some());
            }
        }
    }

    #[test]
    fn export_sizes_follow_the_border_checkbox_and_sidecar() {
        let tmp = shoot(&["a.jpg"]);
        let path = tmp.path().join("a.jpg");
        fs::write(&path, crate::thumbs::tests::jpeg(600, 400)).unwrap();
        let photo = cerno_core::pair([path]).remove(0);
        let mut border = cerno_core::Border::default();
        border.shape = cerno_core::BorderShape::Square;
        cerno_core::write_border(&photo, Some(border)).unwrap();
        let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        let mut harness = crate::one_device::builder()
            .with_size([1000.0, 900.0])
            .build_eframe(|cc| styled(cc, app));
        step_until(&mut harness, |h| {
            h.query_by_label("a  ·  JPG only  ·  With a border")
                .is_some()
        });
        harness.key_press(egui::Key::E);
        let borders = "Add borders";
        let square = "24 MP: 648 × 648 px (0.4 MP), quality 90";
        let bare = "24 MP: 600 × 400 px (0.2 MP), quality 90";
        let wait_for_size = |h: &mut Harness<'_, App>, size| {
            step_until(h, |h| h.query_by_label(size).is_some());
        };
        wait_for_size(&mut harness, square);
        harness.run();
        let buttons = |h: &Harness<'_, App>| {
            ["Cancel", "Export 1 photo"].map(|label| h.get_by_label(label).rect())
        };
        for size in [bare, square] {
            let before = buttons(&harness);
            harness.get_by_label(borders).click();
            wait_for_size(&mut harness, size);
            assert_eq!(buttons(&harness), before);
        }
        border.shape = cerno_core::BorderShape::FourByFive;
        cerno_core::write_border(&photo, Some(border)).unwrap();
        wait_for_size(&mut harness, "24 MP: 648 × 810 px (0.5 MP), quality 90");
    }

    #[test]
    fn tab_shows_each_choice_it_moves_to_in_the_export_dialog() {
        let tmp = shoot(&["a.jpg"]);
        let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
        let mut app = app.with_settings(None, Settings::default(), None);
        settle(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.key_press(egui::Key::E);
        step_until(&mut harness, |h| {
            h.query_by_label("Export 1 photo").is_some()
        });
        // It adds the fields for a size of the user's own.
        harness.get_by_label_contains("Custom: ").click_accesskit();
        step_until(&mut harness, |h| {
            h.query_all_by_label("Quality").next().is_some()
        });
        harness.get_by_label("Apply crops").focus();
        step_until(&mut harness, |h| has_keyboard(h, "Apply crops"));
        harness.key_press(egui::Key::Tab);
        step_until(&mut harness, |h| has_keyboard(h, "Add borders"));
        dialog::tab_shows_each_control(&mut harness, 16);
    }

    #[test]
    fn tab_shows_each_checkbox_it_moves_to_in_the_plan() {
        let names: Vec<String> = (0..56)
            .map(|i| format!("day{}/{i:02}", i / 28 + 1))
            .collect();
        let files: Vec<String> = names.iter().map(|name| format!("{name}.jpg")).collect();
        let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
        mark_deletes(
            tmp.path(),
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        );
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        let mut harness = plan_open(app, "Apply 56 marks");
        // Each photo, and the checkbox over each of the two folders.
        dialog::tab_shows_each_control(&mut harness, 58);
    }

    /// The window with the Clear marks dialog open, once it says `text`.
    fn clear_open(app: App, text: &str) -> Harness<'static, App> {
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.state_mut().clear.open();
        step_until(&mut harness, |harness| {
            harness.query_by_label(text).is_some()
        });
        harness
    }

    /// What the Clear marks dialog says it clears.
    fn clears(what: &str) -> String {
        format!("This clears {what}. Crops stay. {COMMAND_Z} brings the marks back.")
    }

    /// The button that clears the marks. The dialog's heading has the same words.
    fn clear_button<'a>(harness: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
        harness.get_by_role_and_label(egui::accesskit::Role::Button, "Clear marks")
    }

    #[test]
    fn clear_takes_off_the_marks_shown_and_they_stay_in_view() {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
        mark_deletes(tmp.path(), &["b", "c"]);
        let d = cerno_core::pair([tmp.path().join("d.jpg")]).remove(0);
        cerno_core::write_mark(&d, Some(&Mark::Move("./picks".into()))).unwrap();
        let mut app = with_picks(tmp.path());
        app.pick_filter(Filter::Delete);
        read_marks(&mut app);
        assert_eq!(shown(&app), "Bc");
        let mut harness = clear_open(app, &clears("2 marks on the photos shown (Delete)"));
        // Clear marks has the keyboard once it's on.
        harness.key_press(egui::Key::Enter);
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        let said = format!("2 marks cleared. {COMMAND_Z} brings them back.");
        step_until(&mut harness, |harness| {
            harness.query_by_label(&said).is_some()
        });
        let app = harness.state_mut();
        assert_eq!(shown(app), "Bc");
        app.marks
            .when_written()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        // Cerno made those sidecars, so they go (D-42). The photo the filter hides keeps its mark.
        assert!(!tmp.path().join("b.xmp").exists() && !tmp.path().join("c.xmp").exists());
        assert_eq!(
            cerno_core::read_mark(&d).unwrap(),
            Some(Mark::Move("./picks".into()))
        );
    }

    #[test]
    fn clear_opened_with_space_takes_the_keyboard_and_holding_space_doesnt_clear() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a", "b"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.run();
        harness.get_by_label("Clear all").focus();
        harness.run();
        // Space goes down and stays down. egui takes each press after the first for a repeat.
        harness.input_mut().events.push(key_down(egui::Key::Space));
        step_until(&mut harness, |harness| {
            harness.query_by_label(&clears("2 marks")).is_some()
        });
        for _ in 0..5 {
            harness.input_mut().events.push(key_down(egui::Key::Space));
            harness.step();
        }
        assert!(harness.state().clear.is_open());
        assert!(tmp.path().join("a.xmp").exists());
        // Enter presses Clear marks, not the button behind the dialog.
        harness
            .input_mut()
            .events
            .push(key_event(egui::Key::Space, false));
        harness.key_press(egui::Key::Enter);
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        let app = harness.state_mut();
        app.marks
            .when_written()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(!tmp.path().join("a.xmp").exists() && !tmp.path().join("b.xmp").exists());
    }

    #[test]
    fn clear_takes_in_other_folders_once_the_box_is_ticked() {
        let tmp = shoot(&["day1/a.jpg", "day1/b.jpg", "day2/c.jpg"]);
        mark_deletes(&tmp.path().join("day1"), &["a"]);
        mark_deletes(&tmp.path().join("day2"), &["c"]);
        let mut app = with_picks(tmp.path());
        app.select_folder(tmp.path().join("day1"));
        app.refresh();
        read_marks(&mut app);
        let mut harness = clear_open(app, &clears("1 mark"));
        let others = "Include marks in other folders (1)";
        step_until(&mut harness, |harness| {
            harness.query_by_label(others).is_some()
        });
        harness.get_by_label(others).click();
        step_until(&mut harness, |harness| {
            let text = clears("2 marks here and in other folders");
            harness.query_by_label(&text).is_some()
        });
        clear_button(&harness).click();
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        let app = harness.state_mut();
        app.marks
            .when_written()
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        assert!(!tmp.path().join("day1/a.xmp").exists());
        assert!(!tmp.path().join("day2/c.xmp").exists());
    }

    #[test]
    fn clear_all_and_undo_leave_every_sidecar_as_it_was() {
        use crate::marks::tests::{RATED_BETWEEN, sidecars};
        let tmp = shoot(&[
            "day1/a.jpg",
            "day1/b.jpg",
            "day1/c.jpg",
            "day2/d.jpg",
            "day2/e.jpg",
        ]);
        let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
        mark_deletes(&day1, &["a"]);
        let mark = |path: PathBuf, mark: &str| {
            let photo = cerno_core::pair([path]).remove(0);
            cerno_core::write_mark(&photo, Some(&Mark::Move(mark.into()))).unwrap();
        };
        mark(day1.join("b.jpg"), "./picks");
        mark(day2.join("d.jpg"), "./picks");
        // Another app's -1, which shows as a delete mark, and another app's rating, which isn't a mark.
        fs::write(day1.join("c.xmp"), RATED_BETWEEN).unwrap();
        fs::write(day2.join("e.xmp"), RATED_BETWEEN.replace("-1", "3")).unwrap();
        let was = sidecars(&[&day1, &day2]);
        let mut app = with_picks(tmp.path());
        app.select_folder(day1.clone());
        app.pick_filter(Filter::Delete);
        app.refresh();
        read_marks(&mut app);
        assert_eq!(shown(&app), "Ac");
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 700.0])
            .build_eframe(|cc| styled(cc, app));
        harness.run_steps(2);
        harness.get_by_label("Clear all").click();
        let others = "Include marks in other folders (1)";
        step_until(&mut harness, |harness| {
            harness.query_by_label(others).is_some()
        });
        harness.get_by_label(others).click();
        let text = clears("3 marks on the photos shown (Delete) and in other folders");
        step_until(&mut harness, |harness| {
            harness.query_by_label(&text).is_some()
        });
        clear_button(&harness).click();
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        let wait = |harness: &mut Harness<'_, App>| {
            let marks = &harness.state().marks;
            marks
                .when_written()
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            harness.run_steps(2);
        };
        wait(&mut harness);
        // b is hidden by the filter (D-38), and the photos cleared stay in view.
        let left = sidecars(&[&day1, &day2]).into_keys();
        let left: Vec<PathBuf> = left.collect();
        assert_eq!(
            left,
            [day1.join("b.xmp"), day1.join("c.xmp"), day2.join("e.xmp")]
        );
        assert_eq!(shown(harness.state()), "Ac");
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        step_until(&mut harness, |harness| {
            harness.query_by_label("Cleared marks restored.").is_some()
        });
        wait(&mut harness);
        assert_eq!(sidecars(&[&day1, &day2]), was);
        let app = harness.state();
        assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
        let picks = Mark::Move("./picks".into());
        assert_eq!(app.marks.get(&day2.join("d.jpg")), Some(&picks));
        assert_eq!(app.marks.get(&day1.join("c.jpg")), Some(&Mark::Delete));
    }

    /// Waits until the marks set or cleared so far are in their sidecars.
    fn wait_until_written(app: &App) {
        let written = app.marks.when_written();
        written.recv_timeout(Duration::from_secs(10)).unwrap();
    }

    /// The window with the Clear marks dialog open on `a.jpg` and `b.jpg`, both marked for delete. With
    /// `filter`, the dialog names it, which takes a second line.
    fn clear_open_on_two(filter: bool) -> (tempfile::TempDir, Harness<'static, App>) {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a", "b"]);
        let mut app = with_picks(tmp.path());
        if filter {
            app.pick_filter(Filter::Delete);
        }
        read_marks(&mut app);
        let what = if filter {
            "2 marks on the photos shown (Delete)"
        } else {
            "2 marks"
        };
        let mut harness = clear_open(app, &clears(what));
        harness.run();
        (tmp, harness)
    }

    /// Where the Clear marks dialog and its two buttons are.
    fn clear_and_buttons(harness: &Harness<'_, App>) -> [egui::Rect; 3] {
        let dialog = crate::dialog::rect(&harness.ctx, "clear marks");
        let cancel = harness.get_by_label("Cancel").rect();
        [dialog, clear_button(harness).rect(), cancel]
    }

    fn is_clear_on(harness: &Harness<'_, App>) -> bool {
        !clear_button(harness).accesskit_node().is_disabled()
    }

    #[test]
    fn clear_marks_stays_in_its_place_while_a_mark_is_read_again() {
        for filter in [false, true] {
            let (tmp, mut harness) = clear_open_on_two(filter);
            let sidecars = [tmp.path().join("a.xmp"), tmp.path().join("b.xmp")];
            let before = clear_and_buttons(&harness);
            let_go_of_a(tmp.path(), &mut harness);
            assert!(harness.query_by_label("Reading marks…").is_some());
            assert_eq!(clear_and_buttons(&harness), before);
            // A click where Clear marks was does nothing.
            let at = before[1].center();
            click_with(&mut harness, at, egui::PointerButton::Primary);
            harness.run_steps(4);
            assert!(harness.state().clear.is_open() && !is_clear_on(&harness));
            assert!(sidecars.iter().all(|sidecar| sidecar.exists()));

            read_afresh(&mut harness);
            assert_eq!(clear_and_buttons(&harness), before);
            click_with(&mut harness, at, egui::PointerButton::Primary);
            step_until(&mut harness, |harness| !harness.state().clear.is_open());
            wait_until_written(harness.state());
            assert!(!sidecars.iter().any(|sidecar| sidecar.exists()));
        }
    }

    #[test]
    fn clear_marks_goes_by_the_mark_that_was_read_again() {
        let picks = Mark::Move("./picks".into());
        // The filter still shows the photo with its new mark, so that one goes too.
        for (now, marks) in [(None, "1 mark"), (Some(picks), "2 marks")] {
            let (tmp, mut harness) = clear_open_on_two(true);
            let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
            let before = clear_and_buttons(&harness);
            // Another app changes the mark.
            cerno_core::write_mark(&a, now.as_ref()).unwrap();
            let_go_of_a(tmp.path(), &mut harness);
            read_afresh(&mut harness);
            let what = clears(&format!("{marks} on the photos shown (Delete)"));
            assert!(harness.query_by_label(&what).is_some());
            assert_eq!(clear_and_buttons(&harness), before);
            harness.key_press(egui::Key::Enter);
            step_until(&mut harness, |harness| !harness.state().clear.is_open());
            wait_until_written(harness.state());
            assert_eq!(cerno_core::read_mark(&a).unwrap(), None);
            assert!(!tmp.path().join("b.xmp").exists());
            // Undo brings back the mark that was read last, and never the one before it.
            harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
            step_until(&mut harness, |harness| {
                harness.query_by_label("Cleared marks restored.").is_some()
            });
            wait_until_written(harness.state());
            assert_eq!(cerno_core::read_mark(&a).unwrap(), now);
        }
    }

    #[test]
    fn clear_marks_and_undo_keep_a_mark_that_cerno_hasnt_read_yet() {
        let (tmp, mut harness) = clear_open_on_two(false);
        let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
        let picks = Some(Mark::Move("./picks".into()));
        // Another app writes it just before the click.
        cerno_core::write_mark(&a, picks.as_ref()).unwrap();
        harness.key_press(egui::Key::Enter);
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        wait_until_written(harness.state());
        harness.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Z);
        step_until(&mut harness, |harness| {
            harness.query_by_label("Cleared marks restored.").is_some()
        });
        wait_until_written(harness.state());
        assert_eq!(cerno_core::read_mark(&a).unwrap(), picks);
    }

    #[test]
    fn clear_marks_keeps_its_size_when_the_first_or_the_last_mark_is_read_again() {
        let nothing = "Nothing is marked among the photos shown.";
        for marked in [false, true] {
            let (tmp, mut harness) = clear_open_on_two(true);
            let what = clears("2 marks on the photos shown (Delete)");
            let mark = |mark: Option<Mark>, harness: &mut Harness<'_, App>| {
                for name in ["a.jpg", "b.jpg"] {
                    let photo = cerno_core::pair([tmp.path().join(name)]).remove(0);
                    cerno_core::write_mark(&photo, mark.as_ref()).unwrap();
                    harness.state_mut().marks.forget([&tmp.path().join(name)]);
                }
                read_afresh(harness);
            };
            if !marked {
                mark(None, &mut harness);
            }
            let texts = [nothing, &what];
            assert!(harness.query_by_label(texts[usize::from(marked)]).is_some());
            let before = clear_and_buttons(&harness);
            mark((!marked).then_some(Mark::Delete), &mut harness);
            let text = texts[usize::from(!marked)];
            assert!(harness.query_by_label(text).is_some(), "{text}");
            assert_eq!(clear_and_buttons(&harness), before);
            assert_eq!(is_clear_on(&harness), !marked);
        }
    }

    #[test]
    fn a_press_on_clear_marks_doesnt_clear_what_was_read_again_before_its_let_go() {
        let (tmp, mut harness) = clear_open_on_two(false);
        let at = clear_button(&harness).rect().center();
        press_as_a_mark_is_read_again(tmp.path(), &mut harness, at);
        assert!(is_clear_on(&harness));
        assert!(harness.state().clear.is_open());
        // A click of its own clears the marks.
        click_with(&mut harness, at, egui::PointerButton::Primary);
        assert!(!harness.state().clear.is_open());
    }

    #[test]
    fn clear_is_off_with_nothing_marked_and_cancel_and_esc_close_it() {
        let tmp = shoot(&["day1/a.jpg", "day2/b.jpg"]);
        mark_deletes(&tmp.path().join("day2"), &["b"]);
        let mut app = with_picks(tmp.path());
        app.select_folder(tmp.path().join("day1"));
        app.refresh();
        read_marks(&mut app);
        let text = "Nothing is marked in this folder. Tick the box to clear the other folders.";
        let mut harness = clear_open(app, text);
        assert!(clear_button(&harness).accesskit_node().is_disabled());
        harness.get_by_label("Cancel").click();
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        harness.state_mut().clear.open();
        step_until(&mut harness, |harness| {
            harness.query_by_label(text).is_some()
        });
        // With the box ticked, every mark it clears is in the other folders.
        harness
            .get_by_label("Include marks in other folders (1)")
            .click();
        step_until(&mut harness, |harness| {
            harness
                .query_by_label(&clears("1 mark in other folders"))
                .is_some()
        });
        harness.key_press(egui::Key::Escape);
        step_until(&mut harness, |harness| !harness.state().clear.is_open());
        assert!(tmp.path().join("day2/b.xmp").exists());
    }

    #[test]
    fn with_a_filter_on_the_plan_covers_only_the_photos_shown() {
        let (_tmp, mut app) = deletes_shown();
        app.pick_filter(Filter::Unmarked);
        app.mark(MarkKey::Target(0));
        app.update_rows();
        let harness = plan_open(app, "Apply 1 mark");
        harness
            .get_by_label("The filter is on, so the plan covers only the photos shown (Unmarked).");
    }

    #[test]
    fn a_mark_that_cant_be_written_leaves_the_photos_shown_as_they_are() {
        let (tmp, mut app) = deletes_shown();
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "Adf");
        for i in [0, 1] {
            make_read_only(&app.rows[i]);
        }
        let wait_for_no_mark = |app: &mut App, name: &str| {
            let key = tmp.path().join(name);
            poll_marks_until(app, |app| app.marks.known(&key) == Some(Ok(None)));
        };
        app.mark(MarkKey::Delete);
        app.update_rows();
        assert_eq!(shown(&app), "aDf");
        app.pick_filter(Filter::Delete);
        assert_eq!(shown(&app), "Abce");
        wait_for_no_mark(&mut app, "a.jpg");
        assert_eq!(shown(&app), "Abce");
        app.pick_filter(Filter::Unmarked);
        app.current.pick(&app.rows, 1);
        app.mark(MarkKey::Delete);
        wait_for_no_mark(&mut app, "d.jpg");
        assert_eq!(shown(&app), "adF");
    }

    #[test]
    fn a_photo_that_comes_while_a_filter_is_on_takes_neither_the_view_nor_its_place() {
        let tmp = shoot(&["b.jpg", "c.jpg", "e.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.mark(MarkKey::Delete);
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "Ce");
        let poll_until = |app: &mut App, there: &dyn Fn(&App) -> bool| {
            let deadline = Instant::now() + Duration::from_secs(10);
            while !there(app) {
                assert!(Instant::now() < deadline, "it never came: {}", shown(app));
                std::thread::sleep(Duration::from_millis(1));
                app.poll_marks();
                app.refresh();
                app.update_rows();
            }
        };
        let wait_for = |app: &mut App, expected: &str| {
            poll_until(app, &|app| shown(app) == expected);
        };
        File::create(tmp.path().join("a.jpg")).unwrap();
        wait_for(&mut app, "aCe");
        // One marked elsewhere stays in view until another filter is picked.
        let a = cerno_core::pair([tmp.path().join("a.jpg")]).remove(0);
        cerno_core::write_mark(&a, Some(&Mark::Delete)).unwrap();
        poll_until(&mut app, &|app| {
            app.marks.get(&tmp.path().join("a.jpg")) == Some(&Mark::Delete)
        });
        assert_eq!(shown(&app), "aCe");
        // Another photo comes by its name, without a mark.
        for file in ["a.jpg", "a.xmp"] {
            fs::remove_file(tmp.path().join(file)).unwrap();
        }
        wait_for(&mut app, "Ce");
        File::create(tmp.path().join("a.jpg")).unwrap();
        wait_for(&mut app, "aCe");
        // The next one that shows takes the place of one that goes.
        fs::remove_file(tmp.path().join("c.jpg")).unwrap();
        wait_for(&mut app, "aE");
        app.pick_filter(Filter::Delete);
        assert_eq!(shown(&app), "B");
        app.pick_filter(Filter::All);
        assert_eq!(shown(&app), "aBe");
    }

    #[test]
    fn a_photo_that_a_failed_write_gives_its_old_mark_back_shows_when_no_other_does() {
        let tmp = shoot(&["a.jpg", "b.jpg"]);
        mark_deletes(tmp.path(), &["a"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        make_read_only(&app.rows[1]);
        app.current.pick(&app.rows, 1);
        app.mark(MarkKey::Delete);
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "");
        poll_marks_until(&mut app, |app| !app.rows.is_empty());
        assert_eq!(shown(&app), "B");
    }

    #[test]
    fn a_filter_stays_on_in_another_folder_and_goes_with_its_target() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/c.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.mark(MarkKey::Target(0));
        app.current.pick(&app.rows, 2);
        app.mark(MarkKey::Target(0));
        app.pick_filter(Filter::Target("./picks".into()));
        assert_eq!(shown(&app), "aC");
        app.select_folder(tmp.path().join("x"));
        app.refresh();
        assert_eq!(shown(&app), "C");
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.settings.in_use.targets[0].folder = "./other".into();
        harness.step();
        let app = harness.state();
        assert_eq!(app.show.filter(), &Filter::All);
        assert_eq!(shown(app), "bC");
    }

    #[test]
    fn undo_shows_a_photo_the_filter_hides_until_another_filter_is_picked() {
        let (_tmp, mut app) = deletes_shown();
        app.pick_filter(Filter::All);
        app.current.pick(&app.rows, 3);
        app.mark(MarkKey::Target(0));
        app.pick_filter(Filter::Delete);
        assert_eq!(shown(&app), "bcE");
        app.undo();
        assert_eq!(shown(&app), "bcDe");
        app.update_rows();
        assert_eq!(shown(&app), "bcDe");
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "aDf");
        app.pick_filter(Filter::Delete);
        assert_eq!(shown(&app), "Bce");
    }

    #[test]
    fn undo_shows_a_photo_the_filter_hides_that_got_its_jpeg_since() {
        let tmp = shoot(&["a.raf", "b.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.mark(MarkKey::Delete);
        app.pick_filter(Filter::Unmarked);
        File::create(tmp.path().join("a.jpg")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.show.photos()[0].kind != cerno_core::Kind::RafJpg || app.show.is_reading() {
            assert!(Instant::now() < deadline, "the JPEG never came");
            std::thread::sleep(Duration::from_millis(1));
            app.poll_marks();
            app.refresh();
            app.update_rows();
        }
        assert_eq!(shown(&app), "B");
        app.undo();
        assert_eq!(shown(&app), "Ab");
    }

    #[test]
    fn undo_shows_the_whole_group_the_filter_hides_and_goes_to_its_last_photo() {
        use crate::marks::tests::sidecars;
        let tmp = shoot(&["day1/a.jpg", "day1/b.jpg", "day1/c.jpg", "day2/d.jpg"]);
        let (day1, day2) = (tmp.path().join("day1"), tmp.path().join("day2"));
        mark_deletes(&day2, &["d"]);
        let was = sidecars(&[&day1, &day2]);
        let mut app = with_picks(tmp.path());
        app.select_folder(day1.clone());
        app.refresh();
        read_marks(&mut app);
        assert_eq!(shown(&app), "Abc");
        let group = app.rows[1..].to_vec();
        let target = Mark::Move("./picks".into());
        app.marks.set_selected(&group, Some(target.clone()), 0);
        wait_until_written(&app);
        app.poll_marks();
        for row in &group {
            assert_eq!(
                cerno_core::read_mark(&row.photo).unwrap(),
                Some(target.clone())
            );
        }
        app.pick_filter(Filter::Unmarked);
        assert_eq!(shown(&app), "A");

        app.undo();
        assert_eq!(shown(&app), "abC");
        assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
        assert_eq!(app.show.filter(), &Filter::Unmarked);
        wait_until_written(&app);
        app.poll_marks();
        app.update_rows();
        assert_eq!(shown(&app), "abC");
        assert_eq!(sidecars(&[&day1, &day2]), was);
    }

    #[test]
    fn undoing_a_group_keeps_the_current_photo_when_it_is_in_the_group() {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.current.pick(&app.rows, 1);
        assert_eq!(shown(&app), "aBc");
        app.marks
            .set_selected(&app.rows[1..], Some(Mark::Delete), 0);
        wait_until_written(&app);
        app.poll_marks();

        app.undo();
        assert_eq!(shown(&app), "aBc");
    }

    #[test]
    fn undoing_a_group_with_its_last_photo_gone_goes_to_the_last_one_left() {
        goes_to_the_last_one_left("day1", "Abc");
        // None of the group is in this folder, so undo leaves it.
        goes_to_the_last_one_left("day3", "F");
    }

    /// Marks b, c and d, takes d away while `folder` is picked and shows `there`, then undoes that.
    fn goes_to_the_last_one_left(folder: &str, there: &str) {
        let tmp = shoot(&[
            "day1/a.jpg",
            "day1/b.jpg",
            "day1/c.jpg",
            "day2/d.jpg",
            "day2/e.jpg",
            "day3/f.jpg",
        ]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        assert_eq!(names(&app), ["a", "b", "c", "d", "e", "f"]);
        app.marks
            .set_selected(&app.rows[1..4], Some(Mark::Delete), 0);
        wait_until_written(&app);
        app.poll_marks();

        app.select_folder(tmp.path().join(folder));
        app.refresh();
        read_marks(&mut app);
        let gone = tmp.path().join("day2/d.jpg");
        fs::remove_file(&gone).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while list::rows(app.scan.as_ref().unwrap().scanned(), tmp.path())
            .iter()
            .any(|row| row.key == gone)
        {
            assert!(Instant::now() < deadline, "d.jpg never went");
            std::thread::sleep(Duration::from_millis(1));
            app.refresh();
            app.update_rows();
        }
        assert_eq!(shown(&app), there);

        app.undo();
        assert_eq!(shown(&app), "abC");
        let day1 = tmp.path().join("day1");
        assert_eq!(app.selected.as_deref(), Some(day1.as_path()));
    }

    #[test]
    fn undo_of_a_clearing_puts_the_mark_back_on_a_photo_that_got_its_jpeg_since() {
        let tmp = shoot(&["a.raf", "b.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.mark(MarkKey::Delete);
        let marked: Vec<_> = (app.rows.iter())
            .filter_map(|row| Some((row.clone(), app.marks.get(&row.key)?.clone())))
            .collect();
        app.marks
            .clear_all(marked.iter().map(|(row, mark)| (row, mark)));
        File::create(tmp.path().join("a.jpg")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while app.show.photos()[0].kind != cerno_core::Kind::RafJpg || app.show.is_reading() {
            assert!(Instant::now() < deadline, "the JPEG never came");
            std::thread::sleep(Duration::from_millis(1));
            app.poll_marks();
            app.refresh();
            app.update_rows();
        }
        let a = app.show.photos()[0].clone();
        assert_eq!(app.marks.get(&a.key), None);
        app.undo();
        assert_eq!(app.marks.get(&a.key), Some(&Mark::Delete));
    }

    #[test]
    fn undo_in_another_folder_shows_its_photo_with_a_filter_on() {
        let tmp = shoot(&["x/a.jpg", "x/b.jpg", "x/c.jpg", "y/d.jpg"]);
        mark_deletes(tmp.path(), &["x/a", "y/d"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        app.current.pick(&app.rows, 1);
        app.mark(MarkKey::Target(0));
        app.pick_filter(Filter::Delete);
        app.select_folder(tmp.path().join("y"));
        app.refresh();
        assert_eq!(shown(&app), "D");
        app.undo();
        read_marks(&mut app);
        assert_eq!(app.selected, Some(tmp.path().join("x")));
        assert_eq!(app.show.filter(), &Filter::Delete);
        assert_eq!(shown(&app), "aB");
    }

    #[test]
    fn a_photo_marked_or_cleared_stays_current_as_the_scan_goes_on() {
        for key in [MarkKey::Delete, MarkKey::Clear] {
            let tmp = shoot(&["b.jpg"]);
            let folder = Some(tmp.path().to_path_buf());
            let settings = Settings {
                go_to_next: false,
                ..Settings::default()
            };
            let mut app = App::new(&egui::Context::default(), folder, None)
                .with_settings(None, settings, None);
            settle(&mut app);
            if key == MarkKey::Clear {
                app.marks.set(&app.rows[0], Some(Mark::Delete));
            }
            app.mark(key);
            let mut first = app.rows[0].clone();
            first.key = tmp.path().join("a.jpg");
            first.photo = cerno_core::pair([first.key.clone()]).remove(0);
            app.rows.insert(0, first);
            app.current.find(&app.rows);
            assert_eq!(app.current.index(), Some(1), "{key:?}");
        }
    }

    #[test]
    fn picking_a_subfolder_narrows_the_list_and_starts_at_its_first_photo() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/y/c.raf"]);
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().to_path_buf()),
            None,
        );
        settle(&mut app);
        app.current.pick(&app.rows, 1);
        app.select_folder(tmp.path().join("x/y"));
        app.refresh();
        assert_eq!(names(&app), ["c"]);
        assert_eq!(app.current_row().unwrap().name, "c");
    }

    #[test]
    fn a_key_pressed_as_a_folder_is_picked_keeps_no_photo_of_the_last_folder() {
        let tmp = shoot(&["a.jpg", "x/b.jpg", "x/c.jpg"]);
        let top = tmp.path().to_path_buf();
        let mut app = App::new(&egui::Context::default(), Some(top.clone()), None);
        settle(&mut app);
        let x = top.join("x");
        app.last_photos.set(&x, &x.join("c.jpg"));
        app.select_folder(x);
        // The new folder's rows come in the next pass.
        app.current.go(&app.rows, Move::Next, 1, None);
        app.keep_viewed();
        app.refresh();
        assert_eq!(app.current_row().unwrap().name, "c");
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
        let index = app.rows.iter().position(|r| r.key == key).unwrap();
        app.current.pick(&app.rows, index);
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
        app.current.pick(&app.rows, 0);
        app.open(second.path().to_path_buf());
        assert!(app.current_row().is_none());
        settle(&mut app);
        assert_eq!(names(&app), ["b", "c"]);
        assert_eq!(app.current_row().unwrap().name, "b");
        assert_eq!(app.root.as_deref(), Some(second.path()));
    }

    /// A folder of `count` JPEGs, 400 × 300, open in the window.
    fn open_jpegs(count: usize) -> (tempfile::TempDir, App) {
        open_shapes(&vec![[400, 300]; count])
    }

    /// A folder with a JPEG of each width and height, open in the window.
    fn open_shapes(shapes: &[[usize; 2]]) -> (tempfile::TempDir, App) {
        let files: Vec<String> = (0..shapes.len()).map(|i| format!("{i}.jpg")).collect();
        let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
        for (file, &[width, height]) in files.iter().zip(shapes) {
            let image = turbojpeg::Image {
                pixels: vec![200; width * height * 3],
                width,
                pitch: width * 3,
                height,
                format: turbojpeg::PixelFormat::RGB,
            };
            let jpeg = turbojpeg::compress(image.as_deref(), 90, turbojpeg::Subsamp::Sub2x2);
            fs::write(tmp.path().join(file), &*jpeg.unwrap()).unwrap();
        }
        let folder = Some(tmp.path().to_path_buf());
        let mut app = App::new(&egui::Context::default(), folder, None);
        settle(&mut app);
        (tmp, app)
    }

    #[test]
    fn neighbours_of_any_shape_load_once_at_the_size_theyre_shown() {
        let shapes = [[400, 300], [300, 400], [900, 600], [200, 800], [640, 640]];
        let (_tmp, mut app) = open_shapes(&shapes);
        // More than twice as wide as it's high.
        let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
        // Waits until each photo has its picture and none is loading, and gives the sizes they came
        // in.
        let load = |app: &mut App| {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut came = vec![Vec::new(); shapes.len()];
            while came.iter().any(Vec::is_empty) || !app.picture.is_idle() {
                assert!(Instant::now() < deadline, "loaded {came:?}");
                std::thread::sleep(Duration::from_millis(1));
                app.picture.poll();
                app.want_near(space, 1.0);
                for (row, came) in app.rows.iter().zip(&mut came) {
                    if let Shown::Ready(texture) = app.picture.get(&row.key)
                        && came.last() != Some(&texture.resolution())
                    {
                        came.push(texture.resolution());
                    }
                }
            }
            came
        };
        app.current.pick(&app.rows, 1);
        let fit = [[267, 200], [150, 200], [300, 200], [50, 200], [200, 200]];
        assert_eq!(load(&mut app), fit.map(|size| vec![size]));
        // Zoomed, from one photo to a pair of others that haven't loaded.
        let size = egui::vec2(300.0, 400.0);
        app.zoom.toggle(size, space, 1.0, space.center());
        app.picture.clear();
        let mut whole = fit.map(|size| vec![size]);
        whole[0] = vec![shapes[0]];
        whole[2] = vec![shapes[2]];
        // The current photo loads at fit first, which shows soonest.
        whole[1] = vec![fit[1], shapes[1]];
        assert_eq!(load(&mut app), whole);
    }

    #[test]
    fn full_view_loads_the_neighbours_and_the_nearest_at_the_same_zoom() {
        let (_tmp, mut app) = open_jpegs(6);
        app.current.pick(&app.rows, 1);
        let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
        let size = egui::vec2(400.0, 300.0);
        // The long side of each photo's picture, once they've all come to `expected`.
        let wait = |app: &mut App, expected: [Option<usize>; 6]| {
            let deadline = Instant::now() + Duration::from_secs(10);
            loop {
                app.want_near(space, 1.0);
                app.picture.poll();
                let loaded: Vec<_> = app
                    .rows
                    .iter()
                    .map(|row| match app.picture.get(&row.key) {
                        Shown::Ready(texture) => texture.resolution().into_iter().max(),
                        _ => None,
                    })
                    .collect();
                if loaded == expected {
                    return;
                }
                assert!(Instant::now() < deadline, "loaded {loaded:?}");
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let fit = Some(100);
        wait(&mut app, [fit, fit, fit, fit, fit, None]);
        app.zoom.toggle(size, space, 1.0, space.center());
        let whole = Some(400);
        wait(&mut app, [whole, whole, whole, fit, fit, None]);
        // Going back, the photos before the current one matter more.
        app.current.pick(&app.rows, 5);
        app.current.go(&app.rows, Move::Previous, 1, None);
        wait(&mut app, [None, fit, fit, whole, whole, whole]);
    }

    /// `app` for a harness, which draws it with a context of its own. That needs the look too.
    fn styled(cc: &eframe::CreationContext<'_>, app: App) -> App {
        look::apply(&cc.egui_ctx);
        app
    }

    /// Holds → for one frame, for `repeats` more presses, and gives the current photo after it.
    /// egui counts the first press since the key was let go as a press, and the rest as repeats.
    fn hold(harness: &mut Harness<'_, App>, repeats: usize) -> usize {
        // Into the input itself, since the harness draws a frame for each event it's given.
        let events = std::iter::repeat_n(right(true), repeats);
        harness.input_mut().events.extend(events);
        harness.step();
        harness.state().current.index().unwrap()
    }

    fn right(pressed: bool) -> egui::Event {
        key_event(egui::Key::ArrowRight, pressed)
    }

    fn key_down(key: egui::Key) -> egui::Event {
        key_event(key, true)
    }

    fn key_event(key: egui::Key, pressed: bool) -> egui::Event {
        egui::Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        }
    }

    #[test]
    fn shift_z_does_nothing_until_it_can_tell_where_the_focus_point_is() {
        let (_tmp, app) = open_jpegs(1);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let deadline = Instant::now() + Duration::from_secs(10);
        let wait_for_details = |harness: &mut Harness<'_, App>| {
            while harness
                .state()
                .details
                .get(&harness.state().rows[0].key)
                .is_none()
            {
                assert!(Instant::now() < deadline, "the details never came");
                harness.step();
                std::thread::sleep(Duration::from_millis(1));
            }
        };
        let shift_z = |harness: &mut Harness<'_, App>| {
            let events = [true, false].map(|pressed| egui::Event::Key {
                key: egui::Key::Z,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::SHIFT,
            });
            harness.input_mut().events.extend(events);
            harness.step();
        };
        let app = harness.state_mut();
        app.full_view = true;
        app.zoom.centre_on(egui::pos2(0.5, 0.5));
        app.details.clear();
        shift_z(&mut harness);
        assert!(harness.state().zoomed());
        wait_for_details(&mut harness);
        let app = harness.state_mut();
        let key = app.rows[0].key.clone();
        app.details.set_focus(&key, [0.5, 0.5]);
        // Its turned picture is still to come.
        app.fit();
        while harness.state().picture.orientation(&key).is_none() {
            assert!(Instant::now() < deadline, "the picture never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        harness.state_mut().picture.renew(&key);
        shift_z(&mut harness);
        assert!(!harness.state().zoomed());
        while harness.state().picture.is_outdated(&key) {
            assert!(Instant::now() < deadline, "the turned picture never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        // Another app changed it, and its new details are still to come.
        harness.state_mut().details.renew(&key);
        shift_z(&mut harness);
        assert!(!harness.state().zoomed());
        while !harness.state().details.is_done(&key) {
            assert!(Instant::now() < deadline, "the new details never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        let app = harness.state_mut();
        app.details.set_focus(&key, [0.5, 0.5]);
        // Another change was seen, and nothing has been asked for again yet.
        app.changed.insert(key.clone());
        shift_z(&mut harness);
        assert!(!harness.state().zoomed());
        let app = harness.state_mut();
        app.changed.clear();
        app.zoom.centre_on(egui::pos2(0.5, 0.5));
        // Its picture isn't there to say how it's turned.
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        shift_z(&mut harness);
        assert!(harness.state().zoomed());
        // The photo turns out to have none, so the key does what Z does.
        harness.state_mut().details.clear();
        harness.step();
        wait_for_details(&mut harness);
        shift_z(&mut harness);
        assert!(!harness.state().zoomed());
        // Unless it changed, and may have one now.
        let app = harness.state_mut();
        app.changed.insert(key);
        app.zoom.centre_on(egui::pos2(0.5, 0.5));
        shift_z(&mut harness);
        assert!(harness.state().zoomed());
    }

    #[test]
    fn the_recipe_of_a_photo_that_changed_is_read_again() {
        let (_tmp, app) = open_jpegs(1);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !harness.state().has_all_details() {
            assert!(Instant::now() < deadline, "the details never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
        let app = harness.state_mut();
        let recipe = |app: &App| app.photo_recipe().unwrap().recipe;
        // These photos have no maker notes.
        assert_eq!(recipe(app), PhotoRecipe::None);
        // The change was seen, and nothing has been asked for again yet.
        let key = app.rows[0].key.clone();
        app.changed.insert(key.clone());
        assert_eq!(recipe(app), PhotoRecipe::Loading);
        app.changed.clear();
        app.details.renew(&key);
        assert_eq!(recipe(app), PhotoRecipe::Loading);
    }

    #[test]
    fn the_details_of_photos_far_from_the_current_one_load_too() {
        let (_tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !harness.state().has_all_details() {
            assert!(Instant::now() < deadline, "the details never came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_held_key_steps_once_a_frame_and_waits_for_the_picture() {
        for full_view in [false, true] {
            let (_tmp, app) = open_jpegs(9);
            let mut harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            let app = harness.state_mut();
            app.full_view = full_view;
            app.picture = Picture::with_workers(&app.ctx, Vec::new());
            // The harness has drawn a frame already, which may have shown the picture.
            app.drawn = None;
            harness.step();
            // With a picture that doesn't come, a press steps, and holding the key doesn't.
            assert_eq!(hold(&mut harness, 3), 1);
            assert_eq!(hold(&mut harness, 3), 1);
            harness.input_mut().events.push(right(false));
            assert_eq!(hold(&mut harness, 1), 2);
            // Once they come, each photo is on screen for a frame, however fast the key repeats.
            let app = harness.state_mut();
            app.picture = Picture::new(&app.ctx);
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut at = 2;
            while at < 8 {
                let before = harness.state().drawn.clone();
                let now = hold(&mut harness, 3);
                let rows = &harness.state().rows;
                assert!(now <= at + 1, "stepped past a photo");
                if now > at {
                    assert_eq!(before.as_ref(), Some(&rows[at].key), "not shown yet");
                }
                at = now;
                assert!(Instant::now() < deadline, "stuck at {at}");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_photo_shown_at_fit_as_it_loads_has_no_zoom_level() {
        let (_tmp, mut app) = open_jpegs(9);
        app.full_view = true;
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let shows = |harness: &Harness<'_, App>, label: &str| {
            harness.query_all_by_label_contains(label).next().is_some()
        };
        step_until(&mut harness, |h| shows(h, "Picture of 0"));
        harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
        harness.step();
        assert!(shows(&harness, "Zoomed to 100%"));
        // A key draws the frame twice, and the picture of a photo this small can load in between. So it
        // comes only once the test lets it.
        let app = harness.state_mut();
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        harness.key_press(egui::Key::End);
        harness.step();
        assert!(shows(&harness, "Loading the picture of 8"));
        assert!(!shows(&harness, "Zoomed to"));
        let app = harness.state_mut();
        app.picture = Picture::new(&app.ctx);
        step_until(&mut harness, |h| shows(h, "Picture of 8"));
        assert!(shows(&harness, "Zoomed to 100%"));
    }

    #[test]
    fn u_held_down_waits_for_the_picture_too() {
        for full_view in [false, true] {
            let (_tmp, app) = open_jpegs(5);
            let mut harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            let app = harness.state_mut();
            app.full_view = full_view;
            app.picture = Picture::with_workers(&app.ctx, Vec::new());
            app.drawn = None;
            harness.step();
            for _ in 0..2 {
                let presses = std::iter::repeat_n(key_down(egui::Key::U), 3);
                harness.input_mut().events.extend(presses);
                harness.step();
                assert_eq!(harness.state().current.index(), Some(1));
            }
        }
    }

    #[test]
    fn a_held_key_waits_for_a_photo_whose_picture_was_let_go() {
        for full_view in [false, true] {
            let (tmp, app) = open_jpegs(9);
            let mut harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            let app = harness.state_mut();
            app.full_view = full_view;
            let first = app.rows[0].key.clone();
            // Its picture was on screen, and is gone when the photo comes back.
            app.picture = Picture::with_workers(&app.ctx, Vec::new());
            app.drawn = Some(first.clone());
            assert_eq!(hold(&mut harness, 1), 1);
            let app = harness.state_mut();
            app.current.pick(&app.rows, 0);
            assert_eq!(hold(&mut harness, 1), 0);
            // Gone too when its folder is opened again.
            let app = harness.state_mut();
            app.drawn = Some(first.clone());
            app.open(tmp.path().to_path_buf());
            settle(app);
            assert_eq!(hold(&mut harness, 1), 0);
            // Or picked again in the tree.
            let app = harness.state_mut();
            app.selected = Some(tmp.path().join("other"));
            app.drawn = Some(first);
            app.select_folder(tmp.path().to_path_buf());
            assert_eq!(hold(&mut harness, 1), 0);
        }
    }

    #[test]
    fn a_held_key_goes_past_a_photo_that_wont_load() {
        for full_view in [false, true] {
            let (tmp, app) = open_jpegs(5);
            for file in ["1.jpg", "2.jpg"] {
                fs::write(tmp.path().join(file), b"not a jpeg").unwrap();
            }
            let mut harness = crate::one_device::builder()
                .with_size([600.0, 400.0])
                .build_eframe(|cc| styled(cc, app));
            let app = harness.state_mut();
            app.full_view = full_view;
            app.picture = Picture::new(&app.ctx);
            let deadline = Instant::now() + Duration::from_secs(10);
            while hold(&mut harness, 1) < 4 {
                assert!(Instant::now() < deadline, "stuck");
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn a_held_key_doesnt_wait_in_the_grid_or_with_no_room_for_a_picture() {
        for (layout, full_view, size) in [
            (Layout::Grid, false, egui::vec2(600.0, 400.0)),
            (Layout::Strip, false, egui::vec2(600.0, 60.0)),
            (Layout::Strip, true, egui::vec2(600.0, 0.5)),
            (Layout::Strip, true, egui::vec2(0.5, 400.0)),
        ] {
            let (_tmp, app) = open_jpegs(9);
            let mut harness = crate::one_device::builder()
                .with_size(size)
                .build_eframe(|cc| styled(cc, app));
            let app = harness.state_mut();
            app.layout = layout;
            app.full_view = full_view;
            app.picture = Picture::with_workers(&app.ctx, Vec::new());
            harness.step();
            for at in 1..6 {
                assert_eq!(hold(&mut harness, 1), at, "{layout:?}, {size:?}");
            }
        }
    }

    /// A folder of 200 empty photos in the window, in each layout. The rows are cut to the first
    /// `found`, as when the scan has found only some.
    fn found(found: usize) -> impl Iterator<Item = (tempfile::TempDir, Harness<'static, App>)> {
        [Layout::Strip, Layout::Grid]
            .into_iter()
            .map(move |layout| {
                let files: Vec<_> = (0..200).map(|i| format!("{i:03}.jpg")).collect();
                let tmp = shoot(&files.iter().map(String::as_str).collect::<Vec<_>>());
                let folder = Some(tmp.path().to_path_buf());
                let mut app = App::new(&egui::Context::default(), folder, None);
                settle(&mut app);
                app.layout = layout;
                app.rows.truncate(found);
                let harness = crate::one_device::builder()
                    .with_size([600.0, 400.0])
                    .build_eframe(|cc| styled(cc, app));
                (tmp, harness)
            })
    }

    /// Whether the current photo's thumbnail is on screen, once every scroll has ended.
    fn on_screen(harness: &mut Harness<'_, App>) -> bool {
        harness.run_steps(60);
        let name = harness.state().current_row().unwrap().name.clone();
        let window = harness.ctx.content_rect();
        harness
            .query_by_label_contains(&format!("{name}  ·"))
            .is_some_and(|cell| window.contains_rect(cell.rect()))
    }

    /// Has the next frame rebuild the rows from the scan. Otherwise the rebuild waits its turn after
    /// the last one, and a test's frames can all be drawn before that.
    fn rebuild_next(harness: &mut Harness<'_, App>) {
        let app = harness.state_mut();
        (app.stale, app.rebuild_after) = (true, Duration::ZERO);
    }

    #[test]
    fn the_view_stays_with_the_current_photo_as_rows_move_unless_scrolled_away() {
        for scrolled_away in [false, true] {
            for (_tmp, mut harness) in found(200) {
                // The rows in another order, as before the scan has read the times.
                let app = harness.state_mut();
                app.rows.reverse();
                app.current.pick(&app.rows, 40);
                app.reveal = true;
                assert!(on_screen(&mut harness));
                if scrolled_away {
                    let at = harness.ctx.content_rect().right_bottom() - egui::vec2(100.0, 80.0);
                    harness.hover_at(at);
                    harness.event(egui::Event::MouseWheel {
                        unit: egui::MouseWheelUnit::Point,
                        delta: egui::vec2(0.0, 1.0e7),
                        phase: egui::TouchPhase::Move,
                        source: egui::MouseWheelSource::Unknown,
                        modifiers: egui::Modifiers::NONE,
                    });
                    assert!(!on_screen(&mut harness));
                }
                rebuild_next(&mut harness);
                assert_eq!(on_screen(&mut harness), !scrolled_away);
                assert_eq!(harness.state().current.index(), Some(159));
            }
        }
    }

    #[test]
    fn the_view_stays_with_a_photo_clicked_after_the_current_one_was_scrolled_away() {
        for (_tmp, mut harness) in found(200) {
            let app = harness.state_mut();
            app.rows.reverse();
            app.current.pick(&app.rows, 150);
            harness.run_steps(5);
            // Scrolled away from, since nothing brought it into view.
            harness.state_mut().in_view = false;
            let name = harness.state().rows[1].name.clone();
            harness.get_by_label_contains(&format!("{name}  ·")).click();
            // Until the click counts, and no further.
            while harness.state().current.index() != Some(1) {
                harness.step();
            }
            rebuild_next(&mut harness);
            assert!(on_screen(&mut harness));
            assert_eq!(harness.state().current.index(), Some(198));
        }
    }

    #[test]
    fn the_view_stays_at_a_last_photo_far_past_the_rows_found_before_it() {
        for (tmp, mut harness) in found(30) {
            let app = harness.state_mut();
            app.current.start_at(Some(tmp.path().join("180.jpg")));
            app.current.find(&app.rows);
            // The rest is on its way.
            app.stale = true;
            (app.built_at, app.rebuild_after) = (Some(Instant::now()), Duration::MAX);
            assert!(on_screen(&mut harness));
            harness.state_mut().rebuild_after = Duration::ZERO;
            assert!(on_screen(&mut harness));
            assert_eq!(harness.state().current.index(), Some(180));
        }
    }

    #[test]
    fn the_view_follows_a_photo_that_moves_while_it_scrolls_there() {
        // After one frame the scroll has hardly begun. After five the photo may be partly in view.
        for frames in [1, 5] {
            for (_tmp, mut harness) in found(200) {
                let app = harness.state_mut();
                app.rows.reverse();
                app.current.pick(&app.rows, 0);
                assert!(on_screen(&mut harness));
                harness.input_mut().events.push(key_down(egui::Key::End));
                harness.run_steps(frames);
                rebuild_next(&mut harness);
                assert!(on_screen(&mut harness), "after {frames}");
                assert_eq!(harness.state().current.index(), Some(0));
            }
        }
    }

    /// How many scroll positions egui keeps, and how much it keeps by an id in all.
    fn kept(harness: &Harness<'_, App>) -> (usize, usize) {
        let ctx = &harness.ctx;
        ctx.data(|data| (data.count::<egui::scroll_area::State>(), data.len()))
    }

    /// The window with no folder open.
    fn empty_window(size: [f32; 2]) -> Harness<'static, App> {
        let app = App::new(&egui::Context::default(), None, None);
        crate::one_device::builder()
            .with_size(size)
            .build_eframe(|cc| styled(cc, app))
    }

    /// Opens `folder`, and draws frames until its tree shows `row`.
    fn open_in(harness: &mut Harness<'_, App>, folder: &Path, row: &str) {
        harness.state_mut().open(folder.into());
        step_until(harness, |h| h.query_by_label(row).is_some());
    }

    #[test]
    fn a_thousand_folders_opened_leave_no_more_kept_than_ten() {
        let folders = [(shoot(&["x/a.jpg"]), "x"), (shoot(&["y/b.jpg"]), "y")];
        let mut harness = empty_window([600.0, 400.0]);
        let mut open = |count: usize| {
            for (folder, row) in folders.iter().cycle().take(count) {
                open_in(&mut harness, folder.path(), row);
            }
            kept(&harness)
        };
        let after_ten = open(10);
        assert_eq!(open(1000), after_ten);
    }

    #[test]
    fn a_thousand_folders_and_filters_picked_leave_no_more_kept_than_ten() {
        let tmp = shoot(&["x/a.jpg", "y/b.jpg"]);
        let mut harness = empty_window([600.0, 400.0]);
        open_in(&mut harness, tmp.path(), "x");
        let mut pick = |count: usize| {
            for i in 0..count {
                let app = harness.state_mut();
                app.layout = [Layout::Strip, Layout::Grid][i / 2 % 2];
                app.select_folder(tmp.path().join(["x", "y"][i % 2]));
                harness.step();
                harness.state_mut().pick_filter(Filter::Unmarked);
                harness.step();
            }
            kept(&harness)
        };
        let after_ten = pick(10);
        assert_eq!(pick(1000), after_ten);
    }

    /// Two folders whose trees and photos are too long for the window, each with the name of the first
    /// folder in it.
    fn long_folders() -> [(tempfile::TempDir, String); 2] {
        ["d", "e"].map(|name| {
            let files: Vec<_> = (0..60)
                .map(|i| format!("{name}{i:02}/{i:02}.jpg"))
                .collect();
            let files: Vec<_> = files.iter().map(String::as_str).collect();
            (shoot(&files), format!("{name}00"))
        })
    }

    /// Turns the mouse wheel down at `at`, and draws frames until the scroll has ended.
    fn scroll_down(harness: &mut Harness<'_, App>, at: egui::Pos2) {
        harness.hover_at(at);
        harness.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, -300.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        harness.run_steps(30);
    }

    /// The button in the middle of a window with no folder, rather than the one in the top bar.
    fn middle_button<'a>(harness: &'a Harness<'_, App>) -> Option<egui_kittest::Node<'a>> {
        let mut buttons = harness.query_all_by_label(OPEN_FOLDER);
        buttons.find(|button| button.rect().top() > 100.0)
    }

    #[test]
    fn the_button_in_the_middle_opens_a_folder_with_the_mouse_and_the_keyboard() {
        let tmp = shoot(&["a.jpg"]);
        for key in [None, Some(egui::Key::Enter), Some(egui::Key::Space)] {
            let mut harness = empty_window([900.0, 700.0]);
            harness.run();
            assert!(
                harness
                    .query_by_label("No photos in this folder.")
                    .is_none()
            );
            let at = middle_button(&harness).unwrap().rect().center();
            assert!((at.x - 450.0).abs() < 1.0, "{at}");
            // The picker is closed without a folder first.
            for picked in [None, Some(tmp.path().to_path_buf())] {
                let folder = picked.clone();
                harness.state_mut().settings.pick_folder = Box::new(move |_| folder.clone());
                match key {
                    None => middle_button(&harness).unwrap().click(),
                    Some(key) => {
                        // Tab reaches it last.
                        for _ in 0..20 {
                            if middle_button(&harness).unwrap().is_focused() {
                                break;
                            }
                            harness.key_press(egui::Key::Tab);
                            harness.run();
                        }
                        assert!(middle_button(&harness).unwrap().is_focused());
                        harness.key_press(key);
                    }
                }
                harness.step();
                assert!(!harness.state().full_view);
                assert_eq!(harness.state().root, picked);
                assert_eq!(middle_button(&harness).is_some(), picked.is_none());
            }
            step_until(&mut harness, |h| {
                h.query_by_label_contains("a  ·").is_some()
            });
        }
    }

    #[test]
    fn enter_on_the_top_bars_button_opens_the_folder_and_not_full_view() {
        let tmp = shoot(&["a.jpg"]);
        let folder = tmp.path().to_path_buf();
        let mut harness = empty_window([900.0, 700.0]);
        harness.state_mut().settings.pick_folder = Box::new(move |_| Some(folder.clone()));
        harness.run();
        // Tab reaches it first.
        harness.key_press(egui::Key::Tab);
        harness.run();
        harness.key_press(egui::Key::Enter);
        harness.step();
        assert_eq!(harness.state().root.as_deref(), Some(tmp.path()));
        assert!(!harness.state().full_view);
    }

    #[test]
    fn a_window_with_no_folder_offers_a_drop_only_where_it_takes_one() {
        for takes_drops in [true, false] {
            let app = App::new(&egui::Context::default(), None, None).with_drops(takes_drops);
            let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
            harness.run();
            assert_eq!(harness.query_by_label(DROP_LINE).is_some(), takes_drops);
        }
    }

    #[test]
    fn with_no_folder_the_keys_for_photos_do_nothing() {
        let mut harness = empty_window([900.0, 700.0]);
        harness.run();
        for key in [
            egui::Key::Enter,
            egui::Key::E,
            egui::Key::X,
            egui::Key::Num1,
            egui::Key::U,
            egui::Key::Z,
            egui::Key::OpenBracket,
            egui::Key::ArrowRight,
            egui::Key::ArrowDown,
            egui::Key::End,
            egui::Key::Escape,
        ] {
            harness.key_press(key);
            harness.run();
            let app = harness.state();
            assert!(!app.full_view && !app.dialog_open(), "{key:?}");
            assert!(middle_button(&harness).is_some(), "{key:?}");
        }
    }

    /// Settings with the switch for the last folder on or off.
    fn last_folder(is_on: bool) -> Settings {
        Settings {
            open_last_folder: is_on,
            ..Settings::default()
        }
    }

    /// Storage with `folder` as the last one, and how far down its tree was.
    fn saved(folder: &Path, tree_at: &str) -> Memory {
        let mut storage = Memory::default();
        storage.set_string(LAST_FOLDER, folder.to_str().unwrap().into());
        storage.set_string(TREE_AT, tree_at.into());
        storage
    }

    /// What eframe has in its file once Cerno closes: what the window saves, and egui's own memory.
    fn closed(harness: &mut Harness<'_, App>) -> Memory {
        let mut storage = Memory::default();
        eframe::App::save(harness.state_mut(), &mut storage);
        (harness.ctx).memory(|memory| eframe::set_value(&mut storage, "egui", memory));
        storage
    }

    /// A window that starts on `folder`, or on none given, with what's in `storage`.
    fn started(
        storage: &Memory,
        settings: &Settings,
        folder: Option<&Path>,
    ) -> Harness<'static, App> {
        let (storage, settings) = (storage.clone(), settings.clone());
        let folder = folder.map(Path::to_path_buf);
        crate::one_device::builder()
            .with_size([900.0, 700.0])
            .build_eframe(move |cc| {
                if let Some(memory) = eframe::get_value(&storage, "egui") {
                    cc.egui_ctx.memory_mut(|now| *now = memory);
                }
                App::new(&cc.egui_ctx, folder, None)
                    .with_settings(None, settings, Some(&storage))
                    .with_last_folder(Some(&storage))
            })
    }

    #[test]
    fn after_a_restart_only_the_tree_of_the_last_folder_is_where_it_was_left() {
        let folders = long_folders();
        // Where the tree's top row and the first photo are, when they show.
        let places = |harness: &Harness<'_, App>, folder: &Path| {
            let name = display_name(folder);
            let tree = harness.query_by_label(&name);
            let photo = harness.query_by_label_contains("00  ·");
            [tree, photo].map(|node| node.map(|node| node.rect().left_top()))
        };
        for (layout, is_on) in [
            (Layout::Strip, false),
            (Layout::Strip, true),
            (Layout::Grid, false),
            (Layout::Grid, true),
        ] {
            let settings = last_folder(is_on);
            let settled = |harness: &mut Harness<'_, App>, folder: &Path| {
                step_until(harness, |h| h.query_by_label_contains("00  ·").is_some());
                settle(harness.state_mut());
                if harness.state().layout != layout {
                    harness.key_press(egui::Key::G);
                }
                harness.run_steps(30);
                places(harness, folder)
            };
            let first = folders[0].0.path();
            let mut harness = started(&Memory::default(), &settings, Some(first));
            let top = settled(&mut harness, first);
            for at in top.map(Option::unwrap) {
                scroll_down(&mut harness, at + egui::vec2(10.0, 10.0));
            }
            let scrolled = places(&harness, first);
            assert!(scrolled[0] != top[0] && scrolled[1] != top[1]);
            let left_at = harness.state().tree_at;
            assert!(left_at > 0.0);
            let storage = closed(&mut harness);

            // Given, as after an update.
            let mut next = started(&storage, &settings, Some(first));
            let expected = [if is_on { scrolled[0] } else { top[0] }, top[1]];
            assert_eq!(settled(&mut next, first), expected, "{layout:?} {is_on}");
            // Closed again without a scroll.
            let again = closed(&mut next);
            if is_on {
                let mut next = started(&again, &settings, None);
                assert_eq!(settled(&mut next, first), expected, "{layout:?}");
                assert_eq!(next.state().tree_at, left_at);
            }
            // Another folder.
            let other = folders[1].0.path();
            let mut next = started(&storage, &settings, Some(other));
            assert_eq!(settled(&mut next, other), top, "{layout:?} {is_on}");
        }
    }

    /// A window on the last folder, whose tree was left at 300, with 25 of its 60 folders listed. The
    /// scan goes on once the barrier is waited for again.
    fn partly_listed(folder: &Path) -> (Harness<'static, App>, Arc<std::sync::Barrier>) {
        let mut harness = started(&saved(folder, "300"), &last_folder(true), None);
        let gate = Arc::new(std::sync::Barrier::new(2));
        let (theirs, sent) = (gate.clone(), std::sync::atomic::AtomicUsize::new(0));
        // Each folder is sent by itself, the top one first.
        let scan = Scan::start(folder.into(), move || {
            if sent.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 25 {
                theirs.wait();
                theirs.wait();
            }
        });
        let app = harness.state_mut();
        app.open(folder.into());
        app.scan = Some(scan);
        app.tree_left_at = Some(300.0);
        gate.wait();
        harness.run_steps(5);
        let app = harness.state();
        assert!(app.tree_room > 0.0 && app.tree_room < 300.0);
        assert_eq!((app.tree_at, app.tree_left_at), (0.0, Some(300.0)));
        (harness, gate)
    }

    #[test]
    fn a_tree_listed_bit_by_bit_goes_back_once_it_has_room_unless_its_used_first() {
        let (folder, row) = &long_folders()[0];
        for (is_used, expected) in [(false, 300.0), (true, 0.0)] {
            let (mut harness, gate) = partly_listed(folder.path());
            if is_used {
                harness.get_by_label(row).click();
                harness.run_steps(5);
            }
            gate.wait();
            settle(harness.state_mut());
            harness.run_steps(30);
            assert_eq!(harness.state().tree_at, expected);
        }
    }

    #[test]
    fn a_tree_shorter_than_it_was_goes_back_to_its_end() {
        let (folder, _) = &long_folders()[0];
        for (left_at, is_at_end) in [
            ("100000", true),
            ("-5", false),
            ("NaN", false),
            ("x", false),
        ] {
            let storage = saved(folder.path(), left_at);
            let mut harness = started(&storage, &last_folder(true), None);
            settle(harness.state_mut());
            harness.run_steps(5);
            let app = harness.state();
            assert!(app.tree_room > 0.0);
            let expected = if is_at_end { app.tree_room } else { 0.0 };
            assert_eq!(app.tree_at, expected, "{left_at}");
        }
    }

    #[test]
    fn tab_shows_each_folder_it_moves_to_in_the_tree() {
        let (folder, row) = &long_folders()[0];
        let mut harness = empty_window([900.0, 700.0]);
        open_in(&mut harness, folder.path(), row);
        settle(harness.state_mut());
        harness.key_press(egui::Key::Tab);
        harness.run();
        dialog::tab_shows_each_control(&mut harness, 60);
    }

    #[test]
    fn each_folder_opened_starts_at_the_top_of_its_tree() {
        let folders = long_folders();
        let mut harness = empty_window([900.0, 700.0]);
        let mut top = None;
        for (folder, row) in folders.iter().cycle().take(4) {
            open_in(&mut harness, folder.path(), row);
            let at = harness.get_by_label(row).rect();
            assert_eq!(*top.get_or_insert(at.top()), at.top(), "{row}");
            // All of the tree is there to scroll.
            settle(harness.state_mut());
            scroll_down(&mut harness, at.center());
            let scrolled = harness.query_by_label(row);
            assert!(scrolled.is_none_or(|row| row.rect().top() < at.top()));
        }
    }

    #[test]
    fn a_filter_picked_after_scrolling_shows_the_current_photo_in_both_layouts() {
        for (_tmp, mut harness) in found(200) {
            let app = harness.state_mut();
            app.current.pick(&app.rows, 199);
            app.reveal = true;
            assert!(on_screen(&mut harness));
            for filter in [Filter::Unmarked, Filter::All] {
                harness.state_mut().pick_filter(filter);
                assert!(on_screen(&mut harness));
            }
            harness.input_mut().events.push(key_down(egui::Key::G));
            assert!(on_screen(&mut harness));
        }
    }

    #[test]
    fn a_filter_picked_in_one_layout_starts_the_other_afresh() {
        // As G does.
        let switch = |h: &mut Harness<'_, App>| {
            let app = h.state_mut();
            (app.layout, app.reveal) = (app.layout.toggled(), true);
            h.step();
        };
        for (_tmp, mut harness) in found(200) {
            let app = harness.state_mut();
            app.current.pick(&app.rows, 199);
            app.reveal = true;
            assert!(on_screen(&mut harness));
            switch(&mut harness);
            harness.state_mut().pick_filter(Filter::Unmarked);
            harness.run_steps(5);
            // The first layout was left at its end. It comes back at its start, and scrolls from there.
            switch(&mut harness);
            harness.get_by_label_contains("000  ·");
            assert!(on_screen(&mut harness));
        }
    }

    #[test]
    fn a_start_drops_the_layers_that_were_saved() {
        let ctx = egui::Context::default();
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("old"));
        ctx.memory_mut(|memory| {
            let state = egui::AreaState::default();
            memory.areas_mut().set_state(layer, state);
        });
        App::new(&ctx, None, None);
        assert_eq!(ctx.memory(|memory| memory.layer_ids().len()), 0);
    }

    #[test]
    fn a_photo_opened_in_full_view_stays_when_the_scan_finds_the_last_one() {
        for (tmp, mut harness) in found(30) {
            let app = harness.state_mut();
            app.current.start_at(Some(tmp.path().join("180.jpg")));
            app.current.find(&app.rows);
            harness.input_mut().events.push(key_down(egui::Key::Enter));
            harness.step();
            // Long enough after the last rebuild for another.
            harness.state_mut().built_at = None;
            harness.state_mut().stale = true;
            harness.step();
            let app = harness.state();
            assert!(app.full_view && app.rows.len() == 200);
            assert_eq!(app.current.index(), Some(0));
        }
    }

    #[test]
    fn a_folder_with_no_photos_lets_go_of_the_last_ones_pictures() {
        let tmp = shoot(&["a.jpg", "x/notes.txt"]);
        let folder = Some(tmp.path().to_path_buf());
        let mut app = App::new(&egui::Context::default(), folder, None);
        settle(&mut app);
        let row = app.current_row().unwrap();
        let (key, photo) = (row.key.clone(), row.photo.clone());
        app.picture.want(
            &[Wanted {
                key: &key,
                photo: &photo,
                size: Size::long_side(100),
            }],
            1,
        );
        let deadline = Instant::now() + Duration::from_secs(10);
        // An empty file has no picture to load.
        while !matches!(app.picture.get(&key), Shown::Failed) {
            assert!(Instant::now() < deadline, "the picture never came");
            app.picture.poll();
            std::thread::sleep(Duration::from_millis(1));
        }
        app.select_folder(tmp.path().join("x"));
        app.refresh();
        assert!(app.rows.is_empty());
        assert!(matches!(app.picture.get(&key), Shown::Loading));
    }

    /// Waits for `what`, which `done` says has come. The limit is long because moving or emptying the
    /// cache waits for the disk several times in a row. On a busy machine that can take most of a minute.
    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !done() {
            assert!(Instant::now() < deadline, "{what} never came");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn a_moved_or_emptied_cache_fills_with_the_thumbnails_on_screen() {
        let tmp = tempfile::tempdir().unwrap();
        let (shoot, new) = (tmp.path().join("shoot"), tmp.path().join("new"));
        fs::create_dir(&shoot).unwrap();
        fs::write(shoot.join("a.jpg"), crate::thumbs::tests::jpeg(64, 48)).unwrap();
        let cache = Arc::new(Cache::new(&tmp.path().join("cache"), 1_000_000_000));
        let file = tmp.path().join("settings.toml");
        let mut harness = {
            let (cache, new) = (cache.clone(), new.clone());
            crate::one_device::builder().build_eframe(move |cc| {
                let app = App::new(&cc.egui_ctx, Some(shoot), Some(cache));
                let mut app = app.with_settings(Some(file), Settings::default(), None);
                app.settings.default_folder = None;
                app.settings.pick_folder = Box::new(move |_| Some(new.clone()));
                app.settings.section = Section::Cache;
                app
            })
        };
        let wait = |harness: &mut Harness<'_, App>, what: &str, done: &dyn Fn(&App) -> bool| {
            wait_for(what, || {
                harness.step();
                done(harness.state())
            });
        };
        let filled = |_: &App| cache.size().unwrap() > 0;
        wait(&mut harness, "the first thumbnail", &filled);
        harness.key_press(egui::Key::Comma);
        harness.run_ok();
        harness.get_by_label("Browse…").click();
        harness.run_ok();
        harness.get_by_label("Save").click();
        wait(&mut harness, "the end of the move", &|app| {
            !app.settings.is_open()
        });
        assert!(new.join("cerno-cache.db").exists());
        wait(&mut harness, "the thumbnail after the move", &filled);

        // One more thumbnail, not on screen, so it stays gone once the cache is emptied.
        let jpeg = crate::thumbs::tests::jpeg(64, 48);
        let other = crate::thumbs::tests::photo(tmp.path(), "other", &jpeg);
        cache.thumbnail(&other).unwrap();
        harness.key_press(egui::Key::Comma);
        wait(&mut harness, "Settings", &|app| app.settings.is_open());
        // The button is off until the first count ends.
        wait_for("the empty cache", || {
            harness.get_by_label("Empty the cache").click();
            harness.run_ok();
            cache.get(&other).unwrap().is_none()
        });
        wait(&mut harness, "the thumbnail after emptying", &filled);
    }

    /// The window on empty photo files with these names, and what its photo menus were asked to do.
    /// No other app opens.
    fn with_menu(
        files: &[&str],
        full_view: bool,
    ) -> (
        tempfile::TempDir,
        Harness<'static, App>,
        mpsc::Receiver<(Action, PathBuf)>,
    ) {
        let tmp = shoot(files);
        let folder = Some(tmp.path().to_path_buf());
        let mut app = App::new(&egui::Context::default(), folder, None);
        settle(&mut app);
        app.full_view = full_view;
        let asked = hear_menu(&mut app);
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        (tmp, harness, asked)
    }

    /// Clicks in one frame, since the harness draws a frame for each event it's given.
    fn click_with(harness: &mut Harness<'_, App>, at: egui::Pos2, button: egui::PointerButton) {
        click_holding(harness, at, button, egui::Modifiers::NONE);
    }

    /// Right-clicks, and draws until nothing moves.
    fn right_click(harness: &mut Harness<'_, App>, at: egui::Pos2) {
        click_with(harness, at, egui::PointerButton::Secondary);
        harness.run();
    }

    /// Clicks in one frame with `modifiers` held down.
    fn click_holding(
        harness: &mut Harness<'_, App>,
        at: egui::Pos2,
        button: egui::PointerButton,
        modifiers: egui::Modifiers,
    ) {
        let click = [true, false].map(|pressed| egui::Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers,
        });
        let events = &mut harness.input_mut().events;
        events.push(egui::Event::ModifiersChanged(modifiers));
        events.push(egui::Event::PointerMoved(at));
        events.extend(click);
        // Let go of in the same frame, as a quick click can be.
        events.push(egui::Event::ModifiersChanged(egui::Modifiers::NONE));
        harness.step();
    }

    fn picked(asked: &mpsc::Receiver<(Action, PathBuf)>) -> (Action, PathBuf) {
        asked.recv_timeout(Duration::from_secs(10)).unwrap()
    }

    #[test]
    fn a_pairs_menu_opens_and_shows_each_of_its_files() {
        let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b #1.JPG", "b #1.RAF"], false);
        for (entry, action, file) in [
            ("Open with the default app", Action::Open, "b #1.RAF"),
            ("Open with the default app", Action::Open, "b #1.JPG"),
            ("Show in folder", Action::ShowInFolder, "b #1.RAF"),
            ("Show in folder", Action::ShowInFolder, "b #1.JPG"),
        ] {
            harness.get_by_label("b #1  ·  RAF+JPG").click_secondary();
            harness.run();
            let top = |label: &str| harness.get_by_label(label).rect().top();
            let copy = |file: &str| top(&format!("Copy image: {file}"));
            assert!(top("RAF") < copy("b #1.RAF") && copy("b #1.RAF") < top("JPG"));
            assert!(top("JPG") < copy("b #1.JPG"));
            assert!(harness.query_by_label(file).is_none());
            harness.get_by_label(&format!("{entry}: {file}")).click();
            harness.run();
            assert_eq!(picked(&asked), (action, tmp.path().join(file)));
            assert!(!harness.state().menu.is_open());
        }
        // The current photo stays as it was.
        assert_eq!(harness.state().current_row().unwrap().name, "a");
        assert!(asked.try_recv().is_err());
    }

    /// Clicks an entry in the menu of the only photo in the strip.
    fn pick_in_menu(harness: &mut Harness<'_, App>, entry: &str) {
        harness.get_by_label_contains("a  ·  ").click_secondary();
        harness.run_steps(3);
        harness.get_by_label(entry).click();
        harness.step();
    }

    #[test]
    fn copy_image_copies_the_file_it_stands_under() {
        let (tmp, mut harness, _asked) = with_menu(&["a.jpg", "a.raf"], false);
        fs::write(
            tmp.path().join("a.jpg"),
            cerno_test_files::solid_jpeg(48, 32, [200, 0, 0]),
        )
        .unwrap();
        let (send, copied) = mpsc::channel();
        harness.state_mut().copy_image = CopyImage::with_put(move |rgb| {
            send.send((rgb.width, rgb.height)).unwrap();
            Ok(())
        });
        pick_in_menu(&mut harness, "Copy image: a.jpg");
        step_until(&mut harness, |h| {
            h.query_by_label("Copied a.jpg.").is_some()
        });
        assert_eq!(copied.try_recv(), Ok((48, 32)));
        // The RAF is empty, and its JPEG doesn't stand in for it.
        pick_in_menu(&mut harness, "Copy image: a.raf");
        step_until(&mut harness, |h| {
            h.query_by_label_contains("Can't copy a.raf: ").is_some()
        });
        assert!(harness.query_by_label("Copying a.raf…").is_none());
        assert!(copied.try_recv().is_err());
    }

    /// With Cerno as the default app, the system sends back what the menu gave it (D-176).
    #[test]
    fn a_photo_that_comes_back_from_the_system_leaves_the_window_as_it_is() {
        let (tmp, mut harness, asked) = with_menu(&["day1/a.jpg"], true);
        let mailbox = Mailbox::default();
        harness.state_mut().requests = mailbox.clone();
        let image = egui::accesskit::Role::Image;
        harness.get_by_role(image).click_secondary();
        harness.run_steps(2);
        let entry = "Open with the default app: a.jpg";
        harness.get_by_label(entry).click();
        harness.step();
        let photo = picked(&asked).1;
        mailbox.put(Request::Open(fs::canonicalize(&photo).unwrap()));
        harness.run_steps(3);
        harness.get_by_label("Cerno is the default app for a.jpg, so no other app opened it.");
        assert!(is_open_on(&harness, tmp.path()));
        assert!(harness.state().full_view);
        // The same photo opened from outside Cerno later on opens.
        mailbox.put(Request::Open(photo.clone()));
        step_until(&mut harness, |h| {
            is_open_on(h, photo.parent().unwrap()) && shows(h, &photo)
        });
        // So does the log's folder come back, for a Cerno that opens folders.
        let logs = tmp.path().to_path_buf();
        harness.state_mut().settings.log_folder = Some(logs.clone());
        harness.state_mut().settings.logs_asked = true;
        harness.step();
        assert_eq!(picked(&asked), (Action::OpenFolder, logs.clone()));
        mailbox.put(Request::Open(logs));
        harness.run_steps(3);
        harness.get_by_label_contains("Cerno is the default app for folders");
        assert!(is_open_on(&harness, photo.parent().unwrap()));
    }

    /// The current photo's picture. The logo and the focus point are images too (D-98), so it's
    /// found by its label.
    fn the_picture<'a>(harness: &'a Harness<'_, App>) -> egui_kittest::Node<'a> {
        let starts = ["Picture of ", "Loading the picture of ", "Can't show "];
        harness.get_by(move |node| {
            let is_picture = |label: String| starts.iter().any(|start| label.starts_with(start));
            node.role() == egui::accesskit::Role::Image && node.label().is_some_and(is_picture)
        })
    }

    #[test]
    fn a_file_that_cant_be_opened_says_why_in_the_window() {
        for full_view in [false, true] {
            let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], full_view);
            harness.state_mut().other_apps =
                OtherApps::with_run(|_, _| Err(std::io::Error::other("why")));
            for (entry, message) in [
                ("Open with the default app", "Can't open a.jpg: why"),
                ("Show in folder", "Can't show a.jpg in its folder: why"),
            ] {
                the_picture(&harness).click_secondary();
                harness.step();
                harness.step();
                harness.get_by_label(&format!("{entry}: a.jpg")).click();
                let deadline = Instant::now() + Duration::from_secs(10);
                while harness.query_by_label(message).is_none() {
                    assert!(Instant::now() < deadline, "no message came");
                    harness.step();
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
    }

    #[test]
    fn show_logs_in_settings_opens_the_log_folder_and_says_when_it_cant() {
        let logs = PathBuf::from("/state/cerno/logs");
        let (_tmp, mut harness, asked) = with_menu(&["a.jpg"], false);
        harness.state_mut().settings.log_folder = Some(logs.clone());
        harness.state_mut().settings.section = Section::About;
        harness.key_press(egui::Key::Comma);
        harness.run();
        harness.get_by_label("Show logs").click();
        harness.run();
        assert_eq!(picked(&asked), (Action::OpenFolder, logs));

        harness.state_mut().other_apps =
            OtherApps::with_run(|_, _| Err(std::io::Error::other("why")));
        harness.get_by_label("Show logs").click();
        let message = "Can't open the folder /state/cerno/logs: why";
        let deadline = Instant::now() + Duration::from_secs(10);
        while harness.query_by_label(message).is_none() {
            assert!(Instant::now() < deadline, "no message came");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn copy_system_info_copies_the_details_with_the_cache_counted_and_says_so() {
        let tmp = shoot(&["a.jpg"]);
        let limit = 300 * cerno_core::settings::MB;
        let cache = Arc::new(Cache::new(&tmp.path().join("cache"), limit));
        let mut app = App::new(
            &egui::Context::default(),
            Some(tmp.path().into()),
            Some(cache),
        );
        settle(&mut app);
        app.settings.in_use.cache_limit_mb = 300;
        app.settings.section = Section::About;
        let details = Latest::new(Details::gather(Some("1a2b3c4d5e6f"), Some(limit)));
        let app = app.with_details(details.clone());
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        assert!(
            details
                .text()
                .ends_with("\nCache: size not known, limit 300 MB")
        );
        harness.key_press(egui::Key::Comma);
        harness.run();
        harness.get_by_label("Copy system info").click();
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut copied = None;
        while harness.query_by_label("Copied the system info.").is_none() {
            assert!(Instant::now() < deadline, "no message came");
            harness.step();
            let commands = &harness.output().platform_output.commands;
            copied = copied.or(commands.iter().find_map(|command| match command {
                egui::OutputCommand::CopyText(text) => Some(text.clone()),
                _ => None,
            }));
            std::thread::sleep(Duration::from_millis(1));
        }
        let copied = copied.expect("nothing was copied");
        assert_eq!(copied, details.text());
        assert!(copied.starts_with("Cerno ") && copied.contains(", commit 1a2b3c4d5e6f\n"));
        // Counted at the copy, and shared with the crash reports and the log.
        assert!(copied.ends_with(" MB of 300 MB"), "{copied}");
        let folder = tmp.path().to_string_lossy();
        assert!(!copied.contains(folder.as_ref()), "{copied}");
    }

    #[test]
    fn a_photo_with_one_file_lists_that_one() {
        for (file, label) in [("a.jpg", "a  ·  JPG only"), ("a.raf", "a  ·  RAF only")] {
            for layout in [Layout::Strip, Layout::Grid] {
                let (_tmp, mut harness, _asked) = with_menu(&[file], false);
                harness.state_mut().layout = layout;
                harness.run();
                harness.get_by_label(label).click_secondary();
                harness.run();
                // Neither its name nor its type stands over the entries.
                for heading in [file, "RAF", "JPG"] {
                    assert!(harness.query_by_label(heading).is_none(), "{heading}");
                }
                for entry in [
                    "Copy image: ",
                    "Open with the default app: ",
                    "Show in folder: ",
                ] {
                    let found = harness.get_all_by_label_contains(entry);
                    assert_eq!(found.count(), 1, "{file}, {layout:?}");
                }
            }
        }
    }

    #[test]
    fn the_picture_has_the_current_photos_menu() {
        for full_view in [false, true] {
            let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b.jpg"], full_view);
            harness.key_press(egui::Key::ArrowRight);
            harness.run();
            the_picture(&harness).click_secondary();
            harness.run();
            harness.get_by_label("Show in folder: b.jpg").click();
            harness.run();
            let expected = (Action::ShowInFolder, tmp.path().join("b.jpg"));
            assert_eq!(picked(&asked), expected);
            assert_eq!(harness.state().full_view, full_view);
        }
    }

    #[test]
    fn a_right_click_on_the_shot_details_opens_the_photos_menu() {
        for full_view in [false, true] {
            let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], full_view);
            let details = harness.get_by_label_contains("Shot details: ").rect();
            click_with(
                &mut harness,
                details.center(),
                egui::PointerButton::Secondary,
            );
            harness.run();
            assert!(harness.state().menu.is_open(), "full view: {full_view}");
        }
    }

    #[test]
    fn keys_go_to_the_menu_while_its_open() {
        let (tmp, mut harness, asked) = with_menu(&["a.jpg", "b.jpg"], true);
        let image = egui::accesskit::Role::Image;
        harness.get_by_role(image).click_secondary();
        harness.run();
        harness.key_press(egui::Key::ArrowRight);
        harness.run();
        assert_eq!(harness.state().current_row().unwrap().name, "a");
        // Esc closes the menu, and leaves full view as it is.
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().menu.is_open());
        assert!(harness.state().full_view);
        // The arrow keys or Tab, and Enter, pick an entry. "Exit full view" is behind the menu.
        let (none, shift) = (egui::Modifiers::NONE, egui::Modifiers::SHIFT);
        for (key, modifiers, presses, action) in [
            (egui::Key::ArrowDown, none, 3, Action::ShowInFolder),
            (egui::Key::Tab, none, 2, Action::Open),
            (egui::Key::Tab, none, 5, Action::Open),
            (egui::Key::Tab, shift, 1, Action::ShowInFolder),
        ] {
            harness.get_by_role(image).click_secondary();
            harness.run();
            for _ in 0..presses {
                harness.key_press_modifiers(modifiers, key);
                harness.run();
            }
            harness.key_press(egui::Key::Enter);
            harness.run();
            assert_eq!(picked(&asked), (action, tmp.path().join("a.jpg")));
            assert!(!harness.state().menu.is_open());
            assert!(harness.state().full_view);
        }
    }

    #[test]
    fn a_click_that_closes_the_menu_does_nothing_else() {
        for layout in [Layout::Strip, Layout::Grid] {
            let files = ["a.jpg", "b.jpg", "c.jpg", "d.jpg", "x/e.jpg"];
            let (tmp, mut harness, _asked) = with_menu(&files, false);
            harness.state_mut().layout = layout;
            harness.run();
            // Clicked twice, the first time with the menu open.
            for (label, clicked) in [("d  ·  JPG only", "d"), ("x", "e")] {
                let before = harness.state().current_row().unwrap().name.clone();
                harness.get_by_label("a  ·  JPG only").click_secondary();
                harness.run();
                for name in [before.as_str(), clicked] {
                    harness.get_by_label(label).click();
                    harness.run();
                    assert!(!harness.state().menu.is_open());
                    let row = harness.state().current_row().unwrap();
                    assert_eq!(row.name, name, "{layout:?}");
                }
            }
            let picked = harness.state().selected.clone();
            assert_eq!(picked, Some(tmp.path().join("x")));
        }
    }

    #[test]
    fn a_click_that_closes_the_menu_leaves_the_folders_arrow_as_it_is() {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "x/y/b.jpg"], false);
        assert!(harness.query_by_label("y").is_none());
        // Clicked twice, the first time with the menu open.
        harness.get_by_label("a  ·  JPG only").click_secondary();
        harness.run();
        for expanded in [false, true] {
            // The arrow is just left of the name.
            let arrow = harness.get_by_label("x").rect().left_center() - egui::vec2(16.0, 0.0);
            click_with(&mut harness, arrow, egui::PointerButton::Primary);
            harness.run();
            assert!(!harness.state().menu.is_open());
            assert_eq!(harness.query_by_label("y").is_some(), expanded);
        }
    }

    #[test]
    fn a_control_behind_the_menu_loses_the_focus() {
        let (tmp, mut harness, asked) = with_menu(&["a.jpg"], false);
        harness.get_by_label("Open folder").focus();
        harness.run();
        harness.get_by_label("a  ·  JPG only").click_secondary();
        harness.run();
        for _ in 0..2 {
            harness.key_press(egui::Key::ArrowDown);
            harness.run();
        }
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert_eq!(picked(&asked), (Action::Open, tmp.path().join("a.jpg")));
    }

    #[test]
    fn a_short_window_scrolls_the_menu() {
        let (tmp, mut harness, asked) = with_menu(&["a.jpg", "a.raf"], true);
        let height = 120.0;
        harness.set_size(egui::vec2(900.0, height));
        harness.run();
        let at = egui::pos2(450.0, 60.0);
        for wheel in [false, true] {
            click_with(&mut harness, at, egui::PointerButton::Secondary);
            harness.run();
            let last =
                |harness: &Harness<'_, App>| harness.get_by_label("Show in folder: a.jpg").rect();
            assert!(last(&harness).bottom() > height);
            if wheel {
                harness.hover_at(at + egui::vec2(20.0, 0.0));
                harness.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -500.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                });
            } else {
                harness.key_press(egui::Key::ArrowUp);
            }
            harness.run();
            let entry = last(&harness);
            assert!(entry.top() >= 0.0 && entry.bottom() <= height, "{entry:?}");
            if wheel {
                harness.get_by_label("Show in folder: a.jpg").click();
            } else {
                harness.key_press(egui::Key::Enter);
            }
            harness.run();
            let expected = (Action::ShowInFolder, tmp.path().join("a.jpg"));
            assert_eq!(picked(&asked), expected);
        }
    }

    #[test]
    fn the_menu_stays_inside_the_window() {
        let long = "a very long name of a photo from a family trip to the coast, copy.jpg";
        for (size, file) in [
            ([900.0, 600.0], "a.jpg"),
            ([900.0, 600.0], long),
            ([260.0, 600.0], long),
        ] {
            let (_tmp, mut harness, _asked) = with_menu(&[file], true);
            harness.set_size(size.into());
            harness.run();
            // Near the right edge, where it opens to the left.
            let at = egui::pos2(size[0] - 20.0, 300.0);
            click_with(&mut harness, at, egui::PointerButton::Secondary);
            // It's in one place from the first frame it shows.
            let label = format!("Show in folder: {file}");
            let mut rects = Vec::new();
            for _ in 0..6 {
                harness.step();
                rects.extend(harness.query_by_label(&label).map(|entry| entry.rect()));
            }
            let last = *rects.last().expect("the menu shows");
            assert!(rects[1..].iter().all(|rect| *rect == last), "{rects:?}");
            assert!(last.left() >= 0.0 && last.right() <= size[0], "{last:?}");
        }
    }

    #[test]
    fn a_click_that_closes_the_menu_doesnt_step_to_another_photo() {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg"], true);
        let right_edge = egui::pos2(850.0, 100.0);
        let image = egui::accesskit::Role::Image;
        harness.get_by_role(image).click_secondary();
        harness.run();
        for name in ["a", "b"] {
            harness.hover_at(right_edge);
            harness.run();
            harness.drag_at(right_edge);
            harness.drop_at(right_edge);
            harness.run();
            assert!(!harness.state().menu.is_open());
            assert_eq!(harness.state().current_row().unwrap().name, name);
        }
    }

    #[test]
    fn a_left_click_right_after_the_right_one_only_closes_the_menu() {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg"], true);
        // The second is just off the menu's corner. egui takes the two for a double-click.
        for (at, button) in [
            (egui::pos2(450.0, 300.0), egui::PointerButton::Secondary),
            (egui::pos2(447.0, 297.0), egui::PointerButton::Primary),
        ] {
            click_with(&mut harness, at, button);
        }
        harness.run();
        assert!(!harness.state().menu.is_open());
        assert!(harness.state().full_view);
    }

    #[test]
    fn a_right_click_on_another_photo_moves_the_menu_there() {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"], false);
        // The menu opened on one covers the next two.
        for name in ["a", "d"] {
            let label = format!("{name}  ·  JPG only");
            harness.get_by_label(&label).click_secondary();
            harness.run();
            harness.get_by_label(&format!("Show in folder: {name}.jpg"));
        }
        assert!(harness.query_by_label("Show in folder: a.jpg").is_none());
    }

    #[test]
    fn the_menu_keeps_its_photo_when_the_list_changes() {
        let (_tmp, mut harness, _asked) = with_menu(&["a.jpg", "b.jpg"], false);
        harness.get_by_label("a  ·  JPG only").click_secondary();
        harness.run();
        // As new capture times can, while the scan runs.
        harness.state_mut().rows.reverse();
        harness.run();
        harness.get_by_label("Show in folder: a.jpg");
    }

    #[test]
    fn closing_the_window_as_the_cache_empties_or_moves_forgets_the_photo_viewed_meanwhile() {
        for button in ["Empty the cache", "Save"] {
            let tmp = shoot(&["shoot/a.jpg", "shoot/b.jpg"]);
            let [shoot, old, new] = ["shoot", "old", "new"].map(|name| tmp.path().join(name));
            let cache = Arc::new(Cache::new(&old, 1_000_000_000));
            cache.set_last_photo(&shoot, &shoot.join("a.jpg")).unwrap();
            let file = tmp.path().join("settings.toml");
            let mut harness = {
                let (cache, new) = (cache.clone(), new.clone());
                crate::one_device::builder().build_eframe(move |cc| {
                    let app = App::new(&cc.egui_ctx, Some(shoot), Some(cache));
                    let mut app = app.with_settings(Some(file), Settings::default(), None);
                    app.settings.default_folder = None;
                    app.settings.pick_folder = Box::new(move |_| Some(new.clone()));
                    app.settings.section = Section::Cache;
                    app
                })
            };
            wait_for("the list of photos", || {
                harness.step();
                harness.state().rows.len() == 2
            });
            harness.key_press(egui::Key::Comma);
            harness.run_ok();
            harness.get_by_label("Browse…").click();
            harness.run_ok();
            // Emptying waits for the first count.
            wait_for(&format!("the time when {button} is on"), || {
                harness.step();
                !harness.get_by_label(button).accesskit_node().is_disabled()
            });
            harness.get_by_label(button).click();
            harness.step();
            // No frame from here on.
            wait_for(&format!("the end of {button}"), || {
                cache.last_photos().unwrap().is_empty()
            });
            let app = harness.state_mut();
            app.current.go(&app.rows, Move::Last, 1, None);
            app.keep_viewed();
            drop(harness);
            assert_eq!(cache.folder(), if button == "Save" { new } else { old });
            assert!(cache.last_photos().unwrap().is_empty(), "after {button}");
        }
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
    #[derive(Clone, Default)]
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
        fn flush(&mut self) {
            self.set_string("flushes", (self.flushes() + 1).to_string());
        }
    }

    impl Memory {
        /// How many times it was written to the disk.
        fn flushes(&self) -> usize {
            let count = self.get_string("flushes");
            count.map_or(0, |count| count.parse().unwrap())
        }
    }

    #[test]
    fn a_picture_in_a_border_loads_in_steps_up_to_the_raws_preview() {
        assert_eq!(stepped(1.0, None), 1.0);
        for scale in [0.3, 0.52, 0.57, 0.6, 0.9] {
            let step = stepped(scale, None);
            assert!(step >= scale && step < scale * 1.2501, "{scale}: {step}");
            assert_eq!(stepped(step * 0.99, None), step);
        }
        // An X100VI's preview is 4416 of the 7728 pixels.
        let preview = 4416.0 / 7728.0;
        assert_eq!(stepped(0.52, Some(preview)), preview);
        assert_eq!(stepped(0.3, Some(preview)), stepped(0.3, None));
        assert_eq!(stepped(0.6, Some(preview)), stepped(0.6, None));
        let size = Size {
            within: [u32::MAX; 2],
            scale: preview,
        };
        assert_eq!(size.long((7728, 5152)), 4416);
    }

    #[test]
    fn a_border_that_no_sidecar_got_is_gone_after_a_restart() {
        let tmp = shoot(&["a.jpg"]);
        let sidecar = tmp.path().join("a.xmp");
        std::fs::write(&sidecar, crate::marks::tests::RATED_BETWEEN).unwrap();
        let read_only = |is_on| {
            let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
            #[allow(clippy::permissions_set_readonly_false)]
            permissions.set_readonly(is_on);
            std::fs::set_permissions(&sidecar, permissions).unwrap();
        };
        let mut harness = started(&Memory::default(), &Settings::default(), Some(tmp.path()));
        step_until(&mut harness, |h| h.state().current_row().is_some());
        settle(harness.state_mut());
        for (is_read_only, kept) in [(true, None), (false, Some(Border::default().to_line()))] {
            read_only(is_read_only);
            let app = harness.state_mut();
            let rows = app.rows.clone();
            app.last_border = Some(Border::default());
            app.marks.set_borders(&rows, app.last_border, 0);
            (app.marks.when_written())
                .recv_timeout(Duration::from_secs(10))
                .unwrap();
            harness.run_steps(2);
            assert_eq!(closed(&mut harness).get_string(LAST_BORDER), kept);
        }
    }

    #[test]
    fn a_new_border_starts_from_the_last_one_saved_also_after_a_restart() {
        let tmp = shoot(&["a.jpg"]);
        let line = "#336699 0.02 1:1 columns camera date";
        let next = |storage: &Memory| {
            let mut harness = started(storage, &Settings::default(), Some(tmp.path()));
            let last = harness.state().last_border.map(|border| border.to_line());
            (last, closed(&mut harness).get_string(LAST_BORDER))
        };
        let mut storage = Memory::default();
        assert_eq!(next(&storage), (None, None));
        storage.set_string(LAST_BORDER, line.into());
        let same = Some(line.to_owned());
        assert_eq!(next(&storage), (same.clone(), same));
        // A line that isn't a border counts as none saved.
        storage.set_string(LAST_BORDER, "#336699 wide".into());
        assert_eq!(next(&storage), (None, None));
    }

    #[test]
    fn with_the_switch_off_no_folder_is_kept_and_the_one_before_goes_at_once() {
        let tmp = shoot(&["a.jpg"]);
        let last = saved(tmp.path(), "10");
        let is_kept = |storage: &Memory| {
            let kept = tmp.path().to_str().unwrap();
            storage.get_string(TREE_AT).is_some()
                || storage.0.values().any(|value| value.contains(kept))
        };
        assert!(is_kept(&last));
        for folder in [None, Some(tmp.path())] {
            // The switch is off by default.
            let mut harness = started(&last, &Settings::default(), folder);
            assert_eq!(harness.state().root.as_deref(), folder);
            if folder.is_some() {
                settle(harness.state_mut());
            }
            let mut storage = last.clone();
            for _ in 0..2 {
                harness.state().update_last_folder(&mut storage);
                assert!(!is_kept(&storage));
                assert_eq!(storage.flushes(), 1);
            }
            assert!(!is_kept(&closed(&mut harness)));
        }
    }

    #[test]
    fn with_the_switch_on_the_open_folder_is_kept_until_the_switch_goes_off() {
        let folders = [shoot(&["a.jpg"]), shoot(&["b.jpg"])];
        let mut storage = Memory::default();
        let app = App::new(&egui::Context::default(), None, None);
        let mut app = app.with_settings(None, last_folder(true), None);
        app.update_last_folder(&mut storage);
        assert_eq!(storage.flushes(), 0);
        for (i, folder) in folders.iter().enumerate() {
            app.open(folder.path().into());
            settle(&mut app);
            for _ in 0..2 {
                app.update_last_folder(&mut storage);
                let last = storage.get_string(LAST_FOLDER);
                assert_eq!(last.as_deref(), folder.path().to_str());
                assert_eq!(storage.flushes(), i + 1);
            }
        }
        // One that can't be opened leaves the last one that was.
        app.open("/shoots/typo".into());
        settle(&mut app);
        app.update_last_folder(&mut storage);
        app.save_last_folder(&mut storage);
        let last = folders[1].path();
        assert_eq!(storage.get_string(LAST_FOLDER).as_deref(), last.to_str());

        let mut next = started(&storage, &last_folder(true), None);
        assert_eq!(next.state().root.as_deref(), Some(last));
        settle(next.state_mut());
        next.state().update_last_folder(&mut storage);
        assert_eq!(storage.flushes(), 2);
        next.state_mut().settings.in_use.open_last_folder = false;
        next.state().update_last_folder(&mut storage);
        assert_eq!(storage.flushes(), 3);
        assert_eq!(storage.get_string(LAST_FOLDER), None);
        assert_eq!(storage.get_string(TREE_AT), None);
        assert_eq!(
            started(&storage, &last_folder(true), None).state().root,
            None
        );
    }

    #[test]
    fn settings_that_cant_be_read_leave_the_last_folder_saved_until_a_save() {
        let tmp = shoot(&["a.jpg"]);
        let last = saved(tmp.path(), "10");
        let mut storage = last.clone();
        let app = App::new(&egui::Context::default(), None, None)
            .with_settings(None, Settings::default(), Some(&storage))
            .with_last_folder(Some(&storage))
            .with_unread_settings();
        assert_eq!(app.root, None);
        app.update_last_folder(&mut storage);
        app.save_last_folder(&mut storage);
        assert_eq!(storage.0, last.0);
        let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
        harness.state_mut().settings.saved = true;
        harness.step();
        harness.state().update_last_folder(&mut storage);
        assert_eq!(storage.get_string(LAST_FOLDER), None);
    }

    #[test]
    fn a_folder_given_or_asked_for_comes_before_the_last_one() {
        let shoots = [shoot(&["a.jpg"]), shoot(&["b.jpg"])];
        // One that's asked for opens by its real path, and on macOS the temp folder is behind a link.
        let [last, given] = shoots
            .each_ref()
            .map(|tmp| tmp.path().canonicalize().unwrap());
        let storage = saved(&last, "10");
        let harness = started(&storage, &last_folder(true), Some(given.as_path()));
        assert_eq!(harness.state().root.as_deref(), Some(given.as_path()));

        // The Mac sends one from the Dock before the window opens.
        for (request, expected) in [
            (Request::Open(given.clone()), &given),
            // The tree of the last folder goes back to where it was, also when the Mac sends it.
            (Request::Open(last.clone()), &last),
            (Request::Front, &last),
        ] {
            let requests = Mailbox::default();
            requests.put(request);
            let mut app = App::new(&egui::Context::default(), None, None)
                .with_settings(None, last_folder(true), Some(&storage))
                .with_requests(requests)
                .with_last_folder(Some(&storage));
            let is_opened = app.root.is_some();
            app.take_requests(&egui::Context::default());
            assert_eq!(app.root.as_ref(), Some(expected));
            assert_eq!(app.tree_left_at, (*expected == last).then_some(10.0));
            // Only one that nobody asked for may be left out when it can't be read.
            assert_eq!(app.opened_last, is_opened);
        }
    }

    #[test]
    fn a_last_folder_thats_gone_or_cant_be_read_shows_the_start_screen_and_stays_saved() {
        let tmp = shoot(&["a.jpg"]);
        for last in [tmp.path().join("gone"), tmp.path().join("a.jpg")] {
            let mut storage = saved(&last, "10");
            let mut harness = started(&storage, &last_folder(true), None);
            step_until(&mut harness, |h| middle_button(h).is_some());
            assert!(harness.query_by_label_contains("Can't").is_none());
            let app = harness.state_mut();
            assert!(app.root.is_none() && app.selected.is_none());
            assert_eq!(app.window_title, "Cerno");
            let before = storage.0.clone();
            app.save_last_folder(&mut storage);
            assert_eq!(storage.0, before);
        }
        // The same folder given by the user says why.
        let gone = tmp.path().join("gone");
        let mut harness = started(&saved(&gone, "10"), &last_folder(true), Some(&gone));
        step_until(&mut harness, |h| {
            h.query_by_label_contains("Can't open").is_some()
        });
    }

    // macOS file systems refuse names that aren't UTF-8, so only Linux can make this folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_top_folder_that_isnt_utf8_forgets_the_older_one() {
        use std::os::unix::ffi::OsStrExt;
        let tmp = tempfile::tempdir().unwrap();
        let odd = tmp.path().join(std::ffi::OsStr::from_bytes(b"shoot\xff"));
        fs::create_dir(&odd).unwrap();
        let mut storage = saved(Path::new("/shoots/older"), "0");
        let mut app = App::new(&egui::Context::default(), Some(odd), None)
            .with_settings(None, last_folder(true), Some(&storage))
            .with_last_folder(Some(&storage));
        settle(&mut app);
        app.save_last_folder(&mut storage);
        assert!(storage.0.is_empty());
        app.update_last_folder(&mut storage);
        assert_eq!(storage.flushes(), 0);
    }

    #[test]
    fn raws_are_sharpened_as_settings_say_from_the_start_and_after_a_save() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.toml");
        let settings = Settings {
            sharpen_raws: false,
            ..Settings::default()
        };
        settings.save(&file).unwrap();
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let app = App::new(&cc.egui_ctx, None, None);
            let mut app = app.with_settings(Some(file), settings, None);
            app.settings.section = Section::Viewing;
            app
        });
        harness.run_ok();
        assert!(!harness.state().picture.sharpens_raws());
        harness.key_press(egui::Key::Comma);
        harness.run_ok();
        // It's below the edge of this window until it's scrolled into view.
        harness
            .get_by_label("Sharpen developed raws")
            .scroll_to_me();
        harness.run_ok();
        harness.get_by_label("Sharpen developed raws").click();
        harness.run_ok();
        assert!(!harness.state().picture.sharpens_raws(), "not saved yet");
        harness.get_by_label("Save").click();
        let deadline = Instant::now() + Duration::from_secs(10);
        while !harness.state().picture.sharpens_raws() {
            assert!(Instant::now() < deadline, "the save never took effect");
            harness.step();
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_window_checks_for_updates_at_start_only_with_the_switch_on() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for on in [false, true] {
            let asked = Arc::new(AtomicUsize::new(0));
            let count = asked.clone();
            let checker: Checker = Arc::new(move || {
                count.fetch_add(1, Ordering::Relaxed);
                Ok(cerno_update::Checked::UpToDate)
            });
            let settings = Settings {
                check_for_updates: on,
                ..Settings::default()
            };
            let mut harness = crate::one_device::builder().build_eframe(move |cc| {
                let app = App::new(&cc.egui_ctx, None, None).with_settings(None, settings, None);
                let mut app = app.with_checker(checker);
                app.updates.start_after = Duration::ZERO;
                app
            });
            for _ in 0..20 {
                harness.step();
            }
            if on {
                step_until(&mut harness, |_| asked.load(Ordering::Relaxed) > 0);
            }
            assert_eq!(asked.load(Ordering::Relaxed), usize::from(on));
        }
    }

    #[test]
    fn the_window_keeps_when_it_last_checked_so_the_next_start_waits_a_day() {
        use crate::update::CHECKED_AT;
        use std::sync::atomic::{AtomicUsize, Ordering};
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let checker: Checker = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            Ok(cerno_update::Checked::UpToDate)
        });
        let an_hour_ago = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs()
            - 3600;
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let mut storage = Memory::default();
            storage.set_string(CHECKED_AT, an_hour_ago.to_string());
            let app = App::new(&cc.egui_ctx, None, None);
            let app = app.with_settings(None, Settings::default(), Some(&storage));
            let mut app = app.with_checker(checker);
            app.updates.start_after = Duration::ZERO;
            app
        });
        for _ in 0..20 {
            harness.step();
        }
        assert_eq!(asked.load(Ordering::Relaxed), 0);
        let mut saved = Memory::default();
        eframe::App::save(harness.state_mut(), &mut saved);
        assert_eq!(saved.get_string(CHECKED_AT), Some(an_hour_ago.to_string()));
    }

    #[test]
    fn a_newer_version_is_installed_from_the_status_bar_and_restarts_on_the_folder() {
        use crate::installing::Installer;
        use crate::update::FOUND;
        let tmp = shoot(&["a.jpg"]);
        let folder = tmp.path().to_path_buf();
        let release = cerno_update::Release {
            version: cerno_update::Version::parse("99.0.0").unwrap(),
            page: "https://example.com/v99.0.0".into(),
            changes: String::new(),
            files: Vec::new(),
        };
        let json = cerno_update::Newer::from(release).to_json();
        let installer: Installer = Arc::new(|_, _, _| Ok(()));
        let restart = Restart::default();
        let asked = restart.clone();
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let mut storage = Memory::default();
            storage.set_string(FOUND, json);
            let app = App::new(&cc.egui_ctx, Some(folder), None);
            let app = app.with_settings(None, Settings::default(), Some(&storage));
            app.with_install(Offer::Install(installer), asked)
        });
        harness.run_ok();
        harness.get_by_label("Update to 99.0.0").click();
        harness.run_ok();
        harness.get_by_label(crate::update_dialog::INSTALL).click();
        step_until(&mut harness, |harness| {
            harness.query_by_label(RESTART).is_some()
        });
        assert!(!harness.state().update_dialog.is_open());
        assert_eq!(restart.take(), None, "not before the click");
        harness.get_by_label(RESTART).click();
        harness.run_ok();
        assert_eq!(restart.take(), Some(Some(tmp.path().to_path_buf())));
    }

    /// A window that knows of Cerno 99.0.0 and installs it with `installer`, with the update
    /// dialog open.
    fn offering_an_update(installer: crate::installing::Installer) -> Harness<'static, App> {
        use crate::update::FOUND;
        let release = cerno_update::Release {
            version: cerno_update::Version::parse("99.0.0").unwrap(),
            page: "https://example.com/v99.0.0".into(),
            changes: String::new(),
            files: Vec::new(),
        };
        let json = cerno_update::Newer::from(release).to_json();
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let mut storage = Memory::default();
            storage.set_string(FOUND, json);
            let app = App::new(&cc.egui_ctx, None, None);
            let app = app.with_settings(None, Settings::default(), Some(&storage));
            app.with_install(Offer::Install(installer), Restart::default())
        });
        harness.run_ok();
        harness.get_by_label("Update to 99.0.0").click();
        harness.run_ok();
        harness
    }

    #[test]
    fn the_new_version_starts_on_a_folder_that_cant_be_read_too_and_on_none_with_none_open() {
        let tmp = tempfile::tempdir().unwrap();
        for folder in [None, Some(tmp.path().join("gone"))] {
            let mut harness = offering_an_update(Arc::new(|_, _, _| Ok(())));
            let restart = harness.state().restart.clone();
            harness.get_by_label(crate::update_dialog::INSTALL).click();
            step_until(&mut harness, |h| h.query_by_label(RESTART).is_some());
            if let Some(folder) = &folder {
                harness.state_mut().open(folder.clone());
                step_until(&mut harness, |h| {
                    h.query_by_label_contains("Can't open").is_some()
                });
            }
            harness.get_by_label(RESTART).click();
            harness.run_ok();
            assert_eq!(restart.take(), Some(folder));
        }
    }

    #[test]
    fn stop_and_closing_the_window_both_stop_a_download() {
        use crate::installing::{Installer, Step};
        use crate::update_dialog::{INSTALL, STOP};
        use std::sync::atomic::{AtomicBool, Ordering};
        for close in [false, true] {
            let heard = Arc::new(AtomicBool::new(false));
            let told = heard.clone();
            let installer: Installer = Arc::new(move |_, stop, progress| {
                progress(Step::Arrived {
                    arrived: 1,
                    size: 10,
                });
                let deadline = Instant::now() + Duration::from_secs(10);
                while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(1));
                }
                told.store(stop.load(Ordering::Relaxed), Ordering::Relaxed);
                Err(cerno_update::Error::Stopped)
            });
            let mut harness = offering_an_update(installer);
            harness.get_by_label(INSTALL).click();
            step_until(&mut harness, |harness| {
                harness.query_by_label(STOP).is_some()
            });
            if close {
                drop(harness);
            } else {
                // Away first, since a second click where Install was counts as a double click.
                harness.hover_at(egui::pos2(5.0, 5.0));
                harness.step();
                harness.get_by_label(STOP).click();
                step_until(&mut harness, |harness| {
                    harness.query_by_label(INSTALL).is_some()
                });
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while !heard.load(Ordering::Relaxed) {
                assert!(
                    Instant::now() < deadline,
                    "the download never heard Stop ({close})"
                );
                std::thread::sleep(Duration::from_millis(1));
            }
        }
    }

    /// Asks the window for `path`, dropped on it or sent by a later start (D-140, D-161). A Mac sends
    /// what's dropped on the Dock icon the same way as a later start (D-160).
    fn ask_for(harness: &mut Harness<'_, App>, path: &Path, dropped: bool) {
        if dropped {
            drop_on(harness, &[path]);
        } else {
            harness.state().requests.put(Request::Open(path.into()));
        }
    }

    #[test]
    fn a_folder_or_photo_from_outside_closes_the_update_dialog() {
        let tmp = shoot(&["a.jpg"]);
        let photo = tmp.path().join("a.jpg");
        for failed in [false, true] {
            for (path, dropped) in [
                (tmp.path(), false),
                (tmp.path(), true),
                (&photo, false),
                (&photo, true),
            ] {
                let installer: crate::installing::Installer = Arc::new(|_, _, _| {
                    Err(cerno_update::Error::Signature(
                        "made with another key".into(),
                    ))
                });
                let mut harness = offering_an_update(installer);
                if failed {
                    harness.get_by_label(crate::update_dialog::INSTALL).click();
                    step_until(&mut harness, |h| {
                        matches!(h.state().installing.state(), State::Failed(_))
                    });
                }
                assert!(harness.state().update_dialog.is_open());
                ask_for(&mut harness, path, dropped);
                step_until(&mut harness, |h| is_open_on(h, tmp.path()));
                let open = harness.state().update_dialog.is_open();
                assert!(!open, "{path:?}, dropped: {dropped}, failed: {failed}");
                harness.get_by_label("Update to 99.0.0");
            }
        }
    }

    #[test]
    fn a_folder_from_outside_opens_under_a_running_update_which_restarts_on_it() {
        use crate::installing::{Installer, Step};
        for dropped in [false, true] {
            let (first, second) = (shoot(&["a.jpg"]), shoot(&["b.jpg"]));
            // The install takes its next step only when it's told to.
            let (tell, told) = mpsc::channel::<()>();
            let told = std::sync::Mutex::new(told);
            let installer: Installer = Arc::new(move |_, stop, progress| {
                let next = || {
                    let told = told.lock().unwrap();
                    told.recv_timeout(Duration::from_secs(10)).unwrap();
                };
                progress(Step::Arrived {
                    arrived: 1,
                    size: 10,
                });
                next();
                assert!(!stop.load(std::sync::atomic::Ordering::Relaxed));
                progress(Step::Replacing);
                next();
                Ok(())
            });
            let mut harness = offering_an_update(installer);
            let restart = harness.state().restart.clone();
            harness.get_by_label(crate::update_dialog::INSTALL).click();
            step_until(&mut harness, |h| {
                h.query_by_label(crate::update_dialog::STOP).is_some()
            });
            ask_for(&mut harness, first.path(), dropped);
            step_until(&mut harness, |h| is_open_on(h, first.path()));
            harness.step();
            harness.get_by_label(crate::update_dialog::STOP);

            tell.send(()).unwrap();
            step_until(&mut harness, |h| {
                h.state().installing.state() == State::Replacing
            });
            ask_for(&mut harness, second.path(), dropped);
            step_until(&mut harness, |h| is_open_on(h, second.path()));
            harness.step();
            assert!(harness.state().update_dialog.is_open());

            tell.send(()).unwrap();
            step_until(&mut harness, |h| h.query_by_label(RESTART).is_some());
            assert!(!harness.state().update_dialog.is_open());
            harness.get_by_label(RESTART).click();
            step_until(&mut harness, |h| sent(h, &egui::ViewportCommand::Close));
            assert!(is_open_on(&harness, second.path()));
            assert_eq!(restart.take(), Some(harness.state().root.clone()));
        }
    }

    #[test]
    fn check_now_in_settings_checks_with_the_switch_off_and_says_how_it_went() {
        let checker: Checker = Arc::new(|| Ok(cerno_update::Checked::UpToDate));
        let settings = Settings {
            check_for_updates: false,
            ..Settings::default()
        };
        let mut harness = crate::one_device::builder().build_eframe(move |cc| {
            let app = App::new(&cc.egui_ctx, None, None).with_settings(None, settings, None);
            let mut app = app.with_checker(checker);
            app.settings.section = Section::About;
            app
        });
        harness.run_ok();
        harness.key_press(egui::Key::Comma);
        harness.run_ok();
        harness.get_by_label("Check now").click();
        step_until(&mut harness, |harness| {
            harness.query_by_label("Cerno is up to date.").is_some()
        });
    }

    #[test]
    fn saves_the_settings_section_even_with_no_folder_open() {
        let ctx = egui::Context::default();
        let mut storage = Memory::default();
        let mut app =
            App::new(&ctx, None, None).with_settings(None, Settings::default(), Some(&storage));
        assert_eq!(app.settings.section, Section::default());
        eframe::App::save(&mut app, &mut storage);
        let saved = storage.get_string(LAST_SECTION).unwrap();
        assert_eq!(Section::from_key(&saved), app.settings.section);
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
    fn rebuilds_wait_their_turn_unless_a_folder_was_picked_or_the_scan_is_done() {
        let soon = REBUILD_EVERY / 2;
        assert!(!rebuild_now(false, false, soon));
        assert!(rebuild_now(false, false, Duration::ZERO));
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

    /// Clicks photo `name` in the strip or the grid, with `modifiers` held down.
    fn click_photo(harness: &mut Harness<'_, App>, name: &str, modifiers: egui::Modifiers) {
        let label = format!("{name}  ·");
        let at = harness.get_by_label_contains(&label).rect().center();
        click_holding(harness, at, egui::PointerButton::Primary, modifiers);
    }

    /// The names of the photos selected, in the order shown.
    fn selected(app: &App) -> Vec<&str> {
        let rows = app
            .rows
            .iter()
            .filter(|row| app.selection.contains(&row.key));
        rows.map(|row| row.name.as_str()).collect()
    }

    fn select_all(app: &mut App) {
        for row in &app.rows {
            app.selection.toggle(&row.key);
        }
    }

    #[test]
    fn ctrl_or_cmd_click_selects_photos_in_both_layouts_and_a_plain_click_selects_none() {
        let (_tmp, mut harness, _) = with_menu(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"], false);
        let command = egui::Modifiers::COMMAND;
        for name in ["b", "d", "c", "c"] {
            click_photo(&mut harness, name, command);
        }
        assert_eq!(selected(harness.state()), ["b", "d"]);
        assert_eq!(harness.state().current.index(), Some(0));
        harness.key_press(egui::Key::G);
        harness.run();
        assert_eq!(harness.state().layout, Layout::Grid);
        assert_eq!(selected(harness.state()), ["b", "d"]);
        click_photo(&mut harness, "b", command);
        // Shift doesn't take Ctrl or Cmd's place.
        click_photo(&mut harness, "a", command | egui::Modifiers::SHIFT);
        assert_eq!(selected(harness.state()), ["a", "d"]);
        assert_eq!(harness.state().current.index(), Some(0));
        click_photo(&mut harness, "c", egui::Modifiers::NONE);
        assert!(harness.state().selection.is_empty());
        assert_eq!(harness.state().current.index(), Some(2));
    }

    #[test]
    fn esc_selects_no_photo_before_it_leaves_full_view() {
        let (_tmp, mut harness, _) = with_menu(&["a.jpg", "b.jpg"], false);
        click_photo(&mut harness, "b", egui::Modifiers::COMMAND);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().selection.is_empty());
        click_photo(&mut harness, "b", egui::Modifiers::COMMAND);
        harness.key_press(egui::Key::Enter);
        harness.run();
        assert!(harness.state().full_view);
        (harness.state_mut().zoom).centre_on(egui::pos2(0.5, 0.5));
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().zoom.is_fit());
        assert_eq!(selected(harness.state()), ["b"]);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(harness.state().selection.is_empty());
        assert!(harness.state().full_view);
        harness.key_press(egui::Key::Escape);
        harness.run();
        assert!(!harness.state().full_view);
    }

    #[test]
    fn esc_that_selects_no_photo_leaves_the_view_where_it_is() {
        let (_tmp, mut app) = open_jpegs(2);
        app.selection.toggle(&app.rows[1].key.clone());
        app.act(Act::Deselect, &egui::Context::default());
        assert!(app.selection.is_empty());
        assert!(!app.reveal);
    }

    #[test]
    fn another_folder_or_filter_selects_no_photo_and_one_that_goes_leaves_the_selection() {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "x/d.jpg"]);
        let mut app = with_picks(tmp.path());
        read_marks(&mut app);
        select_all(&mut app);
        app.pick_filter(Filter::Delete);
        assert!(app.selection.is_empty());
        app.pick_filter(Filter::All);
        select_all(&mut app);
        app.select_folder(tmp.path().join("x"));
        assert!(app.selection.is_empty());
        app.select_folder(tmp.path().to_path_buf());
        app.refresh();
        assert_eq!(names(&app), ["a", "b", "c", "d"]);
        select_all(&mut app);
        fs::remove_file(tmp.path().join("b.jpg")).unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        while names(&app) != ["a", "c", "d"] {
            assert!(Instant::now() < deadline, "b.jpg never went");
            std::thread::sleep(Duration::from_millis(1));
            app.refresh();
            app.update_rows();
        }
        assert_eq!(selected(&app), ["a", "c", "d"]);
        assert_eq!(app.selection.len(), 3);
    }

    /// Three JPEGs with every mark read, where a mark goes to the next photo when `go_to_next` says so.
    fn three_to_mark(go_to_next: bool) -> (tempfile::TempDir, App) {
        let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg"]);
        let settings = Settings {
            go_to_next,
            ..Settings::default()
        };
        let folder = Some(tmp.path().to_path_buf());
        let app = App::new(&egui::Context::default(), folder, None);
        let mut app = app.with_settings(None, settings, None);
        settle(&mut app);
        read_marks(&mut app);
        (tmp, app)
    }

    /// Which of the photos from `three_to_mark` have a sidecar, once every mark is written.
    fn have_sidecars(tmp: &tempfile::TempDir, app: &App) -> [bool; 3] {
        wait_until_written(app);
        ["a.xmp", "b.xmp", "c.xmp"].map(|name| tmp.path().join(name).exists())
    }

    #[test]
    fn a_mark_with_photos_selected_goes_to_them_and_leaves_the_current_photo_out() {
        for go_to_next in [false, true] {
            let (tmp, mut app) = three_to_mark(go_to_next);
            let keys = [0, 1].map(|i| app.rows[i].key.clone());
            keys.iter().for_each(|key| app.selection.toggle(key));
            app.current.pick(&app.rows, 2);
            app.mark(MarkKey::Delete);
            assert_eq!(have_sidecars(&tmp, &app), [true, true, false]);
            // The photo after the last one selected is the current one here either way.
            assert_eq!(app.current.index(), Some(2));
            assert_eq!(app.selection.len(), if go_to_next { 0 } else { 2 });
        }
    }

    #[test]
    fn a_mark_in_full_view_goes_to_the_photo_shown_and_keeps_the_selection() {
        let (tmp, mut app) = three_to_mark(true);
        select_all(&mut app);
        app.full_view = true;
        app.mark(MarkKey::Delete);
        assert_eq!(have_sidecars(&tmp, &app), [true, false, false]);
        assert_eq!(app.current.index(), Some(1));
        assert_eq!(app.selection.len(), 3);
    }

    /// Set in a child copy of the test binary, to the temp folder it works in.
    const CRASH_CHILD: &str = "CERNO_APP_CRASH_TEST";

    /// Runs the test `name` in this module alone, in a child copy of the test binary, with `folder`
    /// as its temp folder, so its panic hook reaches no other test. Gives whether it passed and
    /// what it wrote to standard error. It starts in the root folder, and fails after two minutes.
    fn crash_child(name: &str, folder: &Path) -> (bool, String) {
        let (out, err) = (folder.join(".stdout"), folder.join(".stderr"));
        let test = format!("app::tests::{name}");
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                test.as_str(),
                "--exact",
                "--nocapture",
                "--test-threads",
                "1",
            ])
            .env(CRASH_CHILD, folder)
            .current_dir("/")
            .stdout(File::create(&out).unwrap())
            .stderr(File::create(&err).unwrap())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_secs(120);
        let status = loop {
            if let Some(status) = child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() > until {
                let _ = child.kill();
                let _ = child.wait();
                let stderr = fs::read_to_string(&err).unwrap_or_default();
                panic!("{name} didn't end within two minutes:\n{stderr}");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        let stdout = fs::read_to_string(&out).unwrap();
        assert!(stdout.contains("running 1 test"), "{stdout}");
        (status.success(), fs::read_to_string(&err).unwrap())
    }

    /// In the child: writes reports to `folder`/crashes with a marker there, and gives the window
    /// on a photo in `folder`/shoot, with the marker.
    fn crashing_window(folder: &Path) -> Harness<'static, App> {
        let crashes = folder.join("crashes");
        let marker = Arc::new(Marker::begin(&crashes).unwrap());
        cerno_core::crash::Reports {
            folder: crashes,
            log_folder: None,
            homes: cerno_core::log_file::Homes::new(&[folder.to_path_buf()]),
            system: Latest::new(Details::gather(None, None)),
            marker: Some(marker.clone()),
        }
        .install();
        let shoot = folder.join("shoot");
        fs::create_dir(&shoot).unwrap();
        File::create(shoot.join("a.jpg")).unwrap();
        let mut app = App::new(&egui::Context::default(), Some(shoot), None);
        settle(&mut app);
        let app = app.with_crashes(None, Some(marker));
        crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app))
    }

    /// The report in `crashes` and how the next start finds that the last Cerno ended.
    fn crash_left(crashes: &Path) -> (String, Ending) {
        let reports = cerno_core::crash::reports(crashes).unwrap();
        assert_eq!(reports.len(), 1, "{reports:?}");
        let text = fs::read_to_string(&reports[0]).unwrap();
        let ending = cerno_core::crash::last_ending(crashes).unwrap();
        assert_eq!(ending.report(), Some(reports[0].as_path()));
        (text, ending)
    }

    #[test]
    fn a_panic_in_a_thumbnail_warns_at_the_next_start_and_shows_its_report() {
        let name = "a_panic_in_a_thumbnail_warns_at_the_next_start_and_shows_its_report";
        if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
            crate::thumbs::PANIC.store(true, std::sync::atomic::Ordering::Relaxed);
            let mut harness = crashing_window(&folder);
            let crashes = folder.join("crashes");
            // The report ends with the log's part, which comes after the marker lists it.
            let written = || {
                let reports = cerno_core::crash::reports(&crashes).unwrap();
                reports
                    .first()
                    .and_then(|report| fs::read_to_string(report).ok())
                    .is_some_and(|text| text.ends_with("There's no log file to add.\n"))
            };
            let deadline = Instant::now() + Duration::from_secs(30);
            while !written() {
                assert!(Instant::now() < deadline, "no whole report came");
                harness.step();
                std::thread::sleep(Duration::from_millis(5));
            }
            // The window goes on, and then closes normally.
            harness.run();
            eframe::App::on_exit(harness.state_mut());
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let (passed, stderr) = crash_child(name, tmp.path());
        assert!(passed, "{stderr}");
        let (text, ending) = crash_left(&tmp.path().join("crashes"));
        assert!(text.contains("\nError: set off on purpose in a thumbnail by a test\n"));
        assert!(text.contains("\nThread: thumbnails "), "{text}");
        assert!(!text.contains(tmp.path().to_str().unwrap()), "{text}");
        assert!(matches!(ending, Ending::HitError(_)), "{ending:?}");
        let report = ending.report().unwrap().to_path_buf();

        // The next start.
        let mut app =
            App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
        let (send, asked) = mpsc::channel();
        app.other_apps = OtherApps::with_run(move |action, file| {
            send.send((action, file.to_path_buf())).unwrap();
            Ok(())
        });
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        harness.get_by_label("Cerno hit an error last time, and saved a report.");
        harness
            .get_by_label(crate::other_apps::SHOW_IN_FOLDER)
            .click();
        harness.run();
        let picked = asked.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(picked, (Action::ShowInFolder, report));
        harness.get_by_label(crate::crash_warning::CLOSE).click();
        harness.run();
        assert!(!harness.state().crash_warning.is_open());
    }

    #[test]
    fn the_first_start_after_an_update_says_so_once_a_crash_warning_is_closed() {
        let ending = Ending::HitError(PathBuf::from("crash.txt"));
        let app = App::new(&egui::Context::default(), None, None)
            .with_crashes(Some(ending), None)
            .after_update();
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        let message = format!("Updated to {}", cerno_update::Version::current());
        assert!(harness.query_by_label(&message).is_none());
        harness.get_by_label(crate::crash_warning::CLOSE).click();
        harness.run();
        harness.get_by_label(&message);
        harness.get_by_label(crate::updated::CLOSE).click();
        harness.run();
        assert!(harness.query_by_label(&message).is_none());
        assert!(!harness.state().updated.is_dialog_open());
    }

    #[test]
    fn whats_new_has_the_keys_until_it_or_a_later_folder_closes_it() {
        let (first, second) = (shoot(&["a.jpg", "b.jpg"]), shoot(&["c.jpg"]));
        let version = cerno_update::Version::current();
        let changelog = format!("## {version} – 2027-01-10\n\n- A change.\n");
        let mut app = App::new(&egui::Context::default(), Some(first.path().into()), None);
        app.updated = Updated::with(&changelog);
        let (mailbox, mut harness) = taking_requests(app);
        assert_eq!(harness.state().current.index(), Some(0));
        harness.get_by_label(crate::updated::WHATS_NEW).click();
        harness.run_steps(4);
        harness.get_by_label("A change.");
        harness.key_press(egui::Key::ArrowRight);
        harness.run_steps(4);
        assert_eq!(harness.state().current.index(), Some(0));
        harness.key_press(egui::Key::Escape);
        harness.run_steps(4);
        assert!(harness.query_by_label("A change.").is_none());
        harness.key_press(egui::Key::ArrowRight);
        harness.run_steps(4);
        assert_eq!(harness.state().current.index(), Some(1));

        // A folder from a later start closes the dialog, and leaves the message.
        harness.state_mut().updated = Updated::with(&changelog);
        harness.run_steps(4);
        mailbox.put(Request::Open(second.path().into()));
        harness.run_steps(4);
        assert!(is_open_on(&harness, second.path()));
        harness.get_by_label(crate::updated::WHATS_NEW).click();
        harness.run_steps(4);
        assert!(harness.state().updated.is_dialog_open());
        mailbox.put(Request::Open(first.path().into()));
        harness.run_steps(4);
        assert!(is_open_on(&harness, first.path()));
        assert!(!harness.state().updated.is_dialog_open());
    }

    #[test]
    fn a_panic_in_the_window_counts_as_closing_on_an_error() {
        let name = "a_panic_in_the_window_counts_as_closing_on_an_error";
        if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
            let mut harness = crashing_window(&folder);
            harness.run();
            PANIC_IN_WINDOW.store(true, std::sync::atomic::Ordering::Relaxed);
            harness.step();
            unreachable!("the frame panics");
        }
        let tmp = tempfile::tempdir().unwrap();
        let (passed, stderr) = crash_child(name, tmp.path());
        assert!(!passed);
        assert!(
            stderr.contains("set off on purpose in the window"),
            "{stderr}"
        );
        let (text, ending) = crash_left(&tmp.path().join("crashes"));
        assert!(text.contains("\nError: set off on purpose in the window by a test\n"));
        assert!(matches!(ending, Ending::ClosedOnError(_)), "{ending:?}");
    }

    #[test]
    fn messages_go_above_the_crash_warning_until_it_closes() {
        let ending = Ending::HitError(PathBuf::from("crash.txt"));
        let mut app =
            App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
        app.notice.warn("Can't write a.xmp");
        let mut harness = crate::one_device::builder()
            .with_size([900.0, 600.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        let warning = harness
            .get_by_label("Cerno hit an error last time, and saved a report.")
            .rect();
        let message = harness.get_by_label("Can't write a.xmp").rect();
        assert!(
            message.bottom() + crate::notice::BETWEEN < warning.top(),
            "{message:?} {warning:?}"
        );
        harness.get_by_label(crate::crash_warning::CLOSE).click();
        harness.run();
        let message = harness.get_by_label("Can't write a.xmp").rect();
        assert!(message.bottom() > warning.top(), "{message:?} {warning:?}");
    }

    #[test]
    fn a_message_that_doesnt_fit_above_the_crash_warning_waits() {
        let ending = Ending::HitError(PathBuf::from("crash.txt"));
        let mut app =
            App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
        app.notice
            .warn("Can't write a.xmp, because the folder has gone");
        let mut harness = crate::one_device::builder()
            .with_size([240.0, 150.0])
            .with_max_steps(30)
            .build_eframe(|cc| styled(cc, app));
        harness.run();
        assert!(
            harness
                .query_by_label_contains("Can't write a.xmp")
                .is_none()
        );
        harness.get_by_label(crate::crash_warning::CLOSE).click();
        harness.run();
        harness.get_by_label_contains("Can't write a.xmp");
    }
}
