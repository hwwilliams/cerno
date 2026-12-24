//! Checks developed raws against the two measures that tuned them, as Findings in docs/product.md
//! describes them: the brightness measure for the tone curve (D-106), and the fine detail for the
//! sharpening (D-108). Each sample pair's raw is developed and compared with its camera JPEG, so a
//! rawler update or a change to the develop code that undoes the tuning fails here.
//!
//! Needs the owner's sample photos, which git doesn't hold: `CERNO_SAMPLES`, or `test-photos` at
//! the repo root. Only numbers come out of it (D-20).
//!
//! cargo test --release -p cerno-core --test develop_quality -- --ignored --nocapture

use std::path::{Path, PathBuf};

use cerno_core::{Rgb, Size, develop_picture, load_picture, pair, scan_folder};

/// The best brightness measure found over `SAMPLES` when D-106 was tuned, with 0.75 stops more than
/// Cerno adds. The curve Cerno uses came to 582 then, and to 565 on 2026-12-24.
const TUNED_BRIGHTNESS: f32 = 575.0;

/// The most the brightness measure may come to: 5% above `TUNED_BRIGHTNESS`.
const MOST_BRIGHTNESS: f32 = TUNED_BRIGHTNESS * 1.05;

/// The share of the camera JPEGs' fine detail that the median developed raw must keep. It was 98%
/// on 2026-12-24. The 104% in Findings was measured on copies saved as JPEG, whose compression adds
/// noise that counts as fine detail.
const LEAST_DETAIL: f64 = 0.95;

/// The names of the sample pairs the limits were worked out on. The brightness measure adds up over
/// the pairs, so pairs added to the samples later are left out.
const SAMPLES: [&str; 13] = [
    "2026-12-20_0001",
    "2026-12-20_0002",
    "2026-12-20_0003",
    "2026-12-20_0004",
    "2026-12-20_0005",
    "2026-12-20_0022",
    "2026-12-20_0024",
    "2026-12-20_0032",
    "2026-12-20_0034",
    "2026-12-20_0037",
    "DSCF2446",
    "DSCF2453",
    "DSCF2460",
];

/// The long side both pictures are shrunk to for the brightness measure.
const BRIGHTNESS_SIDE: u32 = 600;

/// The points of each picture's pixels, darkest first, whose brightness is compared.
const POINTS: [f32; 5] = [0.05, 0.25, 0.5, 0.75, 0.95];

/// The side of the square the detail is measured in.
const TILE: usize = 400;

/// The blur whose difference from the picture is its finest detail, in pixels.
const FINE_BLUR: f32 = 0.7;

#[test]
#[ignore = "reads test-photos/, which git doesn't hold"]
fn developed_raws_keep_their_tuning() {
    let folder = sample_folder();
    let photos = scan_folder(&folder).unwrap_or_else(|e| {
        panic!(
            "can't read the samples at {}: {e}. Set CERNO_SAMPLES to their folder.",
            folder.display()
        )
    });
    let pairs: Vec<(PathBuf, PathBuf)> = photos
        .iter()
        .filter_map(|p| Some((p.raf()?.to_owned(), p.jpg()?.to_owned())))
        .filter(|(raf, _)| {
            SAMPLES
                .iter()
                .any(|name| raf.file_stem() == Some(name.as_ref()))
        })
        .collect();
    assert_eq!(
        pairs.len(),
        SAMPLES.len(),
        "the limits were set on the sample pairs {SAMPLES:?}, and some are missing"
    );
    let mut brightness = 0.0;
    let mut details = Vec::new();
    println!("photo                 brightness  detail");
    // One pair at a time, since a develop at full size takes about 1.2 GB.
    for (raf, jpg) in &pairs {
        let (gap, detail) = measure(raf, jpg);
        let name = raf.file_stem().unwrap().to_string_lossy();
        println!("{name:<22}{gap:>10.0}  {:>5.0}%", detail * 100.0);
        brightness += gap;
        details.push(detail);
    }
    details.sort_by(f64::total_cmp);
    let detail = details[details.len() / 2];
    println!(
        "brightness {brightness:.0} (at most {:.0}), median detail {:.0}% (at least {:.0}%)",
        MOST_BRIGHTNESS,
        detail * 100.0,
        LEAST_DETAIL * 100.0
    );
    assert!(
        brightness <= MOST_BRIGHTNESS,
        "the developed raws are further from their JPEGs' brightness: {brightness:.0}"
    );
    assert!(
        detail >= LEAST_DETAIL,
        "the developed raws hold less of their JPEGs' fine detail: {:.0}%",
        detail * 100.0
    );
}

/// The folder of the owner's sample files: `CERNO_SAMPLES`, or `test-photos` at the repo root.
fn sample_folder() -> PathBuf {
    std::env::var_os("CERNO_SAMPLES").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("../../test-photos"),
        Into::into,
    )
}

/// One pair's brightness gap and its share of the JPEG's fine detail.
fn measure(raf: &Path, jpg: &Path) -> (f32, f64) {
    // Each file as a photo of its own, so the RAF's raw is developed and the JPEG is read whole.
    let raf = pair([raf.to_owned()]).remove(0);
    let jpg = pair([jpg.to_owned()]).remove(0);
    let small = Size::long_side(BRIGHTNESS_SIDE);
    let gap = brightness_gap(
        &develop_picture(&raf, small, true).unwrap().rgb,
        &load_picture(&jpg, small).unwrap().rgb,
    );
    let whole = Size::long_side(u32::MAX);
    let developed = develop_picture(&raf, whole, true).unwrap().rgb;
    let jpeg = load_picture(&jpg, whole).unwrap().rgb;
    (gap, detail_share(&developed, &jpeg))
}

