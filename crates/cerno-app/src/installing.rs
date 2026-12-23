//! The window's side of installing a newer version: what this copy of Cerno can offer, and the
//! download and install on a thread of their own (D-135). The steps themselves are in the
//! cerno-update crate.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use cerno_update::{Client, Error, Place, Release, System};
use eframe::egui;

use crate::task::Task;

/// The public half of the key the Release workflow signs each file with (D-135). None until the
/// builds are signed, so until then no copy installs anything and each is offered the release page.
pub const PUBLIC_KEY: Option<&str> = None;

/// Downloads `release`'s file for this system, checks its signature and puts it in place of this
/// copy. It stops when the flag is set, and tells the bytes that have arrived so far, with the
/// file's size.
pub type Installer =
    Arc<dyn Fn(&Release, &AtomicBool, &mut dyn FnMut(u64, u64)) -> Result<(), Error> + Send + Sync>;

/// What the update dialog offers this copy of Cerno.
#[derive(Clone)]
pub enum Offer {
    /// Install, which replaces this copy with the new version.
    Install(Installer),
    /// Cerno.app runs from somewhere it can't write to, such as the `.dmg`. It has to be moved to
    /// Applications first.
    MoveToApplications,
    /// This copy can't replace itself, so the release page is offered in place of Install.
    ReleasePage,
}

impl Offer {
    /// What the copy at `place` can offer, with `key` to check downloads against.
    pub fn at(place: &Place, key: Option<&'static str>) -> Offer {
        match (place, key) {
            (Place::AppImage(_) | Place::App(_), Some(key)) => {
                Offer::Install(installer(place.clone(), key))
            }
            (Place::MoveToApplications, Some(_)) => Offer::MoveToApplications,
            _ => Offer::ReleasePage,
        }
    }
}

/// The installer for the copy at `place`, which checks downloads against `key`.
fn installer(place: Place, key: &'static str) -> Installer {
    Arc::new(move |release, stop, progress| {
        let system = System::current().ok_or_else(|| cant_replace("no Cerno is built for it"))?;
        let download = release.download_for(system).ok_or_else(|| {
            let name = system.file_name(release.version);
            Error::Answer(format!("the release has no {name} with its signature"))
        })?;
        let to = place
            .download_path()
            .ok_or_else(|| cant_replace("this copy can't replace itself"))?;
        place.remove_leftovers();
        let size = download.file.size;
        let progress = |arrived| progress(arrived, size);
        cerno_update::fetch(&Client::new(), download, &to, key, stop, progress)?;
        place.replace_with(&to)
    })
}

fn cant_replace(why: &str) -> Error {
    Error::Write(io::Error::other(why))
}

/// Where the window leaves word that it closed to restart, and on which folder, for `main` to
/// start the new version once the window is gone.
#[derive(Clone, Default)]
pub struct Restart(Arc<Mutex<Option<Option<PathBuf>>>>);

impl Restart {
    /// Asks for a restart on `folder`, or on the folder open last when there's none.
    pub fn ask(&self, folder: Option<PathBuf>) {
        *self.0.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder);
    }

    /// The folder to restart on, when a restart was asked for.
    pub fn take(&self) -> Option<Option<PathBuf>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
}

/// How the install stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State<'a> {
    /// Not started, or stopped.
    Idle,
    /// Downloading: the bytes that have arrived, and the file's size.
    Running { arrived: u64, size: u64 },
    /// It failed, and why. The running copy is as it was.
    Failed(&'a str),
    /// The new version is in place, and runs once Cerno restarts.
    Done,
}

/// The install, running or ended.
#[derive(Default)]
pub struct Installing {
    phase: Phase,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    Running(Running),
    /// It ended, and why it failed when it did.
    Ended(Result<(), String>),
}

struct Running {
    /// Waited for as the window closes, once told to stop, so a file is never left half replaced.
    task: Task<Result<(), Error>>,
    stop: Arc<AtomicBool>,
    /// The bytes that have arrived, and the file's size.
    progress: Arc<[AtomicU64; 2]>,
}

/// How many bytes arrive between two repaints of the progress, at most: a tenth of the "MB" shown.
const REPAINT_EVERY: u64 = 100_000;

impl Installing {
    /// Starts installing `release` with `installer`, unless an install is running or done.
    pub fn start(&mut self, window: &egui::Context, installer: &Installer, release: &Release) {
        if matches!(self.phase, Phase::Running(_)) || self.is_done() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
        let task = {
            let (installer, release) = (installer.clone(), release.clone());
            let (stop, shown, ctx) = (stop.clone(), progress.clone(), window.clone());
            Task::start(window, "update", move || {
                installer(&release, &stop, &mut |arrived, size| {
                    let before = shown[0].swap(arrived, Ordering::Relaxed);
                    shown[1].store(size, Ordering::Relaxed);
                    if before / REPAINT_EVERY != arrived / REPAINT_EVERY {
                        ctx.request_repaint();
                    }
                })
            })
        };
        self.phase = Phase::Running(Running {
            task,
            stop,
            progress,
        });
    }

    /// Asks a running install to stop. A file being put in place is finished first.
    pub fn stop(&self) {
        if let Phase::Running(running) = &self.phase {
            running.stop.store(true, Ordering::Relaxed);
        }
    }

