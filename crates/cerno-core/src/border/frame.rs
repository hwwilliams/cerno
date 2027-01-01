//! A photo with its border around it: how large both are together, and where the photo and the text go.

use super::layout::{Caption, caption};
use super::letters::draw;
use super::{Border, BorderWords};
use crate::picture::MOST_CAMERA_PIXELS;
use crate::sharpen::brightness;
use crate::thumb::{Rgb, fit};

/// The long side of the photo, in the units that the frame is measured in.
const LONG: f64 = 1000.0;

/// The room around the text, on every side.
const PADDING: f64 = 26.0;

/// The longest side that libjpeg-turbo writes, which is a little less than a JPEG can have.
const MOST_SIDE: f64 = 65_500.0;

/// The most pixels of a photo with its border. A square around a narrow photo has many more than the
/// photo, so the photo is made smaller when they would be more than twice the most it can have.
const MOST_PIXELS: f64 = 2.0 * MOST_CAMERA_PIXELS as f64;

/// The text's colour on a light border and on a dark one.
const DARK_INK: [u8; 3] = [0x2a, 0x2a, 0x2c];
const LIGHT_INK: [u8; 3] = [0xe4, 0xe4, 0xe8];

/// Where a photo with its border goes at one size, in whole pixels.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    /// The width and height of the photo and its border together.
    pub size: (u32, u32),
    /// The photo's left, top, width and height.
    pub photo: [u32; 4],
    /// The pixels in one of the frame's units.
    scale: f64,
}

/// The text of a border, drawn on the border's colour.
#[derive(Debug)]
pub struct DrawnText {
    /// Its left and top in the photo and its border together, in pixels.
    pub at: [u32; 2],
    pub picture: Rgb,
}

/// A border around a photo, measured in units of which the photo's long side has 1000. So one frame fits
/// the photo at every size.
#[derive(Debug, Clone, PartialEq)]
pub struct BorderFrame {
    /// The photo's own size, in pixels.
    full: (u32, u32),
    colour: [u8; 3],
    /// The width and height of the photo and its border together.
    size: [f64; 2],
    /// The photo's left, top, width and height.
    photo: [f64; 4],
    /// The text, at its place in the frame.
    caption: Option<Caption>,
}

impl BorderFrame {
    /// The frame that `border` puts around a photo with these sides, which are what's left of a photo
    /// with a crop. `words` is its text.
    pub fn new(border: &Border, words: &BorderWords, full: (u32, u32)) -> BorderFrame {
        let sides = [full.0, full.1].map(|side| f64::from(side.max(1)));
        let unit = LONG / sides[0].max(sides[1]);
        let [width, height] = sides.map(|side| side * unit);

        let edge = border.width() * LONG;
        // The padding would leave a very narrow photo no room for text.
        let beside = PADDING.min(width / 10.0);
        let mut caption = caption(words, border.layout, width - 2.0 * beside);
        // The text goes in the bottom border, which grows with it.
        let below = (caption.as_ref()).map_or(edge, |text| edge.max(text.height + 2.0 * PADDING));

        let even = [width + 2.0 * edge, edge + height + below];
        let mut size = even;
        if let Some((across, down)) = border.shape.ratio() {
            let ratio = f64::from(across) / f64::from(down);
            if even[0] < even[1] * ratio {
                size[0] = even[1] * ratio;
            } else {
                size[1] = even[0] / ratio;
            }
        }
        // What the shape adds is split evenly, so the text stays right below the photo.
        let left = (size[0] - width) / 2.0;
        let top = edge + (size[1] - even[1]) / 2.0;
        if let Some(text) = &mut caption {
            text.move_by(left + beside, top + height + (below - text.height) / 2.0);
        }
        BorderFrame {
            full,
            colour: border.colour,
            size,
            photo: [left, top, width, height],
            caption,
        }
    }

    /// Where the photo and its border go when both together are at most `long` px on their long side, or
    /// at full size. The photo never grows.
    pub fn placed(&self, long: Option<u32>) -> Placed {
        let [width, height] = self.size;
        let most = long.map_or(MOST_SIDE, |long| f64::from(long).min(MOST_SIDE));
        let scale = (f64::from(self.full.0.max(self.full.1)) / LONG)
            .min(most / width.max(height))
            .min((MOST_PIXELS / (width * height)).sqrt());
        self.around(fit(self.full.0, self.full.1, long_side(scale)), scale)
    }

