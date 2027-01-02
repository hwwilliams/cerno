//! The Apply marks dialog: what will be moved and trashed, before anything is (D-21, D-28). Apply
//! carries it out, and the dialog stays open until that's done.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use cerno_core::MoveTarget;
use eframe::egui;

use crate::app::{display_name, paint_fitted};
use crate::dialog;
use crate::list::Row;
use crate::look;
use crate::marks::{Marks, base};
use crate::photo_menu::PhotoMenu;
use crate::plan::{Action, Group, Included, Plan, Planned, Source};
use crate::run::{Outcome, Places, Run, count};
use crate::thumbs::{Thumb, Thumbs};

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 780.0;

/// The box a thumbnail fits in, and the space around it for its outline.
const THUMB: egui::Vec2 = egui::vec2(120.0, 80.0);
const THUMB_MARGIN: f32 = 4.0;

/// How long the dashes around a photo that's left out are, and the gaps between them.
const DASH: f32 = 5.0;

/// How wide the spinner is on a photo whose mark is being read again.
const SPINNER: f32 = 24.0;

/// The least height of the list when the marks in other folders may join it: one row of photos and the
/// next group's line. More would leave a large gap under a short list.
const LEAST_LIST: f32 = 150.0;

/// The dialog, open or closed.
#[derive(Default)]
pub struct ApplyDialog {
    /// Where the photos go. Without a trash, no photo can be deleted.
    pub places: Places,
    open: Option<Open>,
}

/// What the dialog holds while it's open.
#[derive(Default)]
struct Open {
    live: LivePlan,
    /// Whether each photo in the open folder had a mark when that was last known, by its row's key. A
    /// mark that's being read again isn't known for a moment.
    marked: HashMap<OsString, bool>,
    /// What `marked` was last filled from: when the list was built, and the marks' version.
    marked_from: Option<(Option<Instant>, u64)>,
    /// A click outside found changes, so the dialog asks to apply or go back (D-39).
    ask: bool,
    /// The height the list of groups has in a window with room for it. It follows the groups in view until
    /// `list_is_kept`, and those in other folders scroll. So nothing the user ticks moves the buttons or
    /// the dialog's edges (#365).
    list_height: f32,
    /// Every photo and mark was known at some time since the dialog opened.
    list_is_kept: bool,
    /// The list's width when its height was last set. Another width can take more or fewer rows.
    list_width: f32,
    /// The width of Apply, with room for any number of the marks. It's set when the dialog opens.
    apply_width: Option<f32>,
    on_back: dialog::OnBack,
    run: Option<Run>,
}

/// A plan made again as the photos and marks change, for a dialog that acts on the marks in view.
#[derive(Default)]
pub struct LivePlan {
    pub plan: Plan,
    /// Whether the marks in other folders join the plan (D-21).
    pub with_others: bool,
    /// Every photo in the open folder and the folders in it, and when the list was built from them.
    all: Vec<Row>,
    built_at: Option<Instant>,
    /// What the plan was made from: the marks' version, and `with_others`.
    made_from: Option<(u64, bool)>,
}

impl LivePlan {
    /// Makes the plan again when the window's photos, the marks or `with_others` changed since. Asks for
    /// the marks of every photo in the open folder.
    pub fn update(&mut self, window: &mut Window) {
        let marks = &mut *window.marks;
        if self.built_at != window.built_at || self.made_from.is_none() {
            self.all = (window.all)();
            self.built_at = window.built_at;
            self.made_from = None;
            marks.want(&self.all);
        }
        let from = (marks.version(), self.with_others);
        if self.made_from.replace(from) != Some(from) {
            self.plan.update(&Source {
                shown: window.shown,
                in_view: window.in_view,
                all: &self.all,
                marks,
                targets: window.targets,
                with_others: self.with_others,
            });
        }
    }

    /// Whether the plan can still change by itself, as photos are found and marks are read. `looking`
    /// is what the window says while the scan may still find photos.
    pub fn is_waiting(&self, looking: Option<&str>) -> bool {
        looking.is_some() || self.plan.is_reading()
    }

    /// How many marks the plan can have at most.
    fn most(&self) -> usize {
        self.all.len()
    }

    /// Whether other folders have marks that can join the plan, as far as that's known.
    fn may_have_others(&self) -> bool {
        self.with_others || self.plan.others() > 0 || self.plan.is_reading_others()
    }

