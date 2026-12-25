//! Reads a PNG's picture (D-180), and writes one for the clipboard (D-182).

use std::fs::File;
use std::io::{self, BufReader};
use std::path::Path;

use png::{ColorType, Compression, Decoder, Encoder, SrgbRenderingIntent, Transformations};

use crate::flat::{Channels, Decoded};
use crate::picture::{invalid, pixel_count};
use crate::thumb::Rgb;
use crate::view_only::For;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The picture as a PNG file that says its colours are sRGB. It's written fast rather than small.
pub fn to_png(rgb: &Rgb) -> io::Result<Vec<u8>> {
    let mut file = Vec::new();
    let mut encoder = Encoder::new(&mut file, rgb.width, rgb.height);
    encoder.set_color(ColorType::Rgb);
    encoder.set_source_srgb(SrgbRenderingIntent::Perceptual);
    encoder.set_compression(Compression::Fast);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&rgb.pixels)?;
    writer.finish()?;
    Ok(file)
}

/// The picture in the PNG at `path`, at its full size, and the orientation to turn it by. An
/// animated PNG gives the picture that programs without animation show, which is most often its
/// first frame.
pub(crate) fn whole(path: &Path, whom: For) -> io::Result<(Rgb, u16)> {
    decode(File::open(path)?, whom).map_err(invalid)
}

