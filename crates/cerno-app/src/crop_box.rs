//! The box of a crop as crop mode draws it (D-25): how it's drawn, moved and resized, in whole pixels
//! of the photo as it shows.

use cerno_core::Crop;
use eframe::egui::{Pos2, Rect, Vec2};

/// The least part of the photo's width and height that a box drawn or resized by hand has.
const LEAST: f64 = 0.03;

/// How near an edge the pointer takes hold of it, in points.
const REACH: f32 = 12.0;

/// How far a box has to be from the photo's edge to say that it can move there, as a part of the photo.
const ROOM: f64 = 0.004;

/// Across, then down.
pub type Point = [f64; 2];

/// A crop's box. Its corners are at whole pixels, so a ratio stays the same wherever the box is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CropBox {
    /// The left and top.
    low: Point,
    /// The right and bottom.
    high: Point,
    /// The width and height of the photo.
    photo: Point,
}

/// Which end of the box, across or down.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    Low,
    High,
}

/// What a drag takes hold of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The whole box.
    Inside,
    /// An edge, or a corner, which is an edge across and one down.
    Edges([Option<End>; 2]),
    Outside,
}

/// The place `at` on the screen as pixels of the photo, which is `photo` big and shows in `picture`.
pub fn on_photo(at: Pos2, picture: Rect, photo: Point) -> Point {
    let part = (at - picture.min) / picture.size();
    [f64::from(part.x) * photo[0], f64::from(part.y) * photo[1]]
}

impl CropBox {
    /// The largest centered box in the shape of `ratio`, its long side first (D-34). On an upright photo
    /// the box is upright too.
    pub fn largest(photo: Point, ratio: (u8, u8)) -> CropBox {
        let (long, short) = (f64::from(ratio.0), f64::from(ratio.1));
        let shape = match photo[1] > photo[0] {
            true => short / long,
            false => long / short,
        };
        let size = if photo[0] / photo[1] > shape {
            [photo[1] * shape, photo[1]]
        } else {
            [photo[0], photo[0] / shape]
        };
        let size = size.map(|side| side.round().max(1.0));
        let low = [0, 1].map(|i| ((photo[i] - size[i]) / 2.0).floor().max(0.0));
        CropBox {
            low,
            high: [0, 1].map(|i| (low[i] + size[i]).min(photo[i])),
            photo,
        }
    }

    /// The box of `crop`, a crop of the photo as it shows: the pixels that export keeps.
    pub fn of(crop: Crop, photo: Point) -> CropBox {
        let [left, top, width, height] =
            (crop.pixels((photo[0] as u32, photo[1] as u32))).map(f64::from);
        CropBox {
            low: [left, top],
            high: [left + width, top + height],
            photo,
        }
    }

    /// The crop of the photo as it shows.
    pub fn crop(&self) -> Crop {
        let photo = [self.photo[0].max(1), self.photo[1].max(1)];
        let part = |at: Point, i: usize| at[i] / photo[i];
        let edges = [
            part(self.low, 0),
            part(self.low, 1),
            part(self.high, 0),
            part(self.high, 1),
        ];
        // Clamp and order the edges, ensuring they're far enough apart for Crop::new.
        let left = edges[0].clamp(0.0, 1.0);
        let top = edges[1].clamp(0.0, 1.0);
        let mut right = edges[2].clamp(left, 1.0);
        let mut bottom = edges[3].clamp(top, 1.0);
        // Ensure at least one step apart so rounding doesn't collapse them.
        const MIN_STEP: f64 = 1.0 / 1_000_000.0;
        if right - left < MIN_STEP {
            right = (left + MIN_STEP).min(1.0);
        }
        if bottom - top < MIN_STEP {
            bottom = (top + MIN_STEP).min(1.0);
        }
        Crop::new([left, top, right, bottom]).unwrap_or_else(|| {
            // Fallback: the whole photo. [0, 0, 1, 1] always produces a valid crop.
            Crop::new([0.0, 0.0, 1.0, 1.0]).unwrap()
        })
    }

