//! The formats that Cerno only shows (D-180). A file in one of them can't be marked, turned or
//! exported, and it never pairs with another file.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::picture::{Picture, Size, invalid, pixel_count, upright};
use crate::{bmp, gif, ico, mounts, png, svg, webp};

/// A format that can only be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Gif,
    Png,
    WebP,
    Svg,
    Bmp,
    Ico,
}

impl Format {
    /// The format of a file with this extension, in lower case. None for any other file.
    pub(crate) fn of(ext: &str) -> Option<Format> {
        match ext {
            "gif" => Some(Format::Gif),
            "png" => Some(Format::Png),
            "webp" => Some(Format::WebP),
            "svg" => Some(Format::Svg),
            "bmp" => Some(Format::Bmp),
            "ico" => Some(Format::Ico),
            _ => None,
        }
    }

    /// The name people know the format by.
    pub fn name(self) -> &'static str {
        match self {
            Format::Gif => "GIF",
            Format::Png => "PNG",
            Format::WebP => "WebP",
            Format::Svg => "SVG",
            Format::Bmp => "BMP",
            Format::Ico => "ICO",
        }
    }
}

type Error = Box<dyn std::error::Error + Send + Sync>;

/// The most pixels a file may have and still be read beside others for a thumbnail.
const MOST_SHARED: usize = 4096 * 4096;

/// Who a file is read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum For<'a> {
    /// The picture on screen, which never waits.
    Picture,
    /// A thumbnail of the file at this path. Each core makes one at a time, and a file is read at its
    /// full size for it. So the big files take turns, or a folder of them would use up the memory.
    /// Each drive has turns of its own, since one that stops answering in the middle of a read never
    /// gives its turn back.
    Thumbnail(&'a Path),
}

impl For<'_> {
    /// Checks the size that a file claims, then waits as `turn` does.
    pub(crate) fn admit(
        self,
        width: u32,
        height: u32,
    ) -> Result<Option<MutexGuard<'static, ()>>, Error> {
        Ok(self.turn(pixel_count(width as usize, height as usize)?))
    }

    /// Waits until a file of this many `pixels` may be read. The file's turn lasts as long as what
    /// this gives.
    pub(crate) fn turn(self, pixels: usize) -> Option<MutexGuard<'static, ()>> {
        let For::Thumbnail(path) = self else {
            return None;
        };
        (pixels > MOST_SHARED).then(|| {
            big_turn(path)
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        })
    }
}

/// The turn for big files on the drive of the file at `path`, going by where its links lead.
fn big_turn(path: &Path) -> &'static Mutex<()> {
    static TURNS: Mutex<BTreeMap<PathBuf, &'static Mutex<()>>> = Mutex::new(BTreeMap::new());
    let real = mounts::real(path).unwrap_or_else(|| path.to_path_buf());
    let drive = mounts::deepest(mounts::points().into_iter(), &real).unwrap_or_default();
    let mut turns = TURNS.lock().unwrap_or_else(PoisonError::into_inner);
    // One is kept for each drive for as long as Cerno runs.
    turns
        .entry(drive)
        .or_insert_with(|| Box::leak(Box::default()))
}