    /// The checkbox that adds the marks in other folders, with their count. It's off when `enabled` is
    /// false, and when no other folder has a mark.
    pub fn others_checkbox(&mut self, ui: &mut egui::Ui, enabled: bool) {
        let plan = &self.plan;
        let others = match plan.is_reading_others() {
            true => "Include marks in other folders (reading…)".to_owned(),
            false => format!("Include marks in other folders ({})", plan.others()),
        };
        let some = self.may_have_others();
        ui.add_enabled_ui(enabled && some, |ui| {
            look::checkbox(ui, &mut self.with_others, &others);
        });
    }
}

/// What the dialog needs from the window.
pub struct Window<'a> {
    /// The photos the list shows, and all those in view.
    pub shown: &'a [Row],
    pub in_view: &'a [Row],
    /// Gives every photo in the open folder and the folders in it.
    pub all: &'a dyn Fn() -> Vec<Row>,
    /// When the photos were last taken in from the scan.
    pub built_at: Option<Instant>,
    /// What to say while the scan may still find photos. None once it can't.
    pub looking: Option<&'static str>,
    /// The name of the filter, when one is on.
    pub filter: Option<String>,
    /// The open folder.
    pub root: &'a Path,
    pub marks: &'a mut Marks,
    pub targets: &'a [MoveTarget],
}

enum Click {
    Back,
    Apply,
    Stop,
}

enum Toggle {
    Photo(PathBuf),
    Group(usize),
}

impl ApplyDialog {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn open(&mut self) {
        self.open.get_or_insert_default();
    }

    /// Closes the dialog, unless it's applying the marks.
    pub fn close(&mut self) {
        if !self.is_running() {
            self.open = None;
        }
    }

    /// Whether the marks are being applied.
    pub fn is_running(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.run.is_some())
    }

    /// Whether a photo or a group was left out of the plan, or put back in (D-39).
    pub fn has_changes(&self) -> bool {
        (self.open.as_ref()).is_some_and(|open| open.live.plan.is_changed())
    }

    /// Stops applying after the photo it's at.
    pub fn stop(&self) {
        let run = self.open.as_ref().and_then(|open| open.run.as_ref());
        run.iter().for_each(|run| run.stop());
    }

    /// Does what a click on Apply does, for a test that says itself when the marks are written. Stop
    /// doesn't end that wait here, so the run can't end while the test looks at the dialog. The wait
    /// has a limit, because closing the dialog waits for the run. Gives what tells whether it's
    /// stopping.
    #[cfg(test)]
    pub(crate) fn start_once(
        &mut self,
        ctx: &egui::Context,
        written: mpsc::Receiver<()>,
    ) -> impl Fn() -> bool + Send + 'static {
        let open = self.open.as_mut().unwrap();
        let wait = move |_: &_| {
            let _ = written.recv_timeout(crate::waits::PATIENCE);
        };
        let run = Run::start_after(ctx, &open.live.plan, self.places.clone(), wait);
        open.run.insert(run).stopping()
    }

    /// Draws the dialog when it's open, with the photos' thumbnails from `thumbs`. Call it after the
    /// window, so it's over that. Gives what became of the photos once the marks have been applied, and how
    /// many are still marked. An error means that Cerno panicked partway.
    #[must_use]
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        mut window: Window<'_>,
        thumbs: &mut Thumbs,
        menu: &mut PhotoMenu,
    ) -> Option<thread::Result<(Outcome, usize)>> {
        let open = self.open.as_mut()?;
        if let Some(outcome) = open.run.as_mut().and_then(Run::poll) {
            let outcome = outcome.map(|outcome| {
                let still_marked = open.still_marked(&outcome, &window);
                (outcome, still_marked)
            });
            self.open = None;
            return Some(outcome);
        }
        dialog::only_new_presses(ctx);
        // While it runs, the plan stays as it was applied.
        if open.run.is_none() {
            open.live.update(&mut window);
        }
        open.keep_marked(window.marks);
        let marks = window.marks;
        let look = Look {
            root: window.root,
            looking: window.looking,
            filter: window.filter,
        };
        let room = dialog::room(ctx);
        if menu.is_open() {
            dialog::yield_to_menu(ctx, "apply marks");
        }
        let modal = dialog::show(ctx, "apply marks", |ui| {
            open.contents(ui, room, &look, thumbs, menu)
        });
        if !open.live.plan.is_changed() {
            open.ask = false;
        }
        if menu.is_open() {
            // Its keys and clicks aren't for the plan, also in the frame it opens in.
            return None;
        }
        match modal.inner {
            Some(Click::Stop) => open.run.iter().for_each(Run::stop),
            Some(Click::Apply) => {
                open.ask = false;
                let places = self.places.clone();
                open.run = Some(Run::start(
                    ctx,
                    &open.live.plan,
                    places,
                    marks.when_written(),
                ));
            }
            Some(Click::Back) => self.open = None,
            None if open.run.is_some() => {}
            None => {
                let outside = modal.backdrop_response.clicked();
                if outside && open.live.plan.is_changed() {
                    open.ask = true;
                } else if modal.should_close() {
                    self.open = None;
                }
            }
        }
        None
    }
}

