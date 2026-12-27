//! Opens a photo's file in the app the system uses for it, and shows it in the file manager
//! (D-102). It also opens the log folder (D-147). A name goes to the system as it is, never through
//! a shell.
//!
//! Paths are absolute. The system's answer may come only when the other app closes, so each call
//! runs on a thread that nothing waits for, unlike a `Task`'s.

use std::fs::{self, File};
use std::io;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui;

use crate::app::{display_name, real_path};

/// The name of the action that selects a file in the file manager (D-102).
pub const SHOW_IN_FOLDER: &str = "Show in folder";

/// What another app can do with a file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Open,
    ShowInFolder,
    /// Opens a folder in the file manager, and makes it first if it isn't there.
    OpenFolder,
}

impl Action {
    /// What didn't happen, when it fails.
    fn failure(self, file: &Path) -> String {
        let name = display_name(file);
        match self {
            Action::Open => format!("Can't open {name}"),
            Action::ShowInFolder => format!("Can't show {name} in its folder"),
            // Its name alone, such as "logs", wouldn't say where to look.
            Action::OpenFolder => format!("Can't open the folder {}", file.display()),
        }
    }

    /// Waits for the system's answer.
    fn run(self, file: &Path) -> io::Result<()> {
        match self {
            Action::Open => open(file),
            Action::ShowInFolder => show_in_folder(file),
            Action::OpenFolder => open_folder(file),
        }
    }
}

/// How long the system may take to send back what Cerno gave it.
const BACK_WITHIN: Duration = Duration::from_secs(10);

type Run = dyn Fn(Action, &Path) -> io::Result<()> + Send + Sync;

/// The files and folders given to the system to open a moment ago, and when.
type Given = Vec<(PathBuf, Instant)>;

/// What was given lately enough to come back.
fn lately(given: &Mutex<Given>) -> MutexGuard<'_, Given> {
    let mut given = given.lock().unwrap_or_else(PoisonError::into_inner);
    given.retain(|(_, at)| at.elapsed() < BACK_WITHIN);
    given
}

/// Hands files to other apps in the background.
pub struct OtherApps {
    run: Arc<Run>,
    send: mpsc::Sender<String>,
    failed: mpsc::Receiver<String>,
    given: Arc<Mutex<Given>>,
}

impl Default for OtherApps {
    fn default() -> OtherApps {
        OtherApps::with_run(Action::run)
    }
}

impl OtherApps {
    /// Calls `run` in place of the system. Tests give their own, so no other app opens.
    pub(crate) fn with_run(
        run: impl Fn(Action, &Path) -> io::Result<()> + Send + Sync + 'static,
    ) -> OtherApps {
        let (send, failed) = mpsc::channel();
        OtherApps {
            run: Arc::new(run),
            send,
            failed,
            given: Arc::default(),
        }
    }

    /// Whether `path`, which the system asks Cerno to open, is what Cerno gave the system a moment ago.
    /// Cerno is the system's default app for it then (D-176).
    pub fn gave(&self, path: &Path) -> bool {
        let mut lately = lately(&self.given);
        // One that's gone is known only by its path as written.
        let real = |path: &Path| real_path(path).unwrap_or_else(|_| path.to_path_buf());
        let path = real(path);
        let back = lately.iter().position(|(given, _)| real(given) == path);
        back.map(|back| lately.remove(back)).is_some()
    }

    /// What didn't work since the last call, and why. Call it once a frame.
    pub fn poll(&self) -> impl Iterator<Item = String> {
        self.failed.try_iter()
    }

