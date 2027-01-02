//! Finds the small preview a camera keeps inside its files, so a thumbnail needs only the start
//! of the file (D-02).
//!
//! A Fujifilm JPEG keeps a 640 × 480 preview in FlashPix blocks near its start, in a stream
//! named `/FUJIFILM/Preview`. A RAF keeps a full-size JPEG preview, which the header points at.

use std::cmp::Ordering;
use std::fs::File;
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use exif::{Exif, In, Reader, Tag};

use crate::capture::text;
use crate::pairing::Photo;
use crate::thumb::rest_of_turn;

/// The most a FlashPix preview may hold. More is a damaged file.
const MOST_PREVIEW_BYTES: usize = 16 << 20;

/// The most a RAF's built-in preview may hold. The X100VI's is about 3 MB.
const MOST_RAF_PREVIEW_BYTES: u32 = 64 << 20;

/// The most a RAF's header directory may hold. The X100VI's is about 22 KB.
const MOST_RAF_DIRECTORY_BYTES: u32 = 1 << 20;

/// The biggest JPEG read whole, when it has no preview of its own. A camera JPEG is about 25 MB.
const MOST_JPEG_BYTES: u64 = 256 << 20;

/// A JPEG to make a thumbnail from, with what's needed to show it as the photo looks.
#[derive(Debug)]
pub(crate) struct Preview {
    pub jpeg: Vec<u8>,
    /// The photo's own width and height, before rotation. A preview of another shape has black
    /// bars to cut off. `None` when the preview is the photo itself.
    pub shape: Option<(u32, u32)>,
    /// The EXIF orientation that turns the preview upright, from 1 to 8.
    pub orientation: u16,
    /// What the header of the JPEG it came from says of that JPEG's picture.
    pub header: JpegHeader,
}

impl Preview {
    /// A preview that its own header turns, or that stays as stored when the header has no
    /// orientation.
    pub fn new(jpeg: Vec<u8>, shape: Option<(u32, u32)>, header: JpegHeader) -> Preview {
        Preview {
            jpeg,
            shape,
            orientation: header.orientation.unwrap_or(1),
            header,
        }
    }

    /// The preview, turned by `orientation` in place of its own when it's given.
    pub fn turned_by(mut self, orientation: Option<u16>) -> Preview {
        self.orientation = orientation.unwrap_or(self.orientation);
        self
    }

    /// The preview of the photo's JPEG, turned so that the photo shows in `shown`, an orientation
    /// that counts on the picture as the camera stored it. When that's None, it keeps its own.
    pub fn turned_for(self, photo: &Photo, shown: Option<u16>) -> Preview {
        let Some(shown) = shown else {
            return self;
        };
        let already = turned_already(photo, &self.header);
        self.turned_by(Some(rest_of_turn(already, shown)))
    }

    /// The photo's whole JPEG, turned to show in `turned`, or the camera's way up when that's None.
    /// Also gives that orientation, which a focus point counts on, and `turned_already`, which a
    /// crop needs.
    pub fn shown_as(self, photo: &Photo, turned: Option<u16>) -> (Preview, u16, u16) {
        let (camera, already) = camera_and_already(photo, &self.header);
        let shown = turned.unwrap_or(camera);
        let jpeg = self.turned_by(Some(rest_of_turn(already, shown)));
        (jpeg, shown, already)
    }
}

/// The EXIF orientation that the pixels of the photo's JPEG have been turned by since the camera
/// stored them, or else 1. An editor may turn a JPEG upright and then leave its orientation out or
/// write 1. The camera's turn and layout are still in the pair's RAF, or partly in the JPEG's own
/// thumbnail. `jpeg` is what the JPEG's header says.
pub(crate) fn turned_already(photo: &Photo, jpeg: &JpegHeader) -> u16 {
    camera_and_already(photo, jpeg).1
}

/// The orientation the camera gave the photo, as `camera_orientation` does, and `turned_already`, from
/// one read of the RAF. Read apart, another app that takes the RAF away between the two would leave
/// them at odds, and an export would turn the JPEG twice. `jpeg` is what the JPEG's header says.
pub(crate) fn camera_and_already(photo: &Photo, jpeg: &JpegHeader) -> (u16, u16) {
    if !may_be_turned(jpeg) {
        return (jpeg.orientation.unwrap_or(1), 1);
    }
    let raf = photo.raf().and_then(|raf| raf_preview_header(raf).ok());
    let raf_turn = raf.and_then(|raf| raf.orientation);
    // Without a RAF to say how the camera turned the photo, its JPEG's thumbnail may. Only a
    // Fujifilm JPEG can have had a RAF, whose turn and crop in the sidecar count on the camera's.
    let turn = raf_turn.or(jpeg.thumbnail_orientation.filter(|_| jpeg.fujifilm));
    match turn.filter(|&turn| turn != 1 && was_turned(jpeg, raf.and_then(|raf| raf.size), turn)) {
        Some(turn) => (turn, turn),
        None => (jpeg.orientation.or(raf_turn).unwrap_or(1), 1),
    }
}

/// Whether the pixels of a JPEG that asks for no turn have been turned by `turn`, the camera's.
/// `camera` is the size of the picture the camera stored, when the RAF gives it.
fn was_turned(jpeg: &JpegHeader, camera: Option<(u32, u32)>, turn: u16) -> bool {
    // Wider than tall, square or taller than wide.
    let shape = |(width, height): (u32, u32)| width.cmp(&height);
    // Without the RAF, the camera is taken to have stored its JPEG wider than tall.
    let camera = camera.map_or(Ordering::Greater, shape);
    // A quarter turn changes the shape, and a crop to a square doesn't hide that. A square picture
    // from the camera shows no turn this way.
    let other_shape = (5..=8).contains(&turn)
        && camera != Ordering::Equal
        && jpeg.size.is_some_and(|size| shape(size) != camera);
    // A half turn keeps the shape, and so may a crop. An editor that saves the JPEG again drops the
    // camera's small preview. It then leaves the orientation out, or writes 1 and may keep the
    // thumbnail's.
    let saved = jpeg.saved_again
        && (jpeg.orientation.is_none() || jpeg.thumbnail_orientation == Some(turn));
    other_shape || saved
}

