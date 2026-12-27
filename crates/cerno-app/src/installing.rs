//! The window's side of installing a newer version: what this copy of Cerno can offer, and the
//! download and install on a thread of their own (D-135). The steps themselves are in the
//! cerno-update crate.

use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use cerno_update::signature::RELEASE_KEY;
use cerno_update::{Client, Error, Place, Release, System};
use eframe::egui;

use crate::task::Task;

/// Downloads `release`'s file for this system, checks its signature and puts it in place of this
/// copy. It stops when the flag is set, until the file starts going in place. It tells each step.
pub type Installer =
    Arc<dyn Fn(&Release, &AtomicBool, &mut Tell) -> Result<(), Error> + Send + Sync>;

/// Takes a step of an install. It gives `Error::Stopped` for `Step::Replacing` when Stop came first, and
/// the file must not go in place then.
pub type Tell<'a> = dyn FnMut(Step) -> Result<(), Error> + 'a;

/// A step of an install, as the installer tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    /// The bytes of the download that have arrived, and the file's size.
    Arrived { arrived: u64, size: u64 },
    /// The download is checked, and the file is going in place. Stop no longer stops it.
    Replacing,
}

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
    /// What the copy at `place` can offer.
    pub fn at(place: &Place) -> Offer {
        match place {
            Place::AppImage(_) | Place::App(_) => Offer::Install(installer(place.clone())),
            Place::MoveToApplications => Offer::MoveToApplications,
            Place::Elsewhere => Offer::ReleasePage,
        }
    }
}

/// The installer for the copy at `place`, which checks downloads against the release key.
fn installer(place: Place) -> Installer {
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
        // This Cerno's own, such as one a panic left, which would block the download's new file.
        let _ = std::fs::remove_file(&to);
        let size = download.file.size;
        progress(Step::Arrived { arrived: 0, size })?;
        // `fetch` looks at `stop` itself.
        let arrived = |arrived| {
            let _ = progress(Step::Arrived { arrived, size });
        };
        cerno_update::fetch(&Client::new(), download, &to, RELEASE_KEY, stop, arrived)?;
        progress(Step::Replacing).inspect_err(|_| {
            let _ = std::fs::remove_file(&to);
        })?;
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
    /// Asks for a restart on `folder`, or without one when none is open.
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
    /// Downloading: the bytes that have arrived, the file's size, and whether Stop was pressed.
    Running {
        arrived: u64,
        size: u64,
        stopping: bool,
    },
    /// The download is checked, and the file is going in place.
    Replacing,
    /// It failed, and why. The running copy is as it was.
    Failed(&'a str),
    /// The new version is in place, and runs once Cerno restarts.
    Done,
}

impl State<'_> {
    /// Whether a download runs or the new version is going in place. The update dialog then stays
    /// open, so neither goes on unseen (D-142).
    pub fn is_running(self) -> bool {
        matches!(self, State::Running { .. } | State::Replacing)
    }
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
    /// Left to end by itself as the window closes, unless the file is going in place.
    task: Task<Result<(), Error>>,
    stop: Arc<AtomicBool>,
    /// The bytes that have arrived, and the file's size.
    progress: Arc<[AtomicU64; 2]>,
    /// Whether the file is going in place. Stop is set, and this too, only while it's locked, so
    /// whichever comes first keeps the other out.
    replacing: Arc<Mutex<bool>>,
}

impl Running {
    /// Asks the install to stop, unless the file is going in place. Gives whether it is.
    fn stop(&self) -> bool {
        let replacing = lock(&self.replacing);
        if !*replacing {
            self.stop.store(true, Ordering::Relaxed);
        }
        *replacing
    }
}

