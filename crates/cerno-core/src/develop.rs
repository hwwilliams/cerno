//! Develops a RAF's raw data, for a photo with only a RAF shown bigger than its built-in preview
//! (D-67). rawler gives the colours in linear light. Cerno then adds back the brightness the
//! camera's dynamic range setting held back, applies sRGB gamma and an S-curve (D-106), and
//! sharpens the result (D-108).

use std::fs::File;
use std::io::{self, Read};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Arc;

use exif::Reader;
use rawler::decoders::RawDecodeParams;
use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
use rawler::imgop::matrix::{multiply, multiply_row1, normalize, pseudo_inverse, transform_1d};
use rawler::imgop::raw::clip_euclidean_norm_avg;
use rawler::imgop::sensor::xtrans::markesteijn::XTransMarkesteijnDemosaic;
use rawler::imgop::sensor::{Demosaic, SensorType};
use rawler::imgop::xyz::{Illuminant, SRGB_TO_XYZ_D65};
use rawler::pixarray::{PixF32, RgbF32};
use rawler::rawimage::{CFAConfig, RawPhotometricInterpretation};
use rawler::rawsource::RawSource;
use rawler::{RawImage, RawImageData};
use rayon::prelude::*;

use crate::crop::Cut;
use crate::maker_notes::{maker_notes, number};
use crate::picture::MOST_CAMERA_PIXELS;
use crate::preview::{Preview, exif_block};
use crate::sharpen::sharpen;
use crate::thumb::Rgb;
use crate::tiff_sizes;

/// The encoded value the S-curve leaves in place. Below it the curve darkens, and above it the
/// curve lightens. Tuned against the samples' camera JPEGs (D-106).
const PIVOT: f32 = 0.175;

/// The biggest RAF read. The biggest sample is 53 MB.
const MOST_RAF_BYTES: u64 = 256 << 20;

/// Steps in the table that turns linear light into 8-bit values. Enough that the darkest steps,
/// where sRGB gamma is steepest, still land on separate values.
const LEVELS: usize = 1 << 16;

