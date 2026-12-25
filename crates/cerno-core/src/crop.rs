//! A photo's crop (D-04): which part of the photo it keeps. The `xmp` module reads and writes it.

use crate::thumb::orient_point;

/// Steps in a crop's edges across the photo. The sidecar holds six decimals, as Adobe's apps write
/// them, so a crop reads back the same.
const STEPS: f64 = 1e6;

/// A crop. Its edges are parts of the photo's width and height, from 0 at the left and the top to 1 at
/// the right and the bottom. As Adobe's apps have it, they're measured on the photo as its files store
/// it, before any turn. So a saved crop turns with the photo (D-105), and the sidecar's fields stay the
/// same. `upright` gives the crop of the photo as it shows, and `stored` goes the other way.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crop {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
}

impl Crop {
    /// The crop with these edges: left, top, right and bottom. An edge outside the photo counts as the
    /// photo's own. None when nothing is left between two edges, or one isn't a number.
    pub fn new(edges: [f64; 4]) -> Option<Crop> {
        let [left, top, right, bottom] =
            edges.map(|edge| (edge.clamp(0.0, 1.0) * STEPS).round() / STEPS);
        // A NaN edge fails both.
        (left < right && top < bottom).then_some(Crop {
            left,
            top,
            right,
            bottom,
        })
    }

    /// The left, top, right and bottom edges.
    pub fn edges(&self) -> [f64; 4] {
        [self.left, self.top, self.right, self.bottom]
    }

    /// This crop of the stored photo, as a crop of the photo turned by the EXIF `orientation`.
    pub fn upright(self, orientation: u16) -> Crop {
        let [ax, ay] = orient_point([self.left, self.top], orientation);
        let [bx, by] = orient_point([self.right, self.bottom], orientation);
        Crop::new([ax.min(bx), ay.min(by), ax.max(bx), ay.max(by)])
            .expect("a crop turned by 90° is as big as before")
    }

    /// The part of a `width` × `height` picture that this crop keeps, in whole pixels: its left and top,
    /// then its width and height, which are at least 1.
    pub(crate) fn pixels(&self, (width, height): (u32, u32)) -> [u32; 4] {
        let side = |start: f64, end: f64, long: u32| {
            let at = |edge: f64| (edge * f64::from(long)).round() as u32;
            let first = at(start).min(long.saturating_sub(1));
            (first, at(end).max(first + 1) - first)
        };
        let (left, wide) = side(self.left, self.right, width);
        let (top, high) = side(self.top, self.bottom, height);
        [left, top, wide, high]
    }

    /// This crop of the photo turned by the EXIF `orientation`, as a crop of the stored photo.
    pub fn stored(self, orientation: u16) -> Crop {
        // A quarter turn is taken back by the other one. Every other orientation takes itself back.
        self.upright(match orientation {
            6 => 8,
            8 => 6,
            same => same,
        })
    }
}

/// The crop in a sidecar, whichever app wrote it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SavedCrop {
    Straight(Crop),
    /// Another app turned the crop by an angle, which Cerno's crops can't be. Cerno leaves it as it is
    /// and doesn't apply it (O-20).
    Tilted,
}

impl SavedCrop {
    /// The crop, when it's one that Cerno applies.
    pub fn straight(self) -> Option<Crop> {
        match self {
            SavedCrop::Straight(crop) => Some(crop),
            SavedCrop::Tilted => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_crop_has_room_between_its_edges_and_lies_in_the_photo() {
        let edges = |edges| Crop::new(edges).map(|crop| crop.edges());
        assert_eq!(edges([0.1, 0.2, 0.9, 0.8]), Some([0.1, 0.2, 0.9, 0.8]));
        assert_eq!(edges([-0.1, 0.0, 1.5, 1.0]), Some([0.0, 0.0, 1.0, 1.0]));
        assert_eq!(
            edges([0.123_456_789, 0.0, 1.0, 1.0]),
            Some([0.123_457, 0.0, 1.0, 1.0])
        );
        for none in [
            [0.5, 0.0, 0.5, 1.0],
            [0.0, 0.5, 1.0, 0.5],
            [0.9, 0.0, 0.1, 1.0],
            [0.0, 0.9, 1.0, 0.1],
            [f64::NAN, 0.0, 1.0, 1.0],
            [0.0, 0.0, 1.0, f64::NAN],
        ] {
            assert_eq!(edges(none), None, "{none:?}");
        }
    }

    #[test]
    fn a_crop_turns_with_the_photo_and_back() {
        // The top left of the stored photo, wider than it's high.
        let crop = Crop::new([0.0, 0.0, 0.5, 0.25]).unwrap();
        for (orientation, upright) in [
            (1, [0.0, 0.0, 0.5, 0.25]),
            (2, [0.5, 0.0, 1.0, 0.25]),
            (3, [0.5, 0.75, 1.0, 1.0]),
            (4, [0.0, 0.75, 0.5, 1.0]),
            (5, [0.0, 0.0, 0.25, 0.5]),
            (6, [0.75, 0.0, 1.0, 0.5]),
            (7, [0.75, 0.5, 1.0, 1.0]),
            (8, [0.0, 0.5, 0.25, 1.0]),
        ] {
            let turned = crop.upright(orientation);
            assert_eq!(turned.edges(), upright, "{orientation}");
            assert_eq!(turned.stored(orientation), crop, "{orientation}");
        }
    }

    #[test]
    fn a_crop_keeps_whole_pixels_and_at_least_one() {
        let pixels = |edges, size| Crop::new(edges).unwrap().pixels(size);
        assert_eq!(
            pixels([0.25, 0.5, 0.75, 1.0], (600, 400)),
            [150, 200, 300, 200]
        );
        assert_eq!(pixels([0.0, 0.0, 1.0, 1.0], (7, 5)), [0, 0, 7, 5]);
        // Less than a pixel wide, in the middle and at the far edge.
        assert_eq!(pixels([0.5, 0.0, 0.501, 1.0], (10, 10)), [5, 0, 1, 10]);
        assert_eq!(pixels([0.999, 0.0, 1.0, 1.0], (10, 10)), [9, 0, 1, 10]);
    }

    #[test]
    fn the_thinnest_crop_can_be_turned() {
        let thin = Crop::new([0.333_333, 0.0, 0.333_334, 1.0]).unwrap();
        for orientation in 1..=8 {
            assert_eq!(thin.upright(orientation).stored(orientation), thin);
        }
    }
}
