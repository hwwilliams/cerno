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

/// The decoder for ICOs takes the picture with the most colours, even when it's a small one. It also
/// refuses a PNG with nothing see-through. So the picture is picked here, and a PNG is read as any
/// other PNG is.
fn decode(file: File, whom: For) -> Result<(Rgb, u16), Error> {
    let mut file = BufReader::new(file);
    let mut head = [0; 6];
    file.read_exact(&mut head)?;
    let [0, 0, 1, 0, count @ ..] = head else {
        return Err("it isn't an ICO".into());
    };
    let mut entries = vec![[0; 16]; u16::from_le_bytes(count).into()];
    file.read_exact(entries.as_flattened_mut())?;
    let mut entry = (entries.into_iter())
        .max_by_key(size_and_colours)
        .ok_or("it has no picture")?;
    let [length, offset] = [8, 12].map(|at| [0, 1, 2, 3].map(|i| entry[at + i]));
    file.seek(SeekFrom::Start(u32::from_le_bytes(offset).into()))?;
    let length = u64::from(u32::from_le_bytes(length)).min(MOST_BYTES);
    let mut data = Vec::new();
    file.take(length).read_to_end(&mut data)?;
    if data.starts_with(b"\x89PNG") {
        return png::decode(Cursor::new(data), whom);
    }
    // An ICO with this picture alone, right after its one entry.
    entry[8..12].copy_from_slice(&u32::try_from(data.len())?.to_le_bytes());
    entry[12..].copy_from_slice(&22u32.to_le_bytes());
    let alone = [&[0, 0, 1, 0, 1, 0], &entry[..], &data].concat();
    bmp::read(IcoDecoder::new(Cursor::new(alone))?, whom)
}

/// How many pixels an entry's picture has, then how many bits each has.
fn size_and_colours(entry: &[u8; 16]) -> (u32, u16) {
    // A side of 256 is given as 0.
    let side = |side: u8| if side == 0 { 256 } else { u32::from(side) };
    let bits = u16::from_le_bytes([entry[6], entry[7]]);
    (side(entry[0]) * side(entry[1]), bits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view_only::{self, Format};
    use cerno_test_files::{bmp, ico, png};

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        view_only::tests::read(Format::Ico, bytes)
    }

    /// The picture of a BMP as an ICO holds it: with no file header, twice the height, and a mask
    /// after it, which here hides nothing.
    fn bitmap(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut file = bmp(width, height, rgb).split_off(14);
        file[8..12].copy_from_slice(&(height * 2).to_le_bytes());
        file.resize(file.len() + (width.div_ceil(32) * 4 * height) as usize, 0);
        file
    }

    #[test]
    fn the_biggest_picture_shows_whatever_its_colours_and_its_place() {
        let small = || (16, 16, 32, bitmap(16, 16, BLUE));
        // Many programs don't say how many bits a PNG's pixels have.
        for big in [
            (48, 24, 0, png(48, 24, RED)),
            (48, 24, 24, bitmap(48, 24, RED)),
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
        let mut picture = bitmap(2, 1, RED);
        let mask = picture.len() - 4;
        picture[mask] = 0b0100_0000;
        let rgb = read(&ico(&[(2, 1, 24, picture)])).unwrap();
        assert_eq!(rgb.pixels, [RED, WHITE].concat());
    }

    #[test]
    fn a_damaged_ico_or_one_that_claims_a_huge_picture_is_an_error() {
        let file = ico(&[(16, 16, 24, bitmap(16, 16, RED))]);
        assert!(read(&file).is_ok());
        for end in [0, 5, 6, 21, 22, 40, 200] {
            assert!(read(&file[..end]).is_err(), "{end}");
        }
        assert!(read(&ico(&[])).is_err());
        let mut huge = png(16, 16, RED);
        huge[16..24].copy_from_slice(&[0, 0, 0xEA, 0x60, 0, 0, 0xEA, 0x60]);
        assert!(read(&ico(&[(16, 16, 32, huge)])).is_err());
        let mut huge = bitmap(16, 16, RED);
        huge[4..8].copy_from_slice(&60_000u32.to_le_bytes());
        assert!(read(&ico(&[(16, 16, 24, huge)])).is_err());
    }
}
