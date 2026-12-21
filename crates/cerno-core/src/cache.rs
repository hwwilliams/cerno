//! Keeps thumbnails in an SQLite database, so a folder opens fast the second time (D-55, D-95).
//!
//! The database is only a cache (D-05). A damaged one, or one from another version of Cerno, is
//! thrown away and built again.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, ErrorCode, OptionalExtension, params};

use crate::pairing::Photo;
use crate::thumb::{Thumbnail, make_thumbnail};

/// The cache's default size limit, 1 GB (D-55).
pub const DEFAULT_LIMIT: u64 = 1_000_000_000;

/// The cache's layout. A database with any other number is emptied and laid out again.
const SCHEMA: i64 = 1;

/// When the cache passes its limit, it drops photos until it's this share of the limit, so it
/// doesn't drop one photo for each new one.
const PRUNE_TO_PERCENT: u64 = 90;

/// How long to wait for another Cerno that is writing to the cache.
const BUSY_WAIT: Duration = Duration::from_secs(5);

/// A thumbnail cache, safe to share between threads.
pub struct Cache {
    path: PathBuf,
    limit: u64,
    inner: Mutex<Inner>,
}

struct Inner {
    db: Connection,
    /// The bytes the thumbnails take up, as of the last count.
    total: u64,
    /// The number the next view gets. A bigger number means a later view.
    next_view: i64,
}

/// The file a thumbnail was made from, as it was when the thumbnail was made.
struct Stamp {
    path: Vec<u8>,
    size: i64,
    modified: i64,
}