    /// The width and height, in pixels.
    pub fn size(&self) -> Point {
        [0, 1].map(|i| self.high[i] - self.low[i])
    }

    /// Whether nothing of the photo is outside it.
    pub fn is_whole(&self) -> bool {
        self.low == [0.0; 2] && self.high == self.photo
    }

    /// This box moved by `by`, as far as the photo's edges let it.
    pub fn moved(&self, by: Point) -> CropBox {
        let size = self.size();
        let low = [0, 1].map(|i| {
            let most = self.photo[i] - size[i];
            (self.low[i] + by[i]).round().clamp(0.0, most)
        });
        CropBox {
            low,
            high: [0, 1].map(|i| low[i] + size[i]),
            ..*self
        }
    }

    /// This box moved so that its middle is at that of `other`, as far as the photo's edges let it.
    pub fn centred_on(&self, other: &CropBox) -> CropBox {
        let middle = |of: &CropBox, i: usize| (of.low[i] + of.high[i]) / 2.0;
        self.moved([0, 1].map(|i| middle(other, i) - middle(self, i)))
    }

    /// This box with those `edges` moved by `by`. An edge stops before the one across from it, and at the
    /// photo's.
    pub fn resized(&self, edges: [Option<End>; 2], by: Point) -> CropBox {
        let mut new = *self;
        for i in [0, 1] {
            let least = least(self.photo[i]).min(self.size()[i]);
            match edges[i] {
                Some(End::Low) => {
                    let most = self.high[i] - least;
                    new.low[i] = (self.low[i] + by[i]).round().clamp(0.0, most);
                }
                Some(End::High) => {
                    let lowest = self.low[i] + least;
                    new.high[i] = (self.high[i] + by[i]).round().clamp(lowest, self.photo[i]);
                }
                None => {}
            }
        }
        new
    }

    /// The box drawn from one corner to the other. None while it's too small.
    pub fn drawn(from: Point, to: Point, photo: Point) -> Option<CropBox> {
        let ends = [0, 1].map(|i| [from[i], to[i]].map(|at| at.round().clamp(0.0, photo[i])));
        let new = CropBox {
            low: ends.map(|[a, b]| a.min(b)),
            high: ends.map(|[a, b]| a.max(b)),
            photo,
        };
        let is_big = |i: usize| new.size()[i] >= least(photo[i]);
        (is_big(0) && is_big(1)).then_some(new)
    }

    /// Whether it can move to the left, up, to the right and down (D-34).
    pub fn room(&self) -> [bool; 4] {
        let before = |i: usize| self.low[i] / self.photo[i] > ROOM;
        let after = |i: usize| (self.photo[i] - self.high[i]) / self.photo[i] > ROOM;
        [before(0), before(1), after(0), after(1)]
    }

    /// Where it shows on the screen, on the photo's `picture`.
    pub fn on_screen(&self, picture: Rect) -> Rect {
        let at = |at: Point| {
            let part = [0, 1].map(|i| (at[i] / self.photo[i]) as f32);
            picture.lerp_inside(Vec2::from(part))
        };
        Rect::from_min_max(at(self.low), at(self.high))
    }

    /// What a drag that starts `at` takes hold of. `shown` is where the box shows.
    pub fn hold(shown: Rect, at: Pos2) -> Hold {
        let axis = |at: f32, low: f32, high: f32| {
            // A small box still has a middle to move it by.
            let inside = REACH.min((high - low) / 4.0);
            if at < low - REACH || at > high + REACH {
                None
            } else if at < low + inside {
                Some(Some(End::Low))
            } else if at > high - inside {
                Some(Some(End::High))
            } else {
                Some(None)
            }
        };
        let across = axis(at.x, shown.left(), shown.right());
        let down = axis(at.y, shown.top(), shown.bottom());
        match (across, down) {
            (Some(None), Some(None)) => Hold::Inside,
            (Some(across), Some(down)) => Hold::Edges([across, down]),
            _ => Hold::Outside,
        }
    }
}

