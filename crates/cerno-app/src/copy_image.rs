//! Puts a photo's picture on the clipboard, for the right-click menu's Copy image (D-182).

use std::borrow::Cow;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use cerno_core::{Photo, Rgb, picture_to_copy};
use eframe::egui;

use crate::app::display_name;
use crate::notice::Notice;
use crate::task::Task;

type Put = dyn Fn(Rgb) -> io::Result<()> + Send + Sync;

/// Copies pictures in the background, one at a time. A 40 MP one takes about a second.
pub struct CopyImage {
    put: Arc<Put>,
    /// The copy being made, and the name of its file.
    running: Option<(String, Task<io::Result<()>>)>,
    /// The last one asked for since that one started. It starts next, so it's what the clipboard
    /// ends up with.
    next: Option<(Photo, PathBuf)>,
}

impl Default for CopyImage {
    fn default() -> CopyImage {
        CopyImage::with_put(put_on_clipboard)
    }
}

impl CopyImage {
    /// Gives the pictures to `put` in place of the clipboard. Tests give their own, so the
    /// clipboard stays as it is.
    pub(crate) fn with_put(
        put: impl Fn(Rgb) -> io::Result<()> + Send + Sync + 'static,
    ) -> CopyImage {
        CopyImage {
            put: Arc::new(put),
            running: None,
            next: None,
        }
    }

    /// Copies the picture in `file`, which is one of the photo's.
    pub fn start(&mut self, ctx: &egui::Context, photo: Photo, file: PathBuf, notice: &mut Notice) {
        notice.say(format!("Copying {}…", display_name(&file)));
        self.next = Some((photo, file));
        self.start_next(ctx);
    }

    /// Says how a copy went once it has ended, and starts the next. Call it once a frame.
    pub fn poll(&mut self, ctx: &egui::Context, notice: &mut Notice) {
        let Some((name, task)) = &mut self.running else {
            return;
        };
        let Some(copied) = task.poll() else {
            return;
        };
        let why = match copied {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(e.to_string()),
            Err(_) => Some("the copy stopped partway".to_owned()),
        };
        // With another one waiting, the message about that one stays.
        if self.next.is_none() {
            match why {
                None => notice.say(format!("Copied {name}.")),
                Some(why) => {
                    notice.withdraw(&format!("Copying {name}…"));
                    notice.warn(format!("Can't copy {name}: {why}"));
                }
            }
        }
        self.running = None;
        self.start_next(ctx);
    }

    fn start_next(&mut self, ctx: &egui::Context) {
        if self.running.is_some() {
            return;
        }
        if let Some((photo, file)) = self.next.take() {
            let name = display_name(&file);
            let put = self.put.clone();
            // Closing Cerno doesn't wait for it, since it changes no files.
            let task = Task::start_detached(ctx, "copy image", move || copy(&photo, &file, &*put));
            self.running = Some((name, task));
        }
    }
}

fn copy(photo: &Photo, file: &Path, put: &Put) -> io::Result<()> {
    put(picture_to_copy(photo, file)?)
}

/// On Linux, other apps get the picture from Cerno when they paste it. On X11, it stays there after
/// this ends because egui keeps a clipboard of its own open, which arboard shares with this one.
fn put_on_clipboard(rgb: Rgb) -> io::Result<()> {
    let (width, height) = (rgb.width as usize, rgb.height as usize);
    let (pixels, _) = rgb.pixels.as_chunks::<3>();
    let bytes: Vec<u8> = pixels
        .iter()
        .flat_map(|&[r, g, b]| [r, g, b, 255])
        .collect();
    // It's up to 180 MB, and the clipboard makes copies of its own.
    drop(rgb);
    let image = arboard::ImageData {
        width,
        height,
        bytes: Cow::Owned(bytes),
    };
    arboard::Clipboard::new()
        .and_then(|mut clipboard| clipboard.set_image(image))
        .map_err(io::Error::other)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    #[test]
    fn the_last_of_several_copies_ends_up_on_the_clipboard() {
        let tmp = tempfile::tempdir().unwrap();
        let photos = [10, 20, 30].map(|width| {
            let file = tmp.path().join(format!("{width}.jpg"));
            let jpeg = cerno_test_files::solid_jpeg(width, 8, [200, 0, 0]);
            std::fs::write(&file, jpeg).unwrap();
            (cerno_core::pair([file.clone()]).remove(0), file)
        });
        let (started, starts) = mpsc::channel();
        let (go, held) = mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let mut copies = CopyImage::with_put(move |rgb| {
            started.send(rgb.width).unwrap();
            let _ = held.lock().unwrap().recv_timeout(Duration::from_secs(10));
            Ok(())
        });
        let (ctx, mut notice) = (egui::Context::default(), Notice::default());
        for (photo, file) in photos {
            copies.start(&ctx, photo, file, &mut notice);
        }
        let deadline = Duration::from_secs(10);
        assert_eq!(starts.recv_timeout(deadline), Ok(10));
        go.send(()).unwrap();
        go.send(()).unwrap();
        let until = Instant::now() + deadline;
        while copies.running.is_some() {
            assert!(Instant::now() < until, "the copies never ended");
            copies.poll(&ctx, &mut notice);
            std::thread::sleep(Duration::from_millis(1));
        }
        // The one in between is left out.
        assert_eq!(starts.try_iter().collect::<Vec<_>>(), [30]);
    }
}
