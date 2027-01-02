//! Pictures, zoom and shot details, and the keys that step from photo to photo.

use super::*;

#[test]
fn a_change_seen_just_before_a_folder_is_opened_again_still_goes_past_the_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("open");
    std::fs::create_dir(&root).unwrap();
    // Both have the same size and time.
    let mut jpegs = [(30, 20), (20, 30)].map(|(w, h)| crate::thumbs::tests::jpeg(w, h));
    let len = jpegs[0].len().max(jpegs[1].len());
    let key = root.join("a.jpg");
    let mut put = |i: usize| {
        jpegs[i].resize(len, 0);
        std::fs::write(&key, &jpegs[i]).unwrap();
        let file = std::fs::File::options().write(true).open(&key).unwrap();
        file.set_modified(std::time::SystemTime::UNIX_EPOCH)
            .unwrap();
    };
    put(0);
    let cache = Arc::new(Cache::new(
        &tmp.path().join("cache"),
        cerno_core::DEFAULT_LIMIT,
    ));
    let ctx = egui::Context::default();
    let mut app = App::new(&ctx, Some(root.clone()), Some(cache));
    let shape = |app: &mut App| {
        settle(app);
        let mut shape = None;
        waits::until_true("the thumbnail", || {
            app.thumbs.poll();
            let photos = app.rows.iter().map(|row| (row.key.as_path(), &row.photo));
            app.thumbs.want(photos);
            if let Thumb::Ready(texture) = app.thumbs.get(&key) {
                shape = Some(texture.resolution());
            }
            shape.is_some()
        });
        shape.unwrap()
    };
    assert_eq!(shape(&mut app), [30, 20]);
    put(1);
    app.changed.insert(key.clone());
    app.open(root);
    assert_eq!(shape(&mut app), [20, 30]);
}

#[test]
fn a_photo_stays_zoomed_when_its_jpeg_takes_a_duplicates_name() {
    let tmp = shoot(&["a.raf"]);
    let root = tmp.path().to_path_buf();
    let [jpeg, duplicate] = ["a.jpeg", "a.jpg"].map(|name| root.join(name));
    fs::write(&jpeg, crate::thumbs::tests::jpeg(400, 300)).unwrap();
    fs::write(&duplicate, crate::thumbs::tests::jpeg(200, 100)).unwrap();
    let mut app = App::new(&egui::Context::default(), Some(root), None);
    settle(&mut app);
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
    let load = |app: &mut App, keys: &[&PathBuf]| {
        waits::until_true("the pictures", || {
            app.poll_picture();
            app.want_near(space, 1.0);
            keys.iter()
                .all(|key| app.picture.full(key).is_some() && !app.picture.is_outdated(key))
        });
    };
    // The duplicate's picture is loaded beforehand, as its neighbour.
    load(&mut app, &[&jpeg, &duplicate]);
    assert_eq!(app.current.key(), Some(&*jpeg));
    let size = egui::vec2(400.0, 300.0);
    app.zoom.toggle(size, space, 1.0, space.center());
    fs::rename(&jpeg, &duplicate).unwrap();
    waits::until_true("the new JPEG", || {
        app.refresh();
        app.current.key() == Some(&*duplicate)
    });
    assert!(app.picture.is_outdated(&duplicate));
    app.poll_picture();
    assert!(!app.zoom.is_fit());
    load(&mut app, &[&duplicate]);
    assert_eq!(app.picture.full(&duplicate), Some((400, 300)));
    assert!(!app.zoom.is_fit());
}