/// How far the brightness at each of `POINTS` in the developed raw lies from the JPEG's, added up
/// (D-106). The brightness is the luma by Rec. 709's weights, from 0 to 255.
fn brightness_gap(developed: &Rgb, jpeg: &Rgb) -> f32 {
    let points = |rgb: &Rgb| {
        let mut luma = luma(rgb, [0.2126, 0.7152, 0.0722]);
        luma.sort_by(f32::total_cmp);
        POINTS.map(|q| luma[((luma.len() - 1) as f32 * q) as usize])
    };
    let (d, j) = (points(developed), points(jpeg));
    d.iter().zip(j).map(|(d, j)| (d - j).abs()).sum()
}

/// The fine detail of the developed raw, as a share of the JPEG's, in the square where the JPEG
/// has most (D-108).
fn detail_share(developed: &Rgb, jpeg: &Rgb) -> f64 {
    assert_eq!(
        (developed.width, developed.height),
        (jpeg.width, jpeg.height),
        "the developed raw and the JPEG differ in size"
    );
    let (developed, jpeg) = (Luma::of(developed), Luma::of(jpeg));
    let (y, x) = jpeg.most_detailed_tile();
    let fine = |luma: &Luma| std_dev(&fine_detail(&luma.tile(y, x)));
    fine(&developed) / fine(&jpeg)
}

/// Each pixel's luma by the `weights` of red, green and blue, from 0 to 255.
fn luma(rgb: &Rgb, [r, g, b]: [f32; 3]) -> Vec<f32> {
    let pixels = rgb.pixels.as_chunks::<3>().0.iter();
    pixels
        .map(|p| r * f32::from(p[0]) + g * f32::from(p[1]) + b * f32::from(p[2]))
        .collect()
}

/// A picture's luma by Rec. 601's weights, from 0 to 255.
struct Luma {
    width: usize,
    height: usize,
    values: Vec<f32>,
}

impl Luma {
    fn of(rgb: &Rgb) -> Luma {
        Luma {
            width: rgb.width as usize,
            height: rgb.height as usize,
            values: luma(rgb, [0.299, 0.587, 0.114]),
        }
    }

    /// The `TILE`-px square at `y`, `x`, row by row.
    fn tile(&self, y: usize, x: usize) -> Vec<f32> {
        (y..y + TILE)
            .flat_map(|row| &self.values[row * self.width + x..][..TILE])
            .copied()
            .collect()
    }

    /// The top left of the square, among those on a `TILE`-px grid, where the luma changes most
    /// from one row to the next. Squares that are nearly black or white are left out.
    fn most_detailed_tile(&self) -> (usize, usize) {
        let corners = (0..=self.height - TILE)
            .step_by(TILE)
            .flat_map(|y| (0..=self.width - TILE).step_by(TILE).map(move |x| (y, x)));
        let scored = corners.filter_map(|(y, x)| {
            let tile = self.tile(y, x);
            let mean = mean(&tile);
            let steps: Vec<f32> = (tile[TILE..].iter().zip(&tile))
                .map(|(below, above)| below - above)
                .collect();
            (25.0 < mean && mean < 230.0).then(|| (std_dev(&steps), (y, x)))
        });
        let best = scored.max_by(|a, b| a.0.total_cmp(&b.0));
        best.expect("the JPEG has a square that isn't black or white")
            .1
    }
}

/// A square's finest detail: the square less a blur of `FINE_BLUR` px, with the edge pixels
/// repeated past the edge.
fn fine_detail(tile: &[f32]) -> Vec<f32> {
    let radius = (3.0 * FINE_BLUR).ceil() as isize;
    let mut weights: Vec<f32> = (-radius..=radius)
        .map(|i| (-(i * i) as f32 / (2.0 * FINE_BLUR * FINE_BLUR)).exp())
        .collect();
    let total: f32 = weights.iter().sum();
    weights.iter_mut().for_each(|w| *w /= total);
    let at = |i: usize, k: usize| (i + k).saturating_sub(radius as usize).min(TILE - 1);
    // One pass of the blur, down the columns or along the rows.
    let pass = |values: &[f32], down: bool| -> Vec<f32> {
        (0..TILE * TILE)
            .map(|i| {
                let (row, col) = (i / TILE, i % TILE);
                (weights.iter().enumerate())
                    .map(|(k, w)| {
                        let index = if down {
                            at(row, k) * TILE + col
                        } else {
                            row * TILE + at(col, k)
                        };
                        w * values[index]
                    })
                    .sum()
            })
            .collect()
    };
    let blurred = pass(&pass(tile, true), false);
    tile.iter().zip(blurred).map(|(v, b)| v - b).collect()
}

/// The standard deviation of `values`, over all of them.
fn std_dev(values: &[f32]) -> f64 {
    let mean = mean(values);
    let square = values
        .iter()
        .map(|&v| (f64::from(v) - mean).powi(2))
        .sum::<f64>();
    (square / values.len() as f64).sqrt()
}

/// The mean of `values`.
fn mean(values: &[f32]) -> f64 {
    values.iter().map(|&v| f64::from(v)).sum::<f64>() / values.len() as f64
}