    /// Takes in an install that has ended. Call it each frame.
    pub fn poll(&mut self) {
        let Phase::Running(running) = &mut self.phase else {
            return;
        };
        let Some(result) = running.task.poll() else {
            return;
        };
        self.phase = match result {
            Ok(Ok(())) => Phase::Ended(Ok(())),
            Ok(Err(Error::Stopped)) => Phase::Idle,
            Ok(Err(e)) => Phase::Ended(Err(e.to_string())),
            Err(_) => Phase::Ended(Err("the update stopped partway".into())),
        };
    }

    pub fn state(&self) -> State<'_> {
        match &self.phase {
            Phase::Idle => State::Idle,
            Phase::Running(running) => State::Running {
                arrived: running.progress[0].load(Ordering::Relaxed),
                size: running.progress[1].load(Ordering::Relaxed),
            },
            Phase::Ended(Ok(())) => State::Done,
            Phase::Ended(Err(why)) => State::Failed(why),
        }
    }

    /// Whether the new version is in place.
    pub fn is_done(&self) -> bool {
        matches!(self.phase, Phase::Ended(Ok(())))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    use cerno_update::{Asset, Version};

    use super::*;

    fn release() -> Release {
        let version = Version::parse("99.0.0").unwrap();
        let files = System::current().map_or_else(Vec::new, |system| {
            let name = system.file_name(version);
            let url = format!("https://example.com/{name}");
            vec![
                Asset {
                    name: format!("{name}.minisig"),
                    url: format!("{url}.minisig"),
                    size: 300,
                },
                Asset {
                    name,
                    url,
                    size: 1000,
                },
            ]
        });
        Release {
            version,
            page: "https://example.com/release".into(),
            notes: String::new(),
            files,
        }
    }

    /// Polls until the install has ended.
    fn settle(installing: &mut Installing) {
        let deadline = Instant::now() + Duration::from_secs(10);
        installing.poll();
        while matches!(installing.phase, Phase::Running(_)) {
            assert!(Instant::now() < deadline, "the install never ended");
            std::thread::sleep(Duration::from_millis(1));
            installing.poll();
        }
    }

    #[test]
    fn an_install_that_works_is_done_and_isnt_started_again() {
        let count = Arc::new(AtomicU64::new(0));
        let asked = count.clone();
        let installer: Installer = Arc::new(move |_, _, progress| {
            asked.fetch_add(1, Ordering::Relaxed);
            progress(1000, 1000);
            Ok(())
        });
        let mut installing = Installing::default();
        let ctx = egui::Context::default();
        installing.start(&ctx, &installer, &release());
        settle(&mut installing);
        assert_eq!(installing.state(), State::Done);
        installing.start(&ctx, &installer, &release());
        settle(&mut installing);
        assert_eq!(count.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_failed_install_says_why_and_can_be_tried_again() {
        let installer: Installer =
            Arc::new(|_, _, _| Err(Error::Signature("made with another key".into())));
        let mut installing = Installing::default();
        let ctx = egui::Context::default();
        installing.start(&ctx, &installer, &release());
        settle(&mut installing);
        let State::Failed(why) = installing.state() else {
            panic!("{:?}", installing.state());
        };
        assert!(why.contains("signature"), "{why}");
        installing.start(&ctx, &installer, &release());
        assert!(matches!(installing.state(), State::Running { .. }));
        settle(&mut installing);
    }

    #[test]
    fn stop_ends_the_install_and_leaves_nothing_to_say() {
        let (started, wait) = mpsc::channel();
        let installer: Installer = Arc::new(move |_, stop, progress| {
            progress(10, 1000);
            let _ = started.send(());
            let deadline = Instant::now() + Duration::from_secs(10);
            while !stop.load(Ordering::Relaxed) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(Error::Stopped)
        });
        let mut installing = Installing::default();
        installing.start(&egui::Context::default(), &installer, &release());
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        let State::Running { arrived, size } = installing.state() else {
            panic!("{:?}", installing.state());
        };
        assert_eq!((arrived, size), (10, 1000));
        installing.stop();
        settle(&mut installing);
        assert_eq!(installing.state(), State::Idle);
    }

    #[test]
    fn an_installer_that_panics_fails() {
        let installer: Installer = Arc::new(|_, _, _| panic!("on purpose"));
        let mut installing = Installing::default();
        installing.start(&egui::Context::default(), &installer, &release());
        settle(&mut installing);
        assert!(matches!(installing.state(), State::Failed(_)));
    }

    #[test]
    fn only_a_copy_that_can_replace_itself_and_has_the_key_is_offered_install() {
        let appimage = Place::AppImage("/opt/Cerno.AppImage".into());
        assert!(matches!(
            Offer::at(&appimage, Some("key")),
            Offer::Install(_)
        ));
        assert!(matches!(Offer::at(&appimage, None), Offer::ReleasePage));
        let app = Place::App("/Applications/Cerno.app".into());
        assert!(matches!(Offer::at(&app, Some("key")), Offer::Install(_)));
        assert!(matches!(
            Offer::at(&Place::MoveToApplications, Some("key")),
            Offer::MoveToApplications
        ));
        assert!(matches!(
            Offer::at(&Place::Elsewhere, Some("key")),
            Offer::ReleasePage
        ));
    }
}