    /// Starts `action` with `file`, and wakes the window when it fails. Nothing waits for it, so
    /// closing Cerno doesn't either.
    pub fn start(&self, ctx: &egui::Context, action: Action, file: PathBuf) {
        let opened = match action {
            Action::Open | Action::OpenFolder => file.clone(),
            // Its folder opens where no file manager can select it.
            Action::ShowInFolder => file.parent().unwrap_or(&file).to_path_buf(),
        };
        let now = (opened, Instant::now());
        {
            let mut lately = lately(&self.given);
            // Given twice, it still counts once, so that a request of the user's own isn't refused.
            lately.retain(|(given, _)| *given != now.0);
            lately.push(now.clone());
        }
        let given = self.given.clone();
        let (run, send, ctx) = (self.run.clone(), self.send.clone(), ctx.clone());
        thread::Builder::new()
            .name("other app".into())
            .spawn(move || {
                if let Err(e) = run(action, &file) {
                    // It won't come back, unless it was given again since.
                    lately(&given).retain(|given| *given != now);
                    let failure = action.failure(&file);
                    // The window gives only the file's name, which another folder may have too.
                    // It's an error, since what the user asked for failed (D-149).
                    log::error!("{failure}: {e}. Its full path is {}", file.display());
                    let _ = send.send(format!("{failure}: {e}"));
                    ctx.request_repaint();
                }
            })
            .expect("a thread for another app");
    }
}

/// The system's command that opens a file or a folder in its default app.
#[cfg(target_os = "macos")]
const OPENER: &str = "/usr/bin/open";
#[cfg(not(target_os = "macos"))]
const OPENER: &str = "xdg-open";

/// Opens `file` in the default app for its type. On some Linux desktops this waits until that app
/// closes.
fn open(file: &Path) -> io::Result<()> {
    // The system's own answer doesn't say that a file is gone, or that it can't be read.
    File::open(file)?;
    run(&mut opener(file), "no app could open it")
}

/// Opens `folder` in the default app for folders, which is the file manager. A folder that isn't
/// there is made first, as the log's folder is until its first line, or once the user deletes it.
fn open_folder(folder: &Path) -> io::Result<()> {
    fs::create_dir_all(folder)?;
    run(&mut opener(folder), "no app could open it")
}

/// Shows `file` in Finder, selected.
#[cfg(target_os = "macos")]
fn show_in_folder(file: &Path) -> io::Result<()> {
    file.metadata()?;
    run(&mut finder(file), "Finder couldn't show it")
}

/// Shows `file` in the file manager, selected. When none can select it, its folder opens in the
/// default app for folders.
#[cfg(not(target_os = "macos"))]
fn show_in_folder(file: &Path) -> io::Result<()> {
    file.metadata()?;
    show_with(file, select, |folder| {
        run(&mut opener(folder), "no app could open its folder")
    })
}

/// Shows `file` with `select`, or else its folder with `open_folder`.
#[cfg(not(target_os = "macos"))]
fn show_with(
    file: &Path,
    select: impl FnOnce(&Path) -> zbus::Result<()>,
    open_folder: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    match select(file) {
        Ok(()) => Ok(()),
        // It may still show the file, and the folder would be a second window.
        Err(e) if is_unanswered(&e) => Err(io::Error::other("the file manager didn't answer")),
        Err(_) => open_folder(file.parent().unwrap_or(file)),
    }
}

/// Whether `e` says that the file manager was asked and gave no answer. Either Cerno stopped waiting,
/// or the bus did.
#[cfg(not(target_os = "macos"))]
fn is_unanswered(e: &zbus::Error) -> bool {
    match e {
        zbus::Error::InputOutput(e) => e.kind() == io::ErrorKind::TimedOut,
        zbus::Error::MethodError(name, ..) => *name == "org.freedesktop.DBus.Error.NoReply",
        _ => false,
    }
}

fn opener(path: &Path) -> Command {
    let mut command = Command::new(OPENER);
    command.arg(path);
    command
}

#[cfg(target_os = "macos")]
fn finder(file: &Path) -> Command {
    let mut command = Command::new(OPENER);
    command.arg("-R").arg(file);
    command
}

/// Runs `command` until it ends. `failed` is the error when it ends badly.
fn run(command: &mut Command, failed: &str) -> io::Result<()> {
    let ended = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Apart from Cerno's own group, so Ctrl+C in Cerno's terminal doesn't end the other app.
        .process_group(0)
        .status()
        .map_err(|e| {
            let program = command.get_program().display();
            io::Error::new(e.kind(), format!("can't run {program}: {e}"))
        })?;
    if ended.success() {
        Ok(())
    } else {
        Err(io::Error::other(failed))
    }
}

