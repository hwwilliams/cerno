//! Reads the biggest picture in an ICO (D-180).

use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;

use image::codecs::ico::IcoDecoder;

use crate::picture::invalid;
use crate::thumb::Rgb;
use crate::view_only::For;
use crate::{bmp, png};

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The most bytes that are read for one picture.
const MOST_BYTES: u64 = 64 << 20;

/// The biggest picture in the ICO at `path`, and the orientation to turn it by.
pub(crate) fn whole(path: &Path, whom: For) -> io::Result<(Rgb, u16)> {
    decode(File::open(path)?, whom).map_err(invalid)
}

/// The decoder for ICOs goes by the list at the start of the file, which often has the sizes and the
/// colours wrong, and it refuses a PNG with nothing see-through. So the picture is picked here, by what
/// each one says itself, and a PNG is read as any other PNG is.
fn decode(file: File, whom: For) -> Result<(Rgb, u16), Error> {
    let mut file = BufReader::new(file);
    let mut head = [0; 6];
    file.read_exact(&mut head)?;
    let [0, 0, 1, 0, count @ ..] = head else {
        return Err("it isn't an ICO".into());
    };
    let mut entries = vec![[0; 16]; u16::from_le_bytes(count).into()];
    file.read_exact(entries.as_flattened_mut())?;
    // One whose start can't be read is passed over.
    let (biggest, mut entry) = (entries.into_iter())
        .filter_map(|entry| Some((Shape::read(&mut file, &entry).ok()?, entry)))
        .max_by_key(|(shape, _)| (u64::from(shape.width) * u64::from(shape.height), shape.bits))
        .ok_or("it has no picture")?;
    file.seek(SeekFrom::Start(number(&entry, 12).into()))?;
    let mut data = Vec::new();
    let length = u64::from(number(&entry, 8)).min(MOST_BYTES);
    file.take(length).read_to_end(&mut data)?;
    if data.starts_with(PNG) {
        return png::decode(Cursor::new(data), whom);
    }
    settle_alpha(&mut data, &biggest);
    // An ICO with this picture alone, right after its one entry. A side of 256 or more is given as 0.
    let side = |side: u32| u8::try_from(side).unwrap_or(0);
    (entry[0], entry[1]) = (side(biggest.width), side(biggest.height));
    entry[8..12].copy_from_slice(&u32::try_from(data.len())?.to_le_bytes());
    entry[12..].copy_from_slice(&22u32.to_le_bytes());
    let alone = [&[0, 0, 1, 0, 1, 0], &entry[..], &data].concat();
    bmp::read(IcoDecoder::new(Cursor::new(alone))?, whom)
}

/// How a PNG starts.
const PNG: &[u8] = b"\x89PNG";

/// The length of a bitmap's header.
const HEADER: usize = 40;

/// What a picture says of itself at its start.
struct Shape {
    width: u32,
    height: u32,
    /// How many bits each pixel has.
    bits: u16,
}

impl Shape {
    /// The shape of the picture that `entry` of the list leads to.
    fn read(file: &mut (impl Read + Seek), entry: &[u8; 16]) -> io::Result<Shape> {
        let mut start = [0; HEADER];
        file.seek(SeekFrom::Start(number(entry, 12).into()))?;
        file.read_exact(&mut start)?;
        if start.starts_with(PNG) {
            let side = |at| number(&start, at).swap_bytes();
            return Ok(Shape {
                width: side(16),
                height: side(20),
                bits: 32,
            });
        }
        // The height counts the mask too.
        Ok(Shape {
            width: number(&start, 4),
            height: number(&start, 8) / 2,
            bits: u16::from_le_bytes([start[14], start[15]]),
        })
    }
}

/// The number at a place in the file, the lowest byte first.
fn number(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([0, 1, 2, 3].map(|i| bytes[at + i]))
}

