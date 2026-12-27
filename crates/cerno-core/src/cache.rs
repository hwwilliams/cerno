//! Keeps thumbnails in an SQLite database, so a folder opens fast the second time (D-55, D-95).
//! It also keeps each photo's shot details, and the last photo viewed in each folder (D-104).
//!
//! The database is only a cache (D-05). A damaged one, or one from another version of Cerno, is
//! thrown away and built again.

use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File, TryLockError};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use jiff::SignedDuration;
use jiff::civil::DateTime;
use rusqlite::{Connection, ErrorCode, OptionalExtension, TransactionBehavior, params};

use crate::details::{Frame, ShotDetails, details_with};
use crate::file::folder_of;
use crate::folders::cerno_folder;
use crate::lock::Locked;
use crate::pairing::Photo;
use crate::preview::jpeg_header;
use crate::recipe::RecipeSettings;
use crate::sidecar::shown_orientation;
use crate::thumb::{Rgb, Thumbnail, make_turned};

/// The cache's default size limit, 1 GB (D-55).
pub const DEFAULT_LIMIT: u64 = 1_000_000_000;

/// The database's file in the cache's folder. The name is Cerno's own, so nothing else has a file
/// there that Cerno would take for its cache, as it could with Windows' `Thumbs.db` (D-95).
const FILE_NAME: &str = "cerno-cache.db";

/// The folder the cache is in, unless Settings picks another: the system's cache folder (D-95).
/// That is `~/Library/Caches/cerno` on macOS, and on Linux `$XDG_CACHE_HOME/cerno`, or
/// `~/.cache/cerno` when that isn't set. None when there is no home folder.
pub fn default_folder() -> Option<PathBuf> {
    folder_from(cfg!(target_os = "macos"), |name| std::env::var_os(name))
}

fn folder_from(macos: bool, var: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    cerno_folder(macos, "Library/Caches", ".cache", "XDG_CACHE_HOME", var)
}

/// The cache's layout. A database with any other number is emptied and laid out again.
const SCHEMA: i64 = 2;

/// When the cache passes its limit, it drops photos until it's this share of the limit, so it
/// doesn't drop one photo for each new one.
const PRUNE_TO_PERCENT: u64 = 90;

/// How long to wait for another Cerno that is writing to the cache.
const BUSY_WAIT: Duration = Duration::from_secs(5);

/// How long to wait before trying again to open a database that couldn't be opened. Each try can
/// take a few times `BUSY_WAIT`, and every thumbnail waits for it.
const RETRY_AFTER: Duration = Duration::from_secs(10);

/// Views are written in batches of this many, so reading thumbnails is not a write each.
const VIEWS_PER_WRITE: usize = 64;

/// The byte count is taken again from the database after this many new thumbnails, in case
/// another Cerno is adding to the same cache.
const PUTS_PER_COUNT: u32 = 256;

/// The camera's clock is kept as the seconds since this time, as though it were UTC.
const TAKEN_FROM: DateTime = DateTime::constant(1970, 1, 1, 0, 0, 0, 0);

/// A thumbnail cache, safe to share between threads.
pub struct Cache {
    state: Mutex<State>,
    /// Held through a move, so two can't cross.
    moving: Mutex<()>,
}

struct State {
    /// The database's file.
    path: PathBuf,
    limit: u64,
    /// None until the database is first used, and after it failed and couldn't be made again.
    inner: Option<Inner>,
    /// When the database last couldn't be opened.
    failed: Option<Instant>,
}

struct Inner {
    db: Connection,
    /// The file that was opened. Another Cerno may have put a new one in its place since.
    file: Option<FileId>,
    /// The bytes the thumbnails take up, as of the last count.
    total: u64,
    /// The time of the last view, in microseconds since 1970. Each view is later than the last.
    last_view: i64,
    /// Views not written yet: the path and the time of each.
    views: Vec<(Vec<u8>, i64)>,
    /// New thumbnails since the bytes were last counted.
    puts: u32,
    /// The recipes read from the shot details, by the text they're kept as. The photos of a folder
    /// share a few, and reading one takes longer than everything else in a photo's details.
    recipes: HashMap<String, RecipeSettings>,
}

/// The file a thumbnail or shot details came from, as it was at the time.
struct Stamp {
    path: Vec<u8>,
    size: i64,
    modified: i64,
    /// The orientation in the photo's sidecar, which its thumbnail is turned by (D-105). None for a
    /// photo without one, and for shot details, which no turn changes.
    turned: Option<u16>,
    /// When the RAF next to a JPEG was saved, or 0 when there's none. It's kept only with the
    /// thumbnail of a JPEG with no orientation, which goes by the RAF's. Any RAF does for the others.
    raf: Option<i64>,
}

impl Cache {
    /// The cache in `folder`. The first call that needs its database opens it, making it and the
    /// folder if needed. Past `limit` bytes, the photos viewed longest ago are dropped first.
    pub fn new(folder: &Path, limit: u64) -> Cache {
        Cache {
            state: Mutex::new(State {
                path: folder.join(FILE_NAME),
                limit,
                inner: None,
                failed: None,
            }),
            moving: Mutex::new(()),
        }
    }

    /// The folder the cache is in now.
    pub fn folder(&self) -> PathBuf {
        folder_of(&self.lock().path).to_path_buf()
    }

    /// Opens the database if it isn't open, however lately it failed. The error says why the
    /// folder can't be used.
    pub fn open(&self) -> io::Result<()> {
        self.with_db_now(|_, _| Ok(()))
    }

    /// The photo's thumbnail, from the cache if it's there and neither its file nor its turn has
    /// changed since.
    /// Otherwise it's made and kept. A cache that can't be read or written doesn't stop the
    /// thumbnail being made.
    pub fn thumbnail(&self, photo: &Photo) -> io::Result<Thumbnail> {
        let stamp = Stamp::of(photo)?;
        if let Ok(Some(thumbnail)) = self.with_db(|inner, _| inner.get(&stamp)) {
            return Ok(thumbnail);
        }
        self.make(photo, stamp)
    }

    /// The photo's thumbnail as pixels, shrunk to `long` px on the long side (`Thumbnail::rgb`).
    /// A cached thumbnail that won't decode is made again, and replaces the one kept.
    pub fn rgb(&self, photo: &Photo, long: u32) -> io::Result<Rgb> {
        match self.thumbnail(photo)?.rgb(long) {
            Ok(rgb) => Ok(rgb),
            Err(_) => self.make(photo, Stamp::of(photo)?)?.rgb(long),
        }
    }

    /// As `rgb`, but made again even when the cache has it. For a photo known to have changed, since an
    /// app can leave its size and time as they were. The one kept goes first, so it doesn't come back
    /// when the photo can't be read now.
    pub fn rgb_afresh(&self, photo: &Photo, long: u32) -> io::Result<Rgb> {
        // By its path, since the file may be gone for a moment.
        let path = key(thumbnail_file(photo)?)?;
        let _ = self.with_db(|inner, _| inner.forget(&path));
        self.make(photo, Stamp::of(photo)?)?.rgb(long)
    }

    /// Makes the photo's thumbnail and keeps it. `stamp` is from before it was made: if the file
    /// changed meanwhile, the next look misses and makes it again.
    fn make(&self, photo: &Photo, mut stamp: Stamp) -> io::Result<Thumbnail> {
        let thumbnail = make_turned(photo, stamp.turned)?;
        if stamp.turned.is_some() || !goes_by_raf(photo) {
            stamp.raf = None;
        }
        let _ = self.with_db(|inner, limit| inner.put(&stamp, &thumbnail, limit));
        Ok(thumbnail)
    }

    /// The photo's thumbnail if the cache has it and neither its file nor its turn has changed since.
    /// Counts as a view.
    pub fn get(&self, photo: &Photo) -> io::Result<Option<Thumbnail>> {
        let stamp = Stamp::of(photo)?;
        self.with_db(|inner, _| inner.get(&stamp))
    }

    /// The photo's shot details, as `shot_details` gives them. Those of each file come from the cache
    /// if they're there and the file hasn't changed since. Otherwise they're read from the file and
    /// kept. A cache that can't be read or written doesn't stop them being read. It doesn't count as
    /// a view.
    pub fn details(&self, photo: &Photo) -> io::Result<ShotDetails> {
        self.details_if(photo, |stamp| {
            let kept = self.with_db(|inner, _| inner.details(stamp));
            kept.ok().flatten()
        })
    }

    /// As `details`, but read again even when the cache has them, for a photo known to have changed.
    /// Those kept go first, as in `rgb_afresh`.
    pub fn details_afresh(&self, photo: &Photo) -> io::Result<ShotDetails> {
        for file in photo.images() {
            let path = key(file)?;
            let _ = self.with_db(|inner, _| inner.forget_details(&path));
        }
        self.details_if(photo, |_| None)
    }

    /// The photo's details. Those of a file that `kept` gives none for are read and kept.
    fn details_if(
        &self,
        photo: &Photo,
        kept: impl Fn(&Stamp) -> Option<ShotDetails>,
    ) -> io::Result<ShotDetails> {
        details_with(photo, |file, read| {
            let stamp = Stamp::of_file(file)?;
            if let Some(details) = kept(&stamp) {
                return Ok(details);
            }
            let details = read()?;
            let photo = key(thumbnail_file(photo)?)?;
            let _ = self.with_db(|inner, _| inner.put_details(&stamp, &photo, &details));
            Ok(details)
        })
    }

    /// The last photo viewed in each folder, by the folder's full path (D-104).
    pub fn last_photos(&self) -> io::Result<HashMap<PathBuf, PathBuf>> {
        self.with_db(|inner, _| inner.last_photos())
    }

    /// Keeps `photo`, the path of one of its files, as the last one viewed in `folder` (D-104).
    pub fn set_last_photo(&self, folder: &Path, photo: &Path) -> io::Result<()> {
        let (folder, photo) = (key(folder)?, key(photo)?);
        self.with_db(|inner, _| inner.set_last_photo(&folder, &photo))
    }

    /// Forgets the last photo viewed in every folder, and keeps the thumbnails.
    pub fn forget_last_photos(&self) -> io::Result<()> {
        self.with_db(|inner, _| inner.db.execute("DELETE FROM last_photos", []).map(drop))
    }

    /// The bytes the cache holds now, counted the way its limit is.
    pub fn size(&self) -> io::Result<u64> {
        self.with_db_now(|inner, _| inner.recount())
    }

    /// Changes the size limit. When the cache holds more than that, the photos viewed longest ago
    /// are dropped now. That can take a while on a big cache.
    pub fn set_limit(&self, limit: u64) -> io::Result<()> {
        self.lock().limit = limit;
        self.with_db_now(|inner, limit| {
            inner.recount()?;
            inner.keep_to(limit)
        })
    }

    /// Drops every thumbnail and the shot details (D-116), and the last photo viewed in each folder
    /// (D-104). Thumbnails and details are made again as they're shown. That can take a while on a big
    /// cache.
    pub fn empty(&self) -> io::Result<()> {
        self.with_db_now(|inner, _| inner.empty())
    }

    /// Moves the cache to `folder`. It starts empty there, and the old one's files are deleted
    /// (D-115). Nothing else in either folder is touched. When `folder` can't be used, the cache
    /// stays where it was, and the error says why. Moving to the folder it's in does nothing.
    ///
    /// Another Cerno that has the old cache open goes on using it until it closes, though the files
    /// are gone from the folder. It doesn't make the old cache again.
    ///
    /// Gives the old database's file when it couldn't be deleted. The cache has moved then too.
    pub fn move_to(&self, folder: &Path) -> io::Result<Option<PathBuf>> {
        self.move_to_when(folder, || true)
    }