/// What the dialog says that isn't in the plan.
struct Look<'a> {
    root: &'a Path,
    looking: Option<&'static str>,
    filter: Option<String>,
}

/// Whether the photo with this row's key has a mark. None while that isn't known.
fn is_marked(marks: &Marks, key: &Path) -> Option<bool> {
    Some(matches!(marks.known(key)?, Ok(Some(_))))
}

impl Open {
    /// Keeps which photos have a mark, as far as that's known now.
    fn keep_marked(&mut self, marks: &Marks) {
        let from = (self.live.built_at, marks.version());
        if self.marked_from.replace(from) == Some(from) {
            return;
        }
        for Row { key, .. } in &self.live.all {
            let Some(marked) = is_marked(marks, key) else {
                continue;
            };
            match self.marked.get_mut(key.as_os_str()) {
                Some(before) => *before = marked,
                None => _ = self.marked.insert(key.into(), marked),
            }
        }
    }

    /// How many of the photos that stayed have a mark. It goes by those the plan was made from, since one
    /// that was moved may be found in its new folder by now, with its mark not read yet. A photo that
    /// another app took away meanwhile isn't counted. None are counted while a mark in another folder
    /// hasn't been read for the first time.
    fn still_marked(&self, outcome: &Outcome, window: &Window) -> usize {
        let marks = &*window.marks;
        // A view-only file can have the name of a photo that's gone.
        let there: HashSet<PathBuf> = ((window.all)().iter())
            .filter(|row| row.can_be_marked())
            .map(|row| base(&row.key))
            .collect();
        let stayed = (self.live.all.iter())
            .filter(|row| !outcome.gone.contains(&row.key) && there.contains(&base(&row.key)));
        let known = stayed.map(|row| {
            is_marked(marks, &row.key).or_else(|| self.marked.get(row.key.as_os_str()).copied())
        });
        let marked: Option<Vec<bool>> = known.collect();
        (marked.unwrap_or_default().into_iter())
            .filter(|on| *on)
            .count()
    }

    /// Whether the plan can still change by itself, as photos are found and marks are read.
    fn is_waiting(&self, look: &Look) -> bool {
        self.live.is_waiting(look.looking)
    }

