//! The photo inside its border, as border mode shows it (D-56). The border's size and its text come from
//! the drawing that export uses, made for the window's size. The picture is the one that every view has.
//!
//! The text is laid out and drawn on a thread of its own. That takes a moment, and longer the first time
//! that a letter needs one of the computer's fonts. Until it's done, the border from before shows.

use cerno_core::Border;
use cerno_core::border::{BorderFrame, BorderWords, DrawnText, Placed};
use eframe::egui;

use crate::clipped::SeeThrough;
use crate::task::Task;

/// A border to show, and the photo it goes around.
#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    pub border: Border,
    pub words: BorderWords,
    /// The width and height at 100% of the photo as it shows, or of the part that its crop keeps.
    pub photo: (u32, u32),
    /// The width and height of the space for both, in pixels.
    pub within: [u32; 2],
}

/// What the thread makes of a `Wanted`.
struct Drawn {
    placed: Placed,
    /// The width and height of the photo and its border at 100%, as a full-size export has them.
    full: (u32, u32),
    text: Option<DrawnText>,
}

impl Drawn {
    fn new(wanted: &Wanted, words: &BorderWords) -> Drawn {
        let frame = BorderFrame::new(&wanted.border, words, wanted.photo);
        let placed = frame.placed_within(wanted.within);
        Drawn {
            placed,
            full: frame.placed(None).size,
            text: frame.text(&placed),
        }
    }
}

struct Made {
    wanted: Wanted,
    placed: Placed,
    full: (u32, u32),
    /// The text as a texture, and its left and top in the photo and its border together.
    text: Option<(egui::TextureHandle, [u32; 2])>,
}

/// The border that shows, and the next one while it's being made.
#[derive(Default)]
pub struct Preview {
    made: Option<Made>,
    making: Option<(Wanted, Task<Drawn>)>,
}

impl Preview {
    /// Takes in a border that's done, and starts on the one `wanted` now unless it's there or another is
    /// being made. So a slider that is dragged leaves out the borders that there's no time for.
    pub fn update(&mut self, ctx: &egui::Context, wanted: &Wanted) {
        if let Some(done) = (self.making.as_mut()).and_then(|(_, task)| task.poll())
            && let Some((made, _)) = self.making.take()
            // Not one from in between, when the border that shows is wanted again.
            && !self.shows(wanted)
        {
            let wanted = made;
            // A text that can't be drawn doesn't take the rest of the border with it.
            let drawn = done.unwrap_or_else(|_| Drawn::new(&wanted, &BorderWords::default()));
            let text = drawn.text.map(|text| {
                let size = [text.picture.width, text.picture.height].map(|side| side as usize);
                let image = egui::ColorImage::from_rgb(size, &text.picture.pixels);
                let options = egui::TextureOptions::LINEAR;
                (ctx.load_texture("border text", image, options), text.at)
            });
            self.made = Some(Made {
                wanted,
                placed: drawn.placed,
                full: drawn.full,
                text,
            });
        }
        if self.making.is_none() && !self.shows(wanted) {
            let next = wanted.clone();
            // Not waited for when border mode ends, since it holds nothing and may look for fonts.
            let task = Task::start_detached(ctx, "border", move || Drawn::new(&next, &next.words));
            self.making = Some((wanted.clone(), task));
        }
    }

    fn shows(&self, wanted: &Wanted) -> bool {
        (self.made.as_ref()).is_some_and(|made| made.wanted == *wanted)
    }

    /// The width and height of the photo and its border at 100%, for the border that shows.
    pub fn full(&self) -> Option<(u32, u32)> {
        self.made.as_ref().map(|made| made.full)
    }

    /// The long side that the photo shows with inside its border, in pixels.
    pub fn photo_long(&self) -> Option<u32> {
        let [_, _, width, height] = self.made.as_ref()?.placed.photo;
        Some(width.max(height))
    }