    /// Where the photo and its border go when both together fill this width or height, as in the window.
    /// That can leave a pixel free, since the long side comes in whole pixels, as an export's does. So an
    /// export of that size is the same. A small photo grows, as it does when it's shown without a border.
    pub fn placed_within(&self, within: [u32; 2]) -> Placed {
        let [width, height] = within.map(|side| f64::from(side.max(1)));
        let long = self.size[0].max(self.size[1]);
        let most = long * (width / self.size[0]).min(height / self.size[1]);
        // A hair more, as in `long_side`.
        let scale = (most + 1e-6).floor().max(1.0) / long;
        let whole = f64::from(long_side(scale)) / LONG;
        let side = |side: f64| ((side * whole).round() as u32).max(1);
        self.around((side(self.photo[2]), side(self.photo[3])), scale)
    }

    /// Where a photo of this size goes, with a border that's `scale` times as large as the frame's units.
    fn around(&self, photo: (u32, u32), scale: f64) -> Placed {
        let whole = |side: usize, photo: u32| {
            if self.size[side] == self.photo[side + 2] {
                return photo;
            }
            photo.max((self.size[side] * scale).round() as u32)
        };
        let size = (whole(0, photo.0), whole(1, photo.1));
        let top = ((self.photo[1] * scale).round() as u32).min(size.1 - photo.1);
        Placed {
            size,
            photo: [(size.0 - photo.0) / 2, top, photo.0, photo.1],
            scale,
        }
    }

    /// `picture` with its border, as `placed` has them. The picture is the photo, upright and cropped.
    /// When it's another size than `placed` says, the border is made to fit it.
    pub fn draw(&self, picture: &Rgb, placed: &Placed) -> Rgb {
        let sides = (picture.width, picture.height);
        let placed = match placed.photo {
            [_, _, width, height] if (width, height) == sides => *placed,
            // Its short side was rounded another way, so the border keeps its size.
            [_, _, width, height] if width.max(height) == sides.0.max(sides.1) => {
                self.around(sides, placed.scale)
            }
            _ => self.around(sides, f64::from(sides.0.max(sides.1)) / LONG),
        };
        let (width, height) = placed.size;
        let mut whole = Rgb {
            width,
            height,
            pixels: self.colour.repeat(width as usize * height as usize),
        };
        let [left, top, ..] = placed.photo;
        put(&mut whole, picture, [left, top]);
        if let Some(text) = self.text(&placed) {
            put(&mut whole, &text.picture, text.at);
        }
        whole
    }

    /// The border's text, as `placed` has it. None when it has none, or no room for any.
    pub fn text(&self, placed: &Placed) -> Option<DrawnText> {
        let text = self.caption.as_ref()?;
        let Placed { size, photo, scale } = *placed;
        let [left, top, width, height] = photo;
        let below = top + height;
        let end = ((text.top + text.height + PADDING) * scale).ceil() as u32;
        let part = [left, below, width, end.min(size.1).saturating_sub(below)];
        // The text goes by the photo's place in whole pixels.
        let origin = [
            f64::from(left) - self.photo[0] * scale,
            f64::from(below) - (self.photo[1] + self.photo[3]) * scale,
        ];
        let colours = [self.ink(), self.colour];
        let picture = draw(&text.runs, text.rule, colours, part, origin, scale)?;
        Some(DrawnText {
            at: [left, below],
            picture,
        })
    }

    /// The text's colour, which shows on the border's.
    fn ink(&self) -> [u8; 3] {
        if brightness(&self.colour) > 127.5 {
            DARK_INK
        } else {
            LIGHT_INK
        }
    }
}

/// Puts `part` into `whole` with its top left corner `at` there. It has to fit.
fn put(whole: &mut Rgb, part: &Rgb, [left, top]: [u32; 2]) {
    let row = whole.width as usize * 3;
    let rows = whole.pixels[top as usize * row..].chunks_exact_mut(row);
    for (to, from) in rows.zip(part.pixels.chunks_exact(part.width as usize * 3)) {
        to[left as usize * 3..][..from.len()].copy_from_slice(from);
    }
}

