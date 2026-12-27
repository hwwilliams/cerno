//! Measures CPU frame times while scrolling the grid. Each frame's time covers egui's UI pass and
//! the AccessKit update, not tessellation or GPU rendering. The photos are 300 × 200 JPEGs of one
//! colour each, with no thumbnail cache, and 4 seconds at 2,400 pt/s scrolls past about 500 of
//! the 3,000.
//! Run with `cargo test --release -p cerno-app --test scroll_speed -- --ignored --nocapture`.
//! This test is ignored because it needs a release build and a quiet machine.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use cerno_app::app::App;
use eframe::egui;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;

mod one_device;
mod waits;

const FPS: u32 = 60;
const FRAMES: u32 = 4 * FPS;
const POINTS_PER_SECOND: f32 = 2400.0;

fn shoot() -> tempfile::TempDir {
    let target = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target");
    fs::create_dir_all(&target).unwrap();
    let folder = tempfile::tempdir_in(target).unwrap();
    for i in 0..3000 {
        let rgb = [
            (i % 16) as u8 * 16,
            (i / 16 % 16) as u8 * 16,
            (i / 256) as u8 * 16,
        ];
        let pixels = rgb.repeat(300 * 200);
        let jpeg = turbojpeg::compress(
            turbojpeg::Image {
                pixels: pixels.as_slice(),
                width: 300,
                pitch: 300 * 3,
                height: 200,
                format: turbojpeg::PixelFormat::RGB,
            },
            90,
            turbojpeg::Subsamp::Sub2x2,
        )
        .unwrap();
        fs::write(folder.path().join(format!("frame-{i:04}.jpg")), &*jpeg).unwrap();
    }
    folder
}

fn thumbnail_coverage(harness: &Harness<'_, App>) -> (usize, usize) {
    let shapes = &harness.output().shapes;
    // The photo names use the grid's clip rectangle. AccessKit includes a row past it.
    let viewport = shapes
        .iter()
        .find(|paint| {
            let egui::Shape::Text(text) = &paint.shape else {
                return false;
            };
            let name = text.galley.text();
            name.starts_with("frame-") && name.len() == "frame-0000".len()
        })
        .expect("the last frame shows grid photo names")
        .clip_rect;
    let thumbnails: Vec<_> = shapes
        .iter()
        .filter_map(|paint| match &paint.shape {
            egui::Shape::Mesh(mesh)
                if paint.clip_rect == viewport && mesh.texture_id != egui::TextureId::default() =>
            {
                Some(mesh.calc_bounds())
            }
            _ => None,
        })
        .collect();
    let mut visible = 0;
    let mut loaded = 0;
    for cell in harness.get_all_by_label_contains("  ·  JPG only") {
        let rect = cell.rect();
        if rect.intersect(viewport).is_positive() {
            visible += 1;
            loaded += usize::from(thumbnails.iter().any(|thumb| rect.contains_rect(*thumb)));
        }
    }
    assert!(visible > 0, "the last frame has no visible grid cells");
    (loaded, visible)
}

#[test]
#[ignore]
fn scrolling_3000_thumbnails_keeps_up() {
    let tmp = shoot();
    let folder = tmp.path().to_path_buf();
    let mut harness = one_device::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(1.0 / FPS as f32)
        .build_eframe(move |cc| App::new(&cc.egui_ctx, Some(folder), None));
    waits::until(&mut harness, "the end of the scan", |harness| {
        !harness.state().is_scanning()
    });
    harness.key_press(egui::Key::G);
    harness.step();
    let first = "frame-0000  ·  JPG only";
    harness.get_by_label(first).hover();
    let wheel = |delta, phase| egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, delta),
        phase,
        source: egui::MouseWheelSource::Trackpad,
        modifiers: egui::Modifiers::NONE,
    };
    harness.event(wheel(0.0, egui::TouchPhase::Start));
    harness.step();

    let mut times = Vec::with_capacity(FRAMES as usize);
    let start = Instant::now();
    for frame in 0..FRAMES {
        // Pace input at 60 Hz so the thumbnail workers have a real frame interval.
        let due = start + Duration::from_secs_f64(f64::from(frame) / f64::from(FPS));
        #[expect(
            clippy::disallowed_methods,
            reason = "it draws at the pace of a real window"
        )]
        thread::sleep(due.saturating_duration_since(Instant::now()));
        harness.event(wheel(
            -POINTS_PER_SECOND / FPS as f32,
            egui::TouchPhase::Move,
        ));
        let before = Instant::now();
        harness.step();
        times.push(before.elapsed());
    }

    assert!(
        harness.query_by_label(first).is_none(),
        "the grid did not scroll"
    );
    let (loaded, visible) = thumbnail_coverage(&harness);
    times.sort_unstable();
    let median = (times[times.len() / 2 - 1] + times[times.len() / 2]) / 2;
    let p99 = times[(times.len() * 99).div_ceil(100) - 1];
    let worst = *times.last().unwrap();
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    println!(
        "{} frames: median {:.3} ms, p99 {:.3} ms, worst {:.3} ms",
        times.len(),
        ms(median),
        ms(p99),
        ms(worst),
    );
    println!(
        "Last frame: {loaded}/{visible} visible cells had thumbnails ({:.1}%)",
        loaded as f64 / visible as f64 * 100.0,
    );
    // Thumbnails that stopped loading would make every frame look fast.
    assert!(
        loaded * 2 >= visible,
        "only {loaded} of {visible} cells had thumbnails"
    );
    assert!(p99 < Duration::from_millis(16), "p99 was {p99:?}");
    assert!(
        worst < Duration::from_millis(25),
        "worst frame was {worst:?}"
    );
}
