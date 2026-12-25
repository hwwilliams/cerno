//! The formats that Cerno only shows (D-180). A file in one of them can't be marked, turned or
//! exported, and it never pairs with another file.

use std::io;
use std::path::Path;

use crate::gif::first_frame;
use crate::thumb::Rgb;

/// A format that can only be looked at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Gif,
}

impl Format {
    /// The format of a file with this extension, in lower case. None for any other file.
    pub(crate) fn of(ext: &str) -> Option<Format> {
        match ext {
            "gif" => Some(Format::Gif),
            _ => None,
        }
    }

    /// The name people know the format by.
    pub fn name(self) -> &'static str {
        match self {
            Format::Gif => "GIF",
        }
    }
}

/// The picture in the file at `path`, at its full size. See-through areas are white, and an animated
/// file gives its first frame.
pub(crate) fn picture(format: Format, path: &Path) -> io::Result<Rgb> {
    match format {
        Format::Gif => first_frame(path),
    }
}