fn lock(replacing: &Mutex<bool>) -> MutexGuard<'_, bool> {
    replacing.lock().unwrap_or_else(|e| e.into_inner())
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
        let replacing = Arc::new(Mutex::new(false));
        let task = {
            let (installer, release) = (installer.clone(), release.clone());
            let (stop, shown, ctx) = (stop.clone(), progress.clone(), window.clone());
            let in_place = replacing.clone();
            // A download stalled on the network may take a minute to give up, so closing the
            // window doesn't wait for one.
            Task::start_detached(window, "update", move || {
                installer(&release, &stop, &mut |step| {
                    match step {
                        Step::Arrived { arrived, size } => {
                            let before = shown[0].swap(arrived, Ordering::Relaxed);
                            shown[1].store(size, Ordering::Relaxed);
                            if arrived == 0 || before / REPAINT_EVERY != arrived / REPAINT_EVERY {
                                ctx.request_repaint();
                            }
                        }
                        Step::Replacing => {
                            let mut replacing = lock(&in_place);
                            if stop.load(Ordering::Relaxed) {
                                return Err(Error::Stopped);
                            }
                            *replacing = true;
                            ctx.request_repaint();
                        }
                    }
                    Ok(())
                })
            })
        };
        self.phase = Phase::Running(Running {
            task,
            stop,
            progress,
            replacing,
        });
    }

    /// Asks a running install to stop. A file being put in place is finished first.
    pub fn stop(&self) {
        if let Phase::Running(running) = &self.phase {
            running.stop();
        }
    }

    /// Stops the install as the window closes. A file being put in place is waited for, so it's
    /// never left half replaced. A download is left to end by itself.
    pub fn finish(&mut self) {
        if let Phase::Running(running) = &mut self.phase
            && running.stop()
        {
            running.task.wait();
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
            Phase::Running(running) if *lock(&running.replacing) => State::Replacing,
            Phase::Running(running) => State::Running {
                arrived: running.progress[0].load(Ordering::Relaxed),
                size: running.progress[1].load(Ordering::Relaxed),
                stopping: running.stop.load(Ordering::Relaxed),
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
            changes: String::new(),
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
            progress(Step::Arrived {
                arrived: 1000,
                size: 1000,
            })?;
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
            progress(Step::Arrived {
                arrived: 10,
                size: 1000,
            })?;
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
        let state = installing.state();
        let stopping = |stopping| State::Running {
            arrived: 10,
            size: 1000,
            stopping,
        };
        assert_eq!(state, stopping(false));
        installing.stop();
        assert_eq!(installing.state(), stopping(true));
        settle(&mut installing);
        assert_eq!(installing.state(), State::Idle);
    }

    #[test]
    fn closing_waits_for_a_file_going_in_place_but_not_for_a_download() {
        let ctx = egui::Context::default();
        let placed = Arc::new(AtomicBool::new(false));
        let done = placed.clone();
        let installer: Installer = Arc::new(move |_, _, progress| {
            progress(Step::Replacing)?;
            std::thread::sleep(Duration::from_millis(100));
            done.store(true, Ordering::Relaxed);
            Ok(())
        });
        let mut installing = Installing::default();
        installing.start(&ctx, &installer, &release());
        let deadline = Instant::now() + Duration::from_secs(10);
        while installing.state() != State::Replacing {
            assert!(Instant::now() < deadline, "it never went in place");
            std::thread::sleep(Duration::from_millis(1));
        }
        installing.finish();
        assert!(placed.load(Ordering::Relaxed));

        // A download that never hears Stop, as on a stalled network.
        let stalled: Installer = Arc::new(|_, _, _| {
            std::thread::sleep(Duration::from_secs(10));
            Err(Error::Stopped)
        });
        let mut installing = Installing::default();
        installing.start(&ctx, &stalled, &release());
        let start = Instant::now();
        installing.finish();
        drop(installing);
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn stop_and_closing_just_before_the_file_goes_in_place_keep_it_out() {
        for close in [false, true] {
            let placed = Arc::new(AtomicBool::new(false));
            let done = placed.clone();
            // The download heard no Stop, and its last checks take a moment.
            let (checked, last_checks) = mpsc::channel::<()>();
            let last_checks = Mutex::new(last_checks);
            let installer: Installer = Arc::new(move |_, _, progress| {
                let last_checks = last_checks.lock().unwrap();
                last_checks.recv_timeout(Duration::from_secs(10)).unwrap();
                progress(Step::Replacing)?;
                done.store(true, Ordering::Relaxed);
                Ok(())
            });
            let mut installing = Installing::default();
            installing.start(&egui::Context::default(), &installer, &release());
            if close {
                installing.finish();
            } else {
                installing.stop();
            }
            checked.send(()).unwrap();
            settle(&mut installing);
            assert!(!placed.load(Ordering::Relaxed), "closing: {close}");
            assert_eq!(installing.state(), State::Idle);
        }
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
    fn only_a_copy_that_can_replace_itself_is_offered_install() {
        let appimage = Place::AppImage("/opt/Cerno.AppImage".into());
        assert!(matches!(Offer::at(&appimage), Offer::Install(_)));
        let app = Place::App("/Applications/Cerno.app".into());
        assert!(matches!(Offer::at(&app), Offer::Install(_)));
        assert!(matches!(
            Offer::at(&Place::MoveToApplications),
            Offer::MoveToApplications
        ));
        assert!(matches!(Offer::at(&Place::Elsewhere), Offer::ReleasePage));
    }
}