/// Whether an editor may have turned the pixels of a JPEG, so that the camera's turn has a say:
/// it has no orientation, or it says 1. A camera JPEG says 1 too. One that's wider than tall, with a
/// thumbnail that asks for no turn either, is as the camera stored it, so the RAF isn't read for it.
pub(crate) fn may_be_turned(jpeg: &JpegHeader) -> bool {
    match jpeg.orientation {
        None => true,
        Some(1) => {
            !jpeg.size.is_some_and(|(width, height)| width > height)
                || jpeg.thumbnail_orientation.is_some_and(|turn| turn != 1)
        }
        Some(_) => false,
    }
}

/// The preview to make the photo's thumbnail from. A JPEG's FlashPix preview comes first. A
/// JPEG without one, or with pixels that an editor may have turned or cropped, gives the whole JPEG. A photo
/// with only a RAF gives the RAF's preview. A view-only file has none.
pub(crate) fn preview(photo: &Photo) -> io::Result<Preview> {
    match (photo.jpg(), photo.raf()) {
        (Some(jpg), _) => {
            let preview = jpeg_preview(jpg)?;
            // An app that changed the JPEG's pixels may have kept the camera's small preview as it
            // was, so such a JPEG is used whole. One that cropped or turned it without saving it
            // again still coded its data again. Should such an app keep the restart markers, the
            // picture's shape may still show a turn: a camera stores its JPEG wider than tall and
            // asks for the turn in its orientation.
            let header = preview.header;
            let tall = header.size.is_some_and(|(width, height)| height > width);
            let upright = tall && may_be_turned(&header);
            if preview.shape.is_some()
                && (header.coded_again || upright || turned_already(photo, &header) != 1)
            {
                return whole_jpeg(jpg);
            }
            Ok(preview)
        }
        (None, Some(raf)) => raf_preview(raf),
        (None, None) => Err(invalid("a view-only file has no preview")),
    }
}

/// The orientation in an EXIF block, from its TIFF header on. None when the block won't parse, or its
/// orientation is missing or out of range.
pub(crate) fn exif_orientation(tiff: Vec<u8>) -> Option<u16> {
    orientation_in(&Reader::new().read_raw(tiff).ok()?, In::PRIMARY)
}

/// The orientation that one directory of an EXIF block gives: the picture's, or its thumbnail's.
pub(crate) fn orientation_in(exif: &Exif, directory: In) -> Option<u16> {
    exif.get_field(Tag::Orientation, directory)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|o| u16::try_from(o).ok())
        .filter(|o| (1..=8).contains(o))
}

/// The EXIF orientation the camera gave the photo, from 1 to 8. It counts on the picture as the
/// camera stored it, and so do the turn and the crop in the sidecar. It's the JPEG's own, or the
/// RAF's when the JPEG has none or its pixels were already turned (D-97). A JPEG whose header can't
/// be read gives way to the RAF. A photo that gives no orientation is upright.
pub(crate) fn camera_orientation(photo: &Photo) -> io::Result<u16> {
    let jpg = match photo.jpg().map(jpeg_header) {
        Some(Ok(header)) => return Ok(camera_and_already(photo, &header).0),
        jpg => jpg.and_then(Result::err),
    };
    let raf = photo.raf().map(|raf| {
        // Only the preview's header is read.
        let headers = Headers::read(&mut BufReader::new(open_raf_preview(raf)?), false)?;
        Ok(headers.orientation())
    });
    match (raf, jpg) {
        (Some(Ok(orientation)), _) => Ok(orientation),
        (Some(Err(e)), _) | (None, Some(e)) => Err(e),
        // A view-only file, which its own reader turns upright.
        (None, None) => Ok(1),
    }
}

fn jpeg_preview(path: &Path) -> io::Result<Preview> {
    let headers = Headers::read(&mut BufReader::new(File::open(path)?), true)?;
    let header = headers.header();
    match headers.flashpix_preview() {
        Some(jpeg) => Ok(Preview::new(jpeg, headers.size, header)),
        None => Ok(Preview::new(read_jpeg(path)?, None, header)),
    }
}

/// What a JPEG's header says of its picture.
#[derive(Clone, Copy, Debug)]
pub(crate) struct JpegHeader {
    /// Its EXIF orientation, from 1 to 8, or None when it has none Cerno can read.
    pub orientation: Option<u16>,
    /// Its width and height as stored, before any turn, or None when its frame header is
    /// missing or gives no size.
    pub size: Option<(u32, u32)>,
    /// The orientation of the small thumbnail inside its EXIF. A camera writes the same as the
    /// picture's, and an editor that changes the picture's may keep it.
    pub thumbnail_orientation: Option<u16>,
    /// It has an EXIF block and none of the FlashPix blocks that a camera writes, so another app has
    /// saved it again, or a camera that writes none took it.
    pub saved_again: bool,
    /// Its EXIF names Fujifilm as the maker.
    pub fujifilm: bool,
    /// Its picture data has been coded again since a camera stored it, as by an app that crops or
    /// turns it. A Fujifilm camera writes restart markers, which libjpeg leaves out unless asked.
    /// A FinePix HS10 writes none. It keeps its Huffman tables in one block and writes FlashPix
    /// blocks, where libjpeg writes a block for each table. mozjpeg writes one block too, so the
    /// camera's model has to name the HS10 as well.
    pub coded_again: bool,
}

/// What the header of the JPEG at `path` says of its picture. Only the header is read.
pub(crate) fn jpeg_header(path: &Path) -> io::Result<JpegHeader> {
    let headers = Headers::read(&mut BufReader::new(File::open(path)?), false)?;
    Ok(headers.header())
}

/// What the header of `jpeg`, held in memory, says of its picture.
pub(crate) fn header_of(mut jpeg: &[u8]) -> io::Result<JpegHeader> {
    Ok(Headers::read(&mut jpeg, false)?.header())
}

/// What the header of the JPEG built into the RAF at `path` says of its picture. Only the header is
/// read.
pub(crate) fn raf_preview_header(path: &Path) -> io::Result<JpegHeader> {
    let headers = Headers::read(&mut BufReader::new(open_raf_preview(path)?), false)?;
    Ok(headers.header())
}

/// The whole JPEG at `path`, as its own preview. For a JPEG whose FlashPix preview is damaged.
pub(crate) fn whole_jpeg(path: &Path) -> io::Result<Preview> {
    let jpeg = read_jpeg(path)?;
    let header = Headers::read(&mut io::Cursor::new(&jpeg), false)?.header();
    Ok(Preview::new(jpeg, None, header))
}

