//! The update dialog: the newer version, what changed up to it (#184), a link to its release page,
//! and Install (D-135). The "Update to …" button in the status bar opens it.

use cerno_core::settings::MB;
use cerno_update::changes::lines;
use cerno_update::{Newer, Release, Version};
use eframe::egui;

use crate::changes::{List, Part};
use crate::dialog;
use crate::installing::{Offer, State};
use crate::look;
use crate::update::{CHANGELOG_LINK, CHANGELOG_PAGE};

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 460.0;

/// The lines of text that the dialog leaves room for, for how the install stands. Most failures take two.
const STATUS_LINES: f32 = 2.0;

/// The least height the list of changes keeps when a failure takes more lines. The failure then scrolls.
const LEAST_LIST: f32 = 60.0;

/// The button that installs the newer version.
pub const INSTALL: &str = "Install";

/// The button that closes the dialog and leaves the newer version for later.
pub const NOT_NOW: &str = "Not now";

/// The button that stops the download, and what it says once pressed.
pub const STOP: &str = "Stop";
const STOPPING: &str = "Stopping…";

/// What the dialog says while the new version goes in place.
const INSTALLING: &str = "Installing…";

/// The button that opens the release page, for a copy that can't replace itself.
pub const OPEN_PAGE: &str = "Open the release page";

/// The link to the release page.
const RELEASE_PAGE: &str = "Release page on GitHub";

/// What the dialog says when Cerno may not have every change, beside a link to the changelog.
const NOT_WHOLE: &str = "Some changes may be missing here.";

/// What the dialog asks the window to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Install,
    Stop,
}

/// The dialog, open or closed.
#[derive(Default)]
pub struct UpdateDialog {
    /// What it's open for. It stays the same while the dialog is open, even when a later check
    /// finds another release.
    open: Option<Open>,
}

struct Open {
    release: Release,
    /// The changes of each version that lists any, newest first.
    changes: List,
    /// Whether those are all the changes, as far as Cerno knows.
    whole: bool,
    on_not_now: dialog::OnBack,
}

impl UpdateDialog {
    pub fn is_open(&self) -> bool {
        self.open.is_some()
    }

    pub fn open(&mut self, newer: Newer) {
        let parts = newer.versions().map(|(version, changes)| Part {
            heading: Some(version.to_string()),
            lines: lines(changes),
        });
        self.open = Some(Open {
            changes: List::new(parts),
            whole: newer.whole,
            on_not_now: dialog::OnBack::No,
            release: newer.release,
        });
    }

    /// Closes the dialog, unless an update runs. A download is stopped with Stop.
    pub fn close(&mut self, state: State<'_>) {
        if !state.is_running() {
            self.open = None;
        }
    }

    /// The release the dialog is open for.
    pub fn release(&self) -> Option<&Release> {
        self.open.as_ref().map(|open| &open.release)
    }

    /// Draws the dialog when it's open, with what `offer` allows and the install as `state` has
    /// it. Call it after the window, so it's over that. Once the install is done, it closes, and
    /// the status bar says the rest.
    #[must_use]
    pub fn show(&mut self, ctx: &egui::Context, offer: &Offer, state: State<'_>) -> Option<Asked> {
        let Some(open) = &mut self.open else {
            return None;
        };
        if state == State::Done {
            self.open = None;
            return None;
        }
        dialog::only_new_presses(ctx);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "update", |ui| contents(ui, room, open, offer, state));
        match modal.inner {
            Some(Click::NotNow) => self.open = None,
            Some(Click::OpenPage) => {
                ctx.open_url(egui::OpenUrl::new_tab(&open.release.page));
                self.open = None;
            }
            Some(Click::Install) => return Some(Asked::Install),
            Some(Click::Stop) => return Some(Asked::Stop),
            None if modal.should_close() => self.close(state),
            None => {}
        }
        None
    }
}