#[test]
fn neighbours_of_any_shape_load_once_at_the_size_theyre_shown() {
    let shapes = [[400, 300], [300, 400], [900, 600], [200, 800], [640, 640]];
    let (_tmp, mut app) = open_shapes(&shapes);
    // More than twice as wide as it's high.
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 200.0));
    // Waits until each photo has its picture and none is loading, and gives the sizes they came
    // in.
    let load = |app: &mut App| {
        let mut came = vec![Vec::new(); shapes.len()];
        waits::until_true("a picture of each photo", || {
            app.picture.poll();
            app.want_near(space, 1.0);
            for (row, came) in app.rows.iter().zip(&mut came) {
                if let Shown::Ready(texture) = app.picture.get(&row.key)
                    && came.last() != Some(&texture.resolution())
                {
                    came.push(texture.resolution());
                }
            }
            came.iter().all(|sizes| !sizes.is_empty()) && app.picture.is_idle()
        });
        came
    };
    app.current.pick(&app.rows, 1);
    let fit = [[267, 200], [150, 200], [300, 200], [50, 200], [200, 200]];
    assert_eq!(load(&mut app), fit.map(|size| vec![size]));
    // Zoomed, from one photo to a pair of others that haven't loaded.
    let size = egui::vec2(300.0, 400.0);
    app.zoom.toggle(size, space, 1.0, space.center());
    app.picture.clear();
    let mut whole = fit.map(|size| vec![size]);
    whole[0] = vec![shapes[0]];
    whole[2] = vec![shapes[2]];
    // The current photo loads at fit first, which shows soonest.
    whole[1] = vec![fit[1], shapes[1]];
    assert_eq!(load(&mut app), whole);
}

#[test]
fn full_view_loads_the_neighbours_and_the_nearest_at_the_same_zoom() {
    let (_tmp, mut app) = open_jpegs(6);
    app.current.pick(&app.rows, 1);
    let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(100.0, 100.0));
    let size = egui::vec2(400.0, 300.0);
    // The long side of each photo's picture, once they've all come to `expected`.
    let wait = |app: &mut App, expected: [Option<usize>; 6]| {
        waits::until_equal("the sizes of the pictures", &expected, || {
            app.want_near(space, 1.0);
            app.picture.poll();
            app.rows
                .iter()
                .map(|row| match app.picture.get(&row.key) {
                    Shown::Ready(texture) => texture.resolution().into_iter().max(),
                    _ => None,
                })
                .collect::<Vec<_>>()
        });
    };
    let fit = Some(100);
    wait(&mut app, [fit, fit, fit, fit, fit, None]);
    app.zoom.toggle(size, space, 1.0, space.center());
    let whole = Some(400);
    wait(&mut app, [whole, whole, whole, fit, fit, None]);
    // Going back, the photos before the current one matter more.
    app.current.pick(&app.rows, 5);
    app.current.go(&app.rows, Move::Previous, 1, None);
    wait(&mut app, [None, fit, fit, whole, whole, whole]);
}