/// Held while a raw is developed. A develop takes up to 3 GB of memory, for a 100 MP raw, so the
/// viewer and an export develop one raw at a time between them.
static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The Fujifilm maker notes' tags for the dynamic range. Exiv2 and ExifTool name the last two the
/// other way round from each other. These are Exiv2's names, which fit the sample shot with D-Range
/// Priority: it says Fixed, and has only 0x1444.
pub(crate) const DEVELOPMENT_DYNAMIC_RANGE: u16 = 0x1403;
const AUTO_DYNAMIC_RANGE: u16 = 0x140b;
pub(crate) const D_RANGE_PRIORITY: u16 = 0x1443;
pub(crate) const D_RANGE_PRIORITY_FIXED: u16 = 0x1444;
pub(crate) const D_RANGE_PRIORITY_AUTO: u16 = 0x1445;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The RAF's raw developed, cut to the shape of its `preview` and then as `cut` says, and turned
/// upright as the preview is. `size` is the preview's width and height, as stored.
/// `sharpened` says whether to sharpen it (D-108).
pub(crate) fn develop_raw(
    raf: &Path,
    preview: &Preview,
    size: (u32, u32),
    cut: &Cut,
    sharpened: bool,
) -> io::Result<Rgb> {
    let invalid = |e| io::Error::new(io::ErrorKind::InvalidData, e);
    // Read whole rather than mapped into memory, where a card pulled out while it's read would
    // end the app.
    let mut bytes = Vec::new();
    crate::links::wait_for_drive(raf);
    File::open(raf)?
        .take(MOST_RAF_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST_RAF_BYTES {
        return Err(invalid("the RAF is too big".into()));
    }
    // Taken once the file is read, since its drive may stop answering in the middle.
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    // A RAF whose settings can't be read develops without the extra brightness.
    let stops = exif_block(&preview.jpeg)
        .and_then(|exif| dynamic_range_stops(&exif))
        .unwrap_or(0);
    // rawler panics on some damaged files, where it should give an error.
    catch_unwind(AssertUnwindSafe(|| -> Result<Rgb, Error> {
        let light = linear_light(bytes)?;
        let picture = toned(light, size, &tone_table(stops), sharpened)?;
        picture.cut_and_turned(cut, preview.orientation)
    }))
    .map_err(|_| invalid("the raw data is damaged".into()))?
    .map_err(invalid)
}

/// Whether a raw `width` × `height` pixels is of a size Cerno develops.
fn develops(width: usize, height: usize) -> bool {
    width.saturating_mul(height) <= MOST_CAMERA_PIXELS
}

/// A RAF's raw as linear light in sRGB's colours, from 0 to 1.
fn linear_light(raf: Vec<u8>) -> Result<RgbF32, Error> {
    // rawler would ask for as much memory as a damaged entry or a damaged size claims (#188, #249).
    tiff_sizes::check(&raf)?;
    let source = RawSource::new_from_shared_vec(Arc::new(raf));
    let raw = rawler::decode(&source, &RawDecodeParams::default())?;
    drop(source);
    // Checked before the develop, which needs about 30 bytes for each pixel.
    if !develops(raw.width, raw.height) {
        return Err("the raw is too big to show".into());
    }
    if let Some((config, matrix)) = x_trans(&raw) {
        return x_trans_light(raw, &config, matrix);
    }
    // Everything up to sRGB gamma, which Cerno applies with its own curve.
    let steps = [
        ProcessingStep::Rescale,
        ProcessingStep::Demosaic,
        ProcessingStep::FujiRotate,
        ProcessingStep::CropActiveArea,
        ProcessingStep::WhiteBalance,
        ProcessingStep::Calibrate,
        ProcessingStep::CropDefault,
    ];
    match RawDevelop::new_with(&steps).develop_intermediate(&raw)? {
        Intermediate::ThreeColor(light) => Ok(light),
        _ => Err("the raw isn't in colour".into()),
    }
}

/// The colour filters of an X-Trans sensor, and the matrix from XYZ to its colours in daylight.
/// None for a raw from another kind of sensor, or without that matrix.
fn x_trans(raw: &RawImage) -> Option<(CFAConfig, [[f32; 3]; 3])> {
    let RawPhotometricInterpretation::Cfa(config) = &raw.photometric else {
        return None;
    };
    let matrix = transform_1d(raw.color_matrix.get(&Illuminant::D65)?)?;
    let x_trans = config.sensor == SensorType::Xtrans && config.cfa.is_rgb() && raw.cpp == 1;
    x_trans.then(|| (config.clone(), matrix))
}

/// The linear light of a raw from an X-Trans sensor. rawler's own steps fill in the missing
/// colours with the average of the pixels around, which loses fine detail that no sharpening
/// brings back. rawler also has Markesteijn's filter, which follows the edges, so Cerno runs the
/// steps itself with that one.
fn x_trans_light(
    mut raw: RawImage,
    config: &CFAConfig,
    xyz_to_camera: [[f32; 3]; 3],
) -> Result<RgbF32, Error> {
    raw.apply_scaling()?;
    let RawImageData::Float(data) = raw.data else {
        return Err("the raw didn't scale".into());
    };
    let mut mosaic = PixF32::new_with(data, raw.width, raw.height);
    // Before the filter, which takes the three colours to be equal in a grey. Otherwise it leaves
    // coloured specks along bright edges.
    if raw.wb_coeffs[..3].iter().all(|gain| gain.is_finite()) {
        let rows = mosaic.par_pixel_rows_mut().enumerate();
        rows.for_each(|(y, row)| {
            for (x, v) in row.iter_mut().enumerate() {
                *v *= raw.wb_coeffs[config.cfa.color_at(y, x)];
            }
        });
    }
    let active = raw.active_area.unwrap_or(mosaic.rect());
    let filter = XTransMarkesteijnDemosaic::new_pass_1();
    let mut colours = filter.demosaic(&mosaic, &config.cfa, &config.colors, active);
    drop(mosaic);

    // Cut in place, since the colours of the whole sensor take about 480 MB.
    let crop = (raw.crop_area).map_or(colours.rect(), |crop| crop.adapt(&active));
    // `adapt` leaves this unchecked, and a row too long would run on into the next one.
    if crop.p.x + crop.d.w > colours.width || crop.p.y + crop.d.h > colours.height {
        return Err("the raw's crop reaches past the sensor".into());
    }
    for y in 0..crop.d.h {
        let from = (crop.p.y + y) * colours.width + crop.p.x;
        (colours.data).copy_within(from..from + crop.d.w, y * crop.d.w);
    }
    colours.data.truncate(crop.d.w * crop.d.h);
    let to_srgb = pseudo_inverse(normalize(multiply(&xyz_to_camera, &SRGB_TO_XYZ_D65)));
    let mut light = RgbF32::new_with(colours.data, crop.d.w, crop.d.h);
    light.for_each(|px| clip_euclidean_norm_avg(&multiply_row1(&to_srgb, &px)));
    Ok(light)
}

/// The picture from a raw's linear light: cut to the shape of `preview`, put through the tone
/// `table`, and `sharpened` or not.
fn toned(light: RgbF32, preview: (u32, u32), table: &[u8], sharpened: bool) -> Result<Rgb, Error> {
    let (w, h) = (light.width, light.height);
    if w == 0 || h == 0 || light.data.len() != w * h {
        return Err("the raw is empty".into());
    }
    let (width, height) = cut_to_shape((u32::try_from(w)?, u32::try_from(h)?), preview);
    let (cw, ch) = (width as usize, height as usize);
    let (left, top) = ((w - cw) / 2, (h - ch) / 2);
    let last = (LEVELS - 1) as f32;
    let mut pixels = vec![0; cw * ch * 3];
    (pixels.par_chunks_exact_mut(cw * 3))
        .zip(light.data.par_chunks_exact(w).skip(top))
        .for_each(|(out, row)| {
            for (out, px) in out.as_chunks_mut().0.iter_mut().zip(&row[left..left + cw]) {
                // NaN goes to 0, since `as` turns it into 0.
                *out = px.map(|v| table[(v * last).clamp(0.0, last) as usize]);
            }
        });
    drop(light);
    if sharpened {
        sharpen(cw, &mut pixels);
    }
    Ok(Rgb {
        width,
        height,
        pixels,
    })
}

/// The biggest size within `raw` that has the shape of `preview`. The raw always holds the whole
/// sensor, and the preview is cut when the camera is set to a shape such as 1:1. Shapes less than
/// 1% apart count as the same, since a preview's size is rounded.
pub(crate) fn cut_to_shape(raw: (u32, u32), preview: (u32, u32)) -> (u32, u32) {
    let (w, h) = (f64::from(raw.0), f64::from(raw.1));
    let shape = f64::from(preview.0.max(1)) / f64::from(preview.1.max(1));
    let change = shape / (w / h.max(1.0));
    if (change - 1.0).abs() < 0.01 {
        raw
    } else if change < 1.0 {
        (((h * shape).round() as u32).clamp(1, raw.0.max(1)), raw.1)
    } else {
        (raw.0, ((w / shape).round() as u32).clamp(1, raw.1.max(1)))
    }
}

/// The 8-bit value for each step of linear light from 0 to 1: brightened by `stops`, then sRGB
/// gamma and the S-curve. Light brightened past 1 clips to white.
fn tone_table(stops: u8) -> Vec<u8> {
    let gain = 2f32.powi(i32::from(stops));
    let last = (LEVELS - 1) as f32;
    (0..LEVELS)
        .map(|i| {
            let curved = s_curve(srgb_gamma((i as f32 / last * gain).min(1.0)));
            (curved * 255.0).round().clamp(0.0, 255.0) as u8
        })
        .collect()
}

/// A smoothstep, bent by a power so that it leaves `PIVOT` where it is rather than ½. It keeps 0
/// and 1, and never steps back.
fn s_curve(x: f32) -> f32 {
    let bend = 0.5f32.ln() / PIVOT.ln();
    smoothstep(x.powf(bend)).powf(1.0 / bend)
}

/// sRGB's transfer function, from linear light to the encoded value, both from 0 to 1.
fn srgb_gamma(v: f32) -> f32 {
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

/// An S-curve from 0 to 1 that keeps 0, ½ and 1 where they are.
fn smoothstep(x: f32) -> f32 {
    x * x * (3.0 - 2.0 * x)
}

/// The stops of brightness the camera's dynamic range setting held back, from an EXIF block: 1
/// for DR200 and 2 for DR400. With D-Range Priority on, Weak counts as DR200 and Strong as DR400
/// (D-106). None when the block has no Fujifilm maker notes or they give no setting.
fn dynamic_range_stops(exif: &[u8]) -> Option<u8> {
    let exif = Reader::new().read_raw(exif.to_vec()).ok()?;
    stops_from_maker_notes(maker_notes(&exif)?)
}

fn stops_from_maker_notes(note: &[u8]) -> Option<u8> {
    let get = |tag| number(note, tag);
    if let Some(priority) = get(D_RANGE_PRIORITY) {
        return match priority_strength(note, priority)? {
            1 => Some(1),
            2 => Some(2),
            _ => None,
        };
    }
    // Set by hand, or chosen by the camera when set to Auto.
    match get(DEVELOPMENT_DYNAMIC_RANGE).or(get(AUTO_DYNAMIC_RANGE))? {
        100 => Some(0),
        200 => Some(1),
        400 => Some(2),
        _ => None,
    }
}

/// The strength of D-Range Priority, whose tag holds `priority`: 1 for Weak and 2 for Strong.
pub(crate) fn priority_strength(note: &[u8], priority: u32) -> Option<u32> {
    // 0 for Auto and 1 for Fixed. Each has a strength of its own, and the one in use counts.
    // The other is read only when that one is missing, in case a camera has them swapped.
    let (used, other) = if priority == 0 {
        (D_RANGE_PRIORITY_AUTO, D_RANGE_PRIORITY_FIXED)
    } else {
        (D_RANGE_PRIORITY_FIXED, D_RANGE_PRIORITY_AUTO)
    };
    number(note, used).or(number(note, other))
}

#[cfg(test)]
pub(crate) mod tests {
    use rawler::CFA;
    use rawler::cfa::PlaneColor;
    use rawler::decoders::Camera;
    use rawler::imgop::{Dim2, Point, Rect};
    use rawler::pixarray::PixU16;
    use rawler::rawimage::{BlackLevel, WhiteLevel};

    use super::*;

    use crate::maker_notes::tests::maker_notes;
    use crate::preview::raf_preview;
    use crate::preview::tests::{jpeg_with_maker_notes, raf_with, solid_jpeg};

    /// A test can't develop a raw this big, which takes 3 GB of memory.
    #[test]
    fn a_100_mp_raw_is_of_a_size_cerno_develops() {
        // The size of a Fujifilm GFX100's raw.
        assert!(develops(11_808, 8754));
        assert!(!develops(16_384, 8193));
    }

    #[test]
    fn each_dynamic_range_gives_its_stops() {
        for (dr, stops) in [(100, 0), (200, 1), (400, 2)] {
            let note = maker_notes(&[(0x1000, 7), (DEVELOPMENT_DYNAMIC_RANGE, dr)]);
            assert_eq!(stops_from_maker_notes(&note), Some(stops), "DR{dr}");
            // Chosen by the camera, with the setting on Auto.
            let note = maker_notes(&[(0x1402, 0), (AUTO_DYNAMIC_RANGE, dr)]);
            assert_eq!(stops_from_maker_notes(&note), Some(stops), "auto DR{dr}");
        }
    }

    #[test]
    fn d_range_priority_counts_weak_as_dr200_and_strong_as_dr400() {
        for (priority, auto, fixed, stops) in [
            (0, 1, 0, 1),
            (0, 2, 0, 2),
            (1, 0, 1, 1),
            (1, 0, 2, 2),
            // The strength of the one not in use is left out.
            (0, 1, 2, 1),
            (1, 2, 1, 1),
        ] {
            let note = maker_notes(&[
                (D_RANGE_PRIORITY, priority),
                (D_RANGE_PRIORITY_AUTO, auto),
                (D_RANGE_PRIORITY_FIXED, fixed),
            ]);
            assert_eq!(
                stops_from_maker_notes(&note),
                Some(stops),
                "{priority} {auto} {fixed}"
            );
        }
        // A camera writes only one strength, which counts whichever tag it's in.
        for priority in [0, 1] {
            for tag in [0x1444, 0x1445] {
                let note = maker_notes(&[(D_RANGE_PRIORITY, priority), (tag, 2)]);
                assert_eq!(
                    stops_from_maker_notes(&note),
                    Some(2),
                    "{priority} {tag:#x}"
                );
            }
        }
    }

    #[test]
    fn a_raf_whose_tiff_entry_claims_more_than_the_file_is_refused_before_rawler() {
        // rawler would ask for 34 GB for this 146-byte file (#188).
        let raf = crate::tiff_sizes::tests::huge_count_raf();
        let Err(err) = linear_light(raf) else {
            panic!("the RAF developed");
        };
        let err = err.to_string();
        assert!(err.contains("more than the file holds"), "{err}");
    }

    #[test]
    fn notes_with_no_setting_or_damaged_give_none() {
        assert_eq!(stops_from_maker_notes(&maker_notes(&[(0x1000, 7)])), None);
        let odd = maker_notes(&[(DEVELOPMENT_DYNAMIC_RANGE, 300)]);
        assert_eq!(stops_from_maker_notes(&odd), None);
        let mut cut = maker_notes(&[(DEVELOPMENT_DYNAMIC_RANGE, 200)]);
        cut.truncate(cut.len() - 4);
        assert_eq!(stops_from_maker_notes(&cut), None);
        let mut wrong = maker_notes(&[(DEVELOPMENT_DYNAMIC_RANGE, 200)]);
        wrong[..8].copy_from_slice(b"NIKON\0\0\0");
        assert_eq!(stops_from_maker_notes(&wrong), None);
        let mut far = maker_notes(&[(DEVELOPMENT_DYNAMIC_RANGE, 200)]);
        far[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(stops_from_maker_notes(&far), None);
    }

    #[test]
    fn the_tone_table_runs_from_black_to_white_without_steps_back() {
        for stops in 0..=2 {
            let table = tone_table(stops);
            assert_eq!(table[0], 0);
            assert_eq!(*table.last().unwrap(), 255);
            assert!(table.windows(2).all(|w| w[0] <= w[1]), "{stops} stops");
        }
    }

    #[test]
    fn each_stop_doubles_the_light() {
        let at = |stops, light: f32| tone_table(stops)[(light * (LEVELS - 1) as f32) as usize];
        assert_eq!(at(1, 0.1), at(0, 0.2));
        assert_eq!(at(2, 0.05), at(0, 0.2));
        // Light brightened past white clips to it.
        assert_eq!(at(2, 0.3), 255);
    }

    #[test]
    fn the_curve_keeps_its_pivot_darkens_below_and_lightens_above() {
        assert!((s_curve(PIVOT) - PIVOT).abs() < 1e-4);
        assert!(s_curve(PIVOT / 2.0) < PIVOT / 2.0);
        assert!(s_curve(0.6) > 0.6);
        assert_eq!(s_curve(0.0), 0.0);
        assert!((s_curve(1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn the_setting_is_read_from_a_jpegs_maker_notes() {
        let note = maker_notes(&[(DEVELOPMENT_DYNAMIC_RANGE, 400)]);
        let jpeg = jpeg_with_maker_notes(&solid_jpeg(8, 8, [0; 3]), note);
        assert_eq!(dynamic_range_stops(&exif_block(&jpeg).unwrap()), Some(2));
        assert_eq!(exif_block(&solid_jpeg(8, 8, [0; 3])), None);
    }

    #[test]
    fn the_raw_is_cut_to_its_previews_shape() {
        let raw = (7728, 5152);
        assert_eq!(cut_to_shape(raw, (4416, 2944)), raw);
        assert_eq!(cut_to_shape(raw, (2944, 2944)), (5152, 5152));
        assert_eq!(cut_to_shape(raw, (4416, 2208)), (7728, 3864));
        // Less than 1% apart is rounding.
        assert_eq!(cut_to_shape(raw, (4416, 2960)), raw);
    }

    /// The light of a grey scene at a pixel: dark at the top left and light at the bottom right,
    /// with a soft, slanted edge between.
    fn grey_scene(x: usize, y: usize) -> f32 {
        0.1 + 0.7 * (((2 * x + y) as f32 - 110.0) / 24.0).clamp(0.0, 1.0)
    }

    /// The raw of that scene from an X-Trans sensor, 72 × 60. Its red and blue pixels are weaker
    /// than the green ones, as in daylight.
    fn grey_x_trans(crop: Rect) -> RawImage {
        let cfa = CFA::new("GBGGRGRGRBGBGBGGRGGRGGBGBGBRGRGRGGBG");
        let gains = [2.0, 1.0, 1.6, f32::NAN];
        let mosaic = (0..60 * 72)
            .map(|i| (i / 72, i % 72))
            .map(|(y, x)| 8000.0 * grey_scene(x, y) / gains[cfa.color_at(y, x)])
            .map(|v| v.round() as u16)
            .collect();
        let config = CFAConfig::new(&cfa, &PlaneColor::default());
        let mut raw = RawImage::new(
            Camera::default(),
            PixU16::new_with(mosaic, 72, 60),
            1,
            gains,
            RawPhotometricInterpretation::Cfa(config),
            Some(BlackLevel::zero(1, 1, 1)),
            Some(WhiteLevel::new(vec![8000])),
            false,
        );
        let matrix = [1.2, -0.5, -0.1, -0.4, 1.2, 0.2, -0.1, 0.2, 0.6];
        raw.color_matrix = [(Illuminant::D65, matrix.to_vec())].into();
        raw.active_area = None;
        raw.crop_area = Some(crop);
        raw
    }

    #[test]
    fn a_grey_scene_from_an_x_trans_sensor_stays_grey_and_is_cropped() {
        // Clear of the outer 12 px, which rawler fills in the simple way.
        let raw = grey_x_trans(Rect::new(Point::new(14, 12), Dim2::new(44, 36)));
        let (config, matrix) = x_trans(&raw).unwrap();
        let light = x_trans_light(raw, &config, matrix).unwrap();
        assert_eq!((light.width, light.height), (44, 36));
        for (i, px) in light.data.iter().enumerate() {
            let expected = grey_scene(14 + i % 44, 12 + i / 44);
            assert!((px[1] - expected).abs() < 0.03, "{px:?} at {i}");
            // The colours drift three times as far apart along the edge when the white balance
            // comes after the filter.
            let [low, high] = [f32::min, f32::max].map(|f| px.iter().copied().reduce(f).unwrap());
            assert!(high - low < 0.03, "{px:?} at {i}");
        }
    }

    #[test]
    fn a_crop_past_the_sensors_edge_is_an_error() {
        for (x, y) in [(30, 8), (10, 30)] {
            let raw = grey_x_trans(Rect::new(Point::new(x, y), Dim2::new(50, 40)));
            let (config, matrix) = x_trans(&raw).unwrap();
            assert!(x_trans_light(raw, &config, matrix).is_err(), "{x}, {y}");
        }
    }

    /// Linear light `width` × `height`, red on its left half and blue on its right.
    fn red_and_blue(width: usize, height: usize) -> RgbF32 {
        let pixels = (0..width * height)
            .map(|i| {
                if i % width < width / 2 {
                    [1.0, 0.0, 0.0]
                } else {
                    [0.0, 0.0, 1.0]
                }
            })
            .collect();
        RgbF32::new_with(pixels, width, height)
    }

    #[test]
    fn a_developed_raw_is_shrunk_and_turned() {
        let whole = toned(red_and_blue(60, 40), (60, 40), &tone_table(0), false).unwrap();
        let done = whole.shrunk_and_turned(30, 6).unwrap();
        assert_eq!((done.width, done.height), (20, 30));
        // Turned a quarter to the right, its left side is on top.
        assert_eq!(done.pixels[..3], [255, 0, 0]);
        assert_eq!(done.pixels[done.pixels.len() - 3..], [0, 0, 255]);
    }

    #[test]
    fn a_developed_raw_is_cut_from_its_middle() {
        let done = toned(red_and_blue(60, 40), (40, 40), &tone_table(0), false).unwrap();
        assert_eq!((done.width, done.height), (40, 40));
        let row: Vec<_> = done.pixels[..120].chunks(3).collect();
        assert!(row[..20].iter().all(|px| *px == [255, 0, 0]));
        assert!(row[20..].iter().all(|px| *px == [0, 0, 255]));
    }

    #[test]
    fn a_developed_raw_is_sharpened_only_when_asked() {
        // A soft edge, from dark to light over a few pixels.
        let light = (0..800).map(|i| [((i % 40) as f32 / 8.0 - 2.0).clamp(0.1, 0.5); 3]);
        let light = RgbF32::new_with(light.collect(), 40, 20);
        let table = tone_table(0);
        let [soft, sharp] =
            [false, true].map(|on| toned(light.clone(), (40, 20), &table, on).unwrap().pixels);
        let steepest = |pixels: &[u8]| pixels[..120].windows(4).map(|w| w[0].abs_diff(w[3])).max();
        assert!(steepest(&sharp) > steepest(&soft));
    }

    #[test]
    fn light_outside_0_to_1_and_nan_stay_in_range() {
        let light = vec![[-1.0, 0.0, f32::NAN], [2.0, 1.0, f32::INFINITY]];
        let light = RgbF32::new_with(light, 2, 1);
        let done = toned(light, (2, 1), &tone_table(0), false).unwrap();
        assert_eq!(done.pixels, [0, 0, 0, 255, 255, 255]);
    }

    /// Needs the owner's sample photos, which git doesn't hold.
    #[test]
    #[ignore]
    fn the_samples_give_their_dynamic_range() {
        for (name, stops) in [
            ("2026-12-20_0001.raf", 1),
            ("2026-12-20_0032.raf", 0),
            ("DSCF2460.RAF", 2),
            // D-Range Priority Strong.
            ("DSCF2446.RAF", 2),
        ] {
            let preview = raf_preview(&cerno_test_files::sample_folder().join(name)).unwrap();
            let exif = exif_block(&preview.jpeg).unwrap();
            assert_eq!(dynamic_range_stops(&exif), Some(stops), "{name}");
        }
    }

    #[test]
    fn a_file_that_isnt_a_raw_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raf");
        let preview = solid_jpeg(60, 40, [0; 3]);
        std::fs::write(&path, raf_with(&preview)).unwrap();
        let preview = raf_preview(&path).unwrap();
        assert!(develop_raw(&path, &preview, (60, 40), &Cut::whole(100), true).is_err());
    }

    #[test]
    fn a_raf_on_a_drive_that_stopped_holds_up_no_other_develop() {
        let tmp = tempfile::tempdir().unwrap();
        let away = tmp.path().join("away");
        std::fs::create_dir(&away).unwrap();
        let [far, near] = [away.join("a.raf"), tmp.path().join("b.raf")];
        for path in [&far, &near] {
            std::fs::write(path, raf_with(&solid_jpeg(60, 40, [0; 3]))).unwrap();
        }
        let preview = std::sync::Arc::new(raf_preview(&near).unwrap());
        let nas = crate::test_drives::Drive::at(&away);
        nas.stop();
        let develop = |path: std::path::PathBuf| {
            let preview = preview.clone();
            let (done, ended) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = develop_raw(&path, &preview, (60, 40), &Cut::whole(100), true);
                done.send(())
            });
            ended
        };
        let stuck = develop(far);
        let deadline = std::time::Duration::from_secs(120);
        let began = std::time::Instant::now();
        while nas.waiting() == 0 {
            assert!(began.elapsed() < deadline, "nothing waits for the drive");
            std::thread::yield_now();
        }
        let other = develop(near);
        other
            .recv_timeout(deadline)
            .expect("it waits for the drive");
        nas.start();
        stuck.recv_timeout(deadline).unwrap();
    }

    #[test]
    fn a_develop_waits_for_the_one_before_it() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raf");
        std::fs::write(&path, raf_with(&solid_jpeg(60, 40, [0; 3]))).unwrap();
        let preview = raf_preview(&path).unwrap();
        let held = ONE_AT_A_TIME.lock().unwrap();
        let (done, ended) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                let _ = develop_raw(&path, &preview, (60, 40), &Cut::whole(100), true);
                done.send(()).unwrap();
            });
            let wait = std::time::Duration::from_millis(200);
            assert!(ended.recv_timeout(wait).is_err(), "it didn't wait");
            drop(held);
            // Long enough for the sample tests' develops, which may take the lock first.
            let deadline = std::time::Duration::from_secs(120);
            assert!(ended.recv_timeout(deadline).is_ok());
        });
    }
}