/// Leaves a bitmap of 32 bits either its alpha or its mask, as Windows does. The decoder would use both.
/// Alpha that is 0 everywhere means that only the mask counts.
fn settle_alpha(data: &mut Vec<u8>, shape: &Shape) {
    let pixels = u64::from(shape.width) * u64::from(shape.height);
    let end = (pixels.checked_mul(4))
        .and_then(|bytes| usize::try_from(bytes).ok()?.checked_add(HEADER))
        .filter(|&end| end <= data.len());
    // Only the usual kind, whose pixels come right after its header.
    let usual = data.len() >= HEADER && number(data, 0) == HEADER as u32 && number(data, 16) == 0;
    let (Some(end), 32, true) = (end, shape.bits, usual) else {
        return;
    };
    let (pixels, _) = data[HEADER..end].as_chunks_mut::<4>();
    if pixels.iter().any(|pixel| pixel[3] > 0) {
        data.truncate(end);
    } else {
        pixels.iter_mut().for_each(|pixel| pixel[3] = 255);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_only::{self, Format};
    use cerno_test_files::{ico, ico_bitmap, png};

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        view_only::tests::read(Format::Ico, bytes)
    }

    #[test]
    fn the_biggest_picture_shows_whatever_its_colours_and_its_place() {
        let small = || (16, 16, 32, ico_bitmap(16, 16, BLUE));
        // Many programs don't say how many bits a PNG's pixels have.
        for big in [
            (48, 24, 0, png(48, 24, RED)),
            (48, 24, 24, ico_bitmap(48, 24, RED)),
        ] {
            for file in [ico(&[small(), big.clone()]), ico(&[big, small()])] {
                let rgb = read(&file).unwrap();
                assert_eq!((rgb.width, rgb.height), (48, 24));
                assert_eq!(rgb.pixels, RED.repeat(48 * 24));
            }
        }
        // A side of 256 pixels is written as 0.
        let file = ico(&[small(), (0, 0, 32, png(256, 256, RED))]);
        assert_eq!(read(&file).unwrap().pixels[..3], RED);
    }

    #[test]
    fn the_part_that_the_mask_hides_is_white() {
        let mut picture = ico_bitmap(2, 1, RED);
        let mask = picture.len() - 4;
        picture[mask] = 0b0100_0000;
        let rgb = read(&ico(&[(2, 1, 24, picture)])).unwrap();
        assert_eq!(rgb.pixels, [RED, WHITE].concat());
    }

    #[test]
    fn a_picture_counts_by_its_own_size_and_colours_not_by_the_lists() {
        // Both sides are 0 in the list for 256 pixels and for more.
        let big = || (0, 0, 32, png(512, 256, RED));
        let small = || (0, 0, 32, png(256, 256, BLUE));
        for file in [ico(&[big(), small()]), ico(&[small(), big()])] {
            assert_eq!(read(&file).unwrap().pixels[..3], RED);
        }
        // The list has the wrong size.
        let rgb = read(&ico(&[(32, 32, 24, ico_bitmap(48, 48, RED))])).unwrap();
        assert_eq!((rgb.width, rgb.height), (48, 48));
        // Of two with one size, the one with more colours, which the list leaves out.
        let few = {
            let mut few = ico_bitmap(16, 16, BLUE);
            few[14] = 1;
            few
        };
        let many = ico_bitmap(16, 16, RED);
        let rgb = read(&ico(&[(16, 16, 0, many), (16, 16, 0, few)])).unwrap();
        assert_eq!(rgb.pixels[..3], RED);
        // One that isn't there is passed over.
        let mut file = ico(&[(16, 16, 24, ico_bitmap(16, 16, RED)), big()]);
        file[34..38].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(read(&file).unwrap().pixels[..3], RED);
    }

    #[test]
    fn alpha_wins_over_the_mask_unless_its_0_everywhere() {
        // Two red pixels of 32 bits. The mask hides the second one.
        let icon = |alphas: [u8; 2]| {
            let mut picture = ico_bitmap(2, 1, RED);
            picture.truncate(HEADER);
            picture[14] = 32;
            picture.extend(alphas.iter().flat_map(|&alpha| [0, 0, 255, alpha]));
            picture.extend([0b0100_0000, 0, 0, 0]);
            read(&ico(&[(2, 1, 32, picture)])).unwrap().pixels
        };
        assert_eq!(icon([0, 0]), [RED, WHITE].concat());
        assert_eq!(icon([255, 51]), [RED, [255, 204, 204]].concat());
    }

    #[test]
    fn a_damaged_ico_or_one_that_claims_a_huge_picture_is_an_error() {
        let file = ico(&[(16, 16, 24, ico_bitmap(16, 16, RED))]);
        assert!(read(&file).is_ok());
        for end in [0, 5, 6, 21, 22, 40, 200] {
            assert!(read(&file[..end]).is_err(), "{end}");
        }
        assert!(read(&ico(&[])).is_err());
        let huge = {
            let mut file = Vec::new();
            ::png::Encoder::new(&mut file, 60_000, 60_000)
                .write_header()
                .unwrap();
            file
        };
        let e = read(&ico(&[(0, 0, 32, huge)])).unwrap_err().to_string();
        assert!(e.contains("too big"), "{e}");
        let mut huge = ico_bitmap(16, 16, RED);
        for (at, side) in [(4, 30_000u32), (8, 2 * 30_000)] {
            huge[at..at + 4].copy_from_slice(&side.to_le_bytes());
        }
        let e = read(&ico(&[(0, 0, 24, huge)])).unwrap_err().to_string();
        assert!(e.contains("too big"), "{e}");
    }
}