#[test]
fn shift_z_does_nothing_until_it_can_tell_where_the_focus_point_is() {
    // Why it waits, the photo's focus point, whether the photo is zoomed, and what happens to it.
    type Case = (&'static str, Option<[f64; 2]>, bool, fn(&mut App, &Path));
    let middle = Some([0.5, 0.5]);
    let no_picture = |app: &mut App, _: &Path| {
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
    };
    let cases: [Case; 7] = [
        ("no details yet", None, true, |app, _| app.details.clear()),
        ("turned", middle, false, |app, key| app.picture.renew(key)),
        ("new details", middle, false, |app, key| {
            app.details.renew(key)
        }),
        ("changed", middle, false, |app, key| {
            app.changed.insert(key.into());
        }),
        ("changed, and may have one now", None, true, |app, key| {
            app.changed.insert(key.into());
        }),
        (
            "no picture to say how it's turned",
            middle,
            true,
            no_picture,
        ),
        ("nor when it isn't zoomed", middle, false, no_picture),
    ];
    for (why, focus, zoomed, change) in cases {
        let (_tmp, app) = open_jpegs(1);
        let key = app.rows[0].key.clone();
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        waits::until(&mut harness, "the photo", |harness| {
            let app = harness.state();
            app.details.is_done(&key) && app.picture.orientation(&key).is_some()
        });
        let app = harness.state_mut();
        app.full_view = true;
        if let Some(focus) = focus {
            app.details.loaded_mut(&key).focus = Some(focus);
        }
        if zoomed {
            app.zoom.centre_on(egui::pos2(0.5, 0.5));
        }
        change(app, &key);
        harness.input_mut().events.push(egui::Event::Key {
            key: egui::Key::Z,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::SHIFT,
        });
        harness.step();
        assert_eq!(harness.state().zoomed(), zoomed, "{why}");
    }
}

#[test]
fn the_recipe_of_a_photo_that_changed_is_read_again() {
    let (_tmp, app) = open_jpegs(1);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    waits::until(&mut harness, "the details", |harness| {
        harness.state().has_all_details()
    });
    let app = harness.state_mut();
    let recipe = |app: &App| app.photo_recipe().unwrap().recipe;
    // These photos have no maker notes.
    assert_eq!(recipe(app), PhotoRecipe::None);
    // The change was seen, and nothing has been asked for again yet.
    let key = app.rows[0].key.clone();
    app.changed.insert(key.clone());
    assert_eq!(recipe(app), PhotoRecipe::Loading);
    app.changed.clear();
    app.details.renew(&key);
    assert_eq!(recipe(app), PhotoRecipe::Loading);
}

#[test]
fn the_details_of_photos_far_from_the_current_one_load_too() {
    let (_tmp, app) = open_jpegs(9);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    waits::until(&mut harness, "the details", |harness| {
        harness.state().has_all_details()
    });
}

#[test]
fn a_held_key_steps_once_a_frame_and_waits_for_the_picture() {
    for full_view in [false, true] {
        let (_tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        // The harness has drawn a frame already, which may have shown the picture.
        app.drawn = None;
        harness.step();
        // With a picture that doesn't come, a press steps, and holding the key doesn't.
        assert_eq!(hold(&mut harness, 3), 1);
        assert_eq!(hold(&mut harness, 3), 1);
        harness.input_mut().events.push(right(false));
        assert_eq!(hold(&mut harness, 1), 2);
        // U waits as the arrows do.
        for _ in 0..2 {
            let presses = std::iter::repeat_n(key_down(egui::Key::U), 3);
            harness.input_mut().events.extend(presses);
            harness.step();
            assert_eq!(harness.state().current.index(), Some(3));
        }
        // Once they come, each photo is on screen for a frame, however fast the key repeats.
        let app = harness.state_mut();
        app.picture = Picture::new(&app.ctx);
        let mut at = 3;
        waits::until_equal("how many photos were stepped to", &8, || {
            let before = harness.state().drawn.clone();
            let now = hold(&mut harness, 3);
            let rows = &harness.state().rows;
            assert!(now <= at + 1, "stepped past a photo");
            if now > at {
                assert_eq!(before.as_ref(), Some(&rows[at].key), "not shown yet");
            }
            at = now;
            at
        });
    }
}

#[test]
fn a_photo_shown_at_fit_as_it_loads_has_no_zoom_level() {
    let (_tmp, mut app) = open_jpegs(9);
    app.full_view = true;
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let shows = |harness: &Harness<'_, App>, label: &str| {
        harness.query_all_by_label_contains(label).next().is_some()
    };
    step_until(&mut harness, "Picture of 0", |h| shows(h, "Picture of 0"));
    harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
    harness.step();
    assert!(shows(&harness, "Zoomed to 100%"));
    // A key draws the frame twice, and the picture of a photo this small can load in between. So it
    // comes only once the test lets it.
    let app = harness.state_mut();
    app.picture = Picture::with_workers(&app.ctx, Vec::new());
    harness.key_press(egui::Key::End);
    harness.step();
    assert!(shows(&harness, "Loading the picture of 8"));
    assert!(!shows(&harness, "Zoomed to"));
    let app = harness.state_mut();
    app.picture = Picture::new(&app.ctx);
    step_until(&mut harness, "Picture of 8", |h| shows(h, "Picture of 8"));
    assert!(shows(&harness, "Zoomed to 100%"));
}

#[test]
fn a_held_key_waits_for_a_photo_whose_picture_was_let_go() {
    for full_view in [false, true] {
        let (tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        let first = app.rows[0].key.clone();
        // Its picture was on screen, and is gone when the photo comes back.
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        app.drawn = Some(first.clone());
        assert_eq!(hold(&mut harness, 1), 1);
        let app = harness.state_mut();
        app.current.pick(&app.rows, 0);
        assert_eq!(hold(&mut harness, 1), 0);
        // Gone too when its folder is opened again.
        let app = harness.state_mut();
        app.drawn = Some(first.clone());
        app.open(tmp.path().to_path_buf());
        settle(app);
        assert_eq!(hold(&mut harness, 1), 0);
        // Or picked again in the tree.
        let app = harness.state_mut();
        app.selected = Some(tmp.path().join("other"));
        app.drawn = Some(first);
        app.select_folder(tmp.path().to_path_buf());
        assert_eq!(hold(&mut harness, 1), 0);
    }
}

#[test]
fn a_held_key_goes_past_a_photo_that_wont_load() {
    for full_view in [false, true] {
        let (tmp, app) = open_jpegs(5);
        for file in ["1.jpg", "2.jpg"] {
            fs::write(tmp.path().join(file), b"not a jpeg").unwrap();
        }
        let mut harness = crate::one_device::builder()
            .with_size([600.0, 400.0])
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.full_view = full_view;
        app.picture = Picture::new(&app.ctx);
        waits::until_true("the last photo", || hold(&mut harness, 1) >= 4);
    }
}

#[test]
fn a_held_key_doesnt_wait_in_the_grid_or_with_no_room_for_a_picture() {
    for (layout, full_view, size) in [
        (Layout::Grid, false, egui::vec2(600.0, 400.0)),
        (Layout::Strip, false, egui::vec2(600.0, 60.0)),
        (Layout::Strip, true, egui::vec2(600.0, 0.5)),
        (Layout::Strip, true, egui::vec2(0.5, 400.0)),
    ] {
        let (_tmp, app) = open_jpegs(9);
        let mut harness = crate::one_device::builder()
            .with_size(size)
            .build_eframe(|cc| styled(cc, app));
        let app = harness.state_mut();
        app.layout = layout;
        app.full_view = full_view;
        app.picture = Picture::with_workers(&app.ctx, Vec::new());
        harness.step();
        for at in 1..6 {
            assert_eq!(hold(&mut harness, 1), at, "{layout:?}, {size:?}");
        }
    }
}

#[test]
fn a_photo_opened_in_full_view_stays_when_the_scan_finds_the_last_one() {
    for (tmp, mut harness) in found(30) {
        let app = harness.state_mut();
        app.current.start_at(Some(tmp.path().join("180.jpg")));
        app.current.find(&app.rows);
        harness.input_mut().events.push(key_down(egui::Key::Enter));
        harness.step();
        // Long enough after the last rebuild for another.
        harness.state_mut().built_at = None;
        harness.state_mut().stale = true;
        harness.step();
        let app = harness.state();
        assert!(app.full_view && app.rows.len() == 200);
        assert_eq!(app.current.index(), Some(0));
    }
}

#[test]
fn a_folder_with_no_photos_lets_go_of_the_last_ones_pictures() {
    let tmp = shoot(&["a.jpg", "x/notes.txt"]);
    let folder = Some(tmp.path().to_path_buf());
    let mut app = App::new(&egui::Context::default(), folder, None);
    settle(&mut app);
    let row = app.current_row().unwrap();
    let (key, photo) = (row.key.clone(), row.photo.clone());
    app.picture.want(
        &[Wanted {
            key: &key,
            photo: &photo,
            size: Size::long_side(100),
        }],
        1,
    );
    // An empty file has no picture to load.
    waits::until_true("the failed picture", || {
        app.picture.poll();
        matches!(app.picture.get(&key), Shown::Failed)
    });
    app.select_folder(tmp.path().join("x"));
    app.refresh();
    assert!(app.rows.is_empty());
    assert!(matches!(app.picture.get(&key), Shown::Loading));
}

#[cfg(unix)]
#[test]
fn a_photo_loads_once_its_file_can_be_read_and_one_that_shows_doesnt_load_again() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    // The last one is too far from the current one to have its details read first.
    let paths =
        ["a", "b", "c", "d", "e", "f"].map(|name| tmp.path().join(name).with_extension("jpg"));
    let [a, b, .., far] = &paths;
    let allow = |path: &Path, mode| {
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    };
    for path in &paths {
        fs::write(path, crate::thumbs::tests::jpeg(600, 400)).unwrap();
        // Long enough ago that Cerno doesn't keep an eye on it.
        let file = File::options().write(true).open(path).unwrap();
        file.set_modified(std::time::UNIX_EPOCH).unwrap();
    }
    allow(a, 0o000);
    allow(far, 0o000);
    // Root can read any file.
    if fs::read(a).is_ok() {
        return;
    }
    let app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    let mut app = app.with_settings(None, Settings::default(), None);
    settle(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 900.0])
        .build_eframe(|cc| styled(cc, app));
    // What shows of a photo: its thumbnail, its picture and its shot details.
    let shown = |app: &mut App, key: &Path| {
        let thumb = match app.thumbs.get(key) {
            Thumb::Ready(texture) => Some(texture.id()),
            _ => None,
        };
        let picture = matches!(app.picture.get(key), Shown::Ready(_));
        (thumb, picture, app.details.get(key).is_some())
    };
    waits::until(&mut harness, "a's failure and b's picture", |h| {
        let app = h.state_mut();
        let failed = matches!(app.thumbs.get(a), Thumb::Failed)
            && matches!(app.picture.get(a), Shown::Failed)
            && app.details.is_done(a)
            && app.details.is_done(far);
        failed && matches!(shown(app, b), (Some(_), true, true))
    });
    harness.key_press(egui::Key::E);
    step_until(&mut harness, "the export dialog", |h| {
        h.query_by_label_contains("Export 1 photo").is_some()
    });
    let size = "24 MP: 600 × 400 px (0.2 MP), quality 90";
    assert!(harness.query_by_label(size).is_none());
    let before = shown(harness.state_mut(), b);
    assert!(harness.state().details.get(far).is_none());

    // The news of b comes first or with that of a.
    allow(b, 0o600);
    allow(a, 0o600);
    allow(far, 0o600);
    waits::until(&mut harness, "a's thumbnail, picture and details", |h| {
        matches!(shown(h.state_mut(), a), (Some(_), true, true))
    });
    step_until(&mut harness, "the details of the one far away", |h| {
        h.state().details.get(far).is_some()
    });
    step_until(&mut harness, size, |h| h.query_by_label(size).is_some());
    // On macOS, the news of a file goes on telling that it was made.
    if cfg!(target_os = "linux") {
        assert_eq!(shown(harness.state_mut(), b), before);
    }
}