/// Asks the file manager to show `file` selected, through the interface that Linux file managers
/// share. One that isn't running starts.
#[cfg(not(target_os = "macos"))]
fn select(file: &Path) -> zbus::Result<()> {
    const NAME: &str = "org.freedesktop.FileManager1";
    /// D-Bus's own usual limit, which zbus doesn't set.
    const LIMIT: Duration = Duration::from_secs(25);
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(LIMIT)
        .build()?;
    // The second one is an ID for a startup notification, which Cerno doesn't give.
    let files = (vec![file_uri(file)], "");
    let path = "/org/freedesktop/FileManager1";
    bus.call_method(Some(NAME), path, Some(NAME), "ShowItems", &files)?;
    Ok(())
}

/// The `file:` address of `path`. Every byte that could mean something else there is written as
/// `%` and its number.
#[cfg(not(target_os = "macos"))]
fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = "file://".to_owned();
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                uri.push(byte.into());
            }
            _ => write!(uri, "%{byte:02X}").expect("writing to a string"),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name with everything a shell or an address would read as something else.
    const ODD: &str = "/shoots/été 'a' \"b\" #1 100%20 $(x);&/写真?.RAF";

    #[test]
    fn a_failure_wakes_the_window() {
        let ctx = egui::Context::default();
        let (send, woken) = mpsc::channel();
        ctx.set_request_repaint_callback(move |_| {
            let _ = send.send(());
        });
        let apps = OtherApps::with_run(|_, _| Err(io::Error::other("why")));
        apps.start(&ctx, Action::Open, "/shoots/a.jpg".into());
        let deadline = Duration::from_secs(10);
        woken.recv_timeout(deadline).expect("the window wakes");
        let failures: Vec<_> = apps.poll().collect();
        assert_eq!(failures, ["Can't open a.jpg: why"]);
        let given = Path::new("/shoots/a.jpg");
        assert!(!apps.gave(given), "the system never got it");
    }

    #[test]
    fn each_file_given_a_moment_ago_is_known_when_it_comes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let files = ["a.jpg", "b.jpg"].map(|name| tmp.path().join(name));
        let apps = OtherApps::with_run(|_, _| Ok(()));
        for file in &files {
            fs::write(file, "").unwrap();
            apps.start(&egui::Context::default(), Action::Open, file.clone());
        }
        for file in &files {
            assert!(apps.gave(file), "{}", file.display());
            assert!(!apps.gave(file), "it came back once already");
        }
    }

    #[test]
    fn a_folder_given_twice_comes_back_once() {
        let tmp = tempfile::tempdir().unwrap();
        let apps = OtherApps::with_run(|_, _| Ok(()));
        for name in ["a.jpg", "b.jpg"] {
            let file = tmp.path().join(name);
            apps.start(&egui::Context::default(), Action::ShowInFolder, file);
        }
        assert!(apps.gave(tmp.path()));
        assert!(!apps.gave(tmp.path()), "the user asks for it now");
    }

    #[test]
    fn a_file_thats_gone_isnt_taken_for_another_one_thats_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let [given, other] = ["a.jpg", "b.jpg"].map(|name| tmp.path().join(name));
        let apps = OtherApps::with_run(|_, _| Ok(()));
        apps.start(&egui::Context::default(), Action::Open, given.clone());
        assert!(!apps.gave(&other));
        assert!(apps.gave(&given));
    }

    #[test]
    fn a_name_is_given_as_it_is() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        for name in [OsStr::new(ODD), OsStr::from_bytes(b"/a\xff.jpg")] {
            let command = opener(Path::new(name));
            assert_eq!(command.get_program(), OPENER);
            assert_eq!(command.get_args().collect::<Vec<_>>(), [name]);
            #[cfg(target_os = "macos")]
            assert_eq!(
                finder(Path::new(name)).get_args().collect::<Vec<_>>(),
                [OsStr::new("-R"), name]
            );
        }
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn the_folder_opens_only_when_no_file_manager_takes_the_file() {
        use std::sync::Arc;
        let show = |selected: zbus::Result<()>| {
            let mut opened = None;
            let shown = show_with(
                Path::new("/shoot/a.jpg"),
                |_| selected,
                |folder| {
                    opened = Some(folder.to_path_buf());
                    Ok(())
                },
            );
            (shown.map_err(|e| e.to_string()), opened)
        };
        assert_eq!(show(Ok(())), (Ok(()), None));
        let folder = Some("/shoot".into());
        assert_eq!(show(Err(zbus::Error::Unsupported)), (Ok(()), folder));
        assert_eq!(
            show(Err(refusal("org.freedesktop.DBus.Error.ServiceUnknown"))),
            (Ok(()), Some("/shoot".into()))
        );
        // One that was asked may still show it.
        let late = Arc::new(io::ErrorKind::TimedOut.into());
        for unanswered in [
            zbus::Error::InputOutput(late),
            refusal("org.freedesktop.DBus.Error.NoReply"),
        ] {
            let (shown, opened) = show(Err(unanswered));
            assert_eq!(shown.unwrap_err(), "the file manager didn't answer");
            assert_eq!(opened, None);
        }
    }

    /// The error called `name`, as an answer to a call.
    #[cfg(not(target_os = "macos"))]
    fn refusal(name: &'static str) -> zbus::Error {
        let call = zbus::Message::method_call("/", "ShowItems").unwrap();
        let call = call.build(&()).unwrap();
        let answer = zbus::Message::error(&call.header(), name).unwrap();
        answer.build(&()).unwrap().into()
    }

    #[test]
    fn a_file_that_cant_be_read_says_so() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let locked = tmp.path().join("locked.jpg");
        std::fs::write(&locked, "").unwrap();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        // Root reads anything, and then the file would open for real.
        if File::open(&locked).is_err() {
            let error = open(&locked).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        }
    }

    #[test]
    fn a_folder_that_cant_be_made_says_so_with_its_path() {
        let tmp = tempfile::tempdir().unwrap();
        // A file is in the way of the folder.
        fs::write(tmp.path().join("state"), "").unwrap();
        let logs = tmp.path().join("state/logs");
        assert!(open_folder(&logs).is_err());
        assert!(!logs.exists());
        let failure = Action::OpenFolder.failure(&logs);
        assert_eq!(failure, format!("Can't open the folder {}", logs.display()));
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn an_address_keeps_every_byte_of_the_name() {
        assert_eq!(file_uri(Path::new("/a/B-1_2.~jpg")), "file:///a/B-1_2.~jpg");
        assert_eq!(
            file_uri(Path::new(ODD)),
            "file:///shoots/%C3%A9t%C3%A9%20%27a%27%20%22b%22%20%231%20100%2520%20%24%28x%29%3B%26\
             /%E5%86%99%E7%9C%9F%3F.RAF"
        );
        // A name that isn't UTF-8.
        use std::os::unix::ffi::OsStrExt;
        let odd = std::ffi::OsStr::from_bytes(b"/a\xff.jpg");
        assert_eq!(file_uri(Path::new(odd)), "file:///a%FF.jpg");
    }

    #[test]
    fn a_file_thats_gone_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone.jpg");
        for call in [open, show_in_folder] {
            assert_eq!(call(&gone).unwrap_err().kind(), io::ErrorKind::NotFound);
        }
    }

    #[test]
    fn a_command_that_fails_gives_the_reason() {
        run(&mut Command::new("true"), "why").unwrap();
        let failed = run(&mut Command::new("false"), "why").unwrap_err();
        assert_eq!(failed.to_string(), "why");
        let missing = run(&mut Command::new("cerno-has-no-such-command"), "why");
        let missing = missing.unwrap_err().to_string();
        assert!(missing.starts_with("can't run cerno-has-no-such-command: "));
    }
}
