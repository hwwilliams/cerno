//! Keeps to one Cerno for each user on Linux (D-140, D-141). The first Cerno takes a lock in the folder
//! `cerno` of the user's runtime folder and listens on a socket there. A later start finds the lock
//! taken, and so it knows that another Cerno runs.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// The lock file, which the Cerno that listens holds while it runs.
const LOCK: &str = "lock";
/// The socket that the Cerno holding the lock listens on.
const SOCKET: &str = "socket";
/// The longest path a request may hold, in bytes. It's Linux's own limit.
const LONGEST_PATH: usize = 4096;
/// What a request to open a folder starts with. The folder's path comes after it, as its bytes.
const OPEN: &[u8] = b"cerno 1 open\n";
/// The whole of a request to come to the front.
const FRONT: &[u8] = b"cerno 1 front\n";
/// How long the Cerno that runs waits for a request to arrive whole. Requests are read one at a time,
/// so a sender that stalls holds up the others for no longer than this.
const READ_WAIT: Duration = Duration::from_secs(1);
/// The longest reply.
const LONGEST_REPLY: usize = 8192;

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

/// What a later start asks of the Cerno that runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Request {
    /// Come to the front.
    Front,
    /// Open this folder, given as a full path, and come to the front.
    Open(PathBuf),
}

impl Request {
    fn to_bytes(&self) -> Vec<u8> {
        match self {
            Request::Front => FRONT.to_vec(),
            Request::Open(folder) => [OPEN, folder.as_os_str().as_bytes()].concat(),
        }
    }

    /// Reads a request from another program, which may send anything. Gives why it's refused.
    fn from_bytes(bytes: &[u8]) -> Result<Request, String> {
        if bytes == FRONT {
            return Ok(Request::Front);
        }
        let path = bytes
            .strip_prefix(OPEN)
            .ok_or("the request isn't one that Cerno knows")?;
        if path.len() > LONGEST_PATH {
            return Err("the path is longer than 4,096 bytes".into());
        }
        if path.contains(&0) {
            return Err("the path has a NUL in it".into());
        }
        let path = Path::new(OsStr::from_bytes(path));
        if !path.is_absolute() {
            return Err("the path isn't a full path".into());
        }
        if !fs::metadata(path).is_ok_and(|found| found.is_dir()) {
            return Err(format!("{} isn't a folder", path.display()));
        }
        Ok(Request::Open(path.to_path_buf()))
    }
}

/// The request that the window hasn't taken yet. A newer one takes the place of an older one. A request
/// to come to the front leaves a folder waiting, since opening it brings the window to the front too.
#[derive(Debug, Clone, Default)]
pub struct Mailbox(Arc<Mutex<Option<Request>>>);

impl Mailbox {
    pub fn put(&self, request: Request) {
        let mut held = self.held();
        if request != Request::Front || held.is_none() {
            *held = Some(request);
        }
    }

    pub fn take(&self) -> Option<Request> {
        self.held().take()
    }

    fn held(&self) -> MutexGuard<'_, Option<Request>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Answers later starts on a thread of its own, until it's dropped.
#[derive(Debug)]
pub struct Server {
    mailbox: Mailbox,
    stop: Arc<AtomicBool>,
    socket: PathBuf,
    thread: Option<JoinHandle<()>>,
}

impl Claimed {
    /// Starts answering on the socket. Each request goes to the server's mailbox, and `wake` is called.
    pub fn serve(self, wake: impl Fn() + Send + 'static) -> io::Result<Server> {
        let Claimed {
            lock,
            listener,
            socket,
        } = self;
        let mailbox = Mailbox::default();
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (mailbox, stop, socket) = (mailbox.clone(), stop.clone(), socket.clone());
            thread::Builder::new()
                .name("cerno socket".into())
                .spawn(move || {
                    listen(&listener, &mailbox, &stop, wake);
                    // Before the lock is let go, so that a newer Cerno's socket is never removed.
                    let _ = fs::remove_file(&socket);
                    drop(lock);
                })?
        };
        Ok(Server {
            mailbox,
            stop,
            socket,
            thread: Some(thread),
        })
    }
}

impl Server {
    /// Where the requests come, for the window to take them.
    pub fn mailbox(&self) -> Mailbox {
        self.mailbox.clone()
    }
}

impl Drop for Server {
    /// Stops answering, removes the socket and lets go of the lock.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        // The thread waits for the next start, so this wakes it. Without the socket, it would wait for
        // ever.
        if UnixStream::connect(&self.socket).is_ok()
            && let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
    }
}

