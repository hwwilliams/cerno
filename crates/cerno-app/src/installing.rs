//! The window's side of installing a newer version: what this copy of Cerno can offer, and the
//! download and install on a thread of their own (D-135). The steps themselves are in the
//! cerno-update crate.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::{fs, io};

use cerno_update::signature::RELEASE_KEY;
use cerno_update::{Client, Error, Place, Release, System};
use eframe::egui;

use crate::task::Task;

/// Downloads `release`'s file for this system, checks its signature and puts it in place of this
/// copy. It stops when the flag is set, until the file starts going in place. It tells each step.
pub type Installer =
    Arc<dyn Fn(&Release, &AtomicBool, &mut Tell) -> Result<(), Error> + Send + Sync>;

/// Takes a step of an install. Once Stop has come, it gives `Error::Stopped` for `Step::Saving` and
/// `Step::Replacing`. The file must not be made or go in place then.
pub type Tell<'a> = dyn FnMut(Step) -> Result<(), Error> + 'a;

/// A step of an install, as the installer tells it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// The download goes to this file, which closing the window deletes. Told before the file is
    /// made.
    Saving(PathBuf),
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
        progress(Step::Saving(to.clone()))?;
        let size = download.file.size;
        progress(Step::Arrived { arrived: 0, size })?;
        // `fetch` looks at `stop` itself.
        let arrived = |arrived| {
            let _ = progress(Step::Arrived { arrived, size });
        };
        cerno_update::fetch(&Client::new(), download, &to, RELEASE_KEY, stop, arrived)?;
        progress(Step::Replacing).inspect_err(|_| {
            let _ = fs::remove_file(&to);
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
    /// How far it is. Stop is set, and it takes a step, only while this is locked, so whichever
    /// comes first keeps the other out.
    progress: Arc<Mutex<Progress>>,
}

/// How far an install is, by the steps it has told.
#[derive(Default)]
struct Progress {
    /// Where the download goes, once it's told.
    file: Option<PathBuf>,
    /// The bytes of the download that have arrived.
    arrived: u64,
    /// The size of the file to download.
    size: u64,
    /// Whether the file is going in place.
    replacing: bool,
}

impl Running {
    /// Asks the install to stop, unless the file is going in place. Gives whether it is.
    fn stop(&self) -> bool {
        let progress = lock(&self.progress);
        if !progress.replacing {
            self.stop.store(true, Ordering::Relaxed);
        }
        progress.replacing
    }
}

fn lock(progress: &Mutex<Progress>) -> MutexGuard<'_, Progress> {
    progress.lock().unwrap_or_else(|e| e.into_inner())
}