#[test]
fn a_picture_in_a_border_loads_in_steps_up_to_the_raws_preview() {
    assert_eq!(stepped(1.0, None), 1.0);
    for scale in [0.3, 0.52, 0.57, 0.6, 0.9] {
        let step = stepped(scale, None);
        assert!(step >= scale && step < scale * 1.2501, "{scale}: {step}");
        assert_eq!(stepped(step * 0.99, None), step);
    }
    // An X100VI's preview is 4416 of the 7728 pixels.
    let preview = 4416.0 / 7728.0;
    assert_eq!(stepped(0.52, Some(preview)), preview);
    assert_eq!(stepped(0.3, Some(preview)), stepped(0.3, None));
    assert_eq!(stepped(0.6, Some(preview)), stepped(0.6, None));
    let size = Size {
        within: [u32::MAX; 2],
        scale: preview,
    };
    assert_eq!(size.long((7728, 5152)), 4416);
}

#[test]
fn raws_are_sharpened_as_settings_say_from_the_start_and_after_a_save() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("settings.toml");
    let settings = Settings {
        sharpen_raws: false,
        ..Settings::default()
    };
    settings.save(&file).unwrap();
    let mut harness = crate::one_device::builder().build_eframe(move |cc| {
        let app = App::new(&cc.egui_ctx, None, None);
        let mut app = app.with_settings(Some(file), settings, None);
        app.settings.section = Section::Viewing;
        app
    });
    harness.run_ok();
    assert!(!harness.state().picture.sharpens_raws());
    harness.key_press(egui::Key::Comma);
    harness.run_ok();
    // It's below the edge of this window until it's scrolled into view.
    harness
        .get_by_label("Sharpen developed raws")
        .scroll_to_me();
    harness.run_ok();
    harness.get_by_label("Sharpen developed raws").click();
    harness.run_ok();
    assert!(!harness.state().picture.sharpens_raws(), "not saved yet");
    harness.get_by_label("Save").click();
    waits::until(&mut harness, "the save", |harness| {
        harness.state().picture.sharpens_raws()
    });
}