fn contents(
    ui: &mut egui::Ui,
    room: egui::Vec2,
    open: &mut Open,
    offer: &Offer,
    state: State<'_>,
) -> Option<Click> {
    let release = &open.release;
    let top = ui.cursor().top();
    ui.set_width(room.x.min(WIDTH));
    ui.heading(format!("Cerno {} is out", release.version));
    ui.label(format!("You have Cerno {}.", Version::current()));
    ui.hyperlink_to(RELEASE_PAGE, &release.page);
    if !open.whole {
        ui.horizontal_wrapped(|ui| {
            ui.weak(NOT_WHOLE);
            ui.hyperlink_to(CHANGELOG_LINK, CHANGELOG_PAGE);
        });
    }
    ui.add_space(8.0);
    match offer {
        Offer::Install(_) => return install_contents(ui, room, top, open, offer, state),
        Offer::MoveToApplications => {
            ui.label(
                "Cerno can't update itself while it runs from the disk image, or from \
                     another place it can't write to. Move Cerno to Applications, open it from \
                     there, and update again.",
            );
        }
        Offer::ReleasePage => {
            ui.label(
                "This copy of Cerno can't update itself. The release page has the new \
                     version to download.",
            );
        }
    }
    list(ui, open, dialog::list_height(ui, room, top));
    ui.separator();
    foot(ui, &mut open.on_not_now, offer, state)
}

/// Draws how the install stands, the changes and the buttons, for a copy that can replace itself.
/// `top` is where the dialog starts. The room for how the install stands is always there. A longer
/// failure takes the rest from the list, so neither the buttons nor the dialog's edges move (#365).
fn install_contents(
    ui: &mut egui::Ui,
    room: egui::Vec2,
    top: f32,
    open: &mut Open,
    offer: &Offer,
    state: State<'_>,
) -> Option<Click> {
    let failure = match state {
        State::Failed(why) => {
            let text = format!(
                "{}. Cerno {} stays as it is.",
                look::sentence(why),
                Version::current()
            );
            Some(look::Warning::new(ui, &text, ui.available_width()))
        }
        _ => None,
    };
    let kept = STATUS_LINES * ui.text_style_height(&egui::TextStyle::Body);
    let kept = kept.max(ui.spacing().interact_size.y);
    // The separator over the list takes room too.
    let left = dialog::list_height(ui, room, top)
        - kept
        - dialog::SEPARATOR
        - 2.0 * ui.spacing().item_spacing.y;
    let changes = open.changes.height(left.max(0.0));
    let needs = failure.as_ref().map_or(0.0, |failure| failure.size().y);
    let more = (needs - kept).clamp(0.0, (changes - LEAST_LIST).max(0.0));
    ui.scope(|ui| {
        ui.set_min_height(kept + more);
        match state {
            State::Running { arrived, size, .. } => {
                let share = arrived as f32 / size.max(1) as f32;
                let text = match arrived {
                    // The signature comes first, and the connection may take a while.
                    0 => "Starting the download…".to_owned(),
                    _ => format!("Downloading {} of {}", megabytes(arrived), megabytes(size)),
                };
                ui.add(egui::ProgressBar::new(share.min(1.0)).text(text));
            }
            State::Replacing => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(INSTALLING);
                });
            }
            State::Failed(_) | State::Idle | State::Done => {}
        }
        if let Some(failure) = failure {
            let area = dialog::list_area(kept + more).id_salt("update failure");
            area.show(ui, |ui| {
                // The keys scroll the list of changes too.
                dialog::scroll_with_keys(ui, false);
                failure.show(ui)
            });
        }
    });
    list(ui, open, changes - more);
    ui.separator();
    foot(ui, &mut open.on_not_now, offer, state)
}

/// The changes, up to `height` high, when there are any.
fn list(ui: &mut egui::Ui, open: &mut Open, height: f32) {
    if !open.changes.is_empty() {
        ui.separator();
        open.changes.show(ui, height);
    }
}

