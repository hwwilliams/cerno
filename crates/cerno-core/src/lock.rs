//! A file lock that ends when Cerno is done with it.

use std::fs::{File, TryLockError};

/// A file with a lock on it, which is let go when this is dropped.
///
/// Closing the file alone doesn't always do that. A program that another thread is starting holds a
/// copy of each open file until it runs, and the lock lasts until the last copy is closed (#330).
#[derive(Debug)]
pub(crate) struct Locked(File);

impl Locked {
    /// Locks `file`, or fails at once when someone else holds its lock.
    pub(crate) fn new(file: File) -> Result<Locked, TryLockError> {
        file.try_lock()?;
        Ok(Locked(file))
    }

    pub(crate) fn file(&self) -> &File {
        &self.0
    }
}

impl Drop for Locked {
    fn drop(&mut self) {
        // When this fails, the lock goes once the last copy of the file is closed.
        let _ = self.0.unlock();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_dropped_lock_is_free_while_a_starting_program_has_a_copy_of_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("lock");
        let locked = Locked::new(File::create(&path).unwrap()).unwrap();
        // Shares the lock, as the copy in a program that's starting does.
        let _copy = locked.file().try_clone().unwrap();
        let other = File::open(&path).unwrap();
        assert!(matches!(other.try_lock(), Err(TryLockError::WouldBlock)));
        drop(locked);
        other.try_lock().unwrap();
    }
}
