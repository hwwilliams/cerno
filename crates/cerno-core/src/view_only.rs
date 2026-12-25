//! The formats that Cerno only shows (D-180). A file in one of them can't be marked, turned or
//! exported, and it never pairs with another file.

use std::io;
use std::path::Path;

use crate::picture::{Picture, Size, invalid, upright};
use crate::{gif, png};

/// A format that can only be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Gif,
    Png,
}

impl Format {
    /// The format of a file with this extension, in lower case. None for any other file.
    pub(crate) fn of(ext: &str) -> Option<Format> {
        match ext {
            "gif" => Some(Format::Gif),
            "png" => Some(Format::Png),
            _ => None,
        }
    }

    /// The name people know the format by.
    pub fn name(self) -> &'static str {
        match self {
            Format::Gif => "GIF",
            Format::Png => "PNG",
        }
    }
}

/// The still picture in the file at `path`, at the `wanted` size and upright. A smaller picture stays
/// its own size. See-through areas are white.
pub(crate) fn picture(format: Format, path: &Path, wanted: Size) -> io::Result<Picture> {
    let (whole, orientation) = match format {
        Format::Gif => (gif::first_frame(path)?, 1),
        Format::Png => png::whole(path)?,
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
