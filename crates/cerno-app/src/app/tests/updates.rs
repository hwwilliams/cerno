//! Checking for a new version, and installing it.

use super::*;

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
            step_until(&mut harness, "a check for updates", |_| {
                asked.load(Ordering::Relaxed) > 0
            });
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
    step_until(&mut harness, RESTART, |harness| {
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
        step_until(&mut harness, RESTART, |h| {
            h.query_by_label(RESTART).is_some()
        });
        if let Some(folder) = &folder {
            harness.state_mut().open(folder.clone());
            step_until(&mut harness, "Can't open", |h| {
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
            })?;
            let is_stopped = waits::comes(|| stop.load(Ordering::Relaxed));
            told.store(is_stopped, Ordering::Relaxed);
            Err(cerno_update::Error::Stopped)
        });
        let mut harness = offering_an_update(installer);
        harness.get_by_label(INSTALL).click();
        step_until(&mut harness, STOP, |harness| {
            harness.query_by_label(STOP).is_some()
        });
        if close {
            drop(harness);
        } else {
            // Away first, since a second click where Install was counts as a double click.
            harness.hover_at(egui::pos2(5.0, 5.0));
            harness.step();
            harness.get_by_label(STOP).click();
            step_until(&mut harness, INSTALL, |harness| {
                harness.query_by_label(INSTALL).is_some()
            });
        }
        waits::until_true(&format!("Stop at the download ({close})"), || {
            heard.load(Ordering::Relaxed)
        });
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
                step_until(&mut harness, "the failed update", |h| {
                    matches!(h.state().installing.state(), State::Failed(_))
                });
            }
            assert!(harness.state().update_dialog.is_open());
            ask_for(&mut harness, path, dropped);
            step_until(&mut harness, &format!("{:?} open", tmp.path()), |h| {
                is_open_on(h, tmp.path())
            });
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
                told.recv_timeout(waits::PATIENCE).unwrap();
            };
            progress(Step::Arrived {
                arrived: 1,
                size: 10,
            })?;
            next();
            assert!(!stop.load(std::sync::atomic::Ordering::Relaxed));
            progress(Step::Replacing)?;
            next();
            Ok(())
        });
        let mut harness = offering_an_update(installer);
        let restart = harness.state().restart.clone();
        harness.get_by_label(crate::update_dialog::INSTALL).click();
        step_until(&mut harness, crate::update_dialog::STOP, |h| {
            h.query_by_label(crate::update_dialog::STOP).is_some()
        });
        ask_for(&mut harness, first.path(), dropped);
        step_until(&mut harness, &format!("{:?} open", first.path()), |h| {
            is_open_on(h, first.path())
        });
        harness.step();
        harness.get_by_label(crate::update_dialog::STOP);

        tell.send(()).unwrap();
        step_until(&mut harness, "the file going in place", |h| {
            h.state().installing.state() == State::Replacing
        });
        ask_for(&mut harness, second.path(), dropped);
        step_until(&mut harness, &format!("{:?} open", second.path()), |h| {
            is_open_on(h, second.path())
        });
        harness.step();
        assert!(harness.state().update_dialog.is_open());

        tell.send(()).unwrap();
        step_until(&mut harness, RESTART, |h| {
            h.query_by_label(RESTART).is_some()
        });
        assert!(!harness.state().update_dialog.is_open());
        harness.get_by_label(RESTART).click();
        step_until(&mut harness, "the word to close", |h| {
            sent(h, &egui::ViewportCommand::Close)
        });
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
    step_until(&mut harness, "Cerno is up to date.", |harness| {
        harness.query_by_label("Cerno is up to date.").is_some()
    });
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