/// The least width or height of a box drawn by hand, on a photo with this one.
fn least(photo: f64) -> f64 {
    (photo * LEAST).ceil().clamp(1.0, photo.max(1.0))
}

#[cfg(test)]
mod tests {
    use eframe::egui::pos2;

    use super::*;

    /// The camera's full size.
    const PHOTO: Point = [7728.0, 5152.0];
    const UPRIGHT: Point = [5152.0, 7728.0];
    const RATIOS: [(u8, u8); 5] = [(3, 2), (1, 1), (5, 4), (4, 3), (16, 9)];

    fn at(low: Point, high: Point) -> CropBox {
        CropBox {
            low,
            high,
            photo: PHOTO,
        }
    }

    #[test]
    fn a_ratio_gives_the_largest_box_in_the_middle_and_is_upright_on_an_upright_photo() {
        let sizes = RATIOS.map(|ratio| CropBox::largest(PHOTO, ratio).size());
        let wide = [
            [7728.0, 5152.0],
            [5152.0, 5152.0],
            [6440.0, 5152.0],
            [6869.0, 5152.0],
            [7728.0, 4347.0],
        ];
        assert_eq!(sizes, wide);
        for (ratio, [long, short]) in RATIOS.into_iter().zip(wide) {
            let upright = CropBox::largest(UPRIGHT, ratio);
            assert_eq!(upright.size(), [short, long], "{ratio:?}");
            let sides = [0, 1].map(|i| upright.low[i] - (UPRIGHT[i] - upright.high[i]));
            assert!(sides.iter().all(|side| side.abs() <= 1.0), "{upright:?}");
        }
        assert!(CropBox::largest(PHOTO, (3, 2)).is_whole());
        // On photos of other shapes, down to a single pixel, it stays inside.
        for photo in [[1.0, 1.0], [1.0, 9000.0], [3.0, 2.0], [9000.0, 10.0]] {
            for ratio in RATIOS {
                let largest = CropBox::largest(photo, ratio);
                assert_eq!(CropBox::of(largest.crop(), photo), largest);
                let sides = [0, 1].map(|i| largest.size()[i] == photo[i]);
                assert!(sides.contains(&true), "{largest:?}");
            }
        }
    }

    #[test]
    fn a_box_moved_keeps_its_size_and_stops_at_the_photos_edges() {
        let square = CropBox::largest(PHOTO, (1, 1));
        for (by, left) in [(-500.4, 788.0), (1e9, 2576.0), (-1e9, 0.0)] {
            let moved = square.moved([by, by]);
            assert_eq!(moved.size(), square.size());
            assert_eq!(moved.low, [left, 0.0]);
            // Saved and read again, it's the same box.
            assert_eq!(CropBox::of(moved.crop(), PHOTO), moved);
        }
        assert_eq!(square.room(), [true, false, true, false]);
        assert_eq!(square.moved([1e9, 0.0]).room(), [true, false, false, false]);
        assert_eq!(CropBox::largest(PHOTO, (3, 2)).room(), [false; 4]);
        let corner = at([0.0, 0.0], [100.0, 200.0]);
        assert_eq!(corner.room(), [false, false, true, true]);
        assert_eq!(square.centred_on(&corner).low, [0.0, 0.0]);
    }