    /// Draws the border in the middle of `space` with the `part` of `picture` that the crop keeps inside
    /// it. One made for a bigger space is drawn smaller, until the next is there. Gives where the two are, or None until the first border is made.
    pub fn show(
        &self,
        painter: &egui::Painter,
        space: egui::Rect,
        picture: &SeeThrough,
        part: egui::Rect,
    ) -> Option<egui::Rect> {
        let made = self.made.as_ref()?;
        let ppp = painter.pixels_per_point();
        let size = |[width, height]: [u32; 2]| egui::vec2(width as f32, height as f32);
        let whole = size(made.placed.size.into());
        let room = space.size() * ppp / whole;
        let scale = room.min_elem().min(1.0);
        let whole = whole * scale;
        // On whole pixels, so the text is as sharp as in an export.
        let corner = (space.center().to_vec2() * ppp - whole / 2.0).round();
        let on_screen = |at: egui::Vec2, size: egui::Vec2| {
            let corner = (corner + at * scale) / ppp;
            egui::Rect::from_min_size(corner.to_pos2(), size * scale / ppp)
        };
        let border = on_screen(egui::Vec2::ZERO, size(made.placed.size.into()));
        let [red, green, blue] = made.wanted.border.colour;
        // A mesh, since egui softens the edges of a filled rect.
        let mut mesh = egui::Mesh::default();
        mesh.add_colored_rect(border, egui::Color32::from_rgb(red, green, blue));
        painter.add(mesh);
        if let Some((text, at)) = &made.text {
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            let rect = on_screen(size(*at), text.resolution_vec2());
            painter.image(text.id(), rect, whole, egui::Color32::WHITE);
        }
        let [left, top, width, height] = made.placed.photo;
        let photo = on_screen(size([left, top]), size([width, height]));
        picture.paint_part(painter, photo, part);
        Some(border)
    }
}

#[cfg(test)]
mod tests {
    use cerno_core::border::WordChoices;
    use cerno_core::{BorderLayout, BorderText, Rgb, ShotDetails};
    use egui_kittest::Harness;

    use super::*;
    use crate::clipped::see_through;

    const WINDOW: [u32; 2] = [400, 300];

    /// A photo that is another colour in every pixel, so a wrong part or place of it shows.
    fn picture(width: u32, height: u32) -> Rgb {
        let pixels = (0..height).flat_map(|y| {
            (0..width).flat_map(move |x| [x * 255 / width, y * 255 / height, 90].map(|v| v as u8))
        });
        Rgb {
            width,
            height,
            pixels: pixels.collect(),
        }
    }

    fn wanted(layout: BorderLayout, photo: (u32, u32)) -> Wanted {
        let details = ShotDetails {
            camera: Some("FUJIFILM X100VI".into()),
            film_simulation: Some("Classic Chrome".into()),
            iso: Some(400),
            ..ShotDetails::default()
        };
        let choices = WordChoices::from_settings(&cerno_core::Settings::default());
        let mut border = Border::default();
        border.layout = layout;
        border.colour = [20, 60, 90];
        Wanted {
            border,
            words: BorderWords::new(BorderText::ALL, &details, "DSCF0042", &choices),
            photo,
            within: WINDOW,
        }
    }