    /// Draws what's in the dialog, no bigger than `room`. Gives the button clicked.
    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        room: egui::Vec2,
        look: &Look,
        thumbs: &mut Thumbs,
        menu: &mut PhotoMenu,
    ) -> Option<Click> {
        let top = ui.cursor().top();
        ui.set_width(room.x.min(WIDTH));
        ui.heading("Apply marks");
        ui.label(
            "Click a photo, or untick a group, to leave it out this time. Photos left out keep their \
             marks. Sidecar (.xmp) files go with their photos.",
        );
        if let Some(filter) = &look.filter {
            let text = |with_others| {
                let others = match with_others {
                    true => ", and every mark in other folders",
                    false => "",
                };
                format!(
                    "The filter is on, so the plan covers only the photos shown ({filter}){others}."
                )
            };
            egui::Frame::NONE
                .fill(look::RAISED)
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    let width = ui.available_width();
                    ui.set_min_width(width);
                    // The longer text may take one more line.
                    ui.set_min_height(dialog::text_height(ui, text(true), width));
                    ui.label(text(self.live.with_others))
                });
        }
        let idle = self.run.is_none();
        self.live.others_checkbox(ui, idle);
        ui.separator();
        let mut toggles = Vec::new();
        let room = dialog::list_height(ui, room, top);
        let width = ui.available_width();
        if self.list_width != width {
            (self.list_width, self.list_height) = (width, 0.0);
            self.list_is_kept = false;
        }
        let with_others = self.live.with_others;
        let height = match self.list_is_kept || with_others {
            true => self.list_height,
            false => f32::INFINITY,
        };
        let list_top = ui.cursor().top();
        let list = dialog::list_area(height.min(room)).show(ui, |ui| {
            dialog::follow_focus(ui, |ui| {
                ui.add_enabled_ui(idle, |ui| self.groups(ui, look, thumbs, menu, &mut toggles))
            })
        });
        let in_view = list.inner.inner;
        let height = self.keep_height(if with_others {
            in_view
        } else {
            list.content_size.y
        });
        self.list_is_kept |= !self.is_waiting(look);
        let drawn = ui.cursor().top() - list_top - ui.spacing().item_spacing.y;
        ui.add_space((height.min(room) - drawn).max(0.0));
        for toggle in toggles {
            match toggle {
                Toggle::Photo(key) => self.live.plan.toggle(&key),
                Toggle::Group(group) => self.live.plan.toggle_group(group),
            }
        }
        ui.separator();
        self.foot(ui, look)
    }

    /// Sets the height of the list, whose groups in view are `groups` high, and gives the one to draw. Once
    /// it's kept, it grows only when another app's marks come to a list too low to show them.
    fn keep_height(&mut self, groups: f32) -> f32 {
        let mut least = match self.list_is_kept {
            true => groups.min(LEAST_LIST),
            false => groups,
        };
        if self.live.with_others || self.live.plan.others() > 0 {
            least = least.max(LEAST_LIST);
        }
        self.list_height = self.list_height.max(least);
        // The marks still being read may turn out to be none, and then the room for them goes.
        match self.live.may_have_others() {
            true => self.list_height.max(LEAST_LIST),
            false => self.list_height,
        }
    }

    /// Draws the groups. Gives how high they are together without the ones in other folders.
    fn groups(
        &self,
        ui: &mut egui::Ui,
        look: &Look,
        thumbs: &mut Thumbs,
        menu: &mut PhotoMenu,
        toggles: &mut Vec<Toggle>,
    ) -> f32 {
        if self.live.plan.groups().is_empty() {
            // While it waits, the line at the foot says so.
            if !self.is_waiting(look) {
                ui.weak(match look.filter.is_some() {
                    true => "None of the photos shown is marked.",
                    false => "Nothing is marked in this folder.",
                });
            }
            return 0.0;
        }
        let mut in_view = 0.0;
        // The photos on screen, whose thumbnails load unless they're here already.
        let mut wanted = Vec::new();
        for (i, group) in self.live.plan.groups().iter().enumerate() {
            let mut top = ui.cursor().top();
            if i > 0 {
                ui.separator();
            }
            if in_view == 0.0 {
                // Alone, the first one in view has no separator over it, nor a gap.
                top = ui.cursor().top() + ui.spacing().item_spacing.y;
            }
            if self.header(ui, group, look.root) {
                toggles.push(Toggle::Group(i));
            }
            self.photos(ui, group, thumbs, menu, &mut wanted, toggles);
            if !group.is_other {
                in_view += ui.cursor().top() - top;
            }
        }
        if !wanted.is_empty() {
            // In place of those that the window behind the dialog asked for.
            thumbs.want(wanted.iter().map(|row| (&*row.key, &row.photo)));
        }
        in_view
    }

    /// The line over a group: its checkbox, what happens to it, and how many photos and files it has.
    /// Gives whether the checkbox was clicked.
    fn header(&self, ui: &mut egui::Ui, group: &Group, root: &Path) -> bool {
        let (photos, files) = self.live.plan.count(group);
        let all = group.photos.len();
        let photos = match photos == all {
            true => count(all, "photo"),
            false => format!("{photos} of {}", count(all, "photo")),
        };
        let counts = match group.is_reading() {
            true => "reading…".to_owned(),
            false => format!("{photos}, {}", count(files, "file")),
        };
        let (cap, what, folder) = match &group.action {
            Action::Trash => (Some("X".to_owned()), "Move to the trash".to_owned(), None),
            Action::Move { folder, target } => match target {
                Some((key, name)) => (
                    Some(key.to_string()),
                    format!("Move to {name}"),
                    Some(folder),
                ),
                None => (None, format!("Move to {folder}"), None),
            },
        };
        let mut about = Vec::new();
        if self.live.plan.names_folders() {
            about.push(folder_name(&group.folder, root));
        }
        about.extend(folder.cloned());
        let about = about.join("  ·  ");

        let included = self.live.plan.included_of(group);
        let mut on = included == Included::All;
        let mut clicked = false;
        ui.horizontal(|ui| {
            let tick =
                egui::Checkbox::without_text(&mut on).indeterminate(included == Included::Some);
            let tick = look::outlined(ui, |ui| ui.add(tick));
            let name = [&what, &about, &counts].map(String::as_str);
            let name: Vec<&str> = name.into_iter().filter(|part| !part.is_empty()).collect();
            look::name_for_readers(&tick, name.join(", "));
            clicked = tick.clicked();
            if let Some(cap) = cap {
                let (fill, ink) = match group.action {
                    Action::Trash => (look::DELETE, look::ON_DELETE),
                    Action::Move { .. } => (look::MOVE, look::ON_MOVE),
                };
                egui::Frame::NONE
                    .fill(fill)
                    .corner_radius(3.0)
                    .inner_margin(egui::Margin::symmetric(6, 1))
                    .show(ui, |ui| ui.label(look::bold_text(&cap).color(ink)));
            }
            // The counts keep their room, and what's too long beside them is cut off.
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.weak(counts);
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.shrink_clip_rect(ui.max_rect());
                    ui.add(egui::Label::new(look::bold_text(&what)).truncate());
                    if !about.is_empty() {
                        let about = egui::RichText::new(about).weak();
                        ui.add(egui::Label::new(about).truncate());
                    }
                });
            });
        });
        clicked
    }

    /// The group's thumbnails, in rows. Only the rows on screen are drawn, and those next to them, so
    /// Tab can go on to them. The last row is always there, for Shift+Tab from what's below the group.
    fn photos<'a>(
        &self,
        ui: &mut egui::Ui,
        group: &'a Group,
        thumbs: &mut Thumbs,
        menu: &mut PhotoMenu,
        wanted: &mut Vec<&'a Row>,
        toggles: &mut Vec<Toggle>,
    ) {
        let cell = THUMB + egui::Vec2::splat(2.0 * THUMB_MARGIN);
        let columns = ((ui.available_width() / cell.x) as usize).max(1);
        let rows = group.photos.len().div_ceil(columns);
        let size = egui::vec2(ui.available_width(), rows as f32 * cell.y);
        let (space, _) = ui.allocate_exact_size(size, egui::Sense::hover());
        let row_at = |y: f32| ((y - space.top()) / cell.y).floor().max(0.0) as usize;
        let clip = ui.clip_rect();
        let first = row_at(clip.top()).saturating_sub(1);
        let last = (row_at(clip.bottom()) + 2).min(rows);
        let end = rows.checked_sub(1).filter(|&row| row >= last);
        let drawn = (first..last).chain(end);
        let photos = drawn.flat_map(|row| {
            let photos = group.photos.iter().skip(row * columns).take(columns);
            photos
                .enumerate()
                .map(move |(column, photo)| (row, column, photo))
        });
        for (row, column, photo) in photos {
            let at = space.min + egui::vec2(column as f32 * cell.x, row as f32 * cell.y);
            let rect = egui::Rect::from_min_size(at, cell);
            let has = self.live.plan.has(photo);
            let name = match photo.mark {
                Some(_) => photo.row.name.clone(),
                None => format!("{}, reading its mark", photo.row.name),
            };
            let response = ui.interact(
                rect,
                ui.scope_id().with(&photo.row.key),
                egui::Sense::click(),
            );
            response.widget_info(|| {
                let role = egui::Role::CheckBox;
                egui::WidgetInfo::selected(role, ui.is_enabled(), has, &name)
            });
            if response.clicked() {
                toggles.push(Toggle::Photo(photo.row.key.clone()));
            }
            menu.open_on(&response, &photo.row.photo);
            if ui.is_rect_visible(rect) {
                thumbnail(ui, &response, thumbs.get(&photo.row.key), photo, has);
                wanted.push(&photo.row);
            }
            let does = if has { "leave it out" } else { "include it" };
            response.on_hover_text(format!("{name}: click to {does}"));
        }
    }

    /// The line at the foot of the dialog: Apply, Back, and what's going on.
    fn foot(&mut self, ui: &mut egui::Ui, look: &Look) -> Option<Click> {
        let mut clicked = None;
        // One line high. By itself, it would take all the height that's left.
        let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, from_right, |ui| {
            if let Some(run) = &self.run {
                let (_, stopped) = dialog::stop_button(ui, !run.is_stopping(), "Stop");
                if stopped {
                    clicked = Some(Click::Stop);
                }
                let (done, total) = run.progress();
                let part = done as f32 / total.max(1) as f32;
                let text = format!("{done} of {total}");
                let bar = egui::ProgressBar::new(part).text(text);
                ui.add(bar.desired_width(ui.available_width()));
                return;
            }
            let photos = self.live.plan.included().count();
            let waiting = self.is_waiting(look);
            let text = match photos {
                0 => "Apply".to_owned(),
                n => format!("Apply {}", count(n, "mark")),
            };
            let ready = photos > 0 && !waiting;
            let width = *self.apply_width.get_or_insert_with(|| {
                let (most, looking) = (self.live.most(), look.looking.is_some());
                dialog::count_width(ui, most, looking, |n| format!("Apply {n} marks"))
            });
            let button = look::finish_button(&text).min_size(egui::vec2(width, 0.0));
            // Enter on Back would throw away what was left out.
            let state = (ready, waiting);
            let (apply, back) =
                dialog::finish_and_back(ui, &mut self.on_back, state, button, "Back");
            if apply.clicked() {
                clicked = Some(Click::Apply);
            }
            if back.clicked() {
                clicked = Some(Click::Back);
            }
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.shrink_clip_rect(ui.max_rect());
                if waiting {
                    ui.spinner();
                    ui.weak(look.looking.unwrap_or("Reading marks…"));
                } else if self.ask {
                    let text = "You changed the plan. Apply it, or press Back.";
                    let mut warning = look::Warning::new(ui, text, f32::INFINITY);
                    if warning.size().x > ui.available_width() {
                        // The buttons beside it say the rest.
                        warning = look::Warning::new(ui, "You changed the plan", f32::INFINITY);
                    }
                    warning.show(ui);
                }
            });
        });
        clicked
    }
}

