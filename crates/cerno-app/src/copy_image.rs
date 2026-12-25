//! Puts a photo's picture on the clipboard, for the right-click menu's Copy image (D-182).

use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, mpsc};

use cerno_core::{Photo, Rgb, picture_to_copy, to_png};
use eframe::egui;

use crate::app::display_name;
use crate::clipboard::put_png;
use crate::notice::Notice;
use crate::task::Task;

type Put = dyn Fn(Rgb) -> io::Result<()> + Send + Sync;

/// Copies pictures in the background, one at a time. A 40 MP one takes about a second.
pub struct CopyImage {
    put: Arc<Put>,
    /// The copy being made, and its file.
    running: Option<(PathBuf, Task<io::Result<()>>)>,
    /// The last one asked for since that one started. It starts next, so it's what the clipboard
    /// ends up with.
    next: Option<Wanted>,
}

struct Wanted {
    photo: Photo,
    file: PathBuf,
    turned: mpsc::Receiver<()>,
}

impl Default for CopyImage {
    fn default() -> CopyImage {
        CopyImage::with_put(|rgb| put_png(to_png(&rgb)?))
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

    /// Copies the picture in `file`, which is one of the photo's. It's read once `turned` says that the
    /// turns made so far are written (`Marks::when_written`), so it's turned the way it shows.
    pub fn start(
        &mut self,
        ctx: &egui::Context,
        (photo, file): (Photo, PathBuf),
        turned: mpsc::Receiver<()>,
        notice: &mut Notice,
    ) {
        notice.say(copying(&file));
        self.next = Some(Wanted {
            photo,
            file,
            turned,
        });
        self.start_next(ctx);
    }

    /// Says how a copy went once it has ended, and starts the next. Call it once a frame.
    pub fn poll(&mut self, ctx: &egui::Context, notice: &mut Notice) {
        let Some((file, task)) = &mut self.running else {
            return;
        };
        let Some(copied) = task.poll() else {
            return;
        };
        let name = display_name(file);
        let stopped = |_| Err(io::Error::other("the copy stopped partway"));
        // With another one waiting, the message about that one stays.
        let is_last = self.next.is_none();
        match copied.unwrap_or_else(stopped) {
            Ok(()) if is_last => notice.say(format!("Copied {name}.")),
            Ok(()) => {}
            Err(e) => {
                if is_last {
                    notice.withdraw(&copying(file));
                }
                // The window gives only the file's name, which another folder may have too. It's an
                // error, since what the user asked for failed (D-149).
                let failure = format!("Can't copy {name}: {e}");
                log::error!("{failure}. Its full path is {}", file.display());
                notice.warn(failure);
            }
        }
        self.running = None;
        self.start_next(ctx);
    }

    fn start_next(&mut self, ctx: &egui::Context) {
        if self.running.is_some() {
            return;
        }
        let Some(wanted) = self.next.take() else {
            return;
        };
        let file = wanted.file.clone();
        let put = self.put.clone();
        // Closing Cerno doesn't wait for it, since it changes no files.
        let task = Task::start_detached(ctx, "copy image", move || {
            // An error means that the window has closed, and nothing more is written then.
            let _ = wanted.turned.recv();
            put(picture_to_copy(&wanted.photo, &wanted.file)?)
        });
        self.running = Some((file, task));
    }
}

/// What the window says while the picture in `file` is copied.
fn copying(file: &Path) -> String {
    format!("Copying {}…", display_name(file))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    const DEADLINE: Duration = Duration::from_secs(10);

    /// A photo with one JPEG that's `width` px wide, and its file.
    fn photo(folder: &Path, width: usize) -> (Photo, PathBuf) {
        let file = folder.join(format!("{width}.jpg"));
        let jpeg = cerno_test_files::solid_jpeg(width, 8, [200, 0, 0]);
        std::fs::write(&file, jpeg).unwrap();
        (cerno_core::pair([file.clone()]).remove(0), file)
    }

    /// Nothing is waiting to be written.
    fn written() -> mpsc::Receiver<()> {
        mpsc::channel().1
    }

    fn finish(copies: &mut CopyImage, notice: &mut Notice) {
        let until = Instant::now() + DEADLINE;
        while copies.running.is_some() {
            assert!(Instant::now() < until, "the copies never ended");
            copies.poll(&egui::Context::default(), notice);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_last_of_several_copies_ends_up_on_the_clipboard_and_a_failed_one_still_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let (started, starts) = mpsc::channel();
        let (go, held) = mpsc::channel::<()>();
        let held = std::sync::Mutex::new(held);
        let mut copies = CopyImage::with_put(move |rgb| {
            started.send(rgb.width).unwrap();
            let _ = held.lock().unwrap().recv_timeout(DEADLINE);
            match rgb.width {
                10 => Err(io::Error::other("why")),
                _ => Ok(()),
            }
        });
        let (ctx, mut notice) = (egui::Context::default(), Notice::default());
        for width in [10, 20, 30] {
            copies.start(&ctx, photo(tmp.path(), width), written(), &mut notice);
        }
        assert_eq!(starts.recv_timeout(DEADLINE), Ok(10));
        go.send(()).unwrap();
        go.send(()).unwrap();
        finish(&mut copies, &mut notice);
        // The one in between is left out.
        assert_eq!(starts.try_iter().collect::<Vec<_>>(), [30]);
        let said: Vec<_> = notice.texts().collect();
        assert_eq!(said, ["Can't copy 10.jpg: why", "Copied 30.jpg."]);
    }

    #[test]
    fn a_copy_waits_for_a_turn_thats_still_being_written() {
        let tmp = tempfile::tempdir().unwrap();
        let (put, sizes) = mpsc::channel();
        let mut copies = CopyImage::with_put(move |rgb| {
            put.send((rgb.width, rgb.height)).unwrap();
            Ok(())
        });
        let (ctx, mut notice) = (egui::Context::default(), Notice::default());
        let (tell, turned) = mpsc::channel();
        let copied = photo(tmp.path(), 40);
        copies.start(&ctx, copied.clone(), turned, &mut notice);
        cerno_core::turn_photo(&copied.0, cerno_core::Turn::Right).unwrap();
        tell.send(()).unwrap();
        finish(&mut copies, &mut notice);
        assert_eq!(sizes.try_recv(), Ok((8, 40)));
    }
}