    /// The window with the border that `wanted` asks for around `photo`, once it's made.
    fn shown(wanted: Wanted, photo: &Rgb) -> Harness<'static, Preview> {
        let size = [photo.width, photo.height].map(|side| side as usize);
        let image = see_through(size, &photo.pixels);
        let mut texture = None;
        let mut harness = crate::one_device::builder()
            .with_size(WINDOW.map(|side| side as f32))
            .with_step_dt(1.0 / 60.0)
            .build_ui_state(
                move |ui, preview: &mut Preview| {
                    let texture = texture.get_or_insert_with(|| {
                        let options = egui::TextureOptions::LINEAR;
                        ui.ctx().load_texture("photo", image.clone(), options)
                    });
                    preview.update(ui.ctx(), &wanted);
                    let space = ui.ctx().content_rect();
                    let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
                    preview.show(ui.painter(), space, &SeeThrough(texture), whole);
                },
                Preview::default(),
            );
        let start = std::time::Instant::now();
        while harness.state().full().is_none() {
            assert!(start.elapsed().as_secs() < 30, "no border");
            std::thread::sleep(std::time::Duration::from_millis(5));
            harness.step();
        }
        harness.step();
        harness
    }

    /// Waits until the thread has nothing more to make for `wanted`.
    fn settle(ctx: &egui::Context, preview: &mut Preview, wanted: &Wanted) {
        let start = std::time::Instant::now();
        loop {
            preview.update(ctx, wanted);
            if preview.making.is_none() {
                break;
            }
            assert!(start.elapsed().as_secs() < 30, "no border");
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    }

    #[test]
    fn a_border_wanted_again_stays_when_the_one_in_between_is_done() {
        let ctx = egui::Context::default();
        let mut preview = Preview::default();
        let first = wanted(BorderLayout::Tiers, (600, 400));
        settle(&ctx, &mut preview, &first);
        let mut between = first.clone();
        between.border.colour = [0; 3];
        preview.update(&ctx, &between);
        assert!(preview.making.is_some());
        let start = std::time::Instant::now();
        while preview.making.is_some() {
            preview.update(&ctx, &first);
            assert!(preview.shows(&first));
            assert!(start.elapsed().as_secs() < 30, "no border");
        }
        settle(&ctx, &mut preview, &between);
        assert!(preview.shows(&between));
    }

    #[test]
    fn a_border_made_for_a_bigger_space_fits_a_smaller_one() {
        let photo = picture(300, 200);
        let mut harness = shown(wanted(BorderLayout::Tiers, (600, 400)), &photo);
        let preview = std::mem::take(harness.state_mut());
        let image = see_through([300, 200], &photo.pixels);
        for (width, height) in [(200.0, 280.0), (380.0, 120.0), (400.0, 300.0)] {
            let space = egui::Rect::from_min_size(egui::pos2(7.0, 5.0), egui::vec2(width, height));
            let texture = (harness.ctx).load_texture("photo", image.clone(), Default::default());
            let painter = harness.ctx.debug_painter();
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            let at = (preview.show(&painter, space, &SeeThrough(&texture), whole)).unwrap();
            assert!(space.expand(0.5).contains_rect(at), "{at} in {space}");
            // As big as it can be there, but never bigger than it was made.
            let made = preview.made.as_ref().unwrap().placed.size;
            let room = space.size() / at.size();
            let is_full = (at.width() - made.0 as f32).abs() < 0.01;
            assert!(room.min_elem() < 1.01 || is_full, "{at} in {space}");
        }
    }

    #[test]
    fn a_crop_shows_nothing_around_it_and_the_rest_in_its_place() {
        // Red, with a part that the crop keeps, in green and blue.
        let size = [40_usize, 20];
        let pixels = (0..size[1]).flat_map(|y| {
            (0..size[0]).flat_map(
                move |x| match ((10..30).contains(&x), (5..15).contains(&y)) {
                    (true, true) if (x + y) % 7 < 3 => [0, 0, 200],
                    (true, true) => [0, 200, 0],
                    _ => [255, 0, 0],
                },
            )
        });
        let image = see_through(size, &pixels.collect::<Vec<u8>>());
        let part = egui::Rect::from_min_max(egui::pos2(0.25, 0.25), egui::pos2(0.75, 0.75));
        let shown = |is_cut: bool| {
            let (image, mut texture) = (image.clone(), None);
            let mut harness = crate::one_device::builder()
                .with_size(WINDOW.map(|side| side as f32))
                .build_ui(move |ui| {
                    let texture = texture.get_or_insert_with(|| {
                        let options = egui::TextureOptions::LINEAR;
                        (ui.ctx()).load_texture("photo", image.clone(), options)
                    });
                    let rect = ui.ctx().content_rect();
                    if is_cut {
                        SeeThrough(texture).paint_part(ui.painter(), rect, part);
                    } else {
                        (ui.painter()).image(texture.id(), rect, part, egui::Color32::WHITE);
                    }
                });
            harness.render().unwrap()
        };
        let (cut, whole) = (shown(true), shown(false));
        // Each of the picture's pixels is 20 wide and 30 high in the window.
        for (x, y, pixel) in cut.enumerate_pixels() {
            assert!(pixel.0[0] <= 2, "{:?} at {x}, {y}", pixel.0);
            if (10..390).contains(&x) && (15..285).contains(&y) {
                let there = whole.get_pixel(x, y).0;
                let is_same = pixel.0.iter().zip(there).all(|(a, b)| a.abs_diff(b) <= 2);
                assert!(is_same, "{:?} for {there:?} at {x}, {y}", pixel.0);
            }
        }
    }

    #[test]
    fn it_has_the_pixels_of_an_export_of_its_size() {
        for (layout, photo) in [
            (BorderLayout::Tiers, (600, 400)),
            (BorderLayout::RecipeCard, (400, 600)),
            (BorderLayout::BottomBar, (900, 400)),
        ] {
            let wanted = wanted(layout, photo);
            let frame = BorderFrame::new(&wanted.border, &wanted.words, photo);
            let placed = frame.placed_within(WINDOW);
            let [_, _, width, height] = placed.photo;
            // The photo as export makes it: at this size already.
            let photo = picture(width, height);
            let export = frame.draw(&photo, &placed);
            let mut harness = shown(wanted, &photo);
            let window = harness.render().unwrap();
            let left = (WINDOW[0] - export.width).div_ceil(2);
            let top = (WINDOW[1] - export.height).div_ceil(2);
            let mut most = 0;
            for (i, pixel) in export.pixels.as_chunks::<3>().0.iter().enumerate() {
                let (x, y) = (i as u32 % export.width, i as u32 / export.width);
                let shown = window.get_pixel(left + x, top + y).0;
                for (a, b) in pixel.iter().zip(shown) {
                    most = most.max(a.abs_diff(b));
                }
            }
            assert!(most <= 2, "{layout:?}: {most} apart");
        }
    }
}
