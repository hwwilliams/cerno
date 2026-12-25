//! Converts a picture from its own colours, such as Adobe RGB, to sRGB: a JPEG's for export (D-51),
//! and a view-only file's to show it (D-180).

use exif::{In, Reader, Tag, Value};
use moxcms::{ColorProfile, DataColorSpace, Layout, TransformOptions};
use rayon::prelude::*;

use crate::preview::{IccPart, colour_headers};
use crate::thumb::Rgb;

/// How many pixels of a picture are converted at once: a row of the biggest picture.
const PART: usize = 8192;

/// What EXIF's colour space says when it's neither sRGB nor unknown. Some cameras write it for
/// Adobe RGB, though the standard has no such value.
const ADOBE_RGB_SPACE: u32 = 2;

/// What EXIF's colour space says when it isn't sRGB. A camera that shot in Adobe RGB says so in
/// the interoperability index, which is then `R03`.
const UNCALIBRATED: u32 = 0xFFFF;

/// Turns `rgb`, decoded from `jpeg`, into sRGB. A JPEG says its colours with a profile built in,
/// or else with its EXIF, as a camera that shot in Adobe RGB does. A JPEG that says neither is
/// taken to be sRGB, and so is one whose profile can't be read or isn't for RGB.
pub(crate) fn to_srgb(rgb: &mut Rgb, jpeg: &[u8]) {
    if let Some(profile) = profile(jpeg) {
        convert(&mut rgb.pixels, false, &profile);
    }
}

/// Turns RGB `pixels` from the colours of `profile` into sRGB. With `alpha`, each has a fourth byte,
/// which stays as it is.
pub(crate) fn convert(pixels: &mut [u8], alpha: bool, profile: &ColorProfile) {
    let (layout, size) = if alpha {
        (Layout::Rgba, 4)
    } else {
        (Layout::Rgb, 3)
    };
    let srgb = ColorProfile::new_srgb();
    let Ok(transform) =
        profile.create_transform_8bit(layout, &srgb, layout, TransformOptions::default())
    else {
        return;
    };
    // A row of a big picture at a time, on every core, so no second full-size picture is needed.
    pixels.par_chunks_mut(PART * size).for_each(|part| {
        let mut out = vec![0; part.len()];
        if transform.transform(part, &mut out).is_ok() {
            part.copy_from_slice(&out);
        }
    });
}

/// The colour profile in `icc`, when it can be read and is for pictures in `space`.
pub(crate) fn built_in(icc: &[u8], space: DataColorSpace) -> Option<ColorProfile> {
    (ColorProfile::new_from_slice(icc).ok()).filter(|profile| profile.color_space == space)
}

/// The sRGB colour of each of the 256 grays, by the gray profile in `icc`. Without one that can be
/// used, each stays as it is.
pub(crate) fn gray_levels(icc: Option<&[u8]>) -> [[u8; 3]; 256] {
    let grays: [u8; 256] = std::array::from_fn(|gray| gray as u8);
    let mut colours = grays.map(|gray| [gray; 3]);
    let srgb = ColorProfile::new_srgb();
    let transform = icc
        .and_then(|icc| built_in(icc, DataColorSpace::Gray))
        .and_then(|profile| {
            let options = TransformOptions::default();
            (profile.create_transform_8bit(Layout::Gray, &srgb, Layout::Rgb, options)).ok()
        });
    let mut out = [0; 256 * 3];
    if let Some(transform) = transform
        && transform.transform(&grays, &mut out).is_ok()
    {
        colours.copy_from_slice(out.as_chunks().0);
    }
    colours
}

/// The colour profile `jpeg`'s picture is in, or None when it says nothing. A profile built in
/// comes first, when it can be read and is for RGB. The EXIF comes next.
fn profile(jpeg: &[u8]) -> Option<ColorProfile> {
    let (exif, icc) = colour_headers(jpeg).ok()?;
    let own = joined(icc).and_then(|icc| built_in(&icc, DataColorSpace::Rgb));
    own.or_else(|| {
        let adobe = exif.is_some_and(|tiff| is_adobe_rgb(&tiff));
        adobe.then(ColorProfile::new_adobe_rgb)
    })
}

/// Whether the EXIF block, from its TIFF header on, says the picture is in Adobe RGB.
fn is_adobe_rgb(tiff: &[u8]) -> bool {
    let Ok(exif) = Reader::new().read_raw(tiff.to_vec()) else {
        return false;
    };
    let space = exif.get_field(Tag::ColorSpace, In::PRIMARY);
    match space.and_then(|f| f.value.get_uint(0)) {
        Some(ADOBE_RGB_SPACE) => true,
        Some(UNCALIBRATED) => {
            let index = exif.get_field(Tag::InteroperabilityIndex, In::PRIMARY);
            matches!(index.map(|f| &f.value), Some(Value::Ascii(v)) if v.first().is_some_and(|s| s == b"R03"))
        }
        _ => false,
    }
}