/// The whole JPEG at `path`, if it's no bigger than `MOST_JPEG_BYTES`.
fn read_jpeg(path: &Path) -> io::Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    // Read through a limit, since the file may grow after its size is checked.
    File::open(path)?
        .take(MOST_JPEG_BYTES + 1)
        .read_to_end(&mut jpeg)?;
    if jpeg.len() as u64 > MOST_JPEG_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the JPEG is too big to read whole",
        ));
    }
    Ok(jpeg)
}

/// A JPEG's EXIF block, from its TIFF header on, or None when it has none. It holds the camera's
/// settings, the Fujifilm maker notes among them.
pub(crate) fn exif_block(mut jpeg: &[u8]) -> Option<Vec<u8>> {
    Headers::read(&mut jpeg, false).ok()?.exif
}

/// A JPEG's EXIF block, as `exif_block` gives it, and the parts of its colour profile. Only the
/// headers are read.
pub(crate) fn colour_headers(mut jpeg: &[u8]) -> io::Result<(Option<Vec<u8>>, Vec<IccPart>)> {
    let headers = Headers::read(&mut jpeg, false)?;
    Ok((headers.exif, headers.icc))
}

/// The width and height the RAF's raw develops to, as stored before any turn, or None when the
/// RAF doesn't give them. They're in the directory that the header points to with the offset and
/// length at bytes 92 and 96, big-endian. The directory is a count, then for each entry a tag, a
/// length and the data. Tag 0x111 holds the height, then the width.
pub(crate) fn raf_raw_size(path: &Path) -> io::Result<Option<(u32, u32)>> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 100];
    file.read_exact(&mut head)?;
    if !head.starts_with(b"FUJIFILMCCD-RAW") {
        return Err(invalid("the RAF doesn't start the way a RAF does"));
    }
    let at = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().expect("four bytes"));
    let (offset, len) = (at(92), at(96));
    if len > MOST_RAF_DIRECTORY_BYTES {
        return Ok(None);
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    let mut directory = Vec::new();
    file.take(len.into()).read_to_end(&mut directory)?;
    let u16_at = |i: usize| {
        Some(u16::from_be_bytes(
            directory.get(i..i + 2)?.try_into().ok()?,
        ))
    };
    let count = directory
        .get(..4)
        .map(|b| u32::from_be_bytes(b.try_into().expect("four bytes")));
    let mut at = 4;
    for _ in 0..count.unwrap_or(0) {
        let (Some(tag), Some(size)) = (u16_at(at), u16_at(at + 2)) else {
            break;
        };
        if tag == 0x111 && size == 4 {
            let size = u16_at(at + 4).zip(u16_at(at + 6));
            return Ok(size
                .map(|(h, w)| (u32::from(w), u32::from(h)))
                .filter(|&(w, h)| w > 0 && h > 0));
        }
        at += 4 + usize::from(size);
    }
    Ok(None)
}

/// The RAF's built-in JPEG, ready to read, up to its end. A RAF starts with `FUJIFILMCCD-RAW`. The
/// JPEG's offset and length sit at bytes 84 and 88, big-endian.
fn open_raf_preview(path: &Path) -> io::Result<io::Take<File>> {
    let mut file = File::open(path)?;
    let mut head = [0u8; 92];
    file.read_exact(&mut head)?;
    if !head.starts_with(b"FUJIFILMCCD-RAW") {
        return Err(invalid("the RAF doesn't start the way a RAF does"));
    }
    let at = |i: usize| u32::from_be_bytes(head[i..i + 4].try_into().expect("four bytes"));
    let (offset, len) = (at(84), at(88));
    let fits = u64::from(offset) + u64::from(len) <= file.metadata()?.len();
    if len == 0 || len > MOST_RAF_PREVIEW_BYTES || !fits {
        return Err(invalid("the RAF's preview isn't where its header says"));
    }
    file.seek(SeekFrom::Start(offset.into()))?;
    Ok(file.take(len.into()))
}

/// The JPEG built into the RAF at `path`.
pub(crate) fn raf_preview(path: &Path) -> io::Result<Preview> {
    let mut file = open_raf_preview(path)?;
    let len = file.limit();
    let mut jpeg = Vec::new();
    file.read_to_end(&mut jpeg)?;
    if jpeg.len() as u64 != len {
        return Err(invalid("the RAF's preview runs past the end of the file"));
    }
    let header = Headers::read(&mut io::Cursor::new(&jpeg), false)?.header();
    Ok(Preview::new(jpeg, None, header))
}

fn invalid(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_owned())
}

/// The next `n` bytes of `r`.
fn read_n(r: &mut impl Read, n: usize) -> io::Result<Vec<u8>> {
    let mut bytes = vec![0; n];
    r.read_exact(&mut bytes)?;
    Ok(bytes)
}