/// The photo's long side in whole pixels, with this many in one of the frame's units.
fn long_side(scale: f64) -> u32 {
    // A hair more, since 1440 / 1000 × 1000 can come out just below 1440.
    ((LONG * scale + 1e-6) as u32).max(1)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::super::layout::tests::sample_words;
    use super::super::{BorderLayout, BorderShape, BorderText};
    use super::*;

    fn border(width: f64, shape: BorderShape, layout: BorderLayout) -> Border {
        Border::new([255; 3], width, shape, layout, BorderText::default()).unwrap()
    }

    /// The photos that the layouts were measured with: a landscape, a portrait, and a crop.
    const LANDSCAPE: (u32, u32) = (6000, 4000);
    const PORTRAIT: (u32, u32) = (4000, 6000);
    const CROP: (u32, u32) = (3750, 4000);

    /// The text's place, by its left and by the top of its letters.
    fn place(frame: &BorderFrame, text: &str) -> [f64; 2] {
        let runs = &frame.caption.as_ref().unwrap().runs;
        let run = runs.iter().find(|run| run.text == text);
        let run = run.unwrap_or_else(|| panic!("{text} in {runs:?}"));
        [
            run.left,
            run.baseline - super::super::letters::ASCENT * run.style.size,
        ]
    }

    #[test]
    fn each_layout_is_as_designed() {
        use BorderLayout::*;
        // Measured in the clickable mockup that #554 deleted, drawn by Chrome. Its text is up to 3% wider or
        // narrower, so a place that depends on the text's width is less exact.
        for (layout, photo, size, places) in [
            (
                Tiers,
                LANDSCAPE,
                [1080.0, 950.1],
                [
                    ("FUJIFILM X100VI", [451.4, 736.3]),
                    ("LECIA X", [411.9, 803.6]),
                    ("2026-12-20", [66.0, 897.1]),
                    ("2026-12-20_0001", [860.2, 897.1]),
                ],
            ),
            (
                Tiers,
                PORTRAIT,
                [746.7, 1311.5],
                [
                    ("FUJIFILM X100VI", [286.0, 1069.5]),
                    ("LECIA X", [245.5, 1137.7]),
                    ("2026-12-20", [66.0, 1259.3]),
                    ("2026-12-20_0001", [523.2, 1259.3]),
                ],
            ),
            (
                TwoColumns,
                LANDSCAPE,
                [1080.0, 964.9],
                [
                    ("FUJIFILM X100VI", [66.0, 759.4]),
                    ("1/250 s", [66.0, 827.6]),
                    ("2026-12-20_0001", [66.0, 888.8]),
                    ("WB", [496.1, 912.0]),
                ],
            ),
            (
                TwoColumns,
                PORTRAIT,
                [746.7, 1260.4],
                [
                    ("FUJIFILM X100VI", [66.0, 1088.1]),
                    ("1/250 s", [66.0, 1143.8]),
                    ("2026-12-20_0001", [66.0, 1193.7]),
                    ("WB", [257.9, 1212.6]),
                ],
            ),
            (
                TwoColumns,
                CROP,
                [1017.5, 1298.3],
                [
                    ("FUJIFILM X100VI", [66.0, 1093.5]),
                    ("1/250 s", [66.0, 1161.7]),
                    ("2026-12-20_0001", [66.0, 1222.9]),
                    ("WB", [433.5, 1246.1]),
                ],
            ),
            (
                RecipeCard,
                LANDSCAPE,
                [1080.0, 1072.2],
                [
                    ("FUJIFILM X100VI", [451.4, 737.0]),
                    ("Highlight", [531.6, 840.8]),
                    ("Off", [649.4, 924.9]),
                    ("2026-12-20", [66.0, 1018.4]),
                ],
            ),
            (
                RecipeCard,
                PORTRAIT,
                [746.7, 1405.5],
                [
                    ("FUJIFILM X100VI", [281.9, 1070.4]),
                    ("Highlight", [364.9, 1174.1]),
                    ("Off", [482.7, 1258.3]),
                    ("2026-12-20", [66.0, 1351.8]),
                ],
            ),
            (
                BottomBar,
                LANDSCAPE,
                [1080.0, 820.8],
                [
                    ("FUJIFILM X100VI", [66.0, 735.5]),
                    ("2026-12-20_0001", [204.8, 768.6]),
                    ("23 mm", [615.1, 735.5]),
                    ("LECIA X", [615.1, 768.6]),
                ],
            ),
            (
                BottomBar,
                PORTRAIT,
                [746.7, 1154.2],
                [
                    ("FUJIFILM X100VI", [66.0, 1074.1]),
                    ("2026-12-20_0001", [177.7, 1101.1]),
                    ("23 mm", [344.8, 1074.1]),
                    ("LECIA X", [344.8, 1101.1]),
                ],
            ),
        ] {
            let border = border(0.04, BorderShape::Even, layout);
            let frame = BorderFrame::new(&border, &sample_words(), photo);
            let near = |a: [f64; 2], b: [f64; 2], [x, y]: [f64; 2]| {
                (a[0] - b[0]).abs() < x && (a[1] - b[1]).abs() < y
            };
            let case = format!("{layout:?} {photo:?}");
            assert!(
                near(frame.size, size, [0.1, 3.5]),
                "{case} {:?}",
                frame.size
            );
            assert_eq!(frame.photo[..2], [40.0; 2], "{case}");
            for (text, there) in places {
                let here = place(&frame, text);
                assert!(near(here, there, [16.0, 2.0]), "{case} {text}: {here:?}");
            }
        }
    }

    #[test]
    fn a_shape_is_filled_evenly_and_the_text_stays_below_the_photo() {
        let words = sample_words();
        let layout = BorderLayout::Tiers;
        let even = BorderFrame::new(&border(0.04, BorderShape::Even, layout), &words, LANDSCAPE);
        for (shape, ratio) in [
            (BorderShape::Square, 1.0),
            (BorderShape::FourByFive, 0.8),
            (BorderShape::ThreeByFour, 0.75),
        ] {
            for photo in [LANDSCAPE, PORTRAIT, CROP, (6000, 100), (100, 6000)] {
                let frame = BorderFrame::new(&border(0.04, shape, layout), &words, photo);
                let [width, height] = frame.size;
                assert!((width / height - ratio).abs() < 1e-9, "{shape:?} {photo:?}");
                let [left, _, wide, _] = frame.photo;
                assert!((left - (width - left - wide)).abs() < 1e-9);
                assert!(left > 39.9 && frame.photo[1] > 39.9);
            }
            let frame = BorderFrame::new(&border(0.04, shape, layout), &words, LANDSCAPE);
            let below = |frame: &BorderFrame| {
                let [left, top] = place(frame, "2026-12-20");
                [left - frame.photo[0], top - frame.photo[1]]
            };
            let (here, there) = (below(&frame), below(&even));
            assert!((here[0] - there[0]).abs() < 1e-9 && (here[1] - there[1]).abs() < 1e-9);
        }
    }

    #[test]
    fn a_border_is_as_wide_as_it_is_set_and_grows_below_for_text() {
        let layout = BorderLayout::BottomBar;
        let none = BorderWords::default();
        let frame = |width, words| {
            BorderFrame::new(&border(width, BorderShape::Even, layout), words, (100, 50))
        };
        assert_eq!(frame(0.0, &none).size, [1000.0, 500.0]);
        assert_eq!(frame(0.12, &none).size, [1240.0, 740.0]);
        assert_eq!(frame(0.12, &none).photo, [120.0, 120.0, 1000.0, 500.0]);
        let words = sample_words();
        // The bar is 62.15 high, and has 26 above it and below it.
        let grown = frame(0.0, &words).size;
        assert_eq!(grown[0], 1000.0);
        assert!((grown[1] - 614.15).abs() < 1e-9, "{grown:?}");
        assert_eq!(frame(0.12, &words).size, [1240.0, 740.0]);
        // It's in the middle of a border with more room.
        let top = place(&frame(0.12, &words), "FUJIFILM X100VI")[1];
        assert!((620.0..655.0).contains(&top), "{top}");
    }

    #[test]
    fn the_text_shows_on_every_colour() {
        let ink = |colour| {
            let mut border = border(0.04, BorderShape::Even, BorderLayout::Tiers);
            border.colour = colour;
            BorderFrame::new(&border, &BorderWords::default(), (3, 2)).ink()
        };
        assert_eq!(ink([255; 3]), DARK_INK);
        assert_eq!(ink([0; 3]), LIGHT_INK);
        assert_eq!(ink([0, 255, 0]), DARK_INK);
        assert_eq!(ink([255, 0, 0]), LIGHT_INK);
        assert_eq!(ink([0, 0, 255]), LIGHT_INK);
    }

    #[test]
    fn the_long_side_asked_for_has_the_border_in_it() {
        let words = sample_words();
        for width in [0.0, 0.04, 0.12] {
            for shape in BorderShape::ALL {
                for photo in [LANDSCAPE, PORTRAIT, CROP, (6000, 90), (3, 6000)] {
                    let border = border(width, shape, BorderLayout::Tiers);
                    let frame = BorderFrame::new(&border, &words, photo);
                    for long in [1440, 1080, 997, 100] {
                        let placed = frame.placed(Some(long));
                        let (w, h) = placed.size;
                        assert_eq!(w.max(h), long, "{width} {shape:?} {photo:?}");
                        let [left, top, wide, high] = placed.photo;
                        assert!(left + wide <= w && top + high <= h);
                        assert!(w - 2 * left - wide <= 1, "it's in the middle");
                        if width == 0.0 && shape == BorderShape::Even {
                            assert_eq!((left, top, wide), (0, 0, w));
                        }
                    }
                    let [.., wide, high] = frame.placed(None).photo;
                    let whole = frame.placed(None).size;
                    let pixels = u64::from(whole.0) * u64::from(whole.1);
                    assert!((wide, high) == photo && pixels <= MOST_PIXELS as u64);
                    // A photo that's smaller than the size asked for keeps its own.
                    assert_eq!(frame.placed(Some(60_000)), frame.placed(None));
                }
            }
        }
    }

    #[test]
    fn a_photo_too_large_for_a_jpeg_with_its_border_is_made_smaller() {
        let words = BorderWords::default();
        let square = border(0.12, BorderShape::Square, BorderLayout::Tiers);
        for photo in [(60_000, 10), (16_384, 8192)] {
            let placed = BorderFrame::new(&square, &words, photo).placed(None);
            let (width, height) = placed.size;
            assert_eq!(width, height);
            assert!(f64::from(width) * f64::from(height) < MOST_PIXELS * 1.001);
            assert!(placed.photo[2] < photo.0);
        }
        // This one has few pixels, and only its long side is more than the encoder takes.
        let thin = border(0.01, BorderShape::Even, BorderLayout::Tiers);
        let placed = BorderFrame::new(&thin, &words, (65_000, 100)).placed(None);
        assert_eq!(placed.size.0, 65_500);
    }

    /// A photo of one colour that no border has.
    fn red(width: u32, height: u32) -> Rgb {
        Rgb {
            width,
            height,
            pixels: [200, 0, 0].repeat(width as usize * height as usize),
        }
    }

    /// The rows and columns of `drawn` that hold a pixel which `is`: the first and last of each.
    pub(crate) fn bounds(drawn: &Rgb, is: impl Fn([u8; 3]) -> bool) -> [u32; 4] {
        let mut found = [u32::MAX, u32::MAX, 0, 0];
        for (i, px) in drawn.pixels.as_chunks::<3>().0.iter().enumerate() {
            let (x, y) = (i as u32 % drawn.width, i as u32 / drawn.width);
            if is(*px) {
                found = [
                    found[0].min(x),
                    found[1].min(y),
                    found[2].max(x),
                    found[3].max(y),
                ];
            }
        }
        found
    }

    #[test]
    fn the_photo_is_whole_and_the_text_is_the_same_part_of_it_at_every_size() {
        for layout in BorderLayout::ALL {
            let frame = BorderFrame::new(
                &border(0.04, BorderShape::Square, layout),
                &sample_words(),
                CROP,
            );
            let mut parts = Vec::new();
            for long in [2000, 700] {
                let placed = frame.placed(Some(long));
                let [left, top, width, height] = placed.photo;
                let drawn = frame.draw(&red(width, height), &placed);
                assert_eq!((drawn.width, drawn.height), placed.size);
                let photo = bounds(&drawn, |px| px == [200, 0, 0]);
                assert_eq!(photo, [left, top, left + width - 1, top + height - 1]);
                // The letters have pixels as dark as this, and the bottom bar's thin line doesn't.
                let text = bounds(&drawn, |[r, g, b]| r == g && g.abs_diff(b) < 4 && r < 150);
                assert!(text[1] > top + height, "{layout:?} is below the photo");
                assert!(text[0] > left && text[2] < left + width);
                parts.push(text.map(|side| f64::from(side) / f64::from(long)));
            }
            for (large, small) in parts[0].iter().zip(parts[1]) {
                assert!((large - small).abs() < 0.004, "{layout:?} {parts:?}");
            }
        }
    }

    #[test]
    fn it_fills_the_window_and_is_drawn_there_as_an_export_of_that_size() {
        for layout in BorderLayout::ALL {
            for photo in [LANDSCAPE, PORTRAIT, CROP, (30, 20), (6000, 90)] {
                let border = border(0.04, BorderShape::Even, layout);
                let frame = BorderFrame::new(&border, &sample_words(), photo);
                for within in [[900, 500], [300, 700], [1, 1]] {
                    let placed = frame.placed_within(within);
                    let (width, height) = placed.size;
                    let case = format!("{layout:?} {photo:?} {within:?}: {placed:?}");
                    assert!(width <= within[0] && height <= within[1], "{case}");
                    assert!(width + 1 >= within[0] || height + 1 >= within[1], "{case}");
                    let [left, top, wide, high] = placed.photo;
                    assert!(left + wide <= width && top + high <= height, "{case}");
                }
            }
            // Also when the short side is the one that's full, and with no border at all.
            for (photo, width) in [((6000, 4000), 0.04), ((3750, 4000), 0.0), (CROP, 0.0)] {
                let border = border(width, BorderShape::Even, layout);
                for words in [sample_words(), BorderWords::default()] {
                    let frame = BorderFrame::new(&border, &words, photo);
                    for within in [[900, 501], [674, 741], [501, 900], [333, 1001]] {
                        let here = frame.placed_within(within);
                        let (width, height) = here.size;
                        let case = format!("{layout:?} {photo:?} {within:?}: {here:?}");
                        assert_eq!(here, frame.placed(Some(width.max(height))), "{case}");
                        assert!(width <= within[0] && height <= within[1], "{case}");
                        assert!(width + 1 >= within[0] || height + 1 >= within[1], "{case}");
                    }
                }
            }
            // An export that isn't bigger than the photo is the same, pixel for pixel.
            let border = border(0.04, BorderShape::Square, layout);
            let frame = BorderFrame::new(&border, &sample_words(), LANDSCAPE);
            let here = frame.placed_within([600, 900]);
            let export = frame.placed(Some(600));
            assert_eq!(here.size, export.size);
            assert_eq!(here.photo, export.photo);
            let [_, _, width, height] = here.photo;
            let drawn = frame.draw(&red(width, height), &export);
            let text = frame.text(&here).unwrap();
            for y in 0..text.picture.height {
                let from = |picture: &Rgb, x: u32, y: u32| {
                    let at = (y as usize * picture.width as usize + x as usize) * 3;
                    picture.pixels[at..][..width as usize * 3].to_vec()
                };
                let row = from(&drawn, text.at[0], text.at[1] + y);
                assert!(row == from(&text.picture, 0, y), "{layout:?}, row {y}");
            }
        }
        let bare = border(0.04, BorderShape::Even, BorderLayout::Tiers);
        let bare = BorderFrame::new(&bare, &BorderWords::default(), LANDSCAPE);
        assert!(bare.text(&bare.placed_within([900, 500])).is_none());
    }

    #[test]
    fn a_picture_of_another_size_gets_a_border_that_fits_it() {
        let border = border(0.1, BorderShape::Even, BorderLayout::Tiers);
        let frame = BorderFrame::new(&border, &BorderWords::default(), (4000, 2000));
        let drawn = frame.draw(&red(1000, 500), &frame.placed(None));
        assert_eq!((drawn.width, drawn.height), (1200, 700));
        assert_eq!(
            bounds(&drawn, |px| px == [200, 0, 0]),
            [100, 100, 1099, 599]
        );
        // One a pixel off, as when it's read at a quarter of its size, keeps the size asked for.
        let border = self::border(0.06, BorderShape::Even, BorderLayout::Tiers);
        let frame = BorderFrame::new(&border, &BorderWords::default(), (6000, 4001));
        let placed = frame.placed(Some(1440));
        assert_eq!(placed.photo[2..], [1285, 857]);
        let drawn = frame.draw(&red(1285, 858), &placed);
        assert_eq!((drawn.width, drawn.height), placed.size);
        assert_eq!(drawn.width, 1440);
        // The smallest there is, with text.
        let frame = BorderFrame::new(&border, &sample_words(), (1, 1));
        let drawn = frame.draw(&red(1, 1), &frame.placed(Some(1)));
        assert_eq!((drawn.width, drawn.height), (1, 1));
    }
}
