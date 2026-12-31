//! Crash reports, and the messages at a start.

use super::*;

use std::os::unix::process::ExitStatusExt;
use std::process::{Command, ExitStatus};
use std::sync::OnceLock;

/// Set in a child copy of the test binary, to the temp folder it works in.
const CRASH_CHILD: &str = "CERNO_APP_CRASH_TEST";

/// Runs the test `name` in this module alone, in a child copy of the test binary, with `folder`
/// as its temp folder, so its panic hook reaches no other test. Gives how it ended and
/// what it wrote to standard error. It starts in the root folder, and fails after three times the shared limit.
fn crash_child(name: &str, folder: &Path) -> (ExitStatus, String) {
    let (out, err) = (folder.join(".stdout"), folder.join(".stderr"));
    let test = format!("app::tests::crashes::{name}");
    let mut child = Command::new(std::env::current_exe().unwrap())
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
    // Longer than the child's waits for its scan and its report, so it can say itself what never came.
    let until = Instant::now() + 3 * waits::PATIENCE;
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > until {
            let _ = child.kill();
            let _ = child.wait();
            let stderr = fs::read_to_string(&err).unwrap_or_default();
            panic!("{name} never ended:\n{stderr}");
        }
        #[expect(
            clippy::disallowed_methods,
            reason = "a child that never ends has to be stopped, which the shared wait can't do"
        )]
        std::thread::sleep(Duration::from_millis(20));
    };
    let stdout = fs::read_to_string(&out).unwrap();
    assert!(stdout.contains("running 1 test"), "{stdout}");
    (status, fs::read_to_string(&err).unwrap())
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
        waits::until(&mut harness, "the whole report", |_| written());
        // The window goes on, and then closes normally.
        harness.run();
        eframe::App::on_exit(harness.state_mut());
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (status, stderr) = crash_child(name, tmp.path());
    assert!(status.success(), "{stderr}");
    let (text, ending) = crash_left(&tmp.path().join("crashes"));
    assert!(text.contains("\nError: set off on purpose in a thumbnail by a test\n"));
    assert!(text.contains("\nThread: thumbnails "), "{text}");
    assert!(!text.contains(tmp.path().to_str().unwrap()), "{text}");
    assert!(matches!(ending, Ending::HitError(_)), "{ending:?}");
    let report = ending.report().unwrap().to_path_buf();

    // The next start.
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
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
    let picked = asked.recv_timeout(waits::PATIENCE).unwrap();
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
fn a_panic_in_the_window_counts_as_closing_on_an_error() {
    let name = "a_panic_in_the_window_counts_as_closing_on_an_error";
    if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
        let mut harness = crashing_window(&folder);
        harness.state_mut().settings.pick_folder =
            Box::new(|_| panic!("set off on purpose in the window by a test"));
        harness.run();
        harness.get_by_label(OPEN_FOLDER).click();
        harness.step();
        unreachable!("the frame panics");
    }
    let tmp = tempfile::tempdir().unwrap();
    let (status, stderr) = crash_child(name, tmp.path());
    assert!(!status.success());
    assert!(
        stderr.contains("set off on purpose in the window"),
        "{stderr}"
    );
    let (text, ending) = crash_left(&tmp.path().join("crashes"));
    assert!(text.contains("\nError: set off on purpose in the window by a test\n"));
    assert!(matches!(ending, Ending::ClosedOnError(_)), "{ending:?}");
}

/// With 200 photos, the signal arrives while most of the marks still wait to be written.
#[test]
fn a_signal_to_quit_lets_the_marks_be_written_first() {
    let name = "a_signal_to_quit_lets_the_marks_be_written_first";
    let photos = |folder: &Path| {
        let names: Vec<String> = (0..200).map(|n| n.to_string()).collect();
        crate::marks::tests::rows(
            folder,
            &names.iter().map(String::as_str).collect::<Vec<_>>(),
        )
    };
    if let Some(folder) = std::env::var_os(CRASH_CHILD).map(PathBuf::from) {
        let marker = Marker::begin(&folder.join("crashes")).unwrap();
        let mut app = App::new(&egui::Context::default(), None, None);
        let unwritten = Arc::new(OnceLock::from(app.unwritten()));
        crate::quit::finish_on_signals(Some(Arc::new(marker)), unwritten);
        for row in photos(&folder) {
            app.marks.set(&row, Some(Mark::Delete));
        }
        let id = std::process::id().to_string();
        assert!(Command::new("kill").arg(id).status().unwrap().success());
        // The signal ends the process.
        loop {
            std::thread::park();
        }
    }
    let tmp = tempfile::tempdir().unwrap();
    let (status, stderr) = crash_child(name, tmp.path());
    // 15 is SIGTERM.
    assert_eq!(status.signal(), Some(15), "{stderr}");
    assert_eq!(
        cerno_core::crash::last_ending(&tmp.path().join("crashes")),
        None
    );
    let unmarked = photos(tmp.path())
        .iter()
        .filter(|row| cerno_core::read_mark(&row.photo).unwrap() != Some(Mark::Delete))
        .count();
    assert_eq!(unmarked, 0);
}

#[test]
fn messages_go_above_the_crash_warning_until_it_closes() {
    let ending = Ending::HitError(PathBuf::from("crash.txt"));
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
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
    let mut app = App::new(&egui::Context::default(), None, None).with_crashes(Some(ending), None);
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