#[test]
fn a_100_mp_jpeg_is_sharp_at_100_percent() {
    // The size of a Fujifilm GFX100's JPEG, in gray so that it takes less to make.
    let (width, height) = (11_648, 8736);
    let tmp = shoot(&["a.jpg"]);
    let jpeg = cerno_test_files::gray_jpeg(width, height);
    fs::write(tmp.path().join("a.jpg"), jpeg).unwrap();
    // A graphics card whose textures can be as big as Cerno asks for, and one that stops at 8192 px.
    for (side, shows) in [(16_384, [width, height]), (8192, [8192, 6144])] {
        let ctx = crate::picture::context_with_textures(side);
        let mut app = App::new(&ctx, Some(tmp.path().to_path_buf()), None);
        settle(&mut app);
        let space = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0));
        let size = egui::vec2(width as f32, height as f32);
        app.zoom.toggle(size, space, 1.0, space.center());
        let key = app.rows[0].key.clone();
        waits::until_true("the picture at 100%", || {
            app.poll_picture();
            app.want_near(space, 1.0);
            app.picture.full(&key).is_some() && app.picture.is_idle()
        });
        let Shown::Ready(texture) = app.picture.get(&key) else {
            panic!("no picture");
        };
        assert_eq!(texture.resolution(), shows);
        let too_big = (side == 8192).then_some(crate::zoom_level::Unsharp::TooBig);
        assert_eq!(app.picture.unsharp(&key, 1.0), too_big);
        assert_eq!(app.picture.unsharp(&key, 0.5), None, "sharp at 50%");
    }
}