    #[test]
    fn an_edge_or_a_corner_resizes_the_box_and_stops_before_the_edge_across() {
        let start = at([1000.0, 1000.0], [3000.0, 2000.0]);
        use End::{High, Low};
        for (edges, by, low, high) in [
            (
                [Some(Low), None],
                [-300.0, 900.0],
                [700.0, 1000.0],
                [3000.0, 2000.0],
            ),
            (
                [None, Some(High)],
                [-300.0, 900.0],
                [1000.0, 1000.0],
                [3000.0, 2900.0],
            ),
            (
                [Some(High), Some(Low)],
                [50.4, 50.4],
                [1000.0, 1050.0],
                [3050.0, 2000.0],
            ),
            // Past the photo's edges.
            (
                [Some(Low), Some(High)],
                [-1e6, 1e6],
                [0.0, 1000.0],
                [3000.0, 5152.0],
            ),
            // Past the edges across.
            (
                [Some(Low), Some(High)],
                [1e6, -1e6],
                [2768.0, 1000.0],
                [3000.0, 1155.0],
            ),
        ] {
            assert_eq!(
                start.resized(edges, by),
                at(low, high),
                "{edges:?} by {by:?}"
            );
        }
        // One that another app made smaller than that can grow, and doesn't jump.
        let tiny = at([7700.0, 5140.0], [7710.0, 5145.0]);
        let both = [Some(Low), Some(High)];
        assert_eq!(tiny.resized(both, [0.0, 0.0]), tiny);
        assert_eq!(tiny.resized(both, [-90.0, 1e6]).high[1], 5152.0);
        assert_eq!(tiny.resized(both, [1e6, -1e6]), tiny);
    }

    #[test]
    fn a_box_is_drawn_from_any_corner_once_its_big_enough() {
        let drawn = |from, to| CropBox::drawn(from, to, PHOTO);
        let (a, b) = ([1000.0, 1000.0], [3000.2, 1999.9]);
        let expected = Some(at([1000.0, 1000.0], [3000.0, 2000.0]));
        assert_eq!(drawn(a, b), expected);
        assert_eq!(drawn(b, a), expected);
        assert_eq!(drawn([a[0], b[1]], [b[0], a[1]]), expected);
        assert_eq!(drawn(a, [1100.0, 3000.0]), None);
        assert_eq!(drawn(a, [3000.0, 1010.0]), None);
        assert!(drawn([-1e6, -1e6], [1e6, 1e6]).unwrap().is_whole());
        // On a photo of one pixel, that pixel is all there is.
        assert!(CropBox::drawn([0.0; 2], [1.0; 2], [1.0; 2]).is_some());
    }

    #[test]
    fn a_drag_takes_hold_of_an_edge_a_corner_the_inside_or_the_outside() {
        use End::{High, Low};
        let shown = Rect::from_min_max(pos2(100.0, 100.0), pos2(300.0, 200.0));
        for (x, y, expected) in [
            (200.0, 150.0, Hold::Inside),
            (95.0, 150.0, Hold::Edges([Some(Low), None])),
            (108.0, 150.0, Hold::Edges([Some(Low), None])),
            (305.0, 205.0, Hold::Edges([Some(High), Some(High)])),
            (200.0, 92.0, Hold::Edges([None, Some(Low)])),
            (80.0, 150.0, Hold::Outside),
            (200.0, 220.0, Hold::Outside),
            // In line with an edge, past the box.
            (100.0, 300.0, Hold::Outside),
        ] {
            assert_eq!(CropBox::hold(shown, pos2(x, y)), expected, "at {x}, {y}");
        }
        let small = Rect::from_center_size(pos2(50.0, 50.0), Vec2::splat(12.0));
        assert_eq!(CropBox::hold(small, small.center()), Hold::Inside);
    }

    #[test]
    fn a_place_on_the_screen_is_the_same_on_the_photo_at_any_zoom() {
        let photo = at([1932.0, 1288.0], [3864.0, 5152.0]);
        for picture in [
            Rect::from_min_size(pos2(12.0, 30.0), Vec2::new(600.0, 400.0)),
            Rect::from_min_size(pos2(-9000.0, -300.0), Vec2::new(61824.0, 41216.0)),
        ] {
            let shown = photo.on_screen(picture);
            assert_eq!(shown.min, picture.lerp_inside(Vec2::splat(0.25)));
            let back = on_photo(shown.min, picture, PHOTO);
            assert!(
                (0..2).all(|i| (back[i] - photo.low[i]).abs() < 0.5),
                "{back:?}"
            );
        }
    }
}