/// The still picture in the file at `path`, at the `wanted` size and upright. A smaller picture stays
/// its own size, except an SVG, which is sharp at any size. See-through areas are white.
pub(crate) fn picture(format: Format, path: &Path, wanted: Size, whom: For) -> io::Result<Picture> {
    let (whole, orientation) = match format {
        Format::Gif => (gif::first_frame(path, whom)?, 1),
        Format::Png => png::whole(path, whom)?,
        Format::WebP => webp::whole(path, whom)?,
        Format::Bmp => bmp::whole(path, whom)?,
        Format::Ico => ico::whole(path, whom)?,
        Format::Svg => {
            let svg::Drawn { rgb, full } = svg::picture(path, wanted, whom)?;
            return Ok(Picture {
                rgb,
                full,
                preview: None,
                orientation: 1,
                stood_in: false,
                jpeg_failed: None,
            });
        }
    };
    let full = upright((whole.width, whole.height), orientation);
    let rgb = whole.shrunk_and_turned(wanted.long(full), orientation);
    Ok(Picture {
        rgb: rgb.map_err(invalid)?,
        full,
        preview: None,
        orientation,
        stood_in: false,
        jpeg_failed: None,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::picture::load_picture;
    use crate::preview::tests::photo;
    use crate::thumb::{Rgb, make_thumbnail};
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    /// The picture in a file of this `format`, at most 100 px long.
    pub(crate) fn read(format: Format, bytes: &[u8]) -> io::Result<Rgb> {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a");
        std::fs::write(&path, bytes).unwrap();
        Ok(picture(format, &path, Size::long_side(100), For::Picture)?.rgb)
    }

    /// An ICO with this PNG alone.
    fn one_ico(png: Vec<u8>) -> Vec<u8> {
        cerno_test_files::ico(&[(0, 0, 32, png)])
    }

    #[test]
    fn each_format_gives_a_picture_and_a_thumbnail() {
        let red = [255, 0, 0];
        for (name, file) in [
            ("a.PNG", cerno_test_files::png(600, 300, red)),
            ("a.WebP", cerno_test_files::webp(600, 300, red)),
            ("a.Bmp", cerno_test_files::bmp(600, 300, red)),
            ("a.ICO", one_ico(cerno_test_files::png(600, 300, red))),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            let photo = photo(tmp.path(), &[(name, file)]);
            let picture = load_picture(&photo, Size::long_side(200)).unwrap();
            assert_eq!((picture.rgb.width, picture.rgb.height), (200, 100));
            assert_eq!(picture.full, (600, 300));
            assert!(picture.rgb.pixels.chunks(3).all(|pixel| pixel == red));
            let thumbnail = make_thumbnail(&photo).unwrap();
            assert_eq!((thumbnail.width, thumbnail.height), (512, 256));
        }
    }

    /// A big PNG, with `padding` bytes that no reader needs before its picture.
    fn big_png(padding: usize) -> Vec<u8> {
        let side = u32::try_from(MOST_SHARED.isqrt() + 1).unwrap();
        let mut file = Vec::new();
        let mut encoder = ::png::Encoder::new(&mut file, side, side);
        encoder.set_color(::png::ColorType::Grayscale);
        encoder.set_compression(::png::Compression::Fast);
        let mut writer = encoder.write_header().unwrap();
        let padded = ::png::chunk::ChunkType(*b"paDd");
        writer.write_chunk(padded, &vec![0; padding]).unwrap();
        let pixels = vec![0; side as usize * side as usize];
        writer.write_image_data(&pixels).unwrap();
        writer.finish().unwrap();
        file
    }

    #[test]
    fn a_big_file_on_a_drive_that_stopped_mid_read_holds_up_none_on_another() {
        use std::io::Write;
        let tmp = tempfile::tempdir().unwrap();
        let (here, away) = (tmp.path().join("here"), tmp.path().join("away"));
        std::fs::create_dir(&here).unwrap();
        std::fs::create_dir(&away).unwrap();
        let _nas = crate::links::test_drives::Drive::at(&away);
        // A pipe gives what's written to it and then nothing more, as a drive that stops does.
        let stuck = away.join("stuck.png");
        let made = std::process::Command::new("mkfifo").arg(&stuck).status();
        assert!(made.unwrap().success());
        // More padding than a pipe and a reader hold, so writing it ends once the reader has read on
        // past the size, which is when it has its turn.
        let padding = 4 << 20;
        let bytes = big_png(padding);
        let (wrote, written) = channel();
        let path = stuck.clone();
        std::thread::spawn(move || {
            let mut pipe = std::fs::File::create(path).unwrap();
            pipe.write_all(&bytes[..padding]).unwrap();
            wrote.send(pipe).unwrap();
        });
        // Read through a link from the folder of the other file, as a linked photo is.
        let link = here.join("stuck.png");
        std::os::unix::fs::symlink(&stuck, &link).unwrap();
        let photo = crate::pairing::pair([link]).remove(0);
        let reader = std::thread::spawn(move || make_thumbnail(&photo).map(drop));
        let pipe = written.recv_timeout(Duration::from_secs(10)).unwrap();
        let local = crate::preview::tests::photo(&here, &[("a.png", big_png(0))]);
        let (send, made) = channel();
        std::thread::spawn(move || send.send(make_thumbnail(&local).map(drop)));
        let made = made.recv_timeout(Duration::from_secs(30));
        // The pipe ends, so the stuck read does too.
        drop(pipe);
        assert!(reader.join().unwrap().is_err());
        made.expect("it waits for the drive").unwrap();
    }

    #[test]
    fn big_files_take_turns_for_thumbnails_alone() {
        let big = MOST_SHARED + 1;
        let thumbnail = For::Thumbnail(Path::new("a.png"));
        let first = thumbnail.turn(big);
        assert!(first.is_some());
        assert!(thumbnail.turn(MOST_SHARED).is_none());
        assert!(For::Picture.turn(big).is_none());
        let (sender, receiver) = channel();
        // Another file on the same drive, so it waits for the first.
        let other = For::Thumbnail(Path::new("b.png"));
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let _turn = other.turn(big);
                sender.send(()).unwrap();
            });
            let early = receiver.recv_timeout(Duration::from_millis(50));
            assert_eq!(early, Err(RecvTimeoutError::Timeout));
            drop(first);
            receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        });
    }
}