    /// Moves the cache as `move_to` does, if `ready` gives true. It's called once `folder` is known
    /// to work, and before the old cache is touched. When it gives false the cache stays where it
    /// was, thumbnails and all.
    pub fn move_to_when(
        &self,
        folder: &Path,
        ready: impl FnOnce() -> bool,
    ) -> io::Result<Option<PathBuf>> {
        let _moving = self.moving.lock().unwrap_or_else(|e| e.into_inner());
        let path = folder.join(FILE_NAME);
        // Checked before anything is opened there, since opening a damaged database deletes it.
        {
            let state = self.lock();
            if state.inner.is_some() && same_file(&path, &state.path) {
                drop(state);
                ready();
                return Ok(None);
            }
        }
        // Thumbnails go on loading from the old cache until the new one is ready.
        let mut new = open_or_rebuild(&path)?;
        // A path that isn't full was never opened, so nothing there is the cache's.
        let old_path = Some(self.lock().path.clone()).filter(|old| old.is_absolute());
        let same = old_path.as_ref().is_some_and(|old| same_file(&path, old));
        if !same && let Err(e) = new.empty() {
            // One from an earlier time may be there, with damage that opening it didn't meet.
            if !damaged(&e) {
                return Err(io_error(e));
            }
            new = rebuild(&path, new)?;
        }
        if !ready() {
            drop(new);
            if !same {
                let _ = take_turn(&path).and_then(|_turn| remove_database(&path));
            }
            return Ok(None);
        }
        let old = {
            let mut state = self.lock();
            state.failed = None;
            state.path = path;
            state.inner.replace(new)
        };
        // The old database closes before its files go. Its views go with it.
        if let Some(mut old) = old {
            old.views.clear();
        }
        let Some(old) = old_path.filter(|_| !same) else {
            return Ok(None);
        };
        let removed = take_turn(&old).and_then(|_turn| remove_database(&old));
        Ok(removed.is_err().then_some(old))
    }

    /// Runs `f` on the database and the size limit, opening the database first if it isn't open.
    /// One found damaged is thrown away and made again, and `f` runs once more. For a while after
    /// the database couldn't be opened, this fails at once.
    fn with_db<T>(&self, f: impl FnMut(&mut Inner, u64) -> rusqlite::Result<T>) -> io::Result<T> {
        self.lock().with_db(f)
    }

    /// Like `with_db`, but always tries to open the database, so an error says what's wrong.
    fn with_db_now<T>(
        &self,
        f: impl FnMut(&mut Inner, u64) -> rusqlite::Result<T>,
    ) -> io::Result<T> {
        let mut state = self.lock();
        state.failed = None;
        state.with_db(f)
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        // A thread that panicked holding the lock leaves nothing half done: each change to the
        // database is one transaction.
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl State {
    fn with_db<T>(
        &mut self,
        mut f: impl FnMut(&mut Inner, u64) -> rusqlite::Result<T>,
    ) -> io::Result<T> {
        let limit = self.limit;
        let db = match &mut self.inner {
            Some(db) => db,
            None => {
                if self.failed.is_some_and(|at| at.elapsed() < RETRY_AFTER) {
                    return Err(io::Error::other("the cache couldn't be opened just now"));
                }
                self.keep(open_or_rebuild(&self.path))?
            }
        };
        let result = f(db, limit);
        if let Err(e) = &result
            && damaged(e)
            && let Some(old) = self.inner.take()
        {
            // If it can't be made again now, a later call tries.
            let db = self.keep(rebuild(&self.path, old))?;
            return f(db, limit).map_err(io_error);
        }
        result.map_err(io_error)
    }

    /// Keeps the database that was opened, or when it couldn't be.
    fn keep(&mut self, opened: io::Result<Inner>) -> io::Result<&mut Inner> {
        self.failed = opened.is_err().then(Instant::now);
        Ok(self.inner.insert(opened?))
    }
}

/// Opens the database at `path`, making its folder if needed. A damaged one is made again.
fn open_or_rebuild(path: &Path) -> io::Result<Inner> {
    // A folder written by hand in settings.toml may not be a full path. Where it led would
    // change with the folder Cerno is started from.
    if !path.is_absolute() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the cache's folder needs a full path",
        ));
    }
    fs::create_dir_all(folder_of(path)).map_err(|e| match e.kind() {
        io::ErrorKind::AlreadyExists => io::Error::new(e.kind(), "it's a file, not a folder"),
        _ => e,
    })?;
    let _turn = take_turn(path)?;
    open_until_ready(path, false)
}

/// Replaces `old`, the damaged database at `path`, with an empty one. If another Cerno has already
/// replaced it, opens that one.
fn rebuild(path: &Path, old: Inner) -> io::Result<Inner> {
    let _turn = take_turn(path)?;
    // Compared while the old file is still open, since a new file can get a closed one's id.
    let replaced = matches!((old.file, file_id(path)), (Some(old), Some(now)) if old != now);
    // Closed before it's removed.
    drop(old);
    if !replaced {
        remove_database(path)?;
    }
    open_until_ready(path, true)
}

/// Waits until no other Cerno is opening or removing the database at `path`. The others then wait
/// until the lock this gives is dropped. SQLite can't cope with its files being removed while it
/// opens them: it fails in several ways, some only after 10 seconds.
///
/// The lock is on the folder itself, so it leaves no file behind. None when the folder can't be
/// locked, as on some network disks: there the open goes ahead, and tries again when it meets
/// another Cerno. An error when the wait is longer than a write would wait, since the other Cerno
/// is still using the files.
fn take_turn(path: &Path) -> io::Result<Option<Locked>> {
    let folder = folder_of(path);
    // A "folder" that is a file isn't the cache's to lock.
    if !folder.is_dir() {
        return Ok(None);
    }
    let start = Instant::now();
    loop {
        let Ok(file) = File::open(folder) else {
            return Ok(None);
        };
        match Locked::new(file) {
            Ok(turn) => return Ok(Some(turn)),
            Err(TryLockError::Error(_)) => return Ok(None),
            Err(TryLockError::WouldBlock) if start.elapsed() >= BUSY_WAIT => {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "another Cerno is using the cache",
                ));
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(5)),
        }
    }
}

