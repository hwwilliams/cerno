//! The formats that Cerno only shows (D-180). A file in one of them can't be marked, turned or
//! exported, and it never pairs with another file.

use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard, PoisonError};

use crate::picture::{Picture, Size, invalid, upright};
use crate::{gif, png, webp};

/// A format that can only be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Gif,
    Png,
    WebP,
}

impl Format {
    /// The format of a file with this extension, in lower case. None for any other file.
    pub(crate) fn of(ext: &str) -> Option<Format> {
        match ext {
            "gif" => Some(Format::Gif),
            "png" => Some(Format::Png),
            "webp" => Some(Format::WebP),
            _ => None,
        }
    }

    /// The name people know the format by.
    pub fn name(self) -> &'static str {
        match self {
            Format::Gif => "GIF",
            Format::Png => "PNG",
            Format::WebP => "WebP",
        }
    }
}

/// The most pixels a file may have and still be read beside others for a thumbnail.
const MOST_SHARED: usize = 4096 * 4096;

/// Who a file is read for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum For {
    /// The picture on screen, which never waits.
    Picture,
    /// A thumbnail. Each core makes one at a time, and a file is read at its full size for it. So the
    /// big files take turns, or a folder of them would use up the memory.
    Thumbnail,
}

impl For {
    /// Waits until a file of this many `pixels` may be read. The file's turn lasts as long as what
    /// this gives.
    pub(crate) fn turn(self, pixels: usize) -> Option<MutexGuard<'static, ()>> {
        static BIG: Mutex<()> = Mutex::new(());
        let waits = self == For::Thumbnail && pixels > MOST_SHARED;
        waits.then(|| BIG.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

/// The still picture in the file at `path`, at the `wanted` size and upright. A smaller picture stays
/// its own size. See-through areas are white.
pub(crate) fn picture(format: Format, path: &Path, wanted: Size, whom: For) -> io::Result<Picture> {
    let (whole, orientation) = match format {
        Format::Gif => (gif::first_frame(path, whom)?, 1),
        Format::Png => png::whole(path, whom)?,
        Format::WebP => webp::whole(path, whom)?,
    };
    let full = upright((whole.width, whole.height), orientation);
    let rgb = whole.shrunk_and_turned(wanted.long(full), orientation);
    Ok(Picture {
        rgb: rgb.map_err(invalid)?,
        full,
        preview: None,
        orientation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{RecvTimeoutError, channel};
    use std::time::Duration;

    #[test]
    fn big_files_take_turns_for_thumbnails_alone() {
        let big = MOST_SHARED + 1;
        let first = For::Thumbnail.turn(big);
        assert!(first.is_some());
        assert!(For::Thumbnail.turn(MOST_SHARED).is_none());
        assert!(For::Picture.turn(big).is_none());
        let (sender, receiver) = channel();
        std::thread::scope(|scope| {
            scope.spawn(move || {
                let _turn = For::Thumbnail.turn(big);
                sender.send(()).unwrap();
            });
            let early = receiver.recv_timeout(Duration::from_millis(50));
            assert_eq!(early, Err(RecvTimeoutError::Timeout));
            drop(first);
            receiver.recv_timeout(Duration::from_secs(10)).unwrap();
        });
    }
}