/// The colour profile put together from its `parts`, or None when there are none, or one is
/// missing or there twice.
fn joined(mut parts: Vec<IccPart>) -> Option<Vec<u8>> {
    parts.sort_by_key(|&(seq, _, _)| seq);
    let count = usize::from(parts.first()?.1);
    let whole = parts.len() == count && parts.iter().zip(1..).all(|(&(seq, _, _), n)| seq == n);
    whole.then(|| parts.into_iter().flat_map(|(_, _, data)| data).collect())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::preview::ICC_NAME;
    use crate::preview::tests::{jpeg_with, segment, solid_jpeg};

    /// A colour in Adobe RGB that sRGB can show too.
    pub(crate) const ADOBE: [u8; 3] = [100, 150, 50];

    /// `jpeg` with the EXIF by which a Fujifilm camera says that its colours are Adobe RGB.
    pub(crate) fn adobe_jpeg(jpeg: &[u8]) -> Vec<u8> {
        let index = Value::Ascii(vec![b"R03".to_vec()]);
        let fields = [
            (Tag::ColorSpace, Value::Short(vec![0xFFFF])),
            (Tag::InteroperabilityIndex, index),
        ];
        jpeg_with(jpeg, &fields)
    }

    /// `ADOBE` in sRGB, worked out from the two spaces' definitions: Adobe RGB's gamma of 563/256
    /// and its primaries, then sRGB's curve.
    pub(crate) fn adobe_in_srgb() -> [u8; 3] {
        let linear = ADOBE.map(|v| (f64::from(v) / 255.0).powf(563.0 / 256.0));
        // From Adobe RGB's linear light to sRGB's, both with a D65 white.
        let m = [
            [1.398_35, -0.398_35, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, -0.042_92, 1.042_92],
        ];
        let srgb = |v: f64| {
            let v = v.clamp(0.0, 1.0);
            let e = if v <= 0.003_130_8 {
                12.92 * v
            } else {
                1.055 * v.powf(1.0 / 2.4) - 0.055
            };
            (e * 255.0).round() as u8
        };
        m.map(|row| srgb((0..3).map(|i| row[i] * linear[i]).sum()))
    }

    fn solid(rgb: [u8; 3]) -> Rgb {
        Rgb {
            width: 4,
            height: 2,
            pixels: rgb.repeat(8),
        }
    }

    fn converted(jpeg: &[u8]) -> [u8; 3] {
        let mut rgb = solid(ADOBE);
        to_srgb(&mut rgb, jpeg);
        assert!(rgb.pixels.chunks(3).all(|px| px == &rgb.pixels[..3]));
        [rgb.pixels[0], rgb.pixels[1], rgb.pixels[2]]
    }

    pub(crate) fn near(a: [u8; 3], b: [u8; 3]) -> bool {
        (0..3).all(|i| a[i].abs_diff(b[i]) <= 2)
    }

    /// `jpeg` with `profile` built in, split into APP2 blocks of at most `part` bytes.
    fn with_icc(jpeg: &[u8], profile: &[u8], part: usize) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        let parts: Vec<&[u8]> = profile.chunks(part).collect();
        for (seq, data) in parts.iter().enumerate() {
            let body = [ICC_NAME, &[seq as u8 + 1, parts.len() as u8], data].concat();
            segment(&mut out, 0xE2, &body);
        }
        out.extend(&jpeg[2..]);
        out
    }

    fn adobe_icc() -> Vec<u8> {
        ColorProfile::new_adobe_rgb().encode().unwrap()
    }

    #[test]
    fn a_camera_jpeg_shot_in_adobe_rgb_is_converted() {
        let expected = adobe_in_srgb();
        assert!(!near(expected, ADOBE), "the two spaces differ here");
        let plain = solid_jpeg(8, 8, [0; 3]);
        let camera = adobe_jpeg(&plain);
        let other = jpeg_with(&plain, &[(Tag::ColorSpace, Value::Short(vec![2]))]);
        // A profile that can't be read leaves the EXIF to say.
        let unreadable = with_icc(&camera, b"not a profile", 100);
        for jpeg in [camera, other, unreadable] {
            let got = converted(&jpeg);
            assert!(near(got, expected), "{got:?}, not {expected:?}");
        }
    }

    #[test]
    fn a_built_in_profile_is_converted_from() {
        let expected = adobe_in_srgb();
        let plain = solid_jpeg(8, 8, [0; 3]);
        let icc = adobe_icc();
        // In one block, and in several.
        for part in [icc.len(), 100] {
            let got = converted(&with_icc(&plain, &icc, part));
            assert!(near(got, expected), "{got:?}, not {expected:?}");
        }
        // A profile wins over what the EXIF says.
        let srgb = ColorProfile::new_srgb().encode().unwrap();
        let marked = jpeg_with(&plain, &[(Tag::ColorSpace, Value::Short(vec![2]))]);
        assert!(near(converted(&with_icc(&marked, &srgb, 100)), ADOBE));
    }

    #[test]
    fn a_jpeg_that_says_nothing_or_srgb_is_left_alone() {
        let plain = solid_jpeg(8, 8, [0; 3]);
        let icc = adobe_icc();
        let mut missing = with_icc(&plain, &icc, 100);
        // Its first part is gone.
        let start = missing.windows(2).position(|w| w == [0xFF, 0xE2]).unwrap();
        let len = usize::from(u16::from_be_bytes([missing[start + 2], missing[start + 3]]));
        missing.drain(start..start + 2 + len);
        for jpeg in [
            plain.clone(),
            jpeg_with(&plain, &[(Tag::ColorSpace, Value::Short(vec![1]))]),
            // Uncalibrated, without saying Adobe RGB.
            jpeg_with(&plain, &[(Tag::ColorSpace, Value::Short(vec![0xFFFF]))]),
            with_icc(&plain, b"not a profile", 100),
            with_icc(
                &plain,
                &ColorProfile::new_gray_with_gamma(2.2).encode().unwrap(),
                100,
            ),
            missing,
            b"not a jpeg".to_vec(),
        ] {
            assert_eq!(converted(&jpeg), ADOBE);
        }
    }
}
