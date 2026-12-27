//! A photo's crop (D-04): which part of the photo it keeps. The `xmp` module reads and writes it.

use crate::thumb::{fit, orient_point};

/// Steps in a crop's edges across the photo, and in a border's width. The sidecar holds six decimals,
/// as Adobe's apps write them, so both read back the same.
pub(crate) const STEPS: f64 = 1e6;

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
    pub fn pixels(&self, (width, height): (u32, u32)) -> [u32; 4] {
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

/// How to make a picture from a stored photo: how big, and which part of it to keep. It's worked out from
/// the photo's own size, before any turn, so a crop keeps the same pixels whichever way it's turned.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cut {
    /// The long side that the whole photo needs, so that the part kept is as big as asked for.
    long: u32,
    /// The part to keep, and the width and height to make it. None keeps the whole photo.
    keep: Option<(Crop, (u32, u32))>,
}

impl Cut {
    /// The whole photo, at most `long` px on its long side.
    pub fn whole(long: u32) -> Cut {
        Cut { long, keep: None }
    }

    /// The part that `crop` keeps of a photo `stored` in size, at most `long` px on its long side. It
    /// never grows. A crop that keeps every pixel counts as none.
    pub fn new(stored: (u32, u32), crop: Option<Crop>, long: u32) -> Cut {
        let part = crop.map(|crop| (crop, crop.pixels(stored)));
        let Some((crop, [_, _, width, height])) =
            part.filter(|(_, [.., width, height])| (*width, *height) != stored)
        else {
            return Cut::whole(long.min(stored.0.max(stored.1)));
        };
        let kept = fit(width, height, long);
        // As much bigger than the part it keeps as the photo is, so never more than the photo's own size.
        let whole = u64::from(stored.0.max(stored.1)) * u64::from(kept.0.max(kept.1));
        Cut {
            long: whole.div_ceil(u64::from(width.max(height))) as u32,
            keep: Some((crop, kept)),
        }
    }

    pub fn long(&self) -> u32 {
        self.long
    }

    /// Whether a part of the photo is left out.
    pub fn crops(&self) -> bool {
        self.keep.is_some()
    }

    /// The part to keep of the photo made `size` big, as `Crop::pixels` gives it, and the width and height
    /// to make it. None keeps the whole photo.
    pub fn part(&self, size: (u32, u32)) -> Option<([u32; 4], (u32, u32))> {
        self.keep.map(|(crop, kept)| (crop.pixels(size), kept))
    }

    /// Whether a smaller copy of the photo, `size` big, has all the pixels this asks for.
    pub fn fits_in(&self, size: (u32, u32)) -> bool {
        match self.part(size) {
            Some(([_, _, width, height], kept)) => width >= kept.0 && height >= kept.1,
            None => self.long <= size.0.max(size.1),
        }
    }
}

/// The crop in a sidecar, whichever app wrote it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SavedCrop {
    Straight(Crop),
    /// Another app turned the crop by an angle, which Cerno's crops can't be. Cerno leaves it as it is
    /// and doesn't apply it (D-184).
    Tilted,
    /// It can't be read, as with a missing edge. Cerno doesn't apply it either, and leaves it as it is until
    /// the user saves a new crop or removes this one.
    Damaged,
}

impl SavedCrop {
    /// The crop, when it's one that Cerno applies. One that keeps the whole photo is none.
    pub fn applied(self) -> Option<Crop> {
        match self {
            SavedCrop::Straight(crop) => {
                Some(crop).filter(|crop| crop.edges() != [0.0, 0.0, 1.0, 1.0])
            }
            SavedCrop::Tilted | SavedCrop::Damaged => None,
        }
    }

    /// Whether the user can remove it in crop mode. One that keeps the whole photo looks like none there.
    pub fn is_removable(self) -> bool {
        self == SavedCrop::Damaged || self.applied().is_some()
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
    fn a_tilted_crop_and_one_of_the_whole_photo_arent_applied() {
        let crop = |edges| SavedCrop::Straight(Crop::new(edges).unwrap()).applied();
        assert_eq!(crop([0.0, 0.0, 1.0, 1.0]), None);
        let most = [0.0, 0.0, 1.0, 0.999];
        assert_eq!(crop(most), Crop::new(most));
        assert_eq!(SavedCrop::Tilted.applied(), None);
        assert_eq!(SavedCrop::Damaged.applied(), None);
    }

    #[test]
    fn crop_mode_removes_a_crop_that_shows_and_one_that_cant_be_read() {
        let straight = |edges| SavedCrop::Straight(Crop::new(edges).unwrap());
        assert!(straight([0.0, 0.0, 1.0, 0.999]).is_removable());
        assert!(SavedCrop::Damaged.is_removable());
        assert!(!straight([0.0, 0.0, 1.0, 1.0]).is_removable());
        assert!(!SavedCrop::Tilted.is_removable());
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
    fn a_preview_with_enough_pixels_of_the_crop_will_do() {
        let crop = |edges| Cut::new((7728, 5152), Crop::new(edges), 2048);
        // The whole photo would have to be 4418 px, but the preview's part is 2048 px all the same.
        let cut = crop([0.0, 0.0, 0.4637, 0.5]);
        assert_eq!(cut.long(), 4418);
        assert!(cut.fits_in((4416, 2944)));
        assert!(!crop([0.0, 0.0, 0.46, 0.5]).fits_in((4416, 2944)));
    }

    #[test]
    fn the_thinnest_crop_can_be_turned() {
        let thin = Crop::new([0.333_333, 0.0, 0.333_334, 1.0]).unwrap();
        for orientation in 1..=8 {
            assert_eq!(thin.upright(orientation).stored(orientation), thin);
        }
    }
}