fn listen(listener: &UnixListener, mailbox: &Mailbox, stop: &AtomicBool, wake: impl Fn()) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Relaxed) {
            return;
        }
        match stream {
            Ok(mut stream) => {
                if answer(&mut stream, mailbox) {
                    wake();
                }
            }
            // Such as too many open files. It waits a little rather than try again at once.
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Reads one request from `stream`, puts it in the mailbox and replies. Gives whether the mailbox got it.
fn answer(stream: &mut UnixStream, mailbox: &Mailbox) -> bool {
    let request = from_this_user(stream)
        .and_then(|()| read_request(stream))
        .and_then(|bytes| Request::from_bytes(&bytes));
    let reply = match &request {
        Ok(_) => "ok\n".to_owned(),
        Err(why) => format!("no {why}\n"),
    };
    let taken = request.map(|request| mailbox.put(request)).is_ok();
    // The sender may have gone, and it's told nothing then.
    let _ = stream.set_write_timeout(Some(READ_WAIT));
    let _ = stream.write_all(reply.as_bytes());
    taken
}

/// Whether the program on the other end runs as the same user as this one.
fn from_this_user(stream: &UnixStream) -> Result<(), String> {
    match rustix::net::sockopt::socket_peercred(stream) {
        Ok(peer) if peer.uid == rustix::process::getuid() => Ok(()),
        _ => Err("the request came from another user".into()),
    }
}

fn read_request(stream: &mut UnixStream) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + READ_WAIT;
    read_all(stream, OPEN.len() + LONGEST_PATH, deadline).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => "the request didn't arrive in time".into(),
        io::ErrorKind::FileTooLarge => "the path is longer than 4,096 bytes".into(),
        _ => format!("the request can't be read: {e}"),
    })
}

/// Reads what `stream` sends until it ends, up to `limit` bytes and until `deadline`. What comes past the
/// limit is read and dropped, since a socket closed with bytes unread would lose the reply.
fn read_all(stream: &mut UnixStream, limit: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut part = [0; 4096];
    loop {
        stream.set_read_timeout(Some(time_left(deadline)?))?;
        match stream.read(&mut part) {
            Ok(0) if bytes.len() > limit => return Err(io::ErrorKind::FileTooLarge.into()),
            Ok(0) => return Ok(bytes),
            Ok(n) if bytes.len() <= limit => bytes.extend_from_slice(&part[..n]),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                return Err(io::ErrorKind::TimedOut.into());
            }
            Err(e) => return Err(e),
        }
    }
}

/// The time until `deadline`, or an error once it has passed.
fn time_left(deadline: Instant) -> io::Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::ErrorKind::TimedOut.into());
    }
    Ok(left)
}