/// The line at the foot of the dialog: Install or the release page, and Not now. While the
/// download runs, Stop.
fn foot(
    ui: &mut egui::Ui,
    on_not_now: &mut dialog::OnBack,
    offer: &Offer,
    state: State<'_>,
) -> Option<Click> {
    let mut clicked = None;
    if state.is_running() {
        // Not now is gone, so Install gets the keyboard after a failure.
        *on_not_now = dialog::OnBack::No;
    }
    // One line high. By itself, it would take all the height that's left.
    let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    let from_right = egui::Layout::right_to_left(egui::Align::Center);
    ui.allocate_ui_with_layout(line, from_right, |ui| {
        // As high as a button, also while there's none.
        let text = ui.text_style_height(&egui::TextStyle::Button);
        ui.set_min_height(line.y.max(text + 2.0 * ui.spacing().button_padding.y));
        let nothing_focused = ui.ctx().memory(egui::Memory::focused).is_none();
        match state {
            State::Running { stopping, .. } => {
                let text = if stopping { STOPPING } else { STOP };
                let (stop, stopped) = dialog::stop_button(ui, !stopping, text);
                if stopped {
                    clicked = Some(Click::Stop);
                }
                // A focus the user moved elsewhere stays.
                if nothing_focused {
                    stop.request_focus();
                }
                return;
            }
            // The file going in place can't be stopped, and it's soon done.
            State::Replacing => return,
            State::Idle | State::Failed(_) | State::Done => {}
        }
        let finish = match offer {
            Offer::Install(_) => Some((INSTALL, Click::Install)),
            Offer::ReleasePage => Some((OPEN_PAGE, Click::OpenPage)),
            Offer::MoveToApplications => None,
        };
        let finish = finish.map(|(text, click)| {
            let button = ui.add(look::finish_button(text));
            if dialog::is_single_click(&button) {
                clicked = Some(click);
            }
            button
        });
        let not_now = ui.button(NOT_NOW);
        if not_now.clicked() {
            clicked = Some(Click::NotNow);
        }
        match &finish {
            // Install is never off, so it never waits.
            Some(finish) => dialog::focus_finish(ui, on_not_now, true, (finish, &not_now)),
            None if nothing_focused => not_now.request_focus(),
            None => {}
        }
    });
    clicked
}

enum Click {
    Install,
    OpenPage,
    NotNow,
    Stop,
}