/// Opens the database at `path`, and makes a damaged one again. `removed` says that the old one
/// was just removed.
///
/// Another Cerno may be opening or removing the same file. Switching a new file to WAL then fails
/// at once, without waiting as other writes do. So does using a file that was removed after it was
/// opened. The open is tried again for as long as a write would wait.
fn open_until_ready(path: &Path, mut removed: bool) -> io::Result<Inner> {
    let start = Instant::now();
    loop {
        let e = match Inner::open(path) {
            Ok(inner) => return Ok(inner),
            Err(e) => e,
        };
        let passing = match e.sqlite_error_code() {
            Some(ErrorCode::DatabaseBusy) => true,
            // With no removal, these mean a disk that can't be written or read.
            Some(ErrorCode::ReadOnly | ErrorCode::SystemIoFailure | ErrorCode::CannotOpen) => {
                removed
            }
            _ => damaged(&e),
        };
        if !passing || start.elapsed() >= BUSY_WAIT {
            return Err(io_error(e));
        }
        if damaged(&e) {
            remove_database(path)?;
            removed = true;
        } else {
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Inner {
    fn open(path: &Path) -> rusqlite::Result<Inner> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(BUSY_WAIT)?;
        // Set before the first table, or it has no effect until a VACUUM. It lets pruning give
        // space back.
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // A crash can lose the last few thumbnails, which is fine for a cache, and no write
        // waits for the disk.
        db.pragma_update(None, "synchronous", "NORMAL")?;
        // Takes the write lock at the start, so another Cerno laying out the same new file
        // makes this one wait rather than fail.
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        let laid_out = version != SCHEMA;
        if laid_out {
            tx.execute_batch(
                "DROP TABLE IF EXISTS thumbs;
                 DROP TABLE IF EXISTS views;
                 DROP TABLE IF EXISTS last_photos;
                 DROP TABLE IF EXISTS details_7;",
            )?;
            tx.pragma_update(None, "user_version", SCHEMA)?;
        }
        // Run for a cache that's laid out too, since one from an earlier Cerno may lack the last
        // photos, the shot details or the turns. Adding a table or a column leaves SCHEMA as it is, so
        // that Cerno can still use the cache. To keep other details, or read them another way, name the
        // table details_8 and so on, and drop all those before it.
        //
        // The JPEG comes after the columns that are read without it. Views have a table of
        // their own, so a view doesn't write the whole thumbnail again. A row of the last photos or
        // the details is tiny, so it doesn't count towards the size limit. Details have a row for each
        // file, and `photo` is the path of their photo's thumbnail, which may be of its other file.
        tx.execute_batch(
            "DROP TABLE IF EXISTS details;
             DROP TABLE IF EXISTS details_2;
             DROP TABLE IF EXISTS details_3;
             DROP TABLE IF EXISTS details_4;
             DROP TABLE IF EXISTS details_5;
             DROP TABLE IF EXISTS details_6;
             CREATE TABLE IF NOT EXISTS thumbs (
                 path BLOB PRIMARY KEY,
                 size INTEGER NOT NULL,
                 modified INTEGER NOT NULL,
                 width INTEGER NOT NULL,
                 height INTEGER NOT NULL,
                 bytes INTEGER NOT NULL,
                 jpeg BLOB NOT NULL,
                 turned INTEGER,
                 raf INTEGER
             );
             CREATE TABLE IF NOT EXISTS views (
                 path BLOB PRIMARY KEY,
                 viewed INTEGER NOT NULL
             ) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS views_viewed ON views (viewed);
             CREATE TABLE IF NOT EXISTS last_photos (
                 folder BLOB PRIMARY KEY,
                 photo BLOB NOT NULL
             ) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS details_7 (
                 path BLOB PRIMARY KEY,
                 photo BLOB NOT NULL,
                 size INTEGER NOT NULL,
                 modified INTEGER NOT NULL,
                 shutter REAL,
                 aperture REAL,
                 iso INTEGER,
                 focal_length REAL,
                 lens TEXT,
                 film_simulation TEXT,
                 taken INTEGER,
                 focus_x REAL,
                 focus_y REAL,
                 frame INTEGER,
                 image_count INTEGER,
                 recipe TEXT,
                 camera TEXT
             ) WITHOUT ROWID;",
        )?;
        // Thumbnails from before Cerno read the turn have none, which is right for most of them. The
        // others are made again. Those without a RAF's time do for any RAF.
        for column in ["turned", "raf"] {
            if tx.prepare(&format!("SELECT {column} FROM thumbs")).is_err() {
                let add = format!("ALTER TABLE thumbs ADD COLUMN {column} INTEGER");
                tx.execute(&add, [])?;
            }
        }
        tx.commit()?;
        // A database made by something else may not have given space back. Emptied, it is
        // quick to rebuild.
        let vacuum: i64 = db.pragma_query_value(None, "auto_vacuum", |r| r.get(0))?;
        if laid_out && vacuum != 2 {
            db.execute_batch("VACUUM;")?;
        }
        let last_view = db.query_row("SELECT COALESCE(MAX(viewed), 0) FROM views", [], |r| {
            r.get(0)
        })?;
        let mut inner = Inner {
            db,
            file: file_id(path),
            total: 0,
            last_view,
            views: Vec::new(),
            puts: 0,
            recipes: HashMap::new(),
        };
        inner.total = inner.count()?;
        Ok(inner)
    }

    fn get(&mut self, stamp: &Stamp) -> rusqlite::Result<Option<Thumbnail>> {
        let found = self
            .db
            .prepare_cached(
                "SELECT width, height, jpeg FROM thumbs
                 WHERE path = ?1 AND size = ?2 AND modified = ?3 AND turned IS ?4
                     AND (raf = ?5 OR raf IS NULL)",
            )?
            .query_row(
                params![
                    stamp.path,
                    stamp.size,
                    stamp.modified,
                    stamp.turned,
                    stamp.raf
                ],
                |r| {
                    Ok(Thumbnail {
                        width: r.get(0)?,
                        height: r.get(1)?,
                        jpeg: r.get(2)?,
                    })
                },
            )
            .optional()?;
        if found.is_some() {
            let view = self.view();
            self.views.push((stamp.path.clone(), view));
            if self.views.len() >= VIEWS_PER_WRITE {
                // A cache on a full or read-only disk still gives its thumbnails. The views are
                // lost then, and only change which photos a prune drops.
                let _ = self.write_views();
            }
        }
        Ok(found)
    }

    fn put(&mut self, stamp: &Stamp, thumbnail: &Thumbnail, limit: u64) -> rusqlite::Result<()> {
        let view = self.view();
        let bytes = row_bytes(stamp, thumbnail);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<i64> = tx
            .query_row(
                "SELECT bytes FROM thumbs WHERE path = ?1",
                [&stamp.path],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT OR REPLACE INTO thumbs (path, size, modified, turned, raf, width, height, bytes,
                 jpeg)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                stamp.path,
                stamp.size,
                stamp.modified,
                stamp.turned,
                stamp.raf,
                thumbnail.width,
                thumbnail.height,
                bytes,
                thumbnail.jpeg
            ],
        )?;
        self.views.push((stamp.path.clone(), view));
        save_views(&tx, &self.views)?;
        tx.commit()?;
        self.views.clear();
        log::debug!(
            "The cache added the thumbnail of {}, {bytes} bytes",
            String::from_utf8_lossy(&stamp.path)
        );
        let old = old.and_then(|b| u64::try_from(b).ok()).unwrap_or(0);
        self.total = self
            .total
            .saturating_add(bytes.unsigned_abs())
            .saturating_sub(old);
        self.puts += 1;
        if self.puts >= PUTS_PER_COUNT {
            self.recount()?;
        }
        self.keep_to(limit)
    }

    /// Drops the thumbnail kept for the file at `path`.
    fn forget(&mut self, path: &[u8]) -> rusqlite::Result<()> {
        let bytes: Option<i64> = self
            .db
            .prepare_cached("DELETE FROM thumbs WHERE path = ?1 RETURNING bytes")?
            .query_row([path], |r| r.get(0))
            .optional()?;
        if let Some(bytes) = bytes {
            log::debug!(
                "The cache dropped the thumbnail of {}, {bytes} bytes",
                String::from_utf8_lossy(path)
            );
        }
        let bytes = bytes.and_then(|b| u64::try_from(b).ok()).unwrap_or(0);
        self.total = self.total.saturating_sub(bytes);
        Ok(())
    }

    /// Drops the details kept for the file at `path`.
    fn forget_details(&mut self, path: &[u8]) -> rusqlite::Result<()> {
        let mut delete = (self.db).prepare_cached("DELETE FROM details_7 WHERE path = ?1")?;
        delete.execute([path])?;
        Ok(())
    }

    fn details(&mut self, stamp: &Stamp) -> rusqlite::Result<Option<ShotDetails>> {
        let found = (self.db)
            .prepare_cached(
                "SELECT shutter, aperture, iso, focal_length, lens, film_simulation, taken,
                     focus_x, focus_y, frame, image_count, recipe, camera
                 FROM details_7 WHERE path = ?1 AND size = ?2 AND modified = ?3",
            )?
            .query_row(params![stamp.path, stamp.size, stamp.modified], |r| {
                let taken: Option<i64> = r.get(6)?;
                let (x, y): (Option<f64>, Option<f64>) = (r.get(7)?, r.get(8)?);
                let (number, image_count): (Option<u32>, _) = (r.get(9)?, r.get(10)?);
                let details = ShotDetails {
                    shutter: r.get(0)?,
                    aperture: r.get(1)?,
                    iso: r.get(2)?,
                    focal_length: r.get(3)?,
                    lens: r.get(4)?,
                    film_simulation: r.get(5)?,
                    taken: taken.and_then(|seconds| {
                        TAKEN_FROM
                            .checked_add(SignedDuration::from_secs(seconds))
                            .ok()
                    }),
                    focus: x.zip(y).map(<[f64; 2]>::from),
                    frame: number.map(|number| Frame {
                        number,
                        image_count,
                    }),
                    recipe: None,
                    camera: r.get(12)?,
                };
                Ok((details, r.get(11)?))
            })
            .optional()?;
        let Some((mut details, recipe)) = found else {
            return Ok(None);
        };
        if let Some(text) = recipe {
            details.recipe = self.recipe(text);
            // Text that won't read is damaged, so the file is read again. A Cerno that knows more values
            // has a table of its own, as `details_8` would be.
            if details.recipe.is_none() {
                return Ok(None);
            }
        }
        Ok(Some(details))
    }

    /// The recipe kept as `text`, or None when it won't read.
    fn recipe(&mut self, text: String) -> Option<RecipeSettings> {
        if let Some(recipe) = self.recipes.get(&text) {
            return Some(recipe.clone());
        }
        let recipe = RecipeSettings::from_text(&text)?;
        self.recipes.insert(text, recipe.clone());
        Some(recipe)
    }

    /// Keeps the details of the file in `stamp`. `photo` is the path its photo's thumbnail has here.
    fn put_details(
        &mut self,
        stamp: &Stamp,
        photo: &[u8],
        details: &ShotDetails,
    ) -> rusqlite::Result<()> {
        self.db
            .prepare_cached(
                "INSERT OR REPLACE INTO details_7 (path, photo, size, modified, shutter, aperture,
                     iso, focal_length, lens, film_simulation, taken, focus_x, focus_y,
                     frame, image_count, recipe, camera)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                     ?17)",
            )?
            .execute(params![
                stamp.path,
                photo,
                stamp.size,
                stamp.modified,
                details.shutter,
                details.aperture,
                details.iso,
                details.focal_length,
                details.lens,
                details.film_simulation,
                details
                    .taken
                    .map(|at| at.duration_since(TAKEN_FROM).as_secs()),
                details.focus.map(|[x, _]| x),
                details.focus.map(|[_, y]| y),
                details.frame.map(|frame| frame.number),
                details.frame.and_then(|frame| frame.image_count),
                details.recipe.as_ref().map(RecipeSettings::to_text),
                details.camera,
            ])?;
        Ok(())
    }

    fn last_photos(&self) -> rusqlite::Result<HashMap<PathBuf, PathBuf>> {
        let mut select = self.db.prepare("SELECT folder, photo FROM last_photos")?;
        select
            .query_map([], |r| Ok((path(r.get(0)?), path(r.get(1)?))))?
            .collect()
    }

    fn set_last_photo(&mut self, folder: &[u8], photo: &[u8]) -> rusqlite::Result<()> {
        self.db
            .prepare_cached("INSERT OR REPLACE INTO last_photos (folder, photo) VALUES (?1, ?2)")?
            .execute(params![folder, photo])?;
        Ok(())
    }

    /// Prunes when the thumbnails take up more than `limit`.
    fn keep_to(&mut self, limit: u64) -> rusqlite::Result<()> {
        if self.total > limit {
            let target = u128::from(limit) * u128::from(PRUNE_TO_PERCENT) / 100;
            self.prune(u64::try_from(target).unwrap_or(u64::MAX))?;
        }
        Ok(())
    }

    /// Drops every thumbnail, the shot details and every folder's last photo, and gives the space back
    /// to the disk.
    fn empty(&mut self) -> rusqlite::Result<()> {
        // Views not written yet are of thumbnails that are going.
        self.views.clear();
        self.recipes.clear();
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute_batch(
            "DELETE FROM thumbs; DELETE FROM views; DELETE FROM details_7; DELETE FROM last_photos;",
        )?;
        tx.commit()?;
        log::debug!("The cache dropped everything it held");
        self.shrink()
    }

    /// Drops the photos viewed longest ago until the thumbnails take up at most `target` bytes,
    /// and gives the space back to the disk. Their shot details go too.
    fn prune(&mut self, target: u64) -> rusqlite::Result<()> {
        let target = i64::try_from(target).unwrap_or(i64::MAX);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        save_views(&tx, &self.views)?;
        let dropped = tx.execute(
            "DELETE FROM thumbs WHERE path IN (
                 SELECT path FROM (
                     SELECT t.path, SUM(t.bytes) OVER (
                         ORDER BY COALESCE(v.viewed, 0) DESC, t.rowid DESC
                     ) AS kept
                     FROM thumbs t LEFT JOIN views v ON v.path = t.path
                 )
                 WHERE kept > ?1
             )",
            [target],
        )?;
        tx.execute_batch(
            "DELETE FROM views WHERE path NOT IN (SELECT path FROM thumbs);
             DELETE FROM details_7 WHERE photo NOT IN (SELECT path FROM thumbs);",
        )?;
        tx.commit()?;
        self.views.clear();
        log::debug!(
            "The cache dropped {dropped} thumbnails viewed longest ago, to keep under {target} bytes"
        );
        self.shrink()
    }

    /// Counts the bytes again after thumbnails were dropped, and gives their space back to the
    /// disk.
    fn shrink(&mut self) -> rusqlite::Result<()> {
        self.recount()?;
        // Each freed page is a row of the pragma's result, so it runs until no rows are left.
        self.db
            .pragma_query(None, "incremental_vacuum", |_| Ok(()))?;
        // Moves the WAL into the database and empties it, so neither file keeps the space. A
        // reader in another Cerno can stop it; the next prune tries again.
        let _ = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
        Ok(())
    }

    /// Writes the views not written yet. They're dropped if the write fails, so a full or
    /// read-only disk doesn't keep them piling up.
    fn write_views(&mut self) -> rusqlite::Result<()> {
        // Even an empty write waits for another Cerno's.
        if self.views.is_empty() {
            return Ok(());
        }
        let views = std::mem::take(&mut self.views);
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        save_views(&tx, &views)?;
        tx.commit()
    }

    /// Counts the bytes again, since another Cerno may have changed them.
    fn recount(&mut self) -> rusqlite::Result<u64> {
        self.total = self.count()?;
        self.puts = 0;
        Ok(self.total)
    }

    /// The bytes the thumbnails take up, counted in the database.
    fn count(&self) -> rusqlite::Result<u64> {
        let total: i64 =
            self.db
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM thumbs", [], |r| {
                    r.get(0)
                })?;
        Ok(total.try_into().unwrap_or(0))
    }

    /// The time for a new view: now, or just after the last view if the clock says otherwise.
    fn view(&mut self) -> i64 {
        let now = nanos(SystemTime::now()) / 1000;
        self.last_view = now.max(self.last_view + 1);
        self.last_view
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        let _ = self.write_views();
    }
}

