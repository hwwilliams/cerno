//! Borders in the window.

use super::*;
use crate::border_mode::BarButton;

#[test]
fn a_border_badge_follows_the_crop_badge_in_the_strip_and_grid() {
    let tmp = shoot(&["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
    for name in ["a", "b"] {
        let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
        cerno_core::write_border(&photo, Some(cerno_core::Border::default())).unwrap();
    }
    for name in ["a", "c"] {
        let photo = cerno_core::pair([tmp.path().join(format!("{name}.jpg"))]).remove(0);
        cerno_core::write_crop(&photo, cerno_core::Crop::new([0.0, 0.0, 0.5, 1.0])).unwrap();
    }
    let mut app = App::new(&egui::Context::default(), Some(tmp.path().into()), None);
    settle(&mut app);
    read_marks(&mut app);
    let mut harness = crate::one_device::builder()
        .with_size([1000.0, 800.0])
        .build_eframe(|cc| styled(cc, app));
    for layout in [Layout::Strip, Layout::Grid] {
        if layout == Layout::Grid {
            harness.key_press(egui::Key::G);
        }
        for (name, edits, cropped, bordered) in [
            ("a", "  ·  Cropped  ·  With a border", true, true),
            ("b", "  ·  With a border", false, true),
            ("c", "  ·  Cropped", true, false),
            ("d", "", false, false),
        ] {
            let label = format!("{name}  ·  JPG only{edits}");
            step_until(&mut harness, &label, |h| {
                h.state().layout == layout && h.query_by_label(&label).is_some()
            });
            let node = harness.get_by_label(&label);
            let cell = node.rect();
            let area = cell.with_min_y(cell.bottom() - LINE_BELOW - 16.0);
            let (mut crop_right, mut border_left) = (None, None);
            for clipped in &harness.output().shapes {
                match &clipped.shape {
                    egui::Shape::Path(path)
                        if path.stroke.width == 1.25
                            && path.points.iter().all(|&at| area.contains(at)) =>
                    {
                        let right = path.visual_bounding_rect().right();
                        crop_right = Some(crop_right.map_or(right, |edge: f32| edge.max(right)));
                    }
                    egui::Shape::Rect(rect)
                        if rect.stroke.width == 2.0
                            && (rect.rect.size() - egui::Vec2::splat(10.0)).length() < 0.01
                            && area.contains_rect(rect.rect) =>
                    {
                        border_left = Some(rect.rect.left());
                    }
                    _ => {}
                }
            }
            assert_eq!(crop_right.is_some(), cropped, "{label}");
            assert_eq!(border_left.is_some(), bordered, "{label}");
            if let (Some(crop_right), Some(border_left)) = (crop_right, border_left) {
                assert!(crop_right < border_left);
            }
            node.hover();
            let tip = format!("{name}{edits}");
            step_until(&mut harness, &tip, |h| h.query_by_label(&tip).is_some());
        }
    }
}

#[test]
fn a_border_that_no_sidecar_got_is_gone_after_a_restart() {
    let tmp = shoot(&["a.jpg"]);
    let sidecar = tmp.path().join("a.xmp");
    std::fs::write(&sidecar, crate::marks::tests::RATED_BETWEEN).unwrap();
    let read_only = |is_on| {
        let mut permissions = std::fs::metadata(&sidecar).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        permissions.set_readonly(is_on);
        std::fs::set_permissions(&sidecar, permissions).unwrap();
    };
    let mut harness = started(&Memory::default(), &Settings::default(), Some(tmp.path()));
    step_until(&mut harness, "a current photo", |h| {
        h.state().current_row().is_some()
    });
    settle(harness.state_mut());
    for (is_read_only, kept) in [(true, None), (false, Some(Border::default().to_line()))] {
        read_only(is_read_only);
        let app = harness.state_mut();
        let rows = app.rows.clone();
        app.last_border = Some(Border::default());
        app.marks.set_borders(&rows, app.last_border, 0);
        (app.marks.when_written())
            .recv_timeout(waits::PATIENCE)
            .unwrap();
        harness.run_steps(2);
        assert_eq!(closed(&mut harness).get_string(LAST_BORDER), kept);
    }
}

#[test]
fn a_new_border_starts_from_the_last_one_saved_also_after_a_restart() {
    let tmp = shoot(&["a.jpg"]);
    let line = "#336699 0.02 1:1 columns camera date";
    let next = |storage: &Memory| {
        let mut harness = started(storage, &Settings::default(), Some(tmp.path()));
        let last = harness.state().last_border.map(|border| border.to_line());
        (last, closed(&mut harness).get_string(LAST_BORDER))
    };
    let mut storage = Memory::default();
    assert_eq!(next(&storage), (None, None));
    storage.set_string(LAST_BORDER, line.into());
    let same = Some(line.to_owned());
    assert_eq!(next(&storage), (same.clone(), same));
    // A line that isn't a border counts as none saved.
    storage.set_string(LAST_BORDER, "#336699 wide".into());
    assert_eq!(next(&storage), (None, None));
}

#[test]
fn a_border_is_saved_only_once_the_picture_shows() {
    let (_tmp, mut app) = open_jpegs(1);
    let key = app.rows[0].key.clone();
    let ctx = egui::Context::default();
    // No frame has asked for the picture yet.
    app.border_key(&ctx);
    app.border_bar(BarButton::Save, &ctx);
    let texts: Vec<_> = app.notice.texts().collect();
    assert_eq!(texts, ["The picture is still loading."]);
    assert!(app.border_mode.is_some() && app.marks.border(&key).is_none());
    let mut harness = crate::one_device::builder().build_eframe(|cc| styled(cc, app));
    step_until(&mut harness, "the picture", |h| {
        matches!(h.state().picture.get(&key), Shown::Ready(_))
    });
    assert!(harness.state().border_mode.is_some());
    harness.key_press(egui::Key::Enter);
    step_until(&mut harness, "the end of border mode", |h| {
        h.state().border_mode.is_none()
    });
    assert!(harness.state().marks.border(&key).is_some());
}