/// `bytes` in megabytes, with one decimal.
fn megabytes(bytes: u64) -> String {
    format!("{:.1} MB", bytes as f64 / MB as f64)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use cerno_update::changes::Changes;
    use egui_kittest::Harness;
    use egui_kittest::kittest::{NodeT, Queryable};

    use super::*;
    use crate::installing::Installer;

    struct Shown {
        dialog: UpdateDialog,
        offer: Offer,
        state: Owned,
        asked: Vec<Asked>,
        opened: Vec<String>,
    }

    /// A `State` that the test can hold.
    enum Owned {
        Idle,
        Running(u64, u64, bool),
        Replacing,
        Failed(String),
        Done,
    }

    impl Owned {
        fn state(&self) -> State<'_> {
            match self {
                Owned::Idle => State::Idle,
                Owned::Running(arrived, size, stopping) => State::Running {
                    arrived: *arrived,
                    size: *size,
                    stopping: *stopping,
                },
                Owned::Replacing => State::Replacing,
                Owned::Failed(why) => State::Failed(why),
                Owned::Done => State::Done,
            }
        }
    }

    fn release(version: &str, changes: &str) -> Release {
        Release {
            version: Version::parse(version).unwrap(),
            page: format!("https://example.com/v{version}"),
            changes: changes.into(),
            files: Vec::new(),
        }
    }

    fn changes(version: &str, text: &str) -> Changes {
        Changes {
            version: Version::parse(version).unwrap(),
            text: text.into(),
        }
    }

    fn install() -> Offer {
        let installer: Installer = Arc::new(|_, _, _| Ok(()));
        Offer::Install(installer)
    }

    fn shown(offer: Offer, state: Owned) -> Harness<'static, Shown> {
        shown_for(release("99.0.0", "").into(), offer, state)
    }

    fn shown_for(newer: Newer, offer: Offer, state: Owned) -> Harness<'static, Shown> {
        let mut dialog = UpdateDialog::default();
        dialog.open(newer);
        let mut looks = false;
        let mut harness = Harness::builder().with_size([700.0, 500.0]).build_ui_state(
            move |ui, shown: &mut Shown| {
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                let ctx = ui.ctx().clone();
                let asked = shown.dialog.show(&ctx, &shown.offer, shown.state.state());
                shown.asked.extend(asked);
                ctx.output(|output| {
                    for command in &output.commands {
                        if let egui::OutputCommand::OpenUrl(open) = command {
                            shown.opened.push(open.url.clone());
                        }
                    }
                });
            },
            Shown {
                dialog,
                offer,
                state,
                asked: Vec::new(),
                opened: Vec::new(),
            },
        );
        harness.run_ok();
        harness
    }

    fn click(harness: &mut Harness<'_, Shown>, label: &str) {
        harness.get_by_label(label).click();
        harness.run_ok();
    }

    #[test]
    fn the_dialog_names_the_version_and_links_to_its_page() {
        let mut harness = shown(install(), Owned::Idle);
        harness.get_by_label("Cerno 99.0.0 is out");
        harness.get_by_label(&format!("You have Cerno {}.", Version::current()));
        click(&mut harness, RELEASE_PAGE);
        assert_eq!(harness.state().opened, ["https://example.com/v99.0.0"]);
        // This release lists no change.
        assert!(harness.query_by_label("99.0.0").is_none());
    }

    #[test]
    fn the_dialog_lists_the_changes_of_each_version_newest_first() {
        let newer = Newer {
            release: release(
                "99.0.0",
                "### Added\n\n- A [link](https://example.com).\n\nText.",
            ),
            between: vec![
                changes("98.1.0", ""),
                changes("98.0.0", "- An older change."),
            ],
            whole: true,
        };
        let harness = shown_for(newer, install(), Owned::Idle);
        let tops = [
            "99.0.0",
            "Added",
            "A [link](https://example.com).",
            "Text.",
            "98.0.0",
            "An older change.",
            INSTALL,
        ]
        .map(|label| harness.get_by_label(label).rect().top());
        assert!(tops.is_sorted_by(|a, b| a < b), "{tops:?}");
        assert!(harness.query_by_label("98.1.0").is_none());
        assert!(harness.query_by_label(NOT_WHOLE).is_none());
    }

    #[test]
    fn a_list_that_may_miss_changes_says_so_and_links_to_the_changelog() {
        for changes in ["- A change.", ""] {
            let newer = release("99.0.0", changes).into();
            let mut harness = shown_for(newer, install(), Owned::Idle);
            harness.get_by_label(NOT_WHOLE);
            click(&mut harness, CHANGELOG_LINK);
            assert_eq!(harness.state().opened, [CHANGELOG_PAGE]);
        }
    }

    #[test]
    fn the_list_starts_at_its_top_each_time_the_dialog_opens() {
        let long = format!("- First.\n{}", "- Another.\n".repeat(150));
        let newer = Newer::from(release("99.0.0", &long));
        let mut harness = shown_for(newer.clone(), install(), Owned::Idle);
        let top = |harness: &Harness<'_, Shown>| harness.get_by_label("First.").rect().top();
        let first = top(&harness);
        harness.key_press(egui::Key::End);
        harness.run_ok();
        assert!(top(&harness) < first);
        click(&mut harness, NOT_NOW);
        harness.state_mut().dialog.open(newer);
        harness.run_ok();
        assert_eq!(top(&harness), first);
    }

    #[test]
    fn a_long_list_scrolls_and_the_buttons_stay_in_view() {
        let long = format!("- First.\n{}- Last.", "- Another.\n".repeat(150));
        let newer = Newer {
            release: release("99.0.0", &long),
            between: vec![changes("98.0.0", &"x".repeat(16_000))],
            whole: true,
        };
        for size in [[700.0, 500.0], [300.0, 260.0]] {
            let mut harness = shown_for(newer.clone(), install(), Owned::Idle);
            harness.set_size(size.into());
            harness.run_ok();
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
            let top = |harness: &Harness<'_, Shown>| harness.get_by_label("First.").rect().top();
            let first = top(&harness);
            harness.key_press(egui::Key::PageDown);
            harness.run_ok();
            assert!(top(&harness) < first, "Page Down scrolls");
            harness.key_press(egui::Key::End);
            harness.run_ok();
            let at_end = top(&harness);
            harness.key_press(egui::Key::End);
            harness.run_ok();
            assert_eq!(top(&harness), at_end, "End goes all the way");
            for button in [INSTALL, NOT_NOW] {
                let rect = harness.get_by_label(button).rect();
                assert!(window.contains_rect(rect), "{size:?}: {button} {rect:?}");
            }
            harness.key_press(egui::Key::Home);
            harness.run_ok();
            assert_eq!(top(&harness), first);
            click(&mut harness, INSTALL);
            assert_eq!(harness.state().asked, [Asked::Install]);
        }
    }

    #[test]
    fn install_asks_the_window_to_install_and_not_now_closes() {
        let mut harness = shown(install(), Owned::Idle);
        click(&mut harness, INSTALL);
        assert_eq!(harness.state().asked, [Asked::Install]);
        assert!(harness.state().dialog.is_open());
        click(&mut harness, NOT_NOW);
        assert!(!harness.state().dialog.is_open());
    }

    #[test]
    fn a_running_download_shows_its_progress_and_only_stop_ends_it() {
        let state = Owned::Running(25_000_000, 100_000_000, false);
        let mut harness = shown(install(), state);
        harness.get_by_label("Downloading 25.0 MB of 100.0 MB");
        assert!(harness.query_by_label(INSTALL).is_none());
        harness.key_press(egui::Key::Escape);
        harness.run_ok();
        assert!(harness.state().dialog.is_open());
        click(&mut harness, STOP);
        assert_eq!(harness.state().asked, [Asked::Stop]);
        harness.state_mut().state = Owned::Running(25_000_000, 100_000_000, true);
        harness.run_ok();
        assert!(
            harness
                .get_by_label(STOPPING)
                .accesskit_node()
                .is_disabled()
        );
    }

    #[test]
    fn the_download_starts_with_words_and_ends_with_the_install() {
        let mut harness = shown(install(), Owned::Running(0, 100_000_000, false));
        harness.get_by_label("Starting the download…");
        harness.state_mut().state = Owned::Replacing;
        harness.run_ok();
        harness.get_by_label(INSTALLING);
        assert!(harness.query_by_label(STOP).is_none());
        harness.key_press(egui::Key::Escape);
        harness.run_ok();
        assert!(harness.state().dialog.is_open());
    }

    #[test]
    fn a_focus_moved_off_stop_stays() {
        let mut harness = shown(install(), Owned::Running(10, 100, false));
        harness.get_by_label(RELEASE_PAGE).focus();
        harness.run_ok();
        assert!(
            harness
                .get_by_label(RELEASE_PAGE)
                .accesskit_node()
                .is_focused()
        );
    }

    #[test]
    fn a_click_in_the_dialog_leaves_the_keyboard_on_not_now() {
        let focused = |harness: &Harness<'_, Shown>, label: &str| {
            harness.get_by_label(label).accesskit_node().is_focused()
        };
        for offer in [install, || Offer::ReleasePage] {
            for right in [false, true] {
                let mut harness = shown(offer(), Owned::Idle);
                harness.get_by_label(NOT_NOW).focus();
                harness.run_ok();
                let heading = harness.get_by_label("Cerno 99.0.0 is out");
                match right {
                    true => heading.click_secondary(),
                    false => heading.click(),
                }
                harness.run_ok();
                assert!(focused(&harness, NOT_NOW), "right: {right}");
                harness.key_press(egui::Key::Enter);
                harness.run_ok();
                assert!(!harness.state().dialog.is_open());
                assert!(harness.state().asked.is_empty() && harness.state().opened.is_empty());
            }
        }
    }

    #[test]
    fn install_has_the_keyboard_after_a_failure_when_not_now_had_it_before() {
        let mut harness = shown(install(), Owned::Idle);
        harness.get_by_label(NOT_NOW).focus();
        harness.run_ok();
        for (state, label) in [
            (Owned::Running(10, 100, false), STOP),
            (Owned::Failed("the disk is full".into()), INSTALL),
        ] {
            harness.state_mut().state = state;
            harness.run_ok();
            assert!(harness.get_by_label(label).accesskit_node().is_focused());
        }
    }

    #[test]
    fn a_long_failure_scrolls_with_the_keys() {
        for changes in ["", "- A change."] {
            let newer = Newer::from(release("99.0.0", changes));
            let why = "it timed out ".repeat(40);
            let mut harness = shown_for(newer, install(), Owned::Failed(why));
            let bottom = |harness: &Harness<'_, Shown>| {
                let failure = harness.get_by_label_contains("stays as it is.");
                failure.rect().bottom()
            };
            let install = harness.get_by_label(INSTALL).rect().top();
            assert!(bottom(&harness) > install);
            harness.key_press(egui::Key::End);
            harness.run_ok();
            assert!(bottom(&harness) < install);
        }
    }

    #[test]
    fn a_failed_install_says_why_and_that_this_copy_stays() {
        let state = Owned::Failed("the download's signature doesn't match: bad".into());
        let harness = shown(install(), state);
        let text = format!(
            "The download's signature doesn't match: bad. Cerno {} stays as it is.",
            Version::current()
        );
        harness.get_by_label(&text);
        harness.get_by_label(INSTALL);
    }

    #[test]
    fn neither_the_edges_nor_the_buttons_move_as_the_install_goes_on() {
        let short = "- A change.\n- Another.";
        let long = "- Another.\n".repeat(150);
        let long_why = "can't reach GitHub: ".to_owned() + &"it timed out ".repeat(40);
        let failed = |why: &str| Owned::Failed(why.to_owned());
        for size in [[1000.0, 800.0], [720.0, 480.0]] {
            for changes in ["", "- A change.", short, &long] {
                let newer = Newer::from(release("99.0.0", changes));
                let mut harness = shown_for(newer, install(), Owned::Idle);
                harness.set_size(size.into());
                harness.run_ok();
                let places = |harness: &Harness<'_, Shown>, button: Option<&str>| {
                    let dialog = dialog::rect(&harness.ctx, "update");
                    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size.into());
                    assert!(window.contains_rect(dialog), "{dialog:?}");
                    let button = button.map(|button| harness.get_by_label(button).rect().y_range());
                    (dialog, button)
                };
                let (dialog, button) = places(&harness, Some(INSTALL));
                for (state, label) in [
                    (Owned::Running(0, 100, false), Some(STOP)),
                    (Owned::Running(10, 100, true), Some(STOPPING)),
                    (Owned::Replacing, None),
                    (failed("the disk is full"), Some(INSTALL)),
                    (
                        failed("the download's signature doesn't match: bad"),
                        Some(NOT_NOW),
                    ),
                    (failed(&long_why), Some(INSTALL)),
                    (Owned::Idle, Some(NOT_NOW)),
                ] {
                    harness.state_mut().state = state;
                    harness.run_ok();
                    let now = places(&harness, label);
                    let what = format!("{size:?}, {} long, {label:?}", changes.len());
                    assert_eq!(now, (dialog, label.and(button)), "{what}");
                }
            }
        }
    }

    #[test]
    fn the_dialog_opens_after_a_failure_as_big_as_before_it() {
        let newer = || Newer::from(release("99.0.0", &"- A change.\n".repeat(9)));
        let height = |state| {
            let harness = shown_for(newer(), install(), state);
            dialog::rect(&harness.ctx, "update")
        };
        let failed = Owned::Failed("it timed out ".repeat(20));
        assert_eq!(height(failed), height(Owned::Idle));
    }

    #[test]
    fn a_double_click_presses_only_the_button_that_was_there_first() {
        let mut harness = shown(install(), Owned::Idle);
        // Two frames of a test are half a second apart.
        (harness.ctx).options_mut(|options| options.input_options.max_double_click_delay = 2.0);
        // Stop comes in the same corner.
        let at = harness.get_by_label(INSTALL).rect().right_center() - egui::vec2(8.0, 0.0);
        let click = |harness: &mut Harness<'_, Shown>| {
            harness.hover_at(at);
            harness.drag_at(at);
            harness.drop_at(at);
            harness.step();
        };
        click(&mut harness);
        assert_eq!(harness.state().asked, [Asked::Install]);
        harness.state_mut().state = Owned::Running(0, 100, false);
        harness.step();
        assert!(harness.get_by_label(STOP).rect().contains(at));
        click(&mut harness);
        assert_eq!(harness.state().asked, [Asked::Install]);
        // Nor does one on Stop start another.
        harness.state_mut().state = Owned::Idle;
        harness.step();
        click(&mut harness);
        assert_eq!(harness.state().asked, [Asked::Install]);
    }

    #[test]
    fn a_copy_that_cant_replace_itself_opens_the_release_page() {
        let mut harness = shown(Offer::ReleasePage, Owned::Idle);
        assert!(harness.query_by_label(INSTALL).is_none());
        click(&mut harness, OPEN_PAGE);
        assert_eq!(harness.state().opened, ["https://example.com/v99.0.0"]);
        assert!(!harness.state().dialog.is_open());
    }

    #[test]
    fn a_mac_copy_outside_applications_is_asked_to_move_there() {
        let harness = shown(Offer::MoveToApplications, Owned::Idle);
        assert!(harness.query_by_label(INSTALL).is_none());
        harness.get_by_label_contains("Move Cerno to Applications");
        harness.get_by_label(NOT_NOW);
    }

    #[test]
    fn the_dialog_closes_once_the_install_is_done() {
        let mut harness = shown(install(), Owned::Idle);
        harness.state_mut().state = Owned::Done;
        harness.run_ok();
        assert!(!harness.state().dialog.is_open());
    }
}