/// Sends `request` to the Cerno that runs, and waits up to `wait` for the socket and the reply. Gives why
/// that Cerno refused it.
pub fn send(folder: &Path, request: &Request, wait: Duration) -> io::Result<Result<(), String>> {
    let deadline = Instant::now() + wait;
    let socket = folder.join(SOCKET);
    let mut stream = loop {
        match UnixStream::connect(&socket) {
            Ok(stream) => break stream,
            // That Cerno takes the lock just before it listens.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused
                ) && Instant::now() < deadline =>
            {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    };
    stream.set_write_timeout(Some(time_left(deadline)?))?;
    stream.write_all(&request.to_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let reply = read_all(&mut stream, LONGEST_REPLY, deadline)?;
    let reply = String::from_utf8_lossy(&reply);
    match reply.strip_suffix('\n') {
        Some("ok") => Ok(Ok(())),
        Some(no) if no.starts_with("no ") => Ok(Err(no[3..].to_owned())),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "the open Cerno gave a reply that this one doesn't know",
        )),
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::symlink;
    use std::sync::atomic::AtomicUsize;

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

    /// The Cerno that runs, with how many times it has woken the window.
    fn serve(folder: &Path) -> (Server, Arc<AtomicUsize>) {
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let server = claim(folder).serve(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        (server.unwrap(), woken)
    }

    const WAIT: Duration = Duration::from_secs(5);

    /// Sends `bytes` as they are, and gives the reply.
    fn send_bytes(folder: &Path, bytes: &[u8]) -> String {
        let mut stream = UnixStream::connect(folder.join(SOCKET)).unwrap();
        stream.write_all(bytes).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    fn open_bytes(path: &[u8]) -> Vec<u8> {
        [OPEN, path].concat()
    }

    #[test]
    fn a_later_start_hands_its_folder_to_the_cerno_that_runs() {
        let (tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        assert!(matches!(start(&folder).unwrap(), Start::Running));
        let shoot = tmp.path().join("shoot");
        fs::create_dir(&shoot).unwrap();
        let open = Request::Open(shoot);
        assert_eq!(send(&folder, &open, WAIT).unwrap(), Ok(()));
        assert_eq!(server.mailbox().take(), Some(open));
        assert_eq!(woken.load(Ordering::Relaxed), 1);
        assert_eq!(server.mailbox().take(), None);

        assert_eq!(send(&folder, &Request::Front, WAIT).unwrap(), Ok(()));
        assert_eq!(server.mailbox().take(), Some(Request::Front));
    }

    #[test]
    fn a_newer_request_takes_the_place_of_an_older_one_but_front_leaves_a_folder() {
        let mailbox = Mailbox::default();
        mailbox.put(Request::Front);
        mailbox.put(Request::Open("/a".into()));
        mailbox.put(Request::Front);
        mailbox.put(Request::Open("/b".into()));
        mailbox.put(Request::Front);
        assert_eq!(mailbox.take(), Some(Request::Open("/b".into())));
        assert_eq!(mailbox.take(), None);
    }

    #[test]
    fn a_dropped_server_removes_its_socket_and_lets_go_of_the_lock() {
        let (_tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        drop(server);
        assert!(!folder.join(SOCKET).exists());
        serve(&folder);
    }

    #[test]
    fn a_folder_that_isnt_there_or_isnt_a_full_path_is_refused() {
        let (tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        let file = tmp.path().join("a.jpg");
        fs::write(&file, b"").unwrap();
        let refused = [
            (file.clone(), format!("{} isn't a folder", file.display())),
            (
                tmp.path().join("gone"),
                format!("{} isn't a folder", tmp.path().join("gone").display()),
            ),
            ("shoot".into(), "the path isn't a full path".into()),
            ("".into(), "the path isn't a full path".into()),
        ];
        for (path, why) in refused {
            assert_eq!(send(&folder, &Request::Open(path), WAIT).unwrap(), Err(why));
        }
        assert_eq!(server.mailbox().take(), None);
        assert_eq!(woken.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_path_too_long_or_with_a_nul_or_an_unknown_request_is_refused() {
        let (_tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        let long = [b"/".as_slice(), &[b'a'; LONGEST_PATH]].concat();
        let longer = [long.as_slice(), &[b'a'; 10_000]].concat();
        let refused: [(&[u8], &str); 6] = [
            (
                &open_bytes(&long),
                "no the path is longer than 4,096 bytes\n",
            ),
            (
                &open_bytes(&longer),
                "no the path is longer than 4,096 bytes\n",
            ),
            (&open_bytes(b"/tmp\0/x"), "no the path has a NUL in it\n"),
            (b"", "no the request isn't one that Cerno knows\n"),
            (
                b"cerno 2 open\n/tmp",
                "no the request isn't one that Cerno knows\n",
            ),
            (&[0xff; 64], "no the request isn't one that Cerno knows\n"),
        ];
        for (bytes, reply) in refused {
            assert_eq!(send_bytes(&folder, bytes), reply);
        }
        assert_eq!(server.mailbox().take(), None);
    }

    /// Linux names may be any bytes but `/` and NUL, so a folder whose name isn't UTF-8 opens too.
    #[test]
    fn a_path_that_isnt_utf8_opens_when_it_names_a_folder() {
        let (tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        let name = OsStr::from_bytes(b"caf\xe9");
        let shoot = tmp.path().join(name);
        let bytes = open_bytes(shoot.as_os_str().as_bytes());
        assert!(send_bytes(&folder, &bytes).starts_with("no "));
        fs::create_dir(&shoot).unwrap();
        assert_eq!(send_bytes(&folder, &bytes), "ok\n");
        assert_eq!(server.mailbox().take(), Some(Request::Open(shoot)));
    }

    #[test]
    fn a_sender_that_stalls_holds_up_the_others_for_a_second_at_most() {
        let (_tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        let mut stalled = UnixStream::connect(folder.join(SOCKET)).unwrap();
        stalled.write_all(b"cerno 1").unwrap();
        let started = Instant::now();
        assert_eq!(send(&folder, &Request::Front, WAIT).unwrap(), Ok(()));
        assert!(started.elapsed() < READ_WAIT + Duration::from_secs(2));
        let mut reply = String::new();
        stalled.read_to_string(&mut reply).unwrap();
        assert_eq!(reply, "no the request didn't arrive in time\n");
        assert_eq!(server.mailbox().take(), Some(Request::Front));
    }

    #[test]
    fn a_flood_of_requests_leaves_the_last_one_and_the_socket_still_answers() {
        let (tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        let shoots: Vec<_> = (0..50)
            .map(|i| tmp.path().join(format!("shoot {i}")))
            .collect();
        for shoot in &shoots {
            fs::create_dir(shoot).unwrap();
            send_bytes(&folder, &[0xff; 5000]);
            let open = Request::Open(shoot.clone());
            assert_eq!(send(&folder, &open, WAIT).unwrap(), Ok(()));
        }
        assert_eq!(woken.load(Ordering::Relaxed), 50);
        let last = shoots.last().unwrap().clone();
        assert_eq!(server.mailbox().take(), Some(Request::Open(last)));
        assert_eq!(server.mailbox().take(), None);
    }

    #[test]
    fn a_send_waits_for_a_cerno_that_has_the_lock_but_isnt_listening_yet() {
        let (_tmp, folder) = runtime();
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o700)).unwrap();
        let later = {
            let folder = folder.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(200));
                serve(&folder)
            })
        };
        assert_eq!(send(&folder, &Request::Front, WAIT).unwrap(), Ok(()));
        let (server, _) = later.join().unwrap();
        assert_eq!(server.mailbox().take(), Some(Request::Front));
    }

    #[test]
    fn a_send_with_no_cerno_to_answer_fails_once_the_wait_is_over() {
        let (_tmp, folder) = runtime();
        fs::create_dir(&folder).unwrap();
        let wait = Duration::from_millis(100);
        let e = send(&folder, &Request::Front, wait).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }
}