impl Installing {
    /// Starts installing `release` with `installer`, unless an install is running or done.
    pub fn start(&mut self, window: &egui::Context, installer: &Installer, release: &Release) {
        if matches!(self.phase, Phase::Running(_)) || self.is_done() {
            return;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let progress = Arc::new(Mutex::new(Progress::default()));
        let task = {
            let (installer, release) = (installer.clone(), release.clone());
            let (stop, progress, ctx) = (stop.clone(), progress.clone(), window.clone());
            // A download stalled on the network may take a minute to give up, so closing the
            // window doesn't wait for one.
            Task::start_detached(window, "update", move || {
                installer(&release, &stop, &mut |step| {
                    let mut progress = lock(&progress);
                    let stopped = stop.load(Ordering::Relaxed);
                    match step {
                        Step::Saving(_) | Step::Replacing if stopped => return Err(Error::Stopped),
                        Step::Saving(file) => progress.file = Some(file),
                        Step::Arrived { arrived, size } => {
                            (progress.arrived, progress.size) = (arrived, size);
                        }
                        Step::Replacing => progress.replacing = true,
                    }
                    ctx.request_repaint();
                    Ok(())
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
            running.stop();
        }
    }

    /// Stops the install as the window closes. A file being put in place is waited for, so it's
    /// never left half replaced. A download is left to end by itself, and its file is deleted
    /// here. Cerno may end before a stalled download can delete it.
    pub fn finish(&mut self) {
        let Phase::Running(running) = &mut self.phase else {
            return;
        };
        if running.stop() {
            running.task.wait();
        } else if let Some(file) = &lock(&running.progress).file {
            // It may not be made yet, which is fine.
            let _ = fs::remove_file(file);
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
            Phase::Running(running) => {
                let progress = lock(&running.progress);
                if progress.replacing {
                    State::Replacing
                } else {
                    State::Running {
                        arrived: progress.arrived,
                        size: progress.size,
                        stopping: running.stop.load(Ordering::Relaxed),
                    }
                }
            }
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
    use std::sync::atomic::AtomicU64;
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
        crate::waits::until_true("the end of the install", || {
            installing.poll();
            !matches!(installing.phase, Phase::Running(_))
        });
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
            crate::waits::comes(|| stop.load(Ordering::Relaxed));
            Err(Error::Stopped)
        });
        let mut installing = Installing::default();
        installing.start(&egui::Context::default(), &installer, &release());
        wait.recv_timeout(crate::waits::PATIENCE).unwrap();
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
            #[expect(clippy::disallowed_methods, reason = "it stands in for slow work")]
            std::thread::sleep(Duration::from_millis(100));
            done.store(true, Ordering::Relaxed);
            Ok(())
        });
        let mut installing = Installing::default();
        installing.start(&ctx, &installer, &release());
        crate::waits::until_true("the file going in place", || {
            installing.state() == State::Replacing
        });
        installing.finish();
        assert!(placed.load(Ordering::Relaxed));

        // A download that never hears Stop, as on a stalled network.
        let stalled: Installer = Arc::new(|_, _, _| {
            #[expect(clippy::disallowed_methods, reason = "it stands in for slow work")]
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
    fn closing_deletes_the_file_of_a_stalled_download() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join(".Cerno-update-1.AppImage");
        let (made, wait) = mpsc::channel();
        // Holds the download until the test ends, as a stalled network does.
        let (ends, ended) = mpsc::channel::<()>();
        let ended = Mutex::new(ended);
        let installer: Installer = {
            let file = file.clone();
            Arc::new(move |_, _, progress| {
                progress(Step::Saving(file.clone()))?;
                std::fs::write(&file, b"part of it").unwrap();
                let _ = made.send(());
                let _ = ended.lock().unwrap().recv_timeout(crate::waits::PATIENCE);
                Err(Error::Stopped)
            })
        };
        let mut installing = Installing::default();
        installing.start(&egui::Context::default(), &installer, &release());
        wait.recv_timeout(crate::waits::PATIENCE).unwrap();
        installing.finish();
        assert!(!file.exists());
        drop(ends);
    }

    #[test]
    fn a_download_stopped_before_its_file_is_made_doesnt_make_it() {
        for close in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let file = tmp.path().join(".Cerno-update-1.AppImage");
            let (go, waits) = mpsc::channel::<()>();
            let waits = Mutex::new(waits);
            let (ended, end) = mpsc::channel();
            let installer: Installer = {
                let file = file.clone();
                Arc::new(move |_, _, progress| {
                    let waits = waits.lock().unwrap();
                    waits.recv_timeout(crate::waits::PATIENCE).unwrap();
                    let result = progress(Step::Saving(file.clone()));
                    if result.is_ok() {
                        std::fs::write(&file, b"part of it").unwrap();
                    }
                    let _ = ended.send(());
                    result
                })
            };
            let mut installing = Installing::default();
            installing.start(&egui::Context::default(), &installer, &release());
            if close {
                installing.finish();
            } else {
                installing.stop();
            }
            go.send(()).unwrap();
            end.recv_timeout(crate::waits::PATIENCE).unwrap();
            assert!(!file.exists(), "closing: {close}");
        }
    }

    #[test]
    fn the_download_tells_where_it_goes_before_it_starts() {
        let tmp = tempfile::tempdir().unwrap();
        let place = Place::AppImage(tmp.path().join("Cerno.AppImage"));
        let mut told = Vec::new();
        // Stop is set already, so nothing is asked of the network.
        let result = installer(place.clone())(&release(), &AtomicBool::new(true), &mut |step| {
            told.push(step);
            Ok(())
        });
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
        assert_eq!(
            told.first(),
            place.download_path().map(Step::Saving).as_ref()
        );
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
                last_checks.recv_timeout(crate::waits::PATIENCE).unwrap();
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
}
