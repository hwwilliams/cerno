//! Sharpens a picture, for a developed raw, which is softer than the camera JPEG (D-108).
//!
//! A slightly blurred copy of the picture shows how much detail the blur takes away. Adding that
//! detail once more makes the picture sharper. Added without a limit, it draws a bright line along
//! the light side of an edge, and a dark one along the other. So each pixel stays between the
//! darkest and the lightest of the pixels around it, and an edge gets steeper without lines.
//!
//! Only the brightness is sharpened, which leaves the colour noise as it is. A colour already at
//! its limit, such as a full red, stays there while the other two change. The strength was
//! tuned against the samples' camera JPEGs.

use std::array;

use rayon::prelude::*;

/// How far the blur reaches, in pixels.
const REACH: usize = 3;

/// The blur's weights, from the pixel itself outwards: a bell curve of 1 px, adding up to 1 over
/// both sides.
const WEIGHTS: [f32; REACH + 1] = [0.399_05, 0.242_04, 0.054_01, 0.004_43];

/// Sharpens `pixels`, which hold the red, green and blue of each pixel in rows `width` px long.
pub(crate) fn sharpen(width: usize, pixels: &mut [u8]) {
    if width == 0 || pixels.len() < width * 3 {
        return;
    }
    let mut light = vec![0.0f32; pixels.len() / 3];
    (light.par_iter_mut())
        .zip(pixels.par_chunks_exact(3))
        .for_each(|(light, px)| *light = brightness(px));
    let last = light.len() / width - 1;
    let row_at = |y: usize| &light[y * width..][..width];
    pixels
        .par_chunks_exact_mut(width * 3)
        .enumerate()
        .for_each_init(
            || vec![0.0f32; width],
            |down, (y, row)| {
                // The rows above and below, by how far. Past the picture's edge, its last row repeats.
                let above: [&[f32]; REACH + 1] = array::from_fn(|i| row_at(y.saturating_sub(i)));
                let below: [&[f32]; REACH + 1] = array::from_fn(|i| row_at((y + i).min(last)));
                // Blurred down the columns first, and then along the row.
                for (x, down) in down.iter_mut().enumerate() {
                    *down = blur(above[0][x], |i| above[i][x] + below[i][x]);
                }
                let near = [above[1], above[0], below[1]];
                for (x, px) in row.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                    let blurred = blur(down[x], |i| {
                        down[x.saturating_sub(i)] + down[(x + i).min(width - 1)]
                    });
                    let around = x.saturating_sub(1)..=(x + 1).min(width - 1);
                    let (mut darkest, mut lightest) = (f32::MAX, f32::MIN);
                    for v in near.iter().flat_map(|row| &row[around.clone()]) {
                        darkest = darkest.min(*v);
                        lightest = lightest.max(*v);
                    }
                    let light = near[1][x];
                    let sharp = (light + (light - blurred)).clamp(darkest, lightest);
                    for v in px {
                        *v = (f32::from(*v) + sharp - light).round() as u8;
                    }
                }
            },
        );
}

/// One step of the blur: a pixel's `middle` value with those around it in a line. `pair` gives the
/// sum of the two values that far away.
fn blur(middle: f32, pair: impl Fn(usize) -> f32) -> f32 {
    WEIGHTS[0] * middle + (1..=REACH).map(|i| WEIGHTS[i] * pair(i)).sum::<f32>()
}

/// How bright a pixel looks, from 0 to 255.
pub(crate) fn brightness(px: &[u8]) -> f32 {
    0.299 * f32::from(px[0]) + 0.587 * f32::from(px[1]) + 0.114 * f32::from(px[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Grey pixels, one for each of `values`.
    fn grey(values: impl IntoIterator<Item = u8>) -> Vec<u8> {
        values.into_iter().flat_map(|v| [v; 3]).collect()
    }

    const EDGE: [u8; 12] = [50, 50, 50, 50, 70, 110, 150, 190, 210, 210, 210, 210];

    #[test]
    fn a_soft_edge_gets_steeper_with_no_lines_along_it() {
        let across = grey(EDGE.repeat(9));
        let down = grey(EDGE.into_iter().flat_map(|v| [v; 9]));
        // Each picture's width, and a line across its edge: where it starts, and the step.
        for (picture, width, start, step) in [(across, 12, 4 * 12, 1), (down, 9, 4, 9)] {
            let mut sharp = picture;
            sharpen(width, &mut sharp);
            let line: Vec<u8> = (0..12).map(|i| sharp[(start + i * step) * 3]).collect();
            assert!(line[4] < 70 && line[7] > 190, "steeper: {line:?}");
            assert!(line.windows(2).all(|w| w[0] <= w[1]), "{line:?}");
            assert_eq!((line[0], line[11]), (50, 210), "no lines: {line:?}");
        }
    }

    #[test]
    fn a_plain_picture_stays_as_it_is_and_so_does_a_hard_edge() {
        let plain = [200u8, 30, 90].repeat(70);
        let hard = grey([[0u8; 5], [255; 5]].concat().repeat(7));
        for picture in [plain, hard] {
            let mut sharp = picture.clone();
            sharpen(10, &mut sharp);
            assert_eq!(sharp, picture);
        }
    }

    #[test]
    fn green_looks_brightest_and_blue_darkest() {
        for (pixel, looks) in [
            ([100, 0, 0], 29.9),
            ([0, 100, 0], 58.7),
            ([0, 0, 100], 11.4),
            ([100; 3], 100.0),
        ] {
            assert!((brightness(&pixel) - looks).abs() < 0.01, "{pixel:?}");
        }
    }

    #[test]
    fn the_colours_keep_their_distance() {
        let mut sharp: Vec<u8> = EDGE
            .repeat(9)
            .iter()
            .flat_map(|v| [v + 20, *v, v - 20])
            .collect();
        let soft = sharp.clone();
        sharpen(12, &mut sharp);
        assert_ne!(sharp, soft);
        for px in sharp.chunks(3) {
            assert_eq!((px[0] - px[1], px[1] - px[2]), (20, 20));
        }
    }

    #[test]
    fn a_picture_smaller_than_the_blur_is_fine() {
        for (width, height) in [(1, 1), (2, 1), (1, 3), (2, 2)] {
            let mut pixels = grey((0..width * height).map(|i| i as u8 * 40));
            sharpen(width, &mut pixels);
            assert_eq!(pixels.len(), width * height * 3);
        }
        sharpen(0, &mut []);
        sharpen(4, &mut []);
    }

    #[test]
    fn the_blur_leaves_the_brightness_as_it_is() {
        let total = WEIGHTS[0] + 2.0 * WEIGHTS[1..].iter().sum::<f32>();
        assert!((total - 1.0).abs() < 1e-4, "{total}");
    }
}