/// Draws a photo in its cell. One that's left out is dimmed, with a dashed line around it, so it
/// doesn't rely on its brightness alone. One whose mark is being read again is dimmed a little, with a
/// spinner over it.
fn thumbnail(
    ui: &egui::Ui,
    response: &egui::Response,
    thumb: Thumb<'_>,
    photo: &Planned,
    has: bool,
) {
    let reading = photo.mark.is_none();
    let frame = response.rect.shrink(THUMB_MARGIN);
    let painter = ui.painter();
    painter.rect_filled(frame, 0.0, look::FILM);
    match thumb {
        Thumb::Ready(texture) => {
            let tint = match (has, reading) {
                (true, false) => 255,
                (true, true) => 120,
                (false, _) => 56,
            };
            paint_fitted(ui, texture, frame, egui::Color32::from_gray(tint));
        }
        Thumb::Loading => {}
        // The spinner goes in the same place.
        Thumb::Failed if reading => {}
        Thumb::Failed => {
            let side = egui::Vec2::splat(frame.height() / 3.0);
            look::warning_sign(painter, egui::Rect::from_center_size(frame.center(), side));
        }
    }
    if reading {
        let at = egui::Rect::from_center_size(frame.center(), egui::Vec2::splat(SPINNER));
        egui::Spinner::new().paint_at(ui, at);
    }
    let around = frame.expand(THUMB_MARGIN / 2.0);
    if !has {
        let corners = [
            around.left_top(),
            around.right_top(),
            around.right_bottom(),
            around.left_bottom(),
            around.left_top(),
        ];
        let line = egui::Stroke::new(1.0, look::EDGE);
        painter.extend(egui::Shape::dashed_line(&corners, line, DASH, DASH));
    }
    let outline = if response.has_focus() {
        Some((2.0, look::HERE))
    } else {
        response.hovered().then_some((1.0, look::EDGE))
    };
    if let Some(stroke) = outline {
        painter.rect_stroke(around, 0.0, stroke, egui::StrokeKind::Middle);
    }
}

/// A folder's name for the plan: its path in the open folder `root`, or the name of that one.
fn folder_name(folder: &Path, root: &Path) -> String {
    match folder.strip_prefix(root) {
        Ok(inside) if !inside.as_os_str().is_empty() => inside.display().to_string(),
        _ => display_name(folder),
    }
}