/// Passes over the next `n` bytes of `r` without keeping them.
fn skip(r: &mut impl Read, n: usize) -> io::Result<()> {
    let passed = io::copy(&mut r.take(n as u64), &mut io::sink())?;
    if passed != n as u64 {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    Ok(())
}

/// What a JPEG's headers hold for a thumbnail. Reading stops where the image data starts.
#[derive(Default)]
struct Headers {
    /// The EXIF block, from its TIFF header on.
    exif: Option<Vec<u8>>,
    /// Each FlashPix block, after its `FPXR\0` name.
    flashpix: Vec<Vec<u8>>,
    /// Whether there is any FlashPix block, kept or not.
    has_flashpix: bool,
    /// The image's width and height, from its frame header.
    size: Option<(u32, u32)>,
    /// Each part of the colour profile, after its `ICC_PROFILE\0` name.
    icc: Vec<IccPart>,
    /// Whether the picture data is cut up by restart markers.
    restarts: bool,
    /// How many blocks of Huffman tables there are.
    huffman_blocks: u32,
}

/// A part of a JPEG's colour profile: its number from 1, how many parts there are, and its bytes.
pub(crate) type IccPart = (u8, u8, Vec<u8>);

/// What starts an APP2 block that holds a part of the colour profile.
pub(crate) const ICC_NAME: &[u8] = b"ICC_PROFILE\0";

impl Headers {
    /// Reads the headers, and the FlashPix blocks only when `flashpix` asks for them, since they
    /// can run to megabytes.
    fn read(r: &mut impl Read, flashpix: bool) -> io::Result<Headers> {
        let mut b = [0u8; 2];
        r.read_exact(&mut b)?;
        if b != [0xFF, 0xD8] {
            return Err(invalid("the file isn't a JPEG"));
        }
        let mut headers = Headers::default();
        let mut flashpix_bytes = 0;
        loop {
            r.read_exact(&mut b[..1])?;
            if b[0] != 0xFF {
                return Err(invalid("the JPEG's headers are damaged"));
            }
            // A marker may follow any number of 0xFF fill bytes.
            while b[0] == 0xFF {
                r.read_exact(&mut b[..1])?;
            }
            let marker = b[0];
            match marker {
                // Start of scan, where the image data follows, or the end of the image.
                0xDA | 0xD9 => return Ok(headers),
                // Markers that stand alone, with no length or contents.
                0x01 | 0xD0..=0xD8 => continue,
                0x00 => return Err(invalid("the JPEG's headers are damaged")),
                _ => {}
            }
            r.read_exact(&mut b)?;
            let len = u16::from_be_bytes(b)
                .checked_sub(2)
                .ok_or_else(|| invalid("the JPEG's headers are damaged"))?;
            match marker {
                0xE1 if headers.exif.is_none() => {
                    let segment = read_n(r, len.into())?;
                    if let Some(tiff) = segment.strip_prefix(b"Exif\0\0") {
                        headers.exif = Some(tiff.to_vec());
                    }
                }
                0xE2 if len >= 5 => {
                    let name = read_n(r, 5)?;
                    let rest = usize::from(len) - 5;
                    if name == ICC_NAME[..5] {
                        let body = read_n(r, rest)?;
                        if let Some([seq, count, data @ ..]) = body.strip_prefix(&ICC_NAME[5..]) {
                            headers.icc.push((*seq, *count, data.to_vec()));
                        }
                        continue;
                    }
                    flashpix_bytes += rest;
                    headers.has_flashpix |= name == b"FPXR\0";
                    // Past the most a preview may hold, the blocks are a damaged file's.
                    if flashpix
                        && name == b"FPXR\0"
                        && flashpix_bytes <= MOST_PREVIEW_BYTES + (1 << 20)
                    {
                        headers.flashpix.push(read_n(r, rest)?);
                    } else {
                        skip(r, rest)?;
                    }
                }
                // The frame headers. 0xC4, 0xC8 and 0xCC share the range but are other things.
                0xC0..=0xCF if !matches!(marker, 0xC4 | 0xC8 | 0xCC) && len >= 5 => {
                    let segment = read_n(r, len.into())?;
                    let height = u16::from_be_bytes([segment[1], segment[2]]);
                    let width = u16::from_be_bytes([segment[3], segment[4]]);
                    headers.size = Some((width.into(), height.into()));
                }
                // The restart interval. 0 turns restart markers off.
                0xDD if len >= 2 => headers.restarts = read_n(r, len.into())?[..2] != [0, 0],
                _ => {
                    // A block of Huffman tables.
                    headers.huffman_blocks += u32::from(marker == 0xC4);
                    skip(r, len.into())?;
                }
            }
        }
    }

    /// What these headers say of the picture.
    fn header(&self) -> JpegHeader {
        let exif = (self.exif.clone()).and_then(|tiff| Reader::new().read_raw(tiff).ok());
        let orientation = |directory| orientation_in(exif.as_ref()?, directory);
        let maker = exif.as_ref().and_then(|exif| text(exif, Tag::Make));
        let model = exif.as_ref().and_then(|exif| text(exif, Tag::Model));
        let hs10 = model.is_some_and(|model| model.contains("HS10"));
        JpegHeader {
            orientation: orientation(In::PRIMARY),
            size: self.size.filter(|&(w, h)| w > 0 && h > 0),
            thumbnail_orientation: orientation(In::THUMBNAIL),
            saved_again: self.exif.is_some() && !self.has_flashpix,
            fujifilm: maker.is_some_and(|maker| maker.starts_with("FUJIFILM")),
            coded_again: !self.restarts && !(hs10 && self.has_flashpix && self.huffman_blocks == 1),
        }
    }

    /// The EXIF orientation, or 1 (upright) when there is none.
    fn orientation(&self) -> u16 {
        self.exif.clone().and_then(exif_orientation).unwrap_or(1)
    }

    /// The JPEG in the FlashPix stream `/FUJIFILM/Preview`, or `None` when there's none.
    ///
    /// Each FlashPix block starts with a version byte and a type byte. A type 1 block lists the
    /// streams: a count, then for each a size, a byte and a UTF-16 name, with 16 more bytes when
    /// the size is `0xFFFFFFFF`. A type 2 block holds part of a stream: its number in the list,
    /// where the part starts, and the bytes. The preview's JPEG starts a few bytes into its
    /// stream.
    fn flashpix_preview(&self) -> Option<Vec<u8>> {
        let list = self.flashpix.iter().find(|b| b.get(1) == Some(&1))?;
        let (index, size) = preview_stream(list)?;
        if size > MOST_PREVIEW_BYTES {
            return None;
        }
        let mut stream = vec![0u8; size];
        let mut parts = Vec::new();
        for block in self.flashpix.iter().filter(|b| b.get(1) == Some(&2)) {
            // A block too short to say where it goes is left out.
            let (Some(number), Some(at)) = (block.get(2..4), block.get(4..8)) else {
                continue;
            };
            if usize::from(u16::from_be_bytes([number[0], number[1]])) != index {
                continue;
            }
            let at = u32::from_be_bytes([at[0], at[1], at[2], at[3]]) as usize;
            let bytes = &block[8..];
            let end = at.checked_add(bytes.len()).filter(|&e| e <= size)?;
            stream[at..end].copy_from_slice(bytes);
            parts.push(at..end);
        }
        // The parts must fit end to end and fill the stream. Parts that overlap could each say
        // something else about the same bytes.
        parts.sort_by_key(|p| p.start);
        let mut covered = 0;
        for part in parts {
            if part.start != covered {
                return None;
            }
            covered = part.end;
        }
        if covered != size {
            return None;
        }
        let start = stream.windows(3).position(|w| w == [0xFF, 0xD8, 0xFF])?;
        stream.drain(..start);
        Some(stream)
    }
}

/// The number and size of the stream named `/FUJIFILM/Preview` in a FlashPix list block.
fn preview_stream(list: &[u8]) -> Option<(usize, usize)> {
    let count = u16::from_be_bytes(list.get(2..4)?.try_into().ok()?);
    let mut at = 4;
    for index in 0..usize::from(count) {
        let size = u32::from_be_bytes(list.get(at..at + 4)?.try_into().ok()?);
        at += 5;
        let mut name = Vec::new();
        loop {
            let unit = u16::from_le_bytes(list.get(at..at + 2)?.try_into().ok()?);
            at += 2;
            if unit == 0 {
                break;
            }
            name.push(unit);
        }
        if size == u32::MAX {
            at += 16;
        } else if String::from_utf16_lossy(&name) == "/FUJIFILM/Preview" {
            return Some((index, size as usize));
        }
    }
    None
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::pair;
    use cerno_test_files::with_restart_interval;
    use exif::experimental::Writer;
    use exif::{Field, Value};
    use std::fs;
    use std::io::Cursor;
    use turbojpeg::{Compressor, Image, PixelFormat};

    /// A JPEG of `width` × `height` pixels, all one colour.
    pub(crate) fn solid_jpeg(width: usize, height: usize, rgb: [u8; 3]) -> Vec<u8> {
        let pixels: Vec<u8> = rgb
            .iter()
            .copied()
            .cycle()
            .take(width * height * 3)
            .collect();
        encode(width, height, &pixels)
    }

    /// Whether every pixel is near `rgb`.
    pub(crate) fn all(picture: &crate::Rgb, rgb: [u8; 3]) -> bool {
        picture.pixels.len() == (picture.width * picture.height * 3) as usize
            && picture
                .pixels
                .chunks(3)
                .all(|px| (0..3).all(|i| px[i].abs_diff(rgb[i]) < 20))
    }

    /// A pair whose JPEG an editor has turned upright and saved with no orientation (#545). The
    /// RAF's 600 × 400 preview is stored as the camera stores it, red on the left and blue on the
    /// right, and `orientation` turns it upright. The JPEG is that picture at twice the size, with
    /// the turn already in its pixels.
    pub(crate) fn upright_pair(orientation: u16) -> [(&'static str, Vec<u8>); 2] {
        assert!(matches!(orientation, 6 | 8), "a quarter turn");
        let (red, blue) = ([200, 0, 0], [0, 0, 200]);
        let stored = jpeg(600, 400, |x, _| if x < 300 { red } else { blue });
        let raf = camera_jpeg(&stored, Some(orientation), None, 0);
        // 6 puts the stored left side at the top, and 8 at the bottom.
        let top_is_red = orientation == 6;
        let jpg = jpeg(
            800,
            1200,
            |_, y| {
                if (y < 600) == top_is_red { red } else { blue }
            },
        );
        [("a.raf", raf_with(&raf)), ("a.jpg", jpg)]
    }

    /// `upright_pair`, from an editor that writes orientation 1 instead of leaving none (#592).
    pub(crate) fn tagged_upright_pair(orientation: u16) -> [(&'static str, Vec<u8>); 2] {
        let [raf, (name, jpg)] = upright_pair(orientation);
        [raf, (name, camera_jpeg(&jpg, Some(1), None, 0))]
    }

    /// Which quarters of the picture are red: the top left, the top right, the bottom left and the
    /// bottom right.
    pub(crate) fn red_quarters(picture: &crate::Rgb) -> [bool; 4] {
        let (width, height) = (picture.width as usize, picture.height as usize);
        [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(x, y)| {
            let at = (y * height / 4 * width + x * width / 4) * 3;
            picture.pixels[at] > 100
        })
    }

    /// A JPEG of `width` × `height` pixels, each coloured by `colour(x, y)`.
    pub(crate) fn jpeg(
        width: usize,
        height: usize,
        colour: impl Fn(usize, usize) -> [u8; 3],
    ) -> Vec<u8> {
        let pixels: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| colour(x, y))
            .collect();
        encode(width, height, &pixels)
    }

    fn encode(width: usize, height: usize, pixels: &[u8]) -> Vec<u8> {
        let mut c = Compressor::new().unwrap();
        c.set_quality(95).unwrap();
        let image = Image {
            pixels,
            width,
            pitch: width * 3,
            height,
            format: PixelFormat::RGB,
        };
        c.compress_to_vec(image).unwrap()
    }

    /// `jpeg` with an EXIF block holding `orientation`, and FlashPix blocks holding `preview` as
    /// a Fujifilm camera stores it. The preview is split over blocks of at most `part` bytes. With a
    /// preview it has restart markers too, as a camera's picture does.
    pub(crate) fn camera_jpeg(
        jpeg: &[u8],
        orientation: Option<u16>,
        preview: Option<&[u8]>,
        part: usize,
    ) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        if let Some(o) = orientation {
            exif_segment(&mut out, &[(Tag::Orientation, Value::Short(vec![o]))]);
        }
        if let Some(preview) = preview {
            // A header before the JPEG, as the camera writes one.
            let stream = [vec![0u8; 47], preview.to_vec()].concat();
            let mut list = vec![0, 1, 0, 2];
            list.extend(u32::MAX.to_be_bytes());
            list.push(0);
            list.extend(utf16("/FUJIFILM"));
            list.extend([0x9B; 16]);
            list.extend((stream.len() as u32).to_be_bytes());
            list.push(0);
            list.extend(utf16("/FUJIFILM/Preview"));
            segment(&mut out, 0xE2, &[b"FPXR\0".as_slice(), &list].concat());
            for (n, chunk) in stream.chunks(part).enumerate() {
                let mut block = b"FPXR\0".to_vec();
                block.extend([0, 2, 0, 1]);
                block.extend(((n * part) as u32).to_be_bytes());
                block.extend(chunk);
                segment(&mut out, 0xE2, &block);
            }
        }
        out.extend(&jpeg[2..]);
        if preview.is_some() {
            out = with_restart_interval(&out);
        }
        out
    }

    /// A JPEG from a camera, 640 × 480 with its left half red and its right half blue, whose FlashPix
    /// preview shows the same.
    fn halved_camera_jpeg() -> Vec<u8> {
        let halves = |width: usize| {
            move |x, _| {
                if x < width / 2 {
                    [200, 0, 0]
                } else {
                    [0, 0, 200]
                }
            }
        };
        let preview = jpeg(160, 120, halves(160));
        camera_jpeg(&jpeg(640, 480, halves(640)), Some(1), Some(&preview), 1000)
    }

    /// `jpeg` with its Huffman tables in one block, as a camera writes them.
    fn with_one_huffman_block(jpeg: &[u8]) -> Vec<u8> {
        let (mut out, mut tables, mut at) = (jpeg[..2].to_vec(), Vec::new(), 2);
        while jpeg[at + 1] != 0xDA {
            let len = usize::from(u16::from_be_bytes([jpeg[at + 2], jpeg[at + 3]]));
            let block = &jpeg[at..at + 2 + len];
            match jpeg[at + 1] {
                0xC4 => tables.extend(&block[4..]),
                // The camera writes no restart interval in this one either.
                0xDD => {}
                _ => out.extend(block),
            }
            at += 2 + len;
        }
        segment(&mut out, 0xC4, &tables);
        out.extend(&jpeg[at..]);
        out
    }

    /// `jpeg` cut to this left, top, width and height without being saved again, as jpegtran does.
    fn cropped(jpeg: &[u8], [x, y, width, height]: [usize; 4]) -> Vec<u8> {
        let mut crop = turbojpeg::Transform::default();
        crop.crop = Some(turbojpeg::TransformCrop {
            x,
            y,
            width: Some(width),
            height: Some(height),
        });
        turbojpeg::transform(&crop, jpeg).unwrap().to_vec()
    }

    /// An app that crops a JPEG without saving it again, as jpegtran does, keeps the camera's preview
    /// of the whole photo (#598).
    #[test]
    fn a_jpeg_cropped_without_saving_it_again_is_used_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let cropped = cropped(&halved_camera_jpeg(), [320, 0, 320, 240]);
        let photo = photo(tmp.path(), &[("a.jpg", cropped)]);
        let thumbnail = crate::make_thumbnail(&photo).unwrap();
        assert_eq!((thumbnail.width, thumbnail.height), (320, 240));
        assert!(all(&thumbnail.rgb(512).unwrap(), [0, 0, 200]));
    }

    /// A FinePix HS10 writes no restart markers, and its preview is still the camera's. mozjpeg keeps
    /// the Huffman tables in one block too, so the block counts only in an HS10's JPEG.
    #[test]
    fn only_an_hs10s_jpeg_without_restart_markers_gives_its_preview() {
        let tmp = tempfile::tempdir().unwrap();
        // A restart interval of 0 turns restart markers off.
        let mut off = halved_camera_jpeg();
        let marker = off
            .windows(2)
            .position(|pair| pair == [0xFF, 0xDD])
            .unwrap();
        off[marker + 4..marker + 6].fill(0);
        let hs10 = |jpeg: &[u8]| {
            let model = Value::Ascii(vec!["FinePix HS10 HS11".into()]);
            let orientation = Value::Short(vec![1]);
            jpeg_with(
                jpeg,
                &[(Tag::Orientation, orientation), (Tag::Model, model)],
            )
        };
        let one_block = with_one_huffman_block(&halved_camera_jpeg());
        for (name, jpg, cameras) in [
            ("usual", halved_camera_jpeg(), true),
            ("hs10", hs10(&one_block), true),
            ("mozjpeg", one_block, false),
            ("restarts off", off, false),
        ] {
            let dir = tmp.path().join(name);
            fs::create_dir(&dir).unwrap();
            let photo = photo(&dir, &[("a.jpg", jpg)]);
            assert_eq!(preview(&photo).unwrap().shape.is_some(), cameras, "{name}");
        }
        // Without FlashPix blocks, one block of Huffman tables doesn't make it a camera's.
        let other = tmp.path().join("other.jpg");
        let tables = with_one_huffman_block(&jpeg(16, 16, |_, _| [0, 0, 0]));
        fs::write(&other, hs10(&tables)).unwrap();
        assert!(jpeg_header(&other).unwrap().coded_again);
    }

    /// `jpeg` with these Fujifilm maker notes in its EXIF block.
    pub(crate) fn jpeg_with_maker_notes(jpeg: &[u8], notes: Vec<u8>) -> Vec<u8> {
        jpeg_with(jpeg, &[(Tag::MakerNote, Value::Undefined(notes, 0))])
    }

    /// `jpeg` with an EXIF block holding these fields.
    pub(crate) fn jpeg_with(jpeg: &[u8], fields: &[(Tag, Value)]) -> Vec<u8> {
        let mut out = jpeg[..2].to_vec();
        exif_segment(&mut out, fields);
        out.extend(&jpeg[2..]);
        out
    }

    fn exif_segment(out: &mut Vec<u8>, fields: &[(Tag, Value)]) {
        let tiff = exif_block(fields);
        segment(out, 0xE1, &[b"Exif\0\0".as_slice(), &tiff].concat());
    }

    /// An EXIF block holding these fields, from its TIFF header on.
    pub(crate) fn exif_block(fields: &[(Tag, Value)]) -> Vec<u8> {
        let field = |(tag, value): &(Tag, Value)| Field {
            tag: *tag,
            ifd_num: In::PRIMARY,
            value: value.clone(),
        };
        let fields: Vec<Field> = fields.iter().map(field).collect();
        let mut w = Writer::new();
        for field in &fields {
            w.push_field(field);
        }
        let mut tiff = Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        tiff.into_inner()
    }

    /// `jpeg` with an EXIF block holding these fields and, as `thumbnail`, a small JPEG with the
    /// orientation that its directory gives.
    pub(crate) fn jpeg_with_thumbnail(
        jpeg: &[u8],
        fields: &[(Tag, Value)],
        thumbnail: Option<(u16, &[u8])>,
    ) -> Vec<u8> {
        let field = |tag, ifd_num, value| Field {
            tag,
            ifd_num,
            value,
        };
        let mut all: Vec<Field> = (fields.iter())
            .map(|(tag, value)| field(*tag, In::PRIMARY, value.clone()))
            .collect();
        if let Some((orientation, _)) = thumbnail {
            let value = Value::Short(vec![orientation]);
            all.push(field(Tag::Orientation, In::THUMBNAIL, value));
        }
        let mut w = Writer::new();
        for field in &all {
            w.push_field(field);
        }
        if let Some((_, small)) = thumbnail {
            w.set_jpeg(small, In::THUMBNAIL);
        }
        let mut tiff = Cursor::new(Vec::new());
        w.write(&mut tiff, false).unwrap();
        let mut out = jpeg[..2].to_vec();
        let body = [b"Exif\0\0".as_slice(), &tiff.into_inner()].concat();
        segment(&mut out, 0xE1, &body);
        out.extend(&jpeg[2..]);
        out
    }

    fn utf16(s: &str) -> Vec<u8> {
        s.encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect()
    }

    /// Whether `part` is anywhere in `bytes`.
    pub(crate) fn holds(bytes: &[u8], part: &[u8]) -> bool {
        bytes.windows(part.len()).any(|w| w == part)
    }

    pub(crate) fn segment(out: &mut Vec<u8>, marker: u8, body: &[u8]) {
        out.extend([0xFF, marker]);
        out.extend(((body.len() + 2) as u16).to_be_bytes());
        out.extend(body);
    }

    /// A RAF header pointing at `preview`.
    pub(crate) fn raf_with(preview: &[u8]) -> Vec<u8> {
        let mut raf = b"FUJIFILMCCD-RAW 0201FF383501".to_vec();
        raf.resize(84, 0);
        raf.extend(100u32.to_be_bytes());
        raf.extend((preview.len() as u32).to_be_bytes());
        raf.resize(100, 0);
        raf.extend(preview);
        raf
    }

    /// A RAF with this preview, whose header directory says the raw develops to `width` ×
    /// `height`. It has no raw data, so it won't develop.
    pub(crate) fn raf_claiming(preview: &[u8], width: u16, height: u16) -> Vec<u8> {
        let mut raf = raf_with(preview);
        let at = raf.len() as u32;
        let mut directory = 2u32.to_be_bytes().to_vec();
        // Another entry first, so the size is found past it.
        directory.extend([0x01, 0x00, 0x00, 0x04, 0x14, 0x4c, 0x1e, 0xc0]);
        directory.extend([0x01, 0x11, 0x00, 0x04]);
        directory.extend(height.to_be_bytes());
        directory.extend(width.to_be_bytes());
        raf[92..96].copy_from_slice(&at.to_be_bytes());
        raf[96..100].copy_from_slice(&(directory.len() as u32).to_be_bytes());
        raf.extend(directory);
        raf
    }

    /// The photo made of `files`, written to `dir`.
    pub(crate) fn photo(dir: &Path, files: &[(&str, Vec<u8>)]) -> Photo {
        for (name, bytes) in files {
            std::fs::write(dir.join(name), bytes).unwrap();
        }
        let mut photos = pair(files.iter().map(|(n, _)| dir.join(n)));
        assert_eq!(photos.len(), 1);
        photos.remove(0)
    }

    #[test]
    fn a_camera_jpeg_gives_its_flashpix_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let main = solid_jpeg(90, 60, [0, 0, 200]);
        let file = camera_jpeg(&main, Some(8), Some(&small), 1000);
        let p = preview(&photo(tmp.path(), &[("a.jpg", file)])).unwrap();
        assert_eq!(p.jpeg, small);
        assert_eq!(p.shape, Some((90, 60)));
        assert_eq!(p.orientation, 8);
    }

    #[test]
    fn a_preview_spread_over_several_blocks_is_put_back_together() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), None, Some(&small), 100);
        let p = preview(&photo(tmp.path(), &[("a.jpg", file)])).unwrap();
        assert_eq!(p.jpeg, small);
        assert_eq!(p.orientation, 1);
    }

    #[test]
    fn a_jpeg_without_a_preview_gives_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), Some(6), None, 0);
        let p = preview(&photo(tmp.path(), &[("a.jpg", file.clone())])).unwrap();
        assert_eq!(p.jpeg, file);
        assert_eq!(p.shape, None);
        assert_eq!(p.orientation, 6);
    }

    #[test]
    fn a_preview_with_a_part_missing_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let mut file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), None, Some(&small), 100);
        // Renames the second block's `FPXR` so it no longer counts.
        let second = file
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"FPXR")
            .nth(2)
            .unwrap()
            .0;
        file[second] = b'X';
        let p = preview(&photo(tmp.path(), &[("a.jpg", file.clone())])).unwrap();
        assert_eq!(p.jpeg, file);
    }

    #[test]
    fn parts_that_overlap_and_leave_a_gap_are_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let mut file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), None, Some(&small), 400);
        // Moves the second part to where the first one is.
        let second = file
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"FPXR")
            .nth(2)
            .unwrap()
            .0;
        file[second + 9..second + 13].copy_from_slice(&[0; 4]);
        let p = preview(&photo(tmp.path(), &[("a.jpg", file.clone())])).unwrap();
        assert_eq!(p.jpeg, file);
    }

    #[test]
    fn a_part_given_twice_is_skipped() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let mut file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), None, Some(&small), 400);
        // A copy of the first data block's APP2 segment, right after it. Together the parts
        // still cover the stream, but two of them overlap.
        let first = file
            .windows(4)
            .enumerate()
            .filter(|(_, w)| w == b"FPXR")
            .nth(1)
            .unwrap()
            .0;
        let start = first - 4;
        let len = usize::from(u16::from_be_bytes([file[first - 2], file[first - 1]]));
        let segment = file[start..start + 2 + len].to_vec();
        file.splice(start + 2 + len..start + 2 + len, segment);
        let p = preview(&photo(tmp.path(), &[("a.jpg", file.clone())])).unwrap();
        assert_eq!(p.jpeg, file);
    }

    #[test]
    fn a_huge_jpeg_with_no_preview_is_not_read_whole() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(8, 8, [0; 3]))]);
        // Sparse, so it takes no room on disk.
        let file = std::fs::OpenOptions::new()
            .write(true)
            .open(p.jpg().unwrap())
            .unwrap();
        file.set_len(MOST_JPEG_BYTES + 1).unwrap();
        for e in [
            preview(&p).unwrap_err(),
            whole_jpeg(p.jpg().unwrap()).unwrap_err(),
        ] {
            assert_eq!(e.kind(), io::ErrorKind::InvalidData);
            assert!(e.to_string().contains("too big"), "{e}");
        }
    }

    #[test]
    fn markers_with_no_length_are_passed_over() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let file = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), Some(6), Some(&small), 1000);
        let file = [&file[..2], &[0xFF, 0x01, 0xFF, 0xD0], &file[2..]].concat();
        let p = preview(&photo(tmp.path(), &[("a.jpg", file)])).unwrap();
        assert_eq!(p.jpeg, small);
        assert_eq!(p.orientation, 6);
    }

    #[test]
    fn a_jpeg_that_ends_before_its_picture_gives_itself() {
        let tmp = tempfile::tempdir().unwrap();
        let file = b"\xFF\xD8\xFF\xD9".to_vec();
        let p = preview(&photo(tmp.path(), &[("a.jpg", file.clone())])).unwrap();
        assert_eq!((p.jpeg, p.shape), (file, None));
    }

    #[test]
    fn a_raf_header_with_a_wrong_length_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let preview_at = |len: u32| {
            let mut raf = raf_with(&solid_jpeg(8, 8, [0; 3]));
            raf[88..92].copy_from_slice(&len.to_be_bytes());
            raf
        };
        for (name, len) in [("a.raf", 0), ("b.raf", u32::MAX)] {
            let p = photo(tmp.path(), &[(name, preview_at(len))]);
            assert_eq!(preview(&p).unwrap_err().kind(), io::ErrorKind::InvalidData);
        }
    }

    #[test]
    fn a_photo_with_only_a_raf_gives_the_rafs_preview() {
        let tmp = tempfile::tempdir().unwrap();
        let inner = camera_jpeg(&solid_jpeg(96, 64, [0, 200, 0]), Some(6), None, 0);
        let p = preview(&photo(tmp.path(), &[("a.raf", raf_with(&inner))])).unwrap();
        assert_eq!(p.jpeg, inner);
        assert_eq!(p.shape, None);
        assert_eq!(p.orientation, 6);
    }

    #[test]
    fn the_jpeg_is_used_when_there_is_a_raf_too() {
        let tmp = tempfile::tempdir().unwrap();
        let small = solid_jpeg(64, 48, [200, 0, 0]);
        let jpg = camera_jpeg(&solid_jpeg(90, 60, [0; 3]), None, Some(&small), 1000);
        let raf = raf_with(&solid_jpeg(96, 64, [0, 200, 0]));
        let p = preview(&photo(tmp.path(), &[("a.jpg", jpg), ("a.raf", raf)])).unwrap();
        assert_eq!(p.jpeg, small);
    }

    #[test]
    fn damaged_files_are_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let not_jpeg = photo(tmp.path(), &[("a.jpg", b"not a jpeg".to_vec())]);
        assert_eq!(
            preview(&not_jpeg).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let mut raf = raf_with(&solid_jpeg(8, 8, [0; 3]));
        raf.truncate(raf.len() - 10);
        let short = photo(tmp.path(), &[("b.raf", raf)]);
        assert_eq!(
            preview(&short).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
        let not_raf = photo(tmp.path(), &[("c.raf", vec![0; 200])]);
        assert_eq!(
            preview(&not_raf).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    #[ignore = "reads the owner's sample photos, which git doesn't hold"]
    fn the_sample_jpegs_give_their_640_by_480_previews() {
        for photo in crate::details::tests::samples() {
            let p = preview(&photo).unwrap();
            let header = turbojpeg::read_header(&p.jpeg).unwrap();
            assert_eq!((header.width, header.height), (640, 480), "{photo:?}");
            assert_eq!(p.shape, Some((7728, 5152)), "{photo:?}");
        }
    }

    #[test]
    #[ignore = "reads the owner's sample photos, which git doesn't hold"]
    fn a_sample_jpeg_cropped_without_saving_it_again_is_used_whole() {
        let sample = &crate::details::tests::samples()[0];
        let jpg = fs::read(sample.jpg().unwrap()).unwrap();
        let tmp = tempfile::tempdir().unwrap();
        let photo = photo(tmp.path(), &[("a.jpg", cropped(&jpg, [0, 0, 6000, 4000]))]);
        assert_eq!(preview(&photo).unwrap().shape, None);
    }

    #[test]
    fn a_raf_gives_the_size_its_raw_develops_to() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.raf");
        fs::write(&path, raf_claiming(&solid_jpeg(60, 40, [0; 3]), 7728, 5152)).unwrap();
        assert_eq!(raf_raw_size(&path).unwrap(), Some((7728, 5152)));
        // A RAF whose header has no directory gives none.
        fs::write(&path, raf_with(&solid_jpeg(60, 40, [0; 3]))).unwrap();
        assert_eq!(raf_raw_size(&path).unwrap(), None);
        // Nor does one whose directory is cut off, or that claims no size.
        let mut cut = raf_claiming(&solid_jpeg(60, 40, [0; 3]), 7728, 5152);
        cut.truncate(cut.len() - 3);
        fs::write(&path, cut).unwrap();
        assert_eq!(raf_raw_size(&path).unwrap(), None);
        fs::write(&path, raf_claiming(&solid_jpeg(60, 40, [0; 3]), 0, 5152)).unwrap();
        assert_eq!(raf_raw_size(&path).unwrap(), None);
        fs::write(&path, b"not a raf").unwrap();
        assert!(raf_raw_size(&path).is_err());
    }

    /// An editor that saves a camera JPEG again drops the camera's small preview (#594).
    #[test]
    fn a_jpeg_without_the_cameras_preview_was_saved_again() {
        let main = solid_jpeg(60, 40, [0; 3]);
        let small = solid_jpeg(16, 12, [0; 3]);
        for (preview, saved_again) in [(Some(small.as_slice()), false), (None, true)] {
            let tmp = tempfile::tempdir().unwrap();
            let path = tmp.path().join("a.jpg");
            fs::write(&path, camera_jpeg(&main, Some(1), preview, 1000)).unwrap();
            assert_eq!(jpeg_header(&path).unwrap().saved_again, saved_again);
        }
    }

    #[test]
    fn the_cameras_orientation_is_the_jpegs_or_else_the_rafs() {
        let picture = |o| camera_jpeg(&solid_jpeg(60, 40, [0; 3]), o, None, 0);
        let damaged = b"FUJIFILM".to_vec();
        let of = |files: &[(&str, Vec<u8>)]| {
            let tmp = tempfile::tempdir().unwrap();
            camera_orientation(&photo(tmp.path(), files)).ok()
        };
        let raf = raf_with(&picture(Some(8)));
        assert_eq!(of(&[("a.raf", raf.clone())]), Some(8));
        assert_eq!(
            of(&[("a.raf", raf.clone()), ("a.jpg", picture(Some(6)))]),
            Some(6)
        );
        assert_eq!(of(&[("a.raf", raf), ("a.jpg", picture(None))]), Some(8));
        assert_eq!(
            of(&[("a.raf", damaged.clone()), ("a.jpg", picture(None))]),
            Some(1)
        );
        assert_eq!(of(&[("a.raf", damaged)]), None);
    }
}