#[test]
fn a_photo_too_big_to_show_sharp_says_so() {
    // Wider than the 2048 px that a texture takes here.
    let (_tmp, app) = open_shapes(&[[3000, 200]; 2]);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let shows = |harness: &Harness<'_, App>, label: &str| harness.query_all_by_label(label).count();
    step_until(&mut harness, "Picture of 0", |h| {
        shows(h, "Picture of 0") == 1
    });
    harness.input_mut().events.push(key_down(egui::Key::Enter));
    harness.step();
    step_until(&mut harness, "full view", |h| {
        h.state().full_view && shows(h, "Picture of 0") == 1
    });
    assert_eq!(shows(&harness, "Too big to show sharp"), 0, "sharp at fit");
    harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
    step_until(&mut harness, "the note", |h| {
        shows(h, "Too big to show sharp") == 1
    });
    let level = harness.get_by_label("Zoomed to 100%").rect();
    let note = harness.get_by_label("Too big to show sharp").rect();
    assert!(note.top() > level.bottom(), "the note is under the level");
    // Side by side, each side's caption says it, so nothing covers the photos (D-113).
    harness.key_press(egui::Key::S);
    let captions = |h: &Harness<'_, App>| {
        h.query_all_by_label_contains(", too big to show sharp")
            .count()
    };
    step_until(&mut harness, "the note in each caption", |h| {
        captions(h) == 2
    });
    assert_eq!(shows(&harness, "Too big to show sharp"), 0, "over a photo");
    // Crop mode says it in its bar, under the photo.
    harness.key_press(egui::Key::S);
    harness.step();
    harness.key_press(egui::Key::C);
    step_until(&mut harness, "crop mode", |h| {
        h.state().crop_mode.is_some() && shows(h, "Picture of 0") == 1
    });
    harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
    step_until(&mut harness, "the note in the bar", |h| {
        shows(h, "Too big to show sharp") == 1
    });
    let picture = harness.get_by_label("Picture of 0").rect();
    let note = harness.get_by_label("Too big to show sharp").rect();
    assert!(note.top() >= picture.bottom(), "the note is over the photo");
    harness.state_mut().zoom.fit();
    harness.step();
    assert_eq!(shows(&harness, "Too big to show sharp"), 0);
}