fn decode(file: File, whom: For) -> Result<(Rgb, u16), Error> {
    // Its own limit of 64 MB covers what the decoder takes for itself, such as a colour profile.
    // The picture isn't part of that, so its size is checked here.
    let mut decoder = Decoder::new(BufReader::new(file));
    decoder.set_ignore_text_chunk(true);
    // Palettes become colours, and 16 bits become 8.
    decoder.set_transformations(Transformations::normalize_to_color8());
    let header = decoder.read_header_info()?;
    let (width, height) = (header.width, header.height);
    let _turn = whom.turn(pixel_count(width as usize, height as usize)?);
    let mut reader = decoder.read_info()?;
    let size = reader
        .output_buffer_size()
        .ok_or("the picture is too big")?;
    let mut pixels = vec![0; size];
    let frame = reader.next_frame(&mut pixels)?;
    pixels.truncate(frame.buffer_size());
    // The EXIF may come after the picture. Damage there leaves the picture as it is.
    if reader.info().exif_metadata.is_none() {
        let _ = reader.finish();
    }
    let info = reader.info();
    let channels = match frame.color_type {
        ColorType::Grayscale => Channels::Gray,
        ColorType::GrayscaleAlpha => Channels::GrayAlpha,
        ColorType::Rgb => Channels::Rgb,
        ColorType::Rgba => Channels::Rgba,
        ColorType::Indexed => return Err("the palette is still packed".into()),
    };
    let decoded = Decoded {
        width,
        height,
        channels,
        pixels,
        icc: info.icc_profile.as_deref().map(<[u8]>::to_vec),
        exif: info.exif_metadata.as_deref().map(<[u8]>::to_vec),
    };
    Ok(decoded.flat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::colour::tests::{ADOBE, adobe_in_srgb, near};
    use crate::picture::{Size, load_picture};
    use crate::preview::tests::{exif_block, photo};
    use crate::thumb::make_thumbnail;
    use crate::view_only::{self, Format};
    use ::png::{BitDepth, Encoder, Info};
    use cerno_test_files::png;
    use exif::{Tag, Value};
    use moxcms::ColorProfile;

    const RED: [u8; 3] = [255, 0, 0];
    const BLUE: [u8; 3] = [0, 0, 255];
    const WHITE: [u8; 3] = [255; 3];

    fn read(bytes: &[u8]) -> io::Result<Rgb> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.png");
        std::fs::write(&path, bytes).unwrap();
        Ok(view_only::picture(Format::Png, &path, Size::long_side(100), For::Picture)?.rgb)
    }

    /// A PNG whose header is `info`, holding `data`.
    fn encoded(info: Info, data: &[u8]) -> Vec<u8> {
        let mut file = Vec::new();
        let encoder = Encoder::with_info(&mut file, info).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(data).unwrap();
        writer.finish().unwrap();
        file
    }

    fn info(width: u32, height: u32, color_type: ColorType, bit_depth: BitDepth) -> Info<'static> {
        let mut info = Info::with_size(width, height);
        (info.color_type, info.bit_depth) = (color_type, bit_depth);
        info
    }

    /// The pixels of a row of 8-bit `data`.
    fn row(color_type: ColorType, data: &[u8]) -> Vec<u8> {
        let width = (data.len() / color_type.samples()) as u32;
        read(&encoded(info(width, 1, color_type, BitDepth::Eight), data))
            .unwrap()
            .pixels
    }

    #[test]
    fn a_written_png_reads_back_the_same_and_says_its_srgb() {
        let rgb = Rgb {
            width: 3,
            height: 2,
            pixels: (0..18).map(|n| n * 14).collect(),
        };
        let file = to_png(&rgb).unwrap();
        let mut reader = Decoder::new(io::Cursor::new(&file)).read_info().unwrap();
        assert!(reader.info().srgb.is_some());
        let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
        let frame = reader.next_frame(&mut pixels).unwrap();
        assert_eq!((frame.width, frame.height), (3, 2));
        assert_eq!((frame.color_type, pixels), (ColorType::Rgb, rgb.pixels));
    }

    #[test]
    fn a_png_gives_a_picture_and_a_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let photo = photo(tmp.path(), &[("a.PNG", png(600, 300, RED))]);
        let picture = load_picture(&photo, Size::long_side(200)).unwrap();
        assert_eq!((picture.rgb.width, picture.rgb.height), (200, 100));
        assert_eq!(picture.full, (600, 300));
        assert!(picture.rgb.pixels.chunks(3).all(|pixel| pixel == RED));
        let thumbnail = make_thumbnail(&photo).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
    }

    #[test]
    fn every_kind_of_png_shows_its_colours() {
        assert_eq!(
            row(ColorType::Rgb, &[RED, BLUE].concat()),
            [RED, BLUE].concat()
        );
        assert_eq!(
            row(ColorType::Grayscale, &[0, 90]),
            [[0; 3], [90; 3]].concat()
        );

        let deep: Vec<u8> = [0xFFFF_u16, 0, 0x8080].map(u16::to_be_bytes).concat();
        let deep = encoded(info(1, 1, ColorType::Rgb, BitDepth::Sixteen), &deep);
        assert_eq!(read(&deep).unwrap().pixels, [255, 0, 0x80]);

        // Two pixels of one bit each: the palette's second colour, then its first, which is clear.
        let mut palette = info(2, 1, ColorType::Indexed, BitDepth::One);
        palette.palette = Some([RED, BLUE].concat().into());
        palette.trns = Some(vec![0].into());
        let palette = encoded(palette, &[0b1000_0000]);
        assert_eq!(read(&palette).unwrap().pixels, [BLUE, WHITE].concat());
    }

    #[test]
    fn see_through_pixels_are_on_white() {
        let pixels = row(
            ColorType::Rgba,
            &[255, 0, 0, 255, 255, 0, 0, 0, 0, 0, 255, 51],
        );
        assert_eq!(pixels, [RED, WHITE, [204, 204, 255]].concat());
        let pixels = row(ColorType::GrayscaleAlpha, &[0, 255, 0, 0, 0, 51]);
        assert_eq!(pixels, [[0; 3], WHITE, [204; 3]].concat());
    }

    #[test]
    fn a_png_with_a_profile_is_converted_to_srgb() {
        let with = |color_type, profile: ColorProfile, data: &[u8]| {
            let mut info = info(1, 1, color_type, BitDepth::Eight);
            info.icc_profile = Some(profile.encode().unwrap().into());
            <[u8; 3]>::try_from(read(&encoded(info, data)).unwrap().pixels).unwrap()
        };
        let adobe = ColorProfile::new_adobe_rgb;
        let [r, g, b] = ADOBE;
        let got = with(ColorType::Rgb, adobe(), &ADOBE);
        assert!(near(got, adobe_in_srgb()), "{got:?}");
        let got = with(ColorType::Rgba, adobe(), &[r, g, b, 255]);
        assert!(near(got, adobe_in_srgb()), "{got:?}");
        assert_eq!(with(ColorType::Rgba, adobe(), &[r, g, b, 0]), WHITE);

        // Linear light: half of it is a light gray in sRGB.
        let linear = || ColorProfile::new_gray_with_gamma(1.0);
        let got = with(ColorType::Grayscale, linear(), &[128]);
        assert!(near(got, [188; 3]), "{got:?}");
        // A profile for the wrong kind of picture is passed over.
        assert_eq!(with(ColorType::Rgb, linear(), &ADOBE), ADOBE);
    }

    #[test]
    fn a_png_shows_upright_by_its_exif() {
        let turned = |orientation| {
            let mut info = info(2, 1, ColorType::Rgb, BitDepth::Eight);
            let fields = [(Tag::Orientation, Value::Short(vec![orientation]))];
            info.exif_metadata = Some(exif_block(&fields).into());
            read(&encoded(info, &[RED, BLUE].concat())).unwrap()
        };
        let rgb = turned(8);
        assert_eq!((rgb.width, rgb.height), (1, 2));
        assert_eq!(rgb.pixels, [BLUE, RED].concat());
        assert_eq!(turned(99).pixels, [RED, BLUE].concat());

        // The EXIF can come after the picture too.
        let mut late = Vec::new();
        let mut encoder = Encoder::new(&mut late, 2, 1);
        encoder.set_color(ColorType::Rgb);
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&[RED, BLUE].concat()).unwrap();
        let exif = exif_block(&[(Tag::Orientation, Value::Short(vec![8]))]);
        writer.write_chunk(::png::chunk::eXIf, &exif).unwrap();
        writer.finish().unwrap();
        assert_eq!(read(&late).unwrap().pixels, [BLUE, RED].concat());
    }

    #[test]
    fn an_animated_png_shows_its_first_frame() {
        let mut file = Vec::new();
        let mut encoder = Encoder::new(&mut file, 1, 1);
        encoder.set_color(ColorType::Rgb);
        encoder.set_animated(2, 0).unwrap();
        let mut writer = encoder.write_header().unwrap();
        writer.write_image_data(&RED).unwrap();
        writer.write_image_data(&BLUE).unwrap();
        writer.finish().unwrap();
        assert_eq!(read(&file).unwrap().pixels, RED);
    }

    #[test]
    fn a_damaged_or_huge_png_is_an_error() {
        let whole = png(60, 40, RED);
        assert!(read(&whole).is_ok());
        let data = whole.windows(4).position(|name| name == b"IDAT").unwrap();
        assert!(read(&whole[..data + 8]).is_err());
        assert!(read(b"").is_err());
        assert!(read(b"not a PNG").is_err());
        // A small file whose header claims more pixels than a picture may have.
        let mut huge = Vec::new();
        let writer = Encoder::new(&mut huge, 100_000, 100_000).write_header();
        drop(writer.unwrap());
        let error = read(&huge).unwrap_err().to_string();
        assert_eq!(error, "the picture is empty, or too big to load whole");
    }
}
