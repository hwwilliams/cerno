//! Keeps to one Cerno for each user on Linux (D-140, D-141). The first Cerno takes a lock in the folder
//! `cerno` of the user's runtime folder and listens on a socket there. A later start finds the lock
//! taken, and so it knows that another Cerno runs.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

/// The lock file, which the Cerno that listens holds while it runs.
const LOCK: &str = "lock";
/// The socket that the Cerno holding the lock listens on.
const SOCKET: &str = "socket";

/// The folder in `runtime`, the value of `$XDG_RUNTIME_DIR`, that holds the lock and the socket. None
/// when it isn't set or isn't a full path, and every start then has a window of its own. Only the app's
/// `main` reads the variable, so that a test never reaches the user's own Cerno.
pub fn folder(runtime: Option<OsString>) -> Option<PathBuf> {
    let runtime = PathBuf::from(runtime?);
    runtime.is_absolute().then(|| runtime.join("cerno"))
}

/// What a start found.
#[derive(Debug)]
pub enum Start {
    /// No other Cerno runs, and this one now holds the lock and the socket.
    First(Claimed),
    /// Another Cerno holds the lock.
    Running,
}

/// The lock and the socket of the Cerno that runs.
#[derive(Debug)]
pub struct Claimed {
    /// Holds the lock until it's dropped. The system drops it when the process ends, even after a crash.
    lock: File,
    listener: UnixListener,
    socket: PathBuf,
}

/// Takes the lock in `folder`, making the folder when it isn't there, and listens on its socket. A socket
/// whose lock no one holds was left by a Cerno that crashed, and this one takes its place. Fails when
/// someone else can open the folder, so that no other user can reach the socket.
pub fn start(folder: &Path) -> io::Result<Start> {
    make_private(folder)?;
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(folder.join(LOCK))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(Start::Running),
        Err(TryLockError::Error(e)) => return Err(e),
    }
    let socket = folder.join(SOCKET);
    match fs::remove_file(&socket) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let listener = UnixListener::bind(&socket)?;
    fs::set_permissions(&socket, fs::Permissions::from_mode(0o600))?;
    Ok(Start::First(Claimed {
        lock,
        listener,
        socket,
    }))
}

/// Makes `folder` with only its user able to open it, or checks that one already there is like that.
fn make_private(folder: &Path) -> io::Result<()> {
    match DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    let found = fs::symlink_metadata(folder)?;
    let problem = if !found.is_dir() {
        "isn't a folder"
    } else if found.uid() != rustix::process::getuid().as_raw() {
        "belongs to another user"
    } else if found.mode() & 0o077 != 0 {
        "can be opened by other users"
    } else {
        return Ok(());
    };
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} {problem}", folder.display()),
    ))
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::os::unix::net::UnixStream;

    use super::*;

    /// A runtime folder of the test's own, never the user's.
    fn runtime() -> (tempfile::TempDir, PathBuf) {
        let tmp = tempfile::tempdir().unwrap();
        let folder = tmp.path().join("cerno");
        (tmp, folder)
    }

    fn claim(folder: &Path) -> Claimed {
        match start(folder).unwrap() {
            Start::First(claimed) => claimed,
            Start::Running => panic!("another Cerno holds the lock"),
        }
    }

    #[test]
    fn the_folder_is_in_the_runtime_folder_when_that_is_a_full_path() {
        assert_eq!(folder(None), None);
        assert_eq!(folder(Some("".into())), None);
        assert_eq!(folder(Some("run/user/1000".into())), None);
        let found = folder(Some("/run/user/1000".into()));
        assert_eq!(found, Some(PathBuf::from("/run/user/1000/cerno")));
    }

    #[test]
    fn the_first_start_makes_a_private_folder_and_listens() {
        let (_tmp, folder) = runtime();
        let claimed = claim(&folder);
        let mode = fs::metadata(&folder).unwrap().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(claimed.socket, folder.join(SOCKET));
        UnixStream::connect(&claimed.socket).unwrap();
    }

    #[test]
    fn a_start_while_the_lock_is_held_finds_cerno_running() {
        let (_tmp, folder) = runtime();
        let claimed = claim(&folder);
        assert!(matches!(start(&folder).unwrap(), Start::Running));
        // Once it's let go, as when that Cerno ends, the next start listens.
        drop(claimed);
        claim(&folder);
    }

    /// `kill -9` leaves the socket, and the system drops the lock.
    #[test]
    fn a_socket_left_without_its_lock_is_replaced() {
        let (_tmp, folder) = runtime();
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        drop(UnixListener::bind(folder.join(SOCKET)).unwrap());
        assert!(UnixStream::connect(folder.join(SOCKET)).is_err());
        let claimed = claim(&folder);
        UnixStream::connect(&claimed.socket).unwrap();
    }

    #[test]
    fn a_folder_that_others_can_open_is_refused() {
        let (_tmp, folder) = runtime();
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        let e = start(&folder).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::PermissionDenied);
        assert!(e.to_string().ends_with("can be opened by other users"));
        assert!(!folder.join(LOCK).exists());
    }

    #[test]
    fn a_link_in_place_of_the_folder_is_refused() {
        let (tmp, folder) = runtime();
        let elsewhere = tmp.path().join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        fs::set_permissions(&elsewhere, fs::Permissions::from_mode(0o700)).unwrap();
        symlink(&elsewhere, &folder).unwrap();
        let e = start(&folder).unwrap_err();
        assert!(e.to_string().ends_with("isn't a folder"));
        assert!(!elsewhere.join(LOCK).exists());
    }

    #[test]
    fn a_runtime_folder_that_isnt_there_is_an_error() {
        let (tmp, _) = runtime();
        let folder = tmp.path().join("gone").join("cerno");
        assert_eq!(start(&folder).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