/// Opens a folder with `files` alone, goes to full view and zooms to 100%, where `note` says why
/// the photo doesn't show sharp.
fn says_why_at_100_percent(files: &[(&str, Vec<u8>)], picture: &str, note: &str) {
    let tmp = tempfile::tempdir().unwrap();
    for (file, bytes) in files {
        fs::write(tmp.path().join(file), bytes).unwrap();
    }
    let folder = Some(tmp.path().to_path_buf());
    let mut app = App::new(&egui::Context::default(), folder, None);
    settle(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([600.0, 400.0])
        .build_eframe(|cc| styled(cc, app));
    let shows = |harness: &Harness<'_, App>, label: &str| harness.query_all_by_label(label).count();
    step_until(&mut harness, "the picture", |h| shows(h, picture) == 1);
    harness.input_mut().events.push(key_down(egui::Key::Enter));
    harness.step();
    step_until(&mut harness, "full view", |h| {
        h.state().full_view && shows(h, picture) == 1
    });
    assert_eq!(shows(&harness, note), 0, "nothing is said at fit");
    harness.state_mut().zoom.centre_on(egui::pos2(0.5, 0.5));
    step_until(&mut harness, "the note", |h| shows(h, note) == 1);
    let level = harness.get_by_label("Zoomed to 100%").rect();
    let note_at = harness.get_by_label(note).rect();
    assert!(
        note_at.top() > level.bottom(),
        "the note is under the level"
    );
    harness.state_mut().zoom.fit();
    harness.step();
    assert_eq!(shows(&harness, note), 0);
}

#[test]
fn a_raw_that_wont_develop_says_so_past_its_preview() {
    // Its header says the raw is 900 × 600, and it has no raw data, as a file cut short has.
    let preview = cerno_test_files::solid_jpeg(300, 200, [200, 0, 0]);
    let raf = cerno_test_files::raf(&preview, Some((900, 600)));
    says_why_at_100_percent(&[("a.raf", raf)], "Picture of a", "Can't develop the raw");
}

#[test]
fn a_pair_whose_jpeg_wont_load_says_so_past_the_preview() {
    let preview = cerno_test_files::solid_jpeg(300, 200, [200, 0, 0]);
    let raf = cerno_test_files::raf(&preview, None);
    // The header says 900 × 600, and most of the data is gone.
    let mut jpeg = cerno_test_files::solid_jpeg(900, 600, [0, 200, 0]);
    jpeg.truncate(jpeg.len() / 2);
    says_why_at_100_percent(
        &[("a.raf", raf), ("a.jpg", jpeg)],
        "Picture of a",
        "Can't load the JPEG",
    );
}
