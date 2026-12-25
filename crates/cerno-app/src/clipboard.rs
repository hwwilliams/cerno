//! Puts a PNG file on the system's clipboard, to paste as a picture (D-183). egui's own clipboard can't
//! hold a big picture on X11, and it works on the window's thread.

use std::io;

/// Puts `png` on the clipboard. On Linux, other apps get it from Cerno when they paste it, so it's
/// there until something else is copied or Cerno closes.
#[cfg(not(target_os = "macos"))]
pub fn put_png(png: Vec<u8>) -> io::Result<()> {
    use wl_clipboard_rs::{copy, utils::is_primary_selection_supported};

    const PNG: &str = "image/png";
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        // An error here means that the desktop doesn't let an app copy without a window, or that it
        // has no Wayland. Either way, X11 may still work.
        match is_primary_selection_supported() {
            Ok(_) => {
                let picture = copy::Source::Bytes(png.into());
                let kind = copy::MimeType::Specific(PNG.to_owned());
                return (copy::Options::new().copy(picture, kind)).map_err(io::Error::other);
            }
            Err(e) => log::debug!("Copying through X11, since Wayland can't: {e}"),
        }
    }
    put_on_x11(png, PNG)
}

/// Puts `data` on X11's clipboard as `kind`. One too big to send at once is sent in parts.
#[cfg(not(target_os = "macos"))]
fn put_on_x11(data: Vec<u8>, kind: &str) -> io::Result<()> {
    use std::sync::{Mutex, PoisonError};
    use x11_clipboard::Clipboard;

    /// Kept until Cerno closes, since it's what gives the data to the other apps.
    static CLIPBOARD: Mutex<Option<Clipboard>> = Mutex::new(None);
    let mut kept = CLIPBOARD.lock().unwrap_or_else(PoisonError::into_inner);
    let clipboard = match kept.take() {
        Some(clipboard) => clipboard,
        None => Clipboard::new().map_err(io::Error::other)?,
    };
    let atoms = &clipboard.setter.atoms;
    let kind = clipboard.setter.get_atom(kind).map_err(io::Error::other)?;
    (clipboard.store(atoms.clipboard, kind, data)).map_err(io::Error::other)?;
    // After an error it isn't kept, so the next copy starts with a new one.
    *kept = Some(clipboard);
    Ok(())
}

/// Puts `png` on the clipboard, which keeps it after Cerno closes.
#[cfg(target_os = "macos")]
pub fn put_png(png: Vec<u8>) -> io::Result<()> {
    use objc2_app_kit::NSPasteboard;
    use objc2_foundation::{NSData, NSString};

    let clipboard = NSPasteboard::generalPasteboard();
    clipboard.clearContents();
    // The system's name for the type (`NSPasteboardTypePNG`).
    let kind = NSString::from_str("public.png");
    if clipboard.setData_forType(Some(&NSData::with_bytes(&png)), &kind) {
        Ok(())
    } else {
        Err(io::Error::other("the clipboard didn't take it"))
    }
}