impl Cache {
    /// Opens the cache at `path`, making it and its folder if needed. Past `limit` bytes, the
    /// photos viewed longest ago are dropped first.
    pub fn open(path: &Path, limit: u64) -> io::Result<Cache> {
        if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
            fs::create_dir_all(folder)?;
        }
        let inner = match Inner::open(path) {
            Err(e) if damaged(&e) => {
                remove_database(path)?;
                Inner::open(path)
            }
            other => other,
        }
        .map_err(io_error)?;
        Ok(Cache {
            path: path.to_owned(),
            limit,
            inner: Mutex::new(inner),
        })
    }

    /// The photo's thumbnail, from the cache if it's there and its file hasn't changed since.
    /// Otherwise it's made and kept. A cache that can't be read or written doesn't stop the
    /// thumbnail being made.
    pub fn thumbnail(&self, photo: &Photo) -> io::Result<Thumbnail> {
        let stamp = Stamp::of(photo)?;
        if let Ok(Some(thumbnail)) = self.with_db(|inner| inner.get(&stamp)) {
            return Ok(thumbnail);
        }
        let thumbnail = make_thumbnail(photo)?;
        // The stamp is from before the thumbnail was made. If the file changed meanwhile, the
        // next look misses and makes it again.
        let _ = self.with_db(|inner| inner.put(&stamp, &thumbnail, self.limit));
        Ok(thumbnail)
    }

    /// The photo's thumbnail if the cache has it and its file hasn't changed since. Counts as a
    /// view.
    pub fn get(&self, photo: &Photo) -> io::Result<Option<Thumbnail>> {
        let stamp = Stamp::of(photo)?;
        self.with_db(|inner| inner.get(&stamp)).map_err(io_error)
    }

    /// Runs `f` on the database. A database found damaged is thrown away and made again.
    fn with_db<T>(&self, f: impl FnOnce(&mut Inner) -> rusqlite::Result<T>) -> rusqlite::Result<T> {
        let mut inner = self.lock();
        let result = f(&mut inner);
        if let Err(e) = &result
            && damaged(e)
        {
            // Close the damaged database before removing it.
            inner.db = Connection::open_in_memory()?;
            if remove_database(&self.path).is_ok()
                && let Ok(fresh) = Inner::open(&self.path)
            {
                *inner = fresh;
            }
        }
        result
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        // A thread that panicked holding the lock leaves nothing half done: each change to the
        // database is one transaction.
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl Inner {
    fn open(path: &Path) -> rusqlite::Result<Inner> {
        let mut db = Connection::open(path)?;
        db.busy_timeout(BUSY_WAIT)?;
        // Set before the first table, or it has no effect. It lets pruning give space back.
        db.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // A crash can lose the last few thumbnails, which is fine for a cache, and no write
        // waits for the disk.
        db.pragma_update(None, "synchronous", "NORMAL")?;
        let tx = db.transaction()?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |r| r.get(0))?;
        if version != SCHEMA {
            tx.execute_batch(
                "DROP TABLE IF EXISTS thumbs;
                 CREATE TABLE thumbs (
                     path BLOB PRIMARY KEY,
                     size INTEGER NOT NULL,
                     modified INTEGER NOT NULL,
                     width INTEGER NOT NULL,
                     height INTEGER NOT NULL,
                     jpeg BLOB NOT NULL,
                     bytes INTEGER NOT NULL,
                     viewed INTEGER NOT NULL
                 );
                 CREATE INDEX thumbs_viewed ON thumbs (viewed);",
            )?;
            tx.pragma_update(None, "user_version", SCHEMA)?;
        }
        tx.commit()?;
        let (total, last_view) = db.query_row(
            "SELECT COALESCE(SUM(bytes), 0), COALESCE(MAX(viewed), 0) FROM thumbs",
            [],
            |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)),
        )?;
        Ok(Inner {
            db,
            total: total.try_into().unwrap_or(0),
            next_view: last_view + 1,
        })
    }

    fn get(&mut self, stamp: &Stamp) -> rusqlite::Result<Option<Thumbnail>> {
        let view = self.view();
        self.db
            .prepare_cached(
                "UPDATE thumbs SET viewed = ?1
                 WHERE path = ?2 AND size = ?3 AND modified = ?4
                 RETURNING width, height, jpeg",
            )?
            .query_row(params![view, stamp.path, stamp.size, stamp.modified], |r| {
                Ok(Thumbnail {
                    width: r.get(0)?,
                    height: r.get(1)?,
                    jpeg: r.get(2)?,
                })
            })
            .optional()
    }

    fn put(&mut self, stamp: &Stamp, thumbnail: &Thumbnail, limit: u64) -> rusqlite::Result<()> {
        let view = self.view();
        let bytes = row_bytes(stamp, thumbnail);
        let tx = self.db.transaction()?;
        let old: Option<i64> = tx
            .query_row(
                "SELECT bytes FROM thumbs WHERE path = ?1",
                [&stamp.path],
                |r| r.get(0),
            )
            .optional()?;
        tx.execute(
            "INSERT OR REPLACE INTO thumbs
                 (path, size, modified, width, height, jpeg, bytes, viewed)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                stamp.path,
                stamp.size,
                stamp.modified,
                thumbnail.width,
                thumbnail.height,
                thumbnail.jpeg,
                bytes,
                view
            ],
        )?;
        tx.commit()?;
        let old = old.and_then(|b| u64::try_from(b).ok()).unwrap_or(0);
        self.total = (self.total + bytes.unsigned_abs()).saturating_sub(old);
        if self.total > limit {
            self.prune(limit / 100 * PRUNE_TO_PERCENT)?;
        }
        Ok(())
    }

    /// Drops the photos viewed longest ago until the thumbnails take up at most `target` bytes.
    fn prune(&mut self, target: u64) -> rusqlite::Result<()> {
        let target = i64::try_from(target).unwrap_or(i64::MAX);
        self.db.execute(
            "DELETE FROM thumbs WHERE path IN (
                 SELECT path FROM (
                     SELECT path, SUM(bytes) OVER (ORDER BY viewed DESC, rowid DESC) AS kept
                     FROM thumbs
                 )
                 WHERE kept > ?1
             )",
            [target],
        )?;
        self.db.execute_batch("PRAGMA incremental_vacuum;")?;
        let total: i64 =
            self.db
                .query_row("SELECT COALESCE(SUM(bytes), 0) FROM thumbs", [], |r| {
                    r.get(0)
                })?;
        self.total = total.try_into().unwrap_or(0);
        Ok(())
    }

    fn view(&mut self) -> i64 {
        let view = self.next_view;
        self.next_view += 1;
        view
    }
}

impl Stamp {
    /// The stamp of the file the photo's thumbnail is made from: its JPEG, or its RAF if it has
    /// no JPEG.
    fn of(photo: &Photo) -> io::Result<Stamp> {
        let path = photo
            .jpg()
            .or(photo.raf())
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "the photo has no files"))?;
        let meta = fs::metadata(path)?;
        Ok(Stamp {
            path: path.as_os_str().as_encoded_bytes().to_vec(),
            size: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            modified: nanos(meta.modified()?),
        })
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

