//! The Settings dialog's cache and system info.

use super::*;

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
        waits::until(harness, what, |harness| done(harness.state()));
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
    waits::until_true("the empty cache", || {
        harness.get_by_label("Empty the cache").click();
        harness.run_ok();
        cache.get(&other).unwrap().is_none()
    });
    wait(&mut harness, "the thumbnail after emptying", &filled);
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

    harness.state_mut().other_apps = OtherApps::with_run(|_, _| Err(std::io::Error::other("why")));
    harness.get_by_label("Show logs").click();
    let message = "Can't open the folder /state/cerno/logs: why";
    waits::until(&mut harness, "the message", |harness| {
        harness.query_by_label(message).is_some()
    });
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
    let mut copied: Option<String> = None;
    waits::until(&mut harness, "the message", |harness| {
        let commands = &harness.output().platform_output.commands;
        let text = commands.iter().find_map(|command| match command {
            egui::OutputCommand::CopyText(text) => Some(text.clone()),
            _ => None,
        });
        copied = copied.take().or(text);
        harness.query_by_label("Copied the system info.").is_some()
    });
    let copied = copied.expect("nothing was copied");
    assert_eq!(copied, details.text());
    assert!(copied.starts_with("Cerno ") && copied.contains(", commit 1a2b3c4d5e6f\n"));
    // Counted at the copy, and shared with the crash reports and the log.
    assert!(copied.ends_with(" MB of 300 MB"), "{copied}");
    let folder = tmp.path().to_string_lossy();
    assert!(!copied.contains(folder.as_ref()), "{copied}");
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
        waits::until(&mut harness, "the list of photos", |harness| {
            harness.state().rows.len() == 2
        });
        harness.key_press(egui::Key::Comma);
        harness.run_ok();
        harness.get_by_label("Browse…").click();
        harness.run_ok();
        // Emptying waits for the first count.
        waits::until(&mut harness, &format!("{button} turned on"), |harness| {
            !harness.get_by_label(button).accesskit_node().is_disabled()
        });
        harness.get_by_label(button).click();
        harness.step();
        // No frame from here on.
        waits::until_true(&format!("the end of {button}"), || {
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
