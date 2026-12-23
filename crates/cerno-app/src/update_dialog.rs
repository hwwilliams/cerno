//! The update dialog: the newer version, a link to its release page, and Install (D-135). The
//! "Update to …" button in the status bar opens it.

use cerno_core::settings::MB;
use cerno_update::{Release, Version};
use eframe::egui;

use crate::dialog;
use crate::installing::{Offer, State};
use crate::look;

/// The width of what's in the dialog, in a window with room for it.
const WIDTH: f32 = 460.0;

/// The button that installs the newer version.
pub const INSTALL: &str = "Install";

/// The button that closes the dialog and leaves the newer version for later.
pub const NOT_NOW: &str = "Not now";

/// The button that opens the release page, for a copy that can't replace itself.
pub const OPEN_PAGE: &str = "Open the release page";

/// What the dialog asks the window to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Install,
    Stop,
}

/// The dialog, open or closed.
#[derive(Default)]
pub struct UpdateDialog {
    open: bool,
    /// Install was off in the last frame, so Not now may have the keyboard focus in its place.
    waiting: bool,
}

impl UpdateDialog {
    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self) {
        self.open = true;
    }

    /// Draws the dialog about `release` when it's open, with what `offer` allows and the install
    /// as `state` has it. Call it after the window, so it's over that. Once the install is done,
    /// it closes, and the status bar says the rest.
    #[must_use]
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        release: &Release,
        offer: &Offer,
        state: State<'_>,
    ) -> Option<Asked> {
        if !self.open {
            return None;
        }
        if state == State::Done {
            self.open = false;
            return None;
        }
        dialog::only_new_presses(ctx);
        let room = dialog::room(ctx);
        let modal = dialog::show(ctx, "update", |ui| {
            self.contents(ui, room, release, offer, state)
        });
        let running = matches!(state, State::Running { .. });
        match modal.inner {
            Some(Click::NotNow) => self.open = false,
            Some(Click::OpenPage) => {
                ctx.open_url(egui::OpenUrl::new_tab(&release.page));
                self.open = false;
            }
            Some(Click::Install) => return Some(Asked::Install),
            Some(Click::Stop) => return Some(Asked::Stop),
            // A download that runs is stopped with Stop, so it never goes on unseen.
            None if modal.should_close() && !running => self.open = false,
            None => {}
        }
        None
    }

    fn contents(
        &mut self,
        ui: &mut egui::Ui,
        room: egui::Vec2,
        release: &Release,
        offer: &Offer,
        state: State<'_>,
    ) -> Option<Click> {
        ui.set_width(room.x.min(WIDTH));
        ui.heading(format!("Cerno {} is out", release.version));
        ui.label(format!("You have Cerno {}.", Version::current()));
        ui.hyperlink_to(format!("What's new in {}", release.version), &release.page);
        ui.add_space(8.0);
        match offer {
            Offer::Install(_) => {}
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
        match state {
            State::Running { arrived, size } => {
                let share = arrived as f32 / size.max(1) as f32;
                let text = format!("Downloading {} of {}", megabytes(arrived), megabytes(size));
                ui.add(egui::ProgressBar::new(share.min(1.0)).text(text));
            }
            State::Failed(why) => {
                let text = format!(
                    "{}. Cerno {} stays as it is.",
                    look::sentence(why),
                    Version::current()
                );
                look::Warning::new(ui, &text, ui.available_width()).show(ui);
            }
            State::Idle | State::Done => {}
        }
        ui.separator();
        self.foot(ui, offer, state)
    }

    /// The line at the foot of the dialog: Install or the release page, and Not now. While the
    /// download runs, Stop.
    fn foot(&mut self, ui: &mut egui::Ui, offer: &Offer, state: State<'_>) -> Option<Click> {
        let mut clicked = None;
        // One line high. By itself, it would take all the height that's left.
        let line = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        let from_right = egui::Layout::right_to_left(egui::Align::Center);
        ui.allocate_ui_with_layout(line, from_right, |ui| {
            if matches!(state, State::Running { .. }) {
                let stop = ui.button("Stop");
                if stop.clicked() {
                    clicked = Some(Click::Stop);
                }
                stop.request_focus();
                return;
            }
            let finish = match offer {
                Offer::Install(_) => Some((INSTALL, Click::Install)),
                Offer::ReleasePage => Some((OPEN_PAGE, Click::OpenPage)),
                Offer::MoveToApplications => None,
            };
            let finish = finish.map(|(text, click)| {
                let button = ui.add(look::finish_button(text));
                if button.clicked() {
                    clicked = Some(click);
                }
                button
            });
            let not_now = ui.button(NOT_NOW);
            if not_now.clicked() {
                clicked = Some(Click::NotNow);
            }
            match &finish {
                Some(finish) => {
                    dialog::focus_finish(ui, &mut self.waiting, true, (finish, &not_now));
                }
                None if ui.ctx().memory(egui::Memory::focused).is_none() => {
                    not_now.request_focus();
                }
                None => {}
            }
        });
        clicked
    }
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

    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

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
        Running(u64, u64),
        Failed(String),
        Done,
    }

    impl Owned {
        fn state(&self) -> State<'_> {
            match self {
                Owned::Idle => State::Idle,
                Owned::Running(arrived, size) => State::Running {
                    arrived: *arrived,
                    size: *size,
                },
                Owned::Failed(why) => State::Failed(why),
                Owned::Done => State::Done,
            }
        }
    }

    fn release() -> Release {
        Release {
            version: Version::parse("99.0.0").unwrap(),
            page: "https://example.com/v99.0.0".into(),
            notes: String::new(),
            files: Vec::new(),
        }
    }

    fn install() -> Offer {
        let installer: Installer = Arc::new(|_, _, _| Ok(()));
        Offer::Install(installer)
    }

    fn shown(offer: Offer, state: Owned) -> Harness<'static, Shown> {
        let mut dialog = UpdateDialog::default();
        dialog.open();
        let release = release();
        let mut looks = false;
        let mut harness = Harness::builder().with_size([700.0, 500.0]).build_ui_state(
            move |ui, shown: &mut Shown| {
                if !std::mem::replace(&mut looks, true) {
                    look::apply(ui.ctx());
                    return;
                }
                let ctx = ui.ctx().clone();
                let asked = shown
                    .dialog
                    .show(&ctx, &release, &shown.offer, shown.state.state());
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
        let harness = shown(install(), Owned::Idle);
        harness.get_by_label("Cerno 99.0.0 is out");
        harness.get_by_label(&format!("You have Cerno {}.", Version::current()));
        harness.get_by_label("What's new in 99.0.0");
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
        let state = Owned::Running(25_000_000, 100_000_000);
        let mut harness = shown(install(), state);
        harness.get_by_label("Downloading 25.0 MB of 100.0 MB");
        assert!(harness.query_by_label(INSTALL).is_none());
        harness.key_press(egui::Key::Escape);
        harness.run_ok();
        assert!(harness.state().dialog.is_open());
        click(&mut harness, "Stop");
        assert_eq!(harness.state().asked, [Asked::Stop]);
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