/// Removes the database and the two files SQLite keeps beside it.
fn remove_database(path: &Path) -> io::Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let mut name = path.as_os_str().to_owned();
        name.push(suffix);
        match fs::remove_file(&name) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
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
    use crate::preview::tests::{photo, solid_jpeg};

    fn open(path: &Path) -> Cache {
        Cache::open(path, DEFAULT_LIMIT).unwrap()
    }

    fn rows(cache: &Cache) -> i64 {
        cache
            .lock()
            .db
            .query_row("SELECT COUNT(*) FROM thumbs", [], |r| r.get(0))
            .unwrap()
    }

    #[test]
    fn a_thumbnail_is_made_once_and_then_read_from_the_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("cache").join("thumbs.db"));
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
        let cache = open(&tmp.path().join("thumbs.db"));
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
        let inner = cache.lock();
        let counted: i64 = inner
            .db
            .query_row("SELECT SUM(bytes) FROM thumbs", [], |r| r.get(0))
            .unwrap();
        assert_eq!(inner.total, counted as u64);
        drop(inner);

        // A file that grew.
        fs::write(jpg, solid_jpeg(80, 60, [0, 200, 0])).unwrap();
        assert_eq!(cache.get(&p).unwrap(), None);
    }

    #[test]
    fn a_photo_with_only_a_raf_is_kept_by_its_raf() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("thumbs.db"));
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
            let cache = open(&tmp.path().join("measure.db"));
            cache.thumbnail(&photos[0]).unwrap();
            cache.lock().total
        };
        let cache = Cache::open(&tmp.path().join("thumbs.db"), one * 3 + one / 2).unwrap();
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
        assert_eq!(cache.lock().total, one * 3);
    }

    #[test]
    fn thumbnails_are_still_there_after_reopening() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("thumbs.db");
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let (made, total, next_view) = {
            let cache = open(&path);
            let made = cache.thumbnail(&p).unwrap();
            cache.get(&p).unwrap();
            let inner = cache.lock();
            (made, inner.total, inner.next_view)
        };
        let cache = open(&path);
        {
            // The views go on from where they were, so the old ones still count as older.
            let inner = cache.lock();
            assert_eq!((inner.total, inner.next_view), (total, next_view));
        }
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn a_file_that_isnt_a_database_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("thumbs.db");
        fs::write(&path, vec![0x5a; 8192]).unwrap();
        let cache = open(&path);
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(open(&path).get(&p).unwrap(), Some(made));
    }

    #[test]
    fn a_database_damaged_while_open_is_replaced() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("thumbs.db");
        let cache = open(&path);
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        cache.thumbnail(&p).unwrap();
        cache
            .lock()
            .db
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();

        // Scribble over everything after the database's first page.
        let size = fs::metadata(&path).unwrap().len();
        assert!(size > 4096);
        let mut bytes = fs::read(&path).unwrap();
        bytes[4096..].fill(0x5a);
        fs::write(&path, bytes).unwrap();
        // A fresh connection, so nothing comes from SQLite's memory of the pages: as in a Cerno
        // that has been running while something else damaged the file.
        cache.lock().db = Connection::open(&path).unwrap();

        // The first look fails and throws the database away. The thumbnail is made again.
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
        assert_eq!(rows(&cache), 1);
    }

    #[test]
    fn a_database_from_another_version_is_emptied() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("thumbs.db");
        {
            let db = Connection::open(&path).unwrap();
            db.execute_batch(
                "CREATE TABLE thumbs (path TEXT PRIMARY KEY, picture BLOB);
                 INSERT INTO thumbs VALUES ('a', x'00');
                 PRAGMA user_version = 99;",
            )
            .unwrap();
        }
        let cache = open(&path);
        assert_eq!(rows(&cache), 0);
        let p = photo(tmp.path(), &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn a_photo_that_is_gone_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("thumbs.db"));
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
        let cache = open(&tmp.path().join("thumbs.db"));
        let p = photo(&dir, &[("a.jpg", solid_jpeg(64, 48, [200, 0, 0]))]);
        let made = cache.thumbnail(&p).unwrap();
        assert_eq!(cache.get(&p).unwrap(), Some(made));
    }

    #[test]
    fn the_cache_can_be_shared_between_threads() {
        fn shared<T: Send + Sync>() {}
        shared::<Cache>();

        let tmp = tempfile::tempdir().unwrap();
        let cache = open(&tmp.path().join("thumbs.db"));
        let photos: Vec<Photo> = (0..8)
            .map(|i| {
                let dir = tmp.path().join(i.to_string());
                fs::create_dir(&dir).unwrap();
                photo(&dir, &[("a.jpg", solid_jpeg(64, 48, [i * 20, 0, 0]))])
            })
            .collect();
        std::thread::scope(|s| {
            for p in &photos {
                s.spawn(|| cache.thumbnail(p).unwrap());
            }
        });
        assert_eq!(rows(&cache), 8);
    }
}