/// Saves views. A view never moves a photo's time back: another Cerno sharing the cache may
/// write a later view first.
fn save_views(tx: &rusqlite::Transaction, views: &[(Vec<u8>, i64)]) -> rusqlite::Result<()> {
    let mut save = tx.prepare_cached(
        "INSERT INTO views (path, viewed) VALUES (?1, ?2)
         ON CONFLICT (path) DO UPDATE SET viewed = MAX(viewed, excluded.viewed)",
    )?;
    for (path, viewed) in views {
        save.execute(params![path, viewed])?;
    }
    Ok(())
}

impl Stamp {
    /// The stamp of the photo's thumbnail: of the file it's made from, the photo's turn, and the RAF
    /// of a pair.
    fn of(photo: &Photo) -> io::Result<Stamp> {
        let raf = photo.raf().filter(|_| photo.jpg().is_some());
        let saved = raf.and_then(|raf| fs::metadata(raf).ok()?.modified().ok());
        Ok(Stamp {
            raf: Some(saved.map_or(0, nanos)),
            turned: shown_orientation(photo),
            ..Stamp::of_file(thumbnail_file(photo)?)?
        })
    }

    fn of_file(path: &Path) -> io::Result<Stamp> {
        let meta = fs::metadata(path)?;
        Ok(Stamp {
            path: key(path)?,
            size: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            modified: nanos(meta.modified()?),
            turned: None,
            raf: None,
        })
    }
}

/// Whether the photo has a JPEG with no orientation of its own, so its RAF's counts, or would if it
/// had one (`camera_orientation`).
fn goes_by_raf(photo: &Photo) -> bool {
    let own = |jpg| jpeg_header(jpg).is_ok_and(|header| header.orientation.is_some());
    photo.jpg().is_some_and(|jpg| !own(jpg))
}

/// The file the photo's thumbnail is made from: its JPEG, or its RAF if it has no JPEG, or
/// its view-only file.
fn thumbnail_file(photo: &Photo) -> io::Result<&Path> {
    (photo.key()).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the photo has no files"))
}

/// The key for a file or a folder: its full path, so a path relative to one folder never matches
/// the same path relative to another. Paths that are equal have the same key, such as one with a
/// slash at its end and one without.
fn key(path: &Path) -> io::Result<Vec<u8>> {
    Ok(std::path::absolute(path)?
        .components()
        .collect::<PathBuf>()
        .into_os_string()
        .into_encoded_bytes())
}

/// The path that `key` made these bytes from.
fn path(key: Vec<u8>) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStringExt;
        OsString::from_vec(key).into()
    }
    #[cfg(not(unix))]
    {
        String::from_utf8_lossy(&key).into_owned().into()
    }
}

/// The bytes a thumbnail's row takes up, near enough.
fn row_bytes(stamp: &Stamp, thumbnail: &Thumbnail) -> i64 {
    // The numbers in the row, and SQLite's own bookkeeping.
    const OVERHEAD: usize = 64;
    (thumbnail.jpeg.len() + stamp.path.len() + OVERHEAD)
        .try_into()
        .unwrap_or(i64::MAX)
}

/// Nanoseconds since 1970, negative before it.
fn nanos(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_nanos()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_nanos()).map_or(i64::MIN, |n| -n),
    }
}

/// Whether the error means the database file is damaged, or isn't a database.
fn damaged(e: &rusqlite::Error) -> bool {
    matches!(
        e.sqlite_error_code(),
        Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase)
    )
}

/// What tells one file from another on this computer: its disk and its number there.
type FileId = (u64, u64);

/// The id of the file at `path`. None when there is no file, or on a system without ids.
fn file_id(path: &Path) -> Option<FileId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        fs::metadata(path).map(|m| (m.dev(), m.ino())).ok()
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

/// Whether both paths lead to one file, such as through a link or in another letter case on a
/// disk that ignores case.
fn same_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        a == b || file_id(a).is_some_and(|a| file_id(b) == Some(a))
    }
    #[cfg(not(unix))]
    {
        let full = |path| fs::canonicalize(path).ok();
        a == b || full(a).is_some_and(|a| full(b) == Some(a))
    }
}

/// Removes the database and the files SQLite keeps beside it.
fn remove_database(path: &Path) -> io::Result<()> {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::remove_file(&name) {
            // A "folder" that is a file holds nothing either.
            Err(e)
                if !matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                return Err(e);
            }
            _ => {}
        }
    }
    Ok(())
}

