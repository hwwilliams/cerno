//! Reads the first frame of a GIF (D-180).

use std::fs::File;
use std::io;
use std::num::NonZeroU64;
use std::path::Path;

use gif::{DecodeOptions, MemoryLimit};

use crate::picture::{MOST_PIXELS, invalid, pixel_count};
use crate::thumb::Rgb;
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The first frame of the GIF at `path`, at its full size. What the frame leaves see-through is white.
pub(crate) fn first_frame(path: &Path, whom: For) -> io::Result<Rgb> {
    decode(File::open(path)?, whom).map_err(invalid)
}

fn decode(file: File, whom: For) -> Result<Rgb, Error> {
    let mut options = DecodeOptions::new();
    // A frame takes a byte for each pixel here.
    options.set_memory_limit(MemoryLimit::Bytes(
        NonZeroU64::new(MOST_PIXELS as u64).expect("it isn't 0"),
    ));
    let mut decoder = options.read_info(file)?;
    let _turn = whom.turn(usize::from(decoder.width()) * usize::from(decoder.height()));
    let (mut w, mut h) = (usize::from(decoder.width()), usize::from(decoder.height()));
    let global = decoder.global_palette().map(<[u8]>::to_vec);
    let frame = (decoder.read_next_frame()?).ok_or("the GIF has no picture")?;
    let [mut left, mut top, frame_w, frame_h] =
        [frame.left, frame.top, frame.width, frame.height].map(usize::from);
    // Some GIFs give no size of their own, or one too small for the frame. As in web browsers, the
    // frame is the whole picture then.
    if frame_w > w || frame_h > h {
        (w, h, left, top) = (frame_w, frame_h, 0, 0);
    }
    let palette = (frame.palette.as_deref().or(global.as_deref())).unwrap_or_default();
    let mut pixels = vec![255; pixel_count(w, h)? * 3];
    let lines = pixels.chunks_exact_mut(w * 3).skip(top);
    for (line, indexes) in lines.zip(frame.buffer.chunks_exact(frame_w.max(1))) {
        let (line, _) = line.as_chunks_mut::<3>();
        for (pixel, &index) in line.iter_mut().skip(left).zip(indexes) {
            let at = usize::from(index) * 3;
            if frame.transparent != Some(index)
                && let Some(colour) = palette.get(at..at + 3)
            {
                pixel.copy_from_slice(colour);
            }
        }
    }
    Ok(Rgb {
        width: u32::try_from(w)?,
        height: u32::try_from(h)?,
        pixels,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::picture::{Size, load_picture};
    use crate::preview::tests::photo;
    use crate::thumb::make_thumbnail;
    use cerno_test_files::gif;
    use gif::{Encoder, Frame};

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    /// The first frame of a GIF with these `bytes`.
    fn first(bytes: &[u8]) -> io::Result<Rgb> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.gif");
        std::fs::write(&path, bytes).unwrap();
        first_frame(&path, For::Picture)
    }

    /// A GIF whose screen is `width` × `height`, with one frame. Its colours are red, then blue.
    fn one_frame(width: u16, height: u16, frame: &Frame) -> Vec<u8> {
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, width, height, &[RED, BLUE].concat()).unwrap();
        encoder.write_frame(frame).unwrap();
        drop(encoder);
        file
    }

    fn frame(width: u16, height: u16, pixels: &[u8]) -> Frame<'_> {
        Frame {
            width,
            height,
            buffer: pixels.into(),
            ..Frame::default()
        }
    }

    #[test]
    fn an_animated_gif_shows_its_first_frame() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = photo(tmp.path(), &[("a.gif", gif(600, 300, &[RED, BLUE]))]);
        let picture = load_picture(&photo, Size::long_side(200)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (200, 100));
        assert_eq!(picture.full, (600, 300));
        assert!(picture.rgb.pixels.chunks(3).all(|pixel| pixel == RED));

        let thumbnail = make_thumbnail(&photo).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
        let [r, g, b] = thumbnail.rgb(512).unwrap().pixels[..3] else {
            panic!("a pixel has three bytes");
        };
        assert!(r > 240 && g < 15 && b < 15, "it's red: {r} {g} {b}");
    }

    #[test]
    fn see_through_pixels_and_those_outside_the_frame_are_white() {
        let part = Frame {
            left: 1,
            top: 1,
            transparent: Some(0),
            ..frame(2, 1, &[0, 1])
        };
        let rgb = first(&one_frame(3, 3, &part)).unwrap();
        assert_eq!((rgb.width, rgb.height), (3, 3));
        let mut expected = [WHITE; 9];
        expected[5] = BLUE;
        assert_eq!(rgb.pixels, expected.concat());
    }

    #[test]
    fn a_frame_that_runs_off_the_screen_is_cut_off() {
        let off = Frame {
            left: 1,
            top: 1,
            ..frame(2, 2, &[1, 0, 0, 0])
        };
        let rgb = first(&one_frame(2, 2, &off)).unwrap();
        assert_eq!(rgb.pixels, [WHITE, WHITE, WHITE, BLUE].concat());
    }

    #[test]
    fn a_frame_bigger_than_the_screen_is_the_whole_picture() {
        for screen in [(0, 0), (1, 2), (2, 1)] {
            let big = Frame {
                left: 5,
                top: 5,
                ..frame(2, 2, &[0, 1, 1, 0])
            };
            let rgb = first(&one_frame(screen.0, screen.1, &big)).unwrap();
            assert_eq!((rgb.width, rgb.height), (2, 2));
            assert_eq!(rgb.pixels, [RED, BLUE, BLUE, RED].concat());
        }
    }

    #[test]
    fn an_interlaced_frame_has_its_lines_in_order() {
        // Stored as lines 0, 4, 2, 1 and 3.
        let lines = Frame {
            interlaced: true,
            ..frame(1, 5, &[0, 0, 0, 1, 1])
        };
        let rgb = first(&one_frame(1, 5, &lines)).unwrap();
        assert_eq!(rgb.pixels, [RED, BLUE, RED, BLUE, RED].concat());
    }

    #[test]
    fn a_damaged_or_huge_gif_is_an_error() {
        let whole = gif(60, 40, &[RED]);
        assert!(first(&whole).is_ok());
        assert!(first(&whole[..whole.len() - 8]).is_err());
        assert!(first(b"").is_err());
        assert!(first(b"not a GIF").is_err());
        // A small file whose screen claims more pixels than a picture may have, and then its frame.
        let huge = one_frame(u16::MAX, u16::MAX, &frame(1, 1, &[0]));
        assert!(first(&huge).is_err());
        let mut huge = one_frame(1, 1, &frame(1, 1, &[0]));
        let at = huge.iter().rposition(|&b| b == b',').unwrap();
        huge[at + 5..at + 9].fill(0xFF);
        assert!(first(&huge).is_err());
    }
}