fn io_error(e: rusqlite::Error) -> io::Error {
    io::Error::other(e)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::details::shot_details;
    use crate::details::tests::detailed_jpeg;
    use crate::file::tests::set_mode;
    use crate::folders::tests::vars;
    use crate::preview::tests::{camera_jpeg, jpeg_with_maker_notes, photo, raf_with, solid_jpeg};
    use crate::sidecar::tests::{is_root, names};
    use crate::thumb::Turn;

    fn open(folder: &Path) -> Cache {
        let cache = Cache::new(folder, DEFAULT_LIMIT);
        cache.open().unwrap();
        cache
    }

    /// Runs `f` on the open database.
    fn with<T>(cache: &Cache, f: impl FnOnce(&mut Inner) -> T) -> T {
        f(cache.lock().inner.as_mut().expect("the cache is open"))
    }

    fn rows(cache: &Cache) -> i64 {
        with(cache, |i| {
            i.db.query_row("SELECT COUNT(*) FROM thumbs", [], |r| r.get(0))
                .unwrap()
        })
    }

    fn size(path: &Path, suffix: &str) -> u64 {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        fs::metadata(name).map_or(0, |m| m.len())
    }

    #[test]
    fn the_cache_lives_in_the_systems_cache_folder() {
        let home = vars(&[("HOME", "/home/u")]);
        assert_eq!(
            folder_from(false, home),
            Some(PathBuf::from("/home/u/.cache/cerno"))
        );
        assert_eq!(
            folder_from(true, home),
            Some(PathBuf::from("/home/u/Library/Caches/cerno"))
        );
        let xdg = vars(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "/fast/cache")]);
        assert_eq!(
            folder_from(false, xdg),
            Some(PathBuf::from("/fast/cache/cerno"))
        );
        // A relative XDG path is ignored, and so is a relative home.
        let relative = vars(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "cache")]);
        assert_eq!(
            folder_from(false, relative),
            Some(PathBuf::from("/home/u/.cache/cerno"))
        );
        assert_eq!(folder_from(false, vars(&[("HOME", "u")])), None);
        // macOS has no XDG folders. On Linux, XDG is enough without a home, and an empty one
        // is ignored.
        assert_eq!(
            folder_from(true, xdg),
            Some(PathBuf::from("/home/u/Library/Caches/cerno"))
        );
        assert_eq!(
            folder_from(false, vars(&[("XDG_CACHE_HOME", "/fast/cache")])),
            Some(PathBuf::from("/fast/cache/cerno"))
        );
        assert_eq!(
            folder_from(false, vars(&[("HOME", "/home/u"), ("XDG_CACHE_HOME", "")])),
            Some(PathBuf::from("/home/u/.cache/cerno"))
        );
        assert_eq!(folder_from(true, vars(&[])), None);
    }

    #[test]
    fn a_thumbnail_is_made_once_and_then_read_from_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("cache"));
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        assert_eq!(cache.get(&p).unwrap(), None);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!((made.width, made.height), (64, 48));
        assert_eq!(cache.get(&p).unwrap(), Some(made.clone()));
        assert_eq!(cache.thumbnail(&p).unwrap(), made);
        assert_eq!(rows(&cache), 1);
    }

    #[test]
    fn a_file_that_changed_is_given_a_new_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let old = cache.thumbnail(&p).unwrap();

        // Another picture, the same size on disk, saved at another time.
        let jpg = p.jpg().unwrap();
        let other = solid_jpeg(64, 48, [0, 0, 200]);
        assert_eq!(other.len(), fs::read(jpg).unwrap().len());
        fs::write(jpg, &other).unwrap();
        fs::File::options()
            .write(true)
            .open(jpg)
            .unwrap()
            .set_modified(UNIX_EPOCH + Duration::from_secs(1_000_000))
            .unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
        let new = cache.thumbnail(&p).unwrap();
        assert_ne!(new, old);
        assert_eq!(rows(&cache), 1);
        // The old thumbnail's bytes no longer count.
        with(&cache, |i| assert_eq!(i.total, i.count().unwrap()));

        // A file that grew.
        fs::write(jpg, solid_jpeg(80, 60, [0, 200, 0])).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
    }

    #[test]
    fn a_turned_photo_is_given_a_new_thumbnail() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let old = cache.thumbnail(&p).unwrap();
        crate::turn_photo(&p, Turn::Left).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
        let turned = cache.thumbnail(&p).unwrap();
        assert_eq!((turned.width, turned.height), (48, 64));
        assert_eq!(cache.get(&p).unwrap(), Some(turned));
        // Turned further.
        crate::turn_photo(&p, Turn::Left).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
        assert_eq!(cache.thumbnail(&p).unwrap().width, 64);
        assert_eq!(rows(&cache), 1, "each takes the old one's place");

        // Another app takes the sidecar away.
        fs::remove_file(tmp.path().join("a.xmp")).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
        assert_eq!(cache.thumbnail(&p).unwrap(), old);
    }

    #[test]
    fn a_jpeg_that_goes_by_its_rafs_orientation_is_made_again_without_the_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let jpg = ("a.jpg", solid_jpeg(64, 48, [200, 0, 0]));
        let turned = camera_jpeg(&solid_jpeg(64, 48, [200, 0, 0]), Some(6), None, 0);
        let pair = photo(tmp.path(), &[jpg.clone(), ("a.raf", raf_with(&turned))]);
        assert_eq!(cache.thumbnail(&pair).unwrap().width, 48);
        assert!(cache.get(&pair).unwrap().is_some());
        // The RAF goes, and comes back later.
        fs::remove_file(pair.raf().unwrap()).unwrap();
        let alone = crate::pairing::pair([pair.jpg().unwrap().to_path_buf()]).remove(0);
        assert_eq!(cache.get(&alone).unwrap(), None);
        assert_eq!(cache.thumbnail(&alone).unwrap().width, 64);
        fs::write(pair.raf().unwrap(), raf_with(&turned)).unwrap();
        assert_eq!(cache.get(&pair).unwrap(), None);
        assert_eq!(cache.thumbnail(&pair).unwrap().width, 48);
        assert_eq!(rows(&cache), 1);
    }

    #[test]
    fn a_cache_from_before_the_turns_keeps_its_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let [p, turned] = ["a", "b"].map(|name| {
            let dir = tmp.path().join(name);
            fs::create_dir(&dir).unwrap();
            photo(&dir, &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))])
        });
        let made = {
            let cache = open(tmp.path());
            let made = cache.thumbnail(&p).unwrap();
            cache.thumbnail(&turned).unwrap();
            for column in ["turned", "raf"] {
                let old = format!("ALTER TABLE thumbs DROP COLUMN {column}");
                with(&cache, |i| i.db.execute(&old, [])).unwrap();
            }
            made
        };
        crate::turn_photo(&turned, Turn::Left).unwrap();
        let cache = open(tmp.path());
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        assert_eq!(cache.get(&turned).unwrap(), None);
        assert_eq!(cache.thumbnail(&turned).unwrap().width, 48);
        assert_eq!(rows(&cache), 2);
    }

    /// The paths and shutter speeds of the details kept.
    fn kept_details(cache: &Cache) -> Vec<(Vec<u8>, Option<f64>)> {
        with(cache, |i| {
            let mut select = i.db.prepare("SELECT path, shutter FROM details_7").unwrap();
            let rows = select.query_map([], |r| Ok((r.get(0)?, r.get(1)?)));
            rows.unwrap().map(Result::unwrap).collect()
        })
    }

    /// The camera's clock time is kept as seconds since 1970, as though it were UTC.
    #[test]
    fn the_capture_time_is_kept_as_seconds() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let cache = open(tmp.path());
        let read = cache.details(&p).unwrap();
        let taken = |i: &mut Inner| {
            i.db.query_row("SELECT taken FROM details_7", [], |r| r.get(0))
        };
        let kept: i64 = with(&cache, taken).unwrap();
        // 2026:12:20 13:25:48 in the EXIF.
        assert_eq!(kept, 1_797_773_148);
        assert_eq!(read.taken_text().as_deref(), Some("2026-12-20 13:25"));
        assert_eq!(cache.details(&p).unwrap(), read);
    }

    #[test]
    fn details_are_read_once_and_then_come_from_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let read = shot_details(&p).unwrap();
        assert!(read.lens.is_some() && read.taken.is_some() && read.focus.is_some());
        let cache = open(tmp.path());
        assert_eq!(cache.details(&p).unwrap(), read);
        assert_eq!(cache.details(&p).unwrap(), read);
        drop(cache);

        // Changed in the cache alone, to tell where they come from after reopening.
        let cache = open(tmp.path());
        with(&cache, |i| i.db.execute("UPDATE details_7 SET iso = 1", [])).unwrap();
        assert_eq!(cache.details(&p).unwrap().iso, Some(1));

        // A file that changed is read again, in the place of the old one.
        let mut longer = detailed_jpeg((1, 60));
        longer.push(0);
        fs::write(p.jpg().unwrap(), longer).unwrap();
        assert_eq!(cache.details(&p).unwrap(), shot_details(&p).unwrap());
        assert_eq!(kept_details(&cache).len(), 1);
    }

    #[test]
    fn a_photo_changed_without_a_trace_is_made_afresh_when_asked() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let cache = open(tmp.path());
        let red = cache.rgb(&p, 64).unwrap();
        cache.details(&p).unwrap();
        // Another one with the same size and time.
        let jpg = p.jpg().unwrap();
        let old = fs::metadata(jpg).unwrap();
        let mut other = detailed_jpeg((1, 60));
        let marker = other
            .windows(2)
            .position(|two| two == [0xFF, 0xDB])
            .unwrap();
        // Its first quantization table is all ones, which changes the colours.
        other[marker + 5..marker + 69].fill(1);
        assert_eq!(other.len() as u64, old.len());
        fs::write(jpg, other).unwrap();
        let file = fs::File::options().write(true).open(jpg).unwrap();
        file.set_modified(old.modified().unwrap()).unwrap();

        let shutter = |details: io::Result<ShotDetails>| details.unwrap().shutter;
        assert_eq!(shutter(cache.details(&p)), Some(1.0 / 250.0));
        assert_eq!(shutter(cache.details_afresh(&p)), Some(1.0 / 60.0));
        assert_eq!(shutter(cache.details(&p)), Some(1.0 / 60.0), "it's kept");
        assert_eq!(cache.rgb(&p, 64).unwrap().pixels, red.pixels);
        let afresh = cache.rgb_afresh(&p, 64).unwrap();
        assert_ne!(afresh.pixels, red.pixels);
        assert_eq!(cache.rgb(&p, 64).unwrap().pixels, afresh.pixels);

        // Then one that can't be read, again with the same size and time.
        fs::write(jpg, vec![0; old.len() as usize]).unwrap();
        let file = fs::File::options().write(true).open(jpg).unwrap();
        file.set_modified(old.modified().unwrap()).unwrap();
        assert!(cache.rgb_afresh(&p, 64).is_err());
        assert!(cache.rgb(&p, 64).is_err(), "the old one came back");
    }

    #[test]
    fn what_was_kept_of_a_photo_goes_even_when_its_file_is_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let cache = open(tmp.path());
        cache.rgb(&p, 64).unwrap();
        cache.details(&p).unwrap();
        // Another app replaces the file, which is gone for a moment.
        let (jpg, away) = (p.jpg().unwrap(), tmp.path().join("away"));
        fs::rename(jpg, &away).unwrap();
        assert!(cache.rgb_afresh(&p, 64).is_err());
        assert!(cache.details_afresh(&p).is_err());
        // It keeps its size and time.
        fs::rename(&away, jpg).unwrap();
        let stamp = Stamp::of_file(jpg).unwrap();
        let details = cache.with_db(|inner, _| inner.details(&stamp)).unwrap();
        assert!(details.is_none(), "the old details came back");
        assert!(cache.get(&p).unwrap().is_none(), "the old one came back");
    }

    #[cfg(unix)]
    #[test]
    fn details_that_cant_be_read_any_more_dont_come_back() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let cache = open(tmp.path());
        cache.details(&p).unwrap();
        // It keeps its size and time.
        fs::set_permissions(p.jpg().unwrap(), fs::Permissions::from_mode(0o000)).unwrap();
        assert!(cache.details(&p).is_ok(), "the cache can't tell");
        // Root can read any file.
        if is_root() {
            return;
        }
        assert!(cache.details_afresh(&p).is_err());
        assert!(cache.details(&p).is_err(), "the old ones came back");
    }

    #[test]
    fn a_recipe_comes_back_from_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let notes = crate::recipe::tests::notes(&[], &[]);
        let jpeg = jpeg_with_maker_notes(&solid_jpeg(64, 48, [200, 0, 0]), notes);
        let p = photo(tmp.path(), &[("a.jpg", jpeg)]);
        let cache = open(tmp.path());
        let read = cache.details(&p).unwrap();
        let recipe = read.recipe.as_ref().unwrap();
        assert!(recipe.to_string().contains("WB Auto R+1 B−2"));
        // Asked of the database alone, as below.
        let stamp = Stamp::of(&p).unwrap();
        let kept = with(&cache, |i| i.details(&stamp)).unwrap();
        assert_eq!(kept.as_ref(), Some(&read));
        // Text that won't read is read again from the file.
        let other = "UPDATE details_7 SET recipe = 'grain = \"huge\"'";
        with(&cache, |i| i.db.execute(other, [])).unwrap();
        assert_eq!(with(&cache, |i| i.details(&stamp)).unwrap(), None);
        assert_eq!(cache.details(&p).unwrap(), read);
    }

    #[test]
    fn a_photo_with_no_exif_is_read_once_too() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let cache = open(tmp.path());
        assert_eq!(cache.details(&p).unwrap(), ShotDetails::default());
        // Asked of the database alone, since a miss would read the file and look the same.
        let stamp = Stamp::of(&p).unwrap();
        let kept = with(&cache, |i| i.details(&stamp)).unwrap();
        assert_eq!(kept, Some(ShotDetails::default()));
    }

    #[test]
    fn details_from_the_raf_follow_the_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let raf = |shutter| crate::preview::tests::raf_with(&detailed_jpeg(shutter));
        let no_exif = solid_jpeg(64, 48, [200, 0, 0]);
        let p = photo(
            tmp.path(),
            &[("a.jpg", no_exif), ("a.raf", b"half".to_vec())],
        );
        assert_eq!(cache.details(&p).unwrap(), ShotDetails::default());
        // The rest of the RAF arrives, as when a card is still being copied.
        fs::write(p.raf().unwrap(), raf((1, 60))).unwrap();
        assert_eq!(cache.details(&p).unwrap().shutter, Some(1.0 / 60.0));
        // They come from the RAF when the JPEG is gone too.
        fs::remove_file(p.jpg().unwrap()).unwrap();
        assert_eq!(cache.details(&p).unwrap().shutter, Some(1.0 / 60.0));
    }

    #[test]
    fn details_go_with_their_thumbnail_and_when_the_cache_is_emptied() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("cache"));
        let photos = photos(tmp.path(), 3);
        for p in &photos {
            cache.details(p).unwrap();
            cache.thumbnail(p).unwrap();
        }
        // Room for one, the last viewed.
        let one = with(&cache, |i| i.total) / 3;
        cache.set_limit(one + one / 2).unwrap();
        assert_eq!(rows(&cache), 1);
        let kept = kept_details(&cache);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].0, key(photos[2].jpg().unwrap()).unwrap());
        cache.empty().unwrap();
        assert!(kept_details(&cache).is_empty());
    }

    #[test]
    fn the_details_of_a_pairs_raf_stay_while_its_jpegs_thumbnail_does() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("cache"));
        let raf = crate::preview::tests::raf_with(&detailed_jpeg((1, 60)));
        let no_exif = solid_jpeg(64, 48, [200, 0, 0]);
        let p = photo(tmp.path(), &[("a.jpg", no_exif), ("a.raf", raf)]);
        cache.thumbnail(&p).unwrap();
        cache.details(&p).unwrap();
        let limit = with(&cache, |i| i.total);
        with(&cache, |i| i.prune(limit)).unwrap();
        // One row for each file.
        assert_eq!(kept_details(&cache).len(), 2);
        with(&cache, |i| i.prune(0)).unwrap();
        assert!(kept_details(&cache).is_empty());
    }

    #[test]
    fn a_cache_with_older_details_keeps_its_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", detailed_jpeg((1, 250)))]);
        let made = {
            let cache = open(tmp.path());
            let made = cache.thumbnail(&p).unwrap();
            // As the Cernos before kept them, without all that's kept now.
            let old = "DROP TABLE details_7;
                 CREATE TABLE details (path BLOB PRIMARY KEY);
                 CREATE TABLE details_2 (path BLOB PRIMARY KEY);
                 CREATE TABLE details_3 (path BLOB PRIMARY KEY);
                 CREATE TABLE details_4 (path BLOB PRIMARY KEY);
                 CREATE TABLE details_5 (path BLOB PRIMARY KEY);
                 CREATE TABLE details_6 (path BLOB PRIMARY KEY);";
            with(&cache, |i| i.db.execute_batch(old)).unwrap();
            made
        };
        let cache = open(tmp.path());
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        cache.details(&p).unwrap();
        assert_eq!(kept_details(&cache).len(), 1);
        for old in [
            "details",
            "details_2",
            "details_3",
            "details_4",
            "details_5",
            "details_6",
        ] {
            let select = format!("SELECT * FROM {old}");
            let gone = with(&cache, |i| i.db.prepare(&select).is_err());
            assert!(gone, "{old} stayed");
        }
    }

    #[test]
    fn a_photo_with_only_a_raf_is_kept_by_its_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let raf = crate::preview::tests::raf_with(&solid_jpeg(96, 64, [0, 0, 200]));
        let p = photo(tmp.path(), &[("a.raf", raf)]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn the_photos_viewed_longest_ago_are_dropped_first() {
        let tmp = tempfile::tempdir().unwrap();
        let jpeg = solid_jpeg(64, 48, [200, 0, 0]);
        let photos: Vec<Photo> = (0..4)
            .map(|i| {
                let dir = tmp.path().join(i.to_string());
                fs::create_dir(&dir).unwrap();
                photo(&dir, &[("a.jpg", jpeg.clone())])
            })
            .collect();

        // Room for three and a half thumbnails. The fourth goes over, and the cache drops one to get
        // under 90% of its limit.
        let one = {
            let cache = open(&tmp.path().join("measure"));
            cache.thumbnail(&photos[0]).unwrap();
            with(&cache, |i| i.total)
        };
        let cache = Cache::new(tmp.path(), one * 3 + one / 2);
        for p in &photos[..3] {
            cache.thumbnail(p).unwrap();
        }
        // Viewing the first makes the second the one viewed longest ago.
        assert!(cache.get(&photos[0]).unwrap().is_some());
        cache.thumbnail(&photos[3]).unwrap();

        let kept: Vec<bool> = photos
            .iter()
            .map(|p| cache.get(p).unwrap().is_some())
            .collect();
        assert_eq!(kept, [true, false, true, true]);
        assert_eq!(with(&cache, |i| i.total), one * 3);
    }

    #[test]
    fn thumbnails_are_still_there_after_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let (made, total, last_view) = {
            let cache = open(tmp.path());
            let made = cache.thumbnail(&p).unwrap();
            cache.get(&p).unwrap();
            with(&cache, |i| i.write_views().unwrap());
            (
                made,
                with(&cache, |i| i.total),
                with(&cache, |i| i.last_view),
            )
        };
        let cache = open(tmp.path());
        // The views go on from where they were, so the old ones still count as older.
        assert_eq!(with(&cache, |i| (i.total, i.last_view)), (total, last_view));
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn a_file_that_isnt_a_database_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        fs::write(&path, vec![0x5a; 8192]).unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(open(tmp.path()).get(&p).unwrap(), Some(made));
    }

    /// Damages the database at `path`, which `cache` has open.
    fn damage(cache: &Cache, path: &Path) {
        with(cache, |i| {
            i.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
        })
        .unwrap();
        // Scribble over everything after the database's first page.
        let mut bytes = fs::read(path).unwrap();
        assert!(bytes.len() > 4096);
        bytes[4096..].fill(0x5a);
        fs::write(path, bytes).unwrap();
        // A fresh connection, so nothing comes from SQLite's memory of the pages: as in a Cerno
        // that has been running while something else damaged the file.
        with(cache, |i| i.db = Connection::open(path).unwrap());
    }

    #[test]
    fn a_database_damaged_while_open_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        cache.thumbnail(&p).unwrap();
        damage(&cache, &path);

        // The first look fails and throws the database away. The thumbnail is made again.
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        assert_eq!(rows(&cache), 1);
    }

    #[test]
    fn a_database_from_another_version_is_emptied() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE thumbs (path TEXT PRIMARY KEY, picture BLOB);
                 INSERT INTO thumbs VALUES ('a', x'00');
                 CREATE TABLE details_7 (path TEXT PRIMARY KEY);
                 CREATE TABLE last_photos (name TEXT);
                 INSERT INTO last_photos VALUES ('a');
                 PRAGMA user_version = 99;",
            )
            .unwrap();
        }
        let cache = open(tmp.path());
        assert_eq!(rows(&cache), 0);
        assert!(cache.last_photos().unwrap().is_empty());
        // The old file didn't give space back. The new layout does.
        let vacuum: i64 = with(&cache, |i| {
            i.db.pragma_query_value(None, "auto_vacuum", |r| r.get(0))
                .unwrap()
        });
        assert_eq!(vacuum, 2);
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        cache.details(&p).unwrap();
        assert_eq!(kept_details(&cache).len(), 1);
    }

    fn set_last_photo(cache: &Cache, folder: &str, photo: &str) {
        cache
            .set_last_photo(Path::new(folder), Path::new(photo))
            .unwrap();
    }

    fn last_photo(cache: &Cache, folder: &str) -> Option<PathBuf> {
        cache.last_photos().unwrap().remove(Path::new(folder))
    }

    #[test]
    fn the_last_photo_viewed_in_each_folder_is_there_after_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        {
            let cache = open(tmp.path());
            assert!(cache.last_photos().unwrap().is_empty());
            set_last_photo(&cache, "/s", "/s/a.jpg");
            set_last_photo(&cache, "/s/x", "/s/x/b.raf");
            set_last_photo(&cache, "/s", "/s/c.jpg");
        }
        let cache = open(tmp.path());
        assert_eq!(last_photo(&cache, "/s"), Some("/s/c.jpg".into()));
        assert_eq!(last_photo(&cache, "/s/x"), Some("/s/x/b.raf".into()));
        assert_eq!(last_photo(&cache, "/other"), None);
    }

    #[test]
    fn a_folder_with_a_slash_at_its_end_is_the_same_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        set_last_photo(&cache, "/s/", "/s/a.jpg");
        set_last_photo(&cache, "/s", "/s/b.jpg");
        assert_eq!(last_photo(&cache, "/s"), Some("/s/b.jpg".into()));
        assert_eq!(last_photo(&cache, "/s/"), Some("/s/b.jpg".into()));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_last_photo_whose_path_isnt_utf8_is_kept() {
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let folder = Path::new(std::ffi::OsStr::from_bytes(b"/caf\xe9"));
        let photo = folder.join("a.jpg");
        cache.set_last_photo(folder, &photo).unwrap();
        assert_eq!(cache.last_photos().unwrap().get(folder), Some(&photo));
    }

    #[test]
    fn a_cache_from_before_last_photos_keeps_its_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = {
            let cache = open(tmp.path());
            let made = cache.thumbnail(&p).unwrap();
            with(&cache, |i| i.db.execute_batch("DROP TABLE last_photos;")).unwrap();
            made
        };
        let cache = open(tmp.path());
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        set_last_photo(&cache, "/s", "/s/a.jpg");
        assert_eq!(last_photo(&cache, "/s"), Some("/s/a.jpg".into()));
    }

    #[test]
    fn emptying_or_moving_the_cache_forgets_the_last_photos_and_pruning_doesnt() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("old"));
        cache.thumbnail(&photos(tmp.path(), 1)[0]).unwrap();
        set_last_photo(&cache, "/s", "/s/a.jpg");
        cache.set_limit(0).unwrap();
        assert_eq!(rows(&cache), 0);
        assert_eq!(last_photo(&cache, "/s"), Some("/s/a.jpg".into()));
        cache.empty().unwrap();
        assert_eq!(last_photo(&cache, "/s"), None);
        set_last_photo(&cache, "/s", "/s/a.jpg");
        cache.forget_last_photos().unwrap();
        assert_eq!(last_photo(&cache, "/s"), None);
        set_last_photo(&cache, "/s", "/s/a.jpg");
        cache.move_to(&tmp.path().join("new")).unwrap();
        assert_eq!(last_photo(&cache, "/s"), None);
    }

    #[test]
    fn a_photo_that_is_gone_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        fs::remove_file(p.jpg().unwrap()).unwrap();
        assert_eq!(
            cache.thumbnail(&p).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_that_isnt_utf8_is_kept() {
        use std::os::unix::ffi::OsStrExt;

        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(std::ffi::OsStr::from_bytes(b"caf\xe9"));
        fs::create_dir(&dir).unwrap();
        let cache = open(tmp.path());
        let p = photo(&dir, &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn the_cache_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Cache>();

        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let photos = photos(tmp.path(), 8);
        std::thread::scope(|s| {
            for p in &photos {
                s.spawn(|| cache.thumbnail(p).unwrap());
            }
        });
        assert_eq!(rows(&cache), 8);
    }

    #[test]
    fn a_thumbnail_in_the_cache_is_not_made_again() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        cache.thumbnail(&p).unwrap();
        // Something no thumbnail could be, so it can only come from the cache.
        with(&cache, |i| {
            i.db.execute("UPDATE thumbs SET jpeg = x'0102'", [])
        })
        .unwrap();
        assert_eq!(cache.thumbnail(&p).unwrap().jpeg, [1, 2]);
    }

    #[test]
    fn a_cached_thumbnail_that_wont_decode_is_made_again() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        with(&cache, |i| {
            i.db.execute("UPDATE thumbs SET jpeg = x'0102'", [])
        })
        .unwrap();
        let rgb = cache.rgb(&p, 32).unwrap();
        assert_eq!((rgb.width, rgb.height), (32, 24));
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn a_pair_is_kept_by_its_jpeg() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let raf = crate::preview::tests::raf_with(&solid_jpeg(96, 64, [0, 0, 200]));
        // With an orientation, as every JPEG from a camera has.
        let jpg = camera_jpeg(&solid_jpeg(64, 48, [200, 0, 0]), Some(1), None, 0);
        let p = photo(tmp.path(), &[("a.raf", raf.clone()), ("a.jpg", jpg)]);
        cache.thumbnail(&p).unwrap();
        // A changed RAF leaves the thumbnail as it was. A changed JPEG doesn't.
        fs::write(p.raf().unwrap(), [raf.as_slice(), &[0]].concat()).unwrap();
        assert!(cache.get(&p).unwrap().is_some());
        fs::write(p.jpg().unwrap(), solid_jpeg(80, 60, [0, 200, 0])).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
    }

    #[test]
    fn pruning_gives_the_space_back_to_the_disk() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let cache = open(tmp.path());
        for p in photos(tmp.path(), 200) {
            cache.thumbnail(&p).unwrap();
        }
        with(&cache, |i| {
            i.db.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .unwrap()
        });
        let before = size(&path, "");
        with(&cache, |i| i.prune(0)).unwrap();
        assert_eq!(rows(&cache), 0);
        assert!(
            size(&path, "") < before / 4,
            "{} of {before}",
            size(&path, "")
        );
        assert_eq!(size(&path, "-wal"), 0);
    }

    #[test]
    fn reading_thumbnails_keeps_the_wal_small() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(400, 300, [200, 0, 0]))]);
        cache.thumbnail(&p).unwrap();
        for _ in 0..5000 {
            assert!(cache.get(&p).unwrap().is_some());
        }
        // SQLite moves the WAL into the database at about 4 MB.
        assert!(size(&path, "-wal") < 4_300_000, "{}", size(&path, "-wal"));
    }

    #[test]
    fn a_read_only_cache_still_gives_its_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        // Every write fails now, as on a full or read-only disk, so the views can't be written.
        with(&cache, |i| i.db.pragma_update(None, "query_only", true)).unwrap();
        for _ in 0..VIEWS_PER_WRITE * 3 {
            assert_eq!(cache.get(&p).unwrap(), Some(made.clone()));
        }
        // The views that couldn't be written are dropped, not kept to try again on each read.
        assert!(with(&cache, |i| i.views.len()) < VIEWS_PER_WRITE);
    }

    #[test]
    fn an_older_view_written_late_doesnt_move_a_photo_back() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let viewed = with(&cache, |i| {
            let tx = i.db.transaction().unwrap();
            save_views(&tx, &[(b"a".to_vec(), 300), (b"a".to_vec(), 100)]).unwrap();
            let viewed: i64 = tx
                .query_row("SELECT viewed FROM views WHERE path = x'61'", [], |r| {
                    r.get(0)
                })
                .unwrap();
            viewed
        });
        assert_eq!(viewed, 300);
    }

    #[test]
    fn a_relative_path_is_kept_by_its_full_path() {
        let full = std::env::current_dir().unwrap().join("a.jpg");
        assert_eq!(
            key(Path::new("a.jpg")).unwrap(),
            full.as_os_str().as_encoded_bytes()
        );
    }

    #[test]
    fn two_cernos_can_share_a_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path();
        let photos = photos(tmp.path(), 16);
        std::thread::scope(|s| {
            for half in photos.chunks(8) {
                s.spawn(move || {
                    let cache = open(folder);
                    for p in half {
                        cache.thumbnail(p).unwrap();
                    }
                });
            }
        });
        assert_eq!(rows(&open(tmp.path())), 16);
    }

    #[test]
    fn a_folder_that_isnt_a_full_path_is_refused() {
        let cache = Cache::new(Path::new("cache"), DEFAULT_LIMIT);
        let err = cache.open().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(!Path::new("cache").exists());
    }

    #[test]
    fn a_folder_that_cant_be_used_still_gives_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        // A file has the folder's name.
        let folder = tmp.path().join("cache");
        fs::write(&folder, "").unwrap();
        let cache = Cache::new(&folder, DEFAULT_LIMIT);
        let err = cache.open().unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(err.to_string(), "it's a file, not a folder");
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        assert_eq!(cache.thumbnail(&p).unwrap().width, 64);
        // Once the folder can be used, it opens on the first call after the wait.
        fs::remove_file(&folder).unwrap();
        cache.thumbnail(&p).unwrap();
        assert!(!folder.exists());
        cache.lock().failed = Instant::now().checked_sub(RETRY_AFTER);
        cache.thumbnail(&p).unwrap();
        assert_eq!(rows(&cache), 1);
    }

    /// `n` photos in folders of their own under `root`.
    fn photos(root: &Path, n: u8) -> Vec<Photo> {
        (0..n)
            .map(|i| {
                let dir = root.join(format!("shoot {i}"));
                fs::create_dir(&dir).unwrap();
                photo(&dir, &[("a.jpg", solid_jpeg(400, 300, [i, 0, 0]))])
            })
            .collect()
    }

    /// Loads the thumbnails of `photos` over and over while `f` runs on another thread.
    fn while_loading(cache: &Cache, photos: &[Photo], f: impl FnOnce() + Send) {
        std::thread::scope(|s| {
            let work = s.spawn(f);
            while !work.is_finished() {
                for p in photos {
                    assert_eq!(cache.thumbnail(p).unwrap().width, 400);
                    // `thumbnail` gives a picture even when the cache fails. This doesn't.
                    cache.get(p).unwrap();
                }
            }
        });
    }

    #[test]
    fn emptying_drops_every_thumbnail_and_gives_the_space_back() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let cache = open(tmp.path());
        let photos = photos(tmp.path(), 100);
        for p in &photos {
            cache.thumbnail(p).unwrap();
        }
        assert!(cache.size().unwrap() > 0);
        cache.empty().unwrap();
        assert_eq!(cache.size().unwrap(), 0);
        assert_eq!(rows(&cache), 0);
        assert!(size(&path, "") < 65_536, "{}", size(&path, ""));
        assert_eq!(size(&path, "-wal"), 0);
        // Thumbnails are kept again from here on.
        cache.thumbnail(&photos[0]).unwrap();
        assert_eq!(rows(&cache), 1);
        assert!(cache.size().unwrap() > 0);
    }

    #[test]
    fn emptying_while_thumbnails_load_causes_no_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        while_loading(&cache, &photos(tmp.path(), 8), || {
            for _ in 0..20 {
                cache.empty().unwrap();
            }
        });
    }

    #[test]
    fn emptying_a_damaged_cache_makes_it_again() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        cache.thumbnail(&photos(tmp.path(), 1)[0]).unwrap();
        damage(&cache, &tmp.path().join(FILE_NAME));
        cache.empty().unwrap();
        assert_eq!(cache.size().unwrap(), 0);
    }

    #[test]
    fn a_smaller_limit_drops_thumbnails_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let photos = photos(tmp.path(), 4);
        for p in &photos {
            cache.thumbnail(p).unwrap();
        }
        let all = cache.size().unwrap();
        cache.set_limit(all).unwrap();
        assert_eq!(rows(&cache), 4);
        cache.set_limit(all / 2).unwrap();
        assert_eq!(rows(&cache), 1);
        assert!(cache.get(&photos[3]).unwrap().is_some());
        // The new limit holds for the thumbnails after it too.
        cache.thumbnail(&photos[0]).unwrap();
        cache.thumbnail(&photos[1]).unwrap();
        assert!(cache.size().unwrap() <= all / 2);
    }

    #[test]
    fn a_moved_cache_starts_afresh_and_deletes_only_its_own_files() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("a").join("new"));
        let photos = photos(tmp.path(), 2);
        // A cache left in the new folder from an earlier time.
        open(&new).thumbnail(&photos[1]).unwrap();
        let cache = open(&old);
        cache.thumbnail(&photos[0]).unwrap();
        for folder in [&old, &new] {
            fs::write(folder.join("Thumbs.db"), "Windows").unwrap();
        }

        assert_eq!(cache.folder(), old);
        assert_eq!(cache.move_to(&new).unwrap(), None);
        assert_eq!(cache.folder(), new);
        assert_eq!(cache.size().unwrap(), 0);
        assert_eq!(names(&old), ["Thumbs.db"]);
        assert_eq!(fs::read(new.join("Thumbs.db")).unwrap(), b"Windows");

        // Thumbnails are kept in the new folder.
        let made = cache.thumbnail(&photos[0]).unwrap();
        drop(cache);
        assert_eq!(open(&new).get(&photos[0]).unwrap(), Some(made));
        assert_eq!(names(&old), ["Thumbs.db"]);
    }

    #[test]
    fn a_folder_that_cant_be_used_leaves_the_cache_where_it_was() {
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        let cache = open(&old);
        let photos = photos(tmp.path(), 1);
        let made = cache.thumbnail(&photos[0]).unwrap();
        let file = tmp.path().join("file");
        fs::write(&file, "").unwrap();
        for folder in [file.as_path(), Path::new("relative")] {
            assert!(cache.move_to(folder).is_err());
            assert_eq!(cache.get(&photos[0]).unwrap(), Some(made.clone()));
        }
        assert!(old.join(FILE_NAME).exists());
    }

    #[test]
    fn a_move_called_off_keeps_the_thumbnails_and_leaves_no_new_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        let cache = open(&old);
        let photos = photos(tmp.path(), 1);
        let made = cache.thumbnail(&photos[0]).unwrap();
        // The folder it's in is asked about too.
        for folder in [&new, &old] {
            let mut asked = false;
            let left = cache.move_to_when(folder, || {
                asked = true;
                false
            });
            assert_eq!(left.unwrap(), None);
            assert!(asked);
            assert_eq!(cache.get(&photos[0]).unwrap(), Some(made.clone()));
        }
        assert_eq!(names(&new), [""; 0]);
    }

    #[test]
    fn a_move_to_the_same_folder_keeps_the_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        let cache = open(&folder);
        let photos = photos(tmp.path(), 1);
        let made = cache.thumbnail(&photos[0]).unwrap();
        let mut ways = vec![folder.clone(), folder.join("..").join("cache")];
        #[cfg(unix)]
        {
            let link = tmp.path().join("link");
            std::os::unix::fs::symlink(&folder, &link).unwrap();
            ways.push(link);
        }
        for way in ways {
            assert_eq!(cache.move_to(&way).unwrap(), None);
            assert_eq!(cache.get(&photos[0]).unwrap(), Some(made.clone()));
        }
        assert!(folder.join(FILE_NAME).exists());
    }

    #[cfg(unix)]
    #[test]
    fn an_old_cache_that_cant_be_deleted_is_named() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let old = tmp.path().join("old");
        let cache = open(&old);
        fs::set_permissions(&old, fs::Permissions::from_mode(0o555)).unwrap();
        let left = cache.move_to(&tmp.path().join("new"));
        fs::set_permissions(&old, fs::Permissions::from_mode(0o755)).unwrap();
        // Root can delete anywhere.
        if is_root() {
            return;
        }
        assert_eq!(left.unwrap(), Some(old.join(FILE_NAME)));
        assert_eq!(cache.size().unwrap(), 0);
    }

    #[test]
    fn moving_while_thumbnails_load_causes_no_errors() {
        let tmp = tempfile::tempdir().unwrap();
        let folders = [tmp.path().join("one"), tmp.path().join("two")];
        let cache = open(&folders[0]);
        while_loading(&cache, &photos(tmp.path(), 8), || {
            for _ in 0..10 {
                for folder in folders.iter().rev() {
                    assert_eq!(cache.move_to(folder).unwrap(), None);
                }
            }
        });
        assert_eq!(names(&folders[1]), [""; 0]);
    }

    #[test]
    fn emptying_and_moving_the_cache_keep_every_mark() {
        use crate::{Mark, read_mark, write_mark};
        let tmp = tempfile::tempdir().unwrap();
        let photos = photos(tmp.path(), 1);
        // The cache is in the photo's own folder, beside its sidecar.
        let cache = open(photos[0].jpg().unwrap().parent().unwrap());
        cache.thumbnail(&photos[0]).unwrap();
        write_mark(&photos[0], Some(&Mark::Delete)).unwrap();
        cache.empty().unwrap();
        cache.move_to(&tmp.path().join("new")).unwrap();
        assert_eq!(read_mark(&photos[0]).unwrap(), Some(Mark::Delete));
    }

    #[test]
    fn a_move_to_the_same_folder_never_replaces_a_damaged_cache_in_use() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let cache = open(tmp.path());
        let photos = photos(tmp.path(), 1);
        fs::write(&path, vec![0x5a; 8192]).unwrap();
        assert_eq!(cache.move_to(tmp.path()).unwrap(), None);
        // The damage is still there to be found, and the next use that meets it repairs it.
        assert_eq!(fs::read(&path).unwrap(), vec![0x5a; 8192]);
        with(&cache, |i| i.db = Connection::open(&path).unwrap());
        let made = cache.thumbnail(&photos[0]).unwrap();
        drop(cache);
        assert_eq!(open(tmp.path()).get(&photos[0]).unwrap(), Some(made));
    }

    #[test]
    fn a_damaged_cache_in_the_new_folder_is_made_again() {
        let tmp = tempfile::tempdir().unwrap();
        let new = tmp.path().join("new");
        let path = new.join(FILE_NAME);
        let photos = photos(tmp.path(), 3);
        let page: i64 = {
            let left = open(&new);
            for p in &photos {
                left.thumbnail(p).unwrap();
            }
            with(&left, |i| {
                i.db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
                    .unwrap();
                i.db.query_row(
                    "SELECT rootpage FROM sqlite_master
                     WHERE tbl_name = 'thumbs' AND type = 'index'",
                    [],
                    |r| r.get(0),
                )
                .unwrap()
            })
        };
        // The index of the paths, which opening the database doesn't read.
        let start = (usize::try_from(page).unwrap() - 1) * 4096;
        let mut bytes = fs::read(&path).unwrap();
        bytes[start..start + 4096].fill(0x5a);
        fs::write(&path, bytes).unwrap();
        Inner::open(&path).expect("the damage doesn't show yet");

        let cache = open(&tmp.path().join("old"));
        assert_eq!(cache.move_to(&new).unwrap(), None);
        cache.thumbnail(&photos[0]).unwrap();
        assert_eq!(rows(&cache), 1);
    }

    #[test]
    fn a_move_to_the_same_folder_opens_a_cache_that_failed() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        fs::write(&folder, "").unwrap();
        let cache = Cache::new(&folder, DEFAULT_LIMIT);
        assert!(cache.open().is_err());
        fs::remove_file(&folder).unwrap();
        // Thumbnails kept there from before are still good.
        let photos = photos(tmp.path(), 1);
        let made = open(&folder).thumbnail(&photos[0]).unwrap();
        assert_eq!(cache.move_to(&folder).unwrap(), None);
        assert_eq!(cache.get(&photos[0]).unwrap(), Some(made));
    }

    #[test]
    fn a_move_away_from_a_folder_never_used_deletes_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let photos = photos(tmp.path(), 1);
        // Relative to the folder the tests run in, and so never opened.
        let relative = tempfile::tempdir_in(".").unwrap();
        let folder = Path::new(relative.path().file_name().unwrap());
        fs::write(folder.join(FILE_NAME), "someone else's").unwrap();
        let cache = Cache::new(folder, DEFAULT_LIMIT);
        assert_eq!(cache.move_to(&tmp.path().join("new")).unwrap(), None);
        assert_eq!(fs::read(folder.join(FILE_NAME)).unwrap(), b"someone else's");

        // The full path of the relative folder can be moved to.
        let cache = Cache::new(folder, DEFAULT_LIMIT);
        let full = fs::canonicalize(folder).unwrap();
        assert_eq!(cache.move_to(&full).unwrap(), None);
        cache.thumbnail(&photos[0]).unwrap();
        assert_eq!(rows(&cache), 1);

        // A "folder" that is a file holds no cache to leave behind.
        let file = tmp.path().join("file");
        fs::write(&file, "").unwrap();
        let cache = Cache::new(&file, DEFAULT_LIMIT);
        assert_eq!(cache.move_to(&tmp.path().join("newer")).unwrap(), None);
    }

    #[test]
    fn a_failed_open_says_why_while_thumbnails_load() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cache");
        fs::write(&folder, "").unwrap();
        let cache = Cache::new(&folder, DEFAULT_LIMIT);
        let why = cache.open().unwrap_err().to_string();
        let photos = photos(tmp.path(), 1);
        std::thread::scope(|s| {
            let asks = s.spawn(|| {
                for _ in 0..2000 {
                    assert_eq!(cache.size().unwrap_err().to_string(), why);
                }
            });
            while !asks.is_finished() {
                assert!(cache.get(&photos[0]).is_err());
            }
        });
    }

    #[test]
    fn two_cernos_can_make_a_damaged_cache_again_at_once() {
        let tmp = tempfile::tempdir().unwrap();
        for i in 0..100 {
            let folder = tmp.path().join(i.to_string());
            fs::create_dir(&folder).unwrap();
            fs::write(folder.join(FILE_NAME), vec![0x5a; 8192]).unwrap();
            std::thread::scope(|s| {
                for _ in 0..2 {
                    s.spawn(|| open(&folder));
                }
            });
        }
    }

    #[test]
    fn nothing_is_removed_while_another_cerno_has_its_turn() {
        let tmp = tempfile::tempdir().unwrap();
        let photos = photos(tmp.path(), 1);
        let [unopened, damaged, moved] =
            ["unopened", "damaged", "moved"].map(|name| tmp.path().join(name));
        fs::create_dir(&unopened).unwrap();
        fs::write(unopened.join(FILE_NAME), vec![0x5a; 8192]).unwrap();
        let damaged_cache = open(&damaged);
        damaged_cache.thumbnail(&photos[0]).unwrap();
        damage(&damaged_cache, &damaged.join(FILE_NAME));
        let moved_cache = open(&moved);

        let files = [&unopened, &damaged, &moved].map(|folder| folder.join(FILE_NAME));
        let ids = files.each_ref().map(|file| file_id(file));
        let turns = files.each_ref().map(|file| take_turn(file).unwrap());
        assert!(turns.iter().all(Option::is_some));
        // Each waits as long as a write would, so they wait together.
        std::thread::scope(|s| {
            s.spawn(|| {
                let cache = Cache::new(&unopened, DEFAULT_LIMIT);
                assert!(cache.open().is_err());
            });
            s.spawn(|| {
                assert!(damaged_cache.get(&photos[0]).is_err());
                // The next thumbnail doesn't wait again.
                let start = Instant::now();
                assert!(damaged_cache.get(&photos[0]).is_err());
                assert!(start.elapsed() < BUSY_WAIT / 2);
            });
            s.spawn(|| {
                let left = moved_cache.move_to(&tmp.path().join("new")).unwrap();
                assert_eq!(left.as_ref(), Some(&files[2]));
            });
        });
        assert_eq!(files.each_ref().map(|file| file_id(file)), ids);

        drop(turns);
        assert_eq!(rows(&open(&unopened)), 0);
        damaged_cache.open().unwrap();
    }

    #[test]
    fn a_folder_that_is_a_file_isnt_locked() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("file");
        fs::write(&file, "someone else's").unwrap();
        assert!(take_turn(&file.join(FILE_NAME)).unwrap().is_none());
    }

    #[test]
    fn two_cernos_that_meet_damage_share_the_new_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        let photos = photos(tmp.path(), 2);
        let (cache, other) = (open(tmp.path()), open(tmp.path()));
        cache.thumbnail(&photos[0]).unwrap();
        damage(&cache, &path);
        // The other one has the damaged file open too, with nothing in memory but its first page.
        with(&other, |i| {
            i.db = Connection::open(&path).unwrap();
            i.db.pragma_query_value(None, "user_version", |r| r.get::<_, i64>(0))
                .unwrap();
        });

        let made = cache.thumbnail(&photos[0]).unwrap();
        assert_eq!(other.get(&photos[0]).unwrap(), Some(made));
        let made = cache.thumbnail(&photos[1]).unwrap();
        assert_eq!(other.get(&photos[1]).unwrap(), Some(made));
    }

    #[test]
    fn closing_an_unused_cache_doesnt_wait_for_another_cerno() {
        let tmp = tempfile::tempdir().unwrap();
        let (one, other) = (open(tmp.path()), open(tmp.path()));
        with(&other, |i| {
            let _writing =
                i.db.transaction_with_behavior(TransactionBehavior::Immediate)
                    .unwrap();
            let start = Instant::now();
            drop(one);
            assert!(start.elapsed() < BUSY_WAIT / 2);
        });
    }

    #[test]
    fn a_move_leaves_another_cerno_working_and_the_old_folder_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let (old, new) = (tmp.path().join("old"), tmp.path().join("new"));
        let photos = photos(tmp.path(), 4);
        let (cache, other) = (open(&old), open(&old));
        other.thumbnail(&photos[0]).unwrap();
        assert_eq!(cache.move_to(&new).unwrap(), None);

        // What the other one had is still there for it, and it goes on keeping new ones.
        assert!(other.get(&photos[0]).unwrap().is_some());
        other.thumbnail(&photos[1]).unwrap();
        assert!(other.get(&photos[1]).unwrap().is_some());
        assert_eq!(names(&old), [""; 0]);

        // Closing it touches nothing, even with a cache in the old folder again.
        assert_eq!(cache.move_to(&old).unwrap(), None);
        let made = cache.thumbnail(&photos[2]).unwrap();
        drop(other);
        assert_eq!(cache.get(&photos[2]).unwrap(), Some(made.clone()));
        cache.thumbnail(&photos[3]).unwrap();
        drop(cache);
        let cache = open(&old);
        assert_eq!(cache.get(&photos[2]).unwrap(), Some(made));
        assert_eq!(rows(&cache), 2);
    }

    /// A stamp and a thumbnail for `path`, which needs no file.
    fn made_up(path: &str, jpeg_bytes: usize) -> (Stamp, Thumbnail) {
        let stamp = Stamp {
            path: path.as_bytes().to_vec(),
            size: 1,
            modified: 1,
            turned: None,
            raf: None,
        };
        let thumbnail = Thumbnail {
            width: 1,
            height: 1,
            jpeg: vec![0; jpeg_bytes],
        };
        (stamp, thumbnail)
    }

    #[test]
    fn a_rows_size_counts_its_path_its_jpeg_and_the_overhead() {
        let size = |path: &str, jpeg_bytes| {
            let (stamp, thumbnail) = made_up(path, jpeg_bytes);
            row_bytes(&stamp, &thumbnail)
        };
        let row = size("/a.jpg", 1000);
        assert!(row > 6 + 1000);
        assert_eq!(size("/ab.jpg", 1000), row + 1);
        assert_eq!(size("/a.jpg", 1001), row + 1);
    }

    #[test]
    fn times_before_1970_are_negative() {
        let second = Duration::from_secs(1);
        assert_eq!(nanos(UNIX_EPOCH + second), 1_000_000_000);
        assert_eq!(nanos(UNIX_EPOCH - second), -1_000_000_000);
    }

    #[test]
    fn views_are_written_once_a_batch_is_full() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        cache.thumbnail(&p).unwrap();
        for _ in 1..VIEWS_PER_WRITE {
            cache.get(&p).unwrap();
        }
        assert_eq!(with(&cache, |i| i.views.len()), VIEWS_PER_WRITE - 1);
        cache.get(&p).unwrap();
        assert_eq!(with(&cache, |i| i.views.len()), 0);
    }

    #[test]
    fn views_go_on_counting_when_the_clock_goes_back() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(tmp.path());
        // A view from a clock that was a day ahead.
        let ahead = nanos(SystemTime::now() + Duration::from_secs(86_400)) / 1000;
        with(&cache, |i| {
            i.last_view = ahead;
            let (first, second) = (i.view(), i.view());
            assert!(ahead < first && first < second);
        });
    }

    #[test]
    fn the_size_is_counted_again_after_many_thumbnails() {
        let tmp = tempfile::tempdir().unwrap();
        let (cache, other) = (open(tmp.path()), open(tmp.path()));
        let put = |cache: &Cache, path| {
            let (stamp, thumbnail) = made_up(path, 100);
            with(cache, |i| i.put(&stamp, &thumbnail, DEFAULT_LIMIT)).unwrap();
            row_bytes(&stamp, &thumbnail).unsigned_abs()
        };
        // The other Cerno's thumbnail isn't counted until the count is made again.
        let theirs = put(&other, "/theirs.jpg");
        with(&cache, |i| i.puts = PUTS_PER_COUNT - 2);
        let mut ours = put(&cache, "/a.jpg");
        assert_eq!(with(&cache, |i| i.total), ours);
        ours += put(&cache, "/b.jpg");
        assert_eq!(with(&cache, |i| i.total), ours + theirs);
    }

    #[test]
    fn a_cache_that_cant_be_made_fails_at_once() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        // The folder is there, but nothing can be written in it.
        set_mode(tmp.path(), 0o500);
        let start = Instant::now();
        let opened = open_until_ready(&tmp.path().join(FILE_NAME), false);
        set_mode(tmp.path(), 0o700);
        assert!(opened.is_err());
        // Far less than the wait for another Cerno.
        assert!(start.elapsed() < BUSY_WAIT / 2, "{:?}", start.elapsed());
    }

    #[test]
    fn an_open_waits_while_another_cerno_lays_out_a_new_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join(FILE_NAME);
        // Another Cerno holds the new file's lock for a moment.
        let other = Connection::open(&path).unwrap();
        other.execute_batch("BEGIN EXCLUSIVE;").unwrap();
        let done = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            other.execute_batch("COMMIT;").unwrap();
        });
        open_until_ready(&path, false).unwrap();
        done.join().unwrap();
    }

    #[test]
    fn an_open_just_after_a_removal_tries_again_while_the_file_cant_be_made() {
        if is_root() {
            return;
        }
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().to_owned();
        // Another Cerno is still busy in the folder, which can't be written for a moment.
        set_mode(&folder, 0o500);
        let done = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(100));
            set_mode(&folder, 0o700);
        });
        let opened = open_until_ready(&tmp.path().join(FILE_NAME), true);
        done.join().unwrap();
        opened.unwrap();
    }
}
