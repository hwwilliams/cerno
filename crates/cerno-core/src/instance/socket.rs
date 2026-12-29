//! The lock and the socket that keep to one Cerno for each user on Linux (D-140, D-141). The first Cerno
//! takes a lock in the folder `cerno` of the user's runtime folder and listens on a socket there. A later
//! start finds the lock taken, so it sends its request to the socket and quits.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::net::Shutdown;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use super::{Mailbox, Request};
use crate::lock::Locked;

/// The lock file, which the Cerno that listens holds while it runs.
const LOCK: &str = "lock";
/// The socket that the Cerno holding the lock listens on.
const SOCKET: &str = "socket";
/// The longest path a request may hold, in bytes (D-141). Linux takes no longer path.
const LONGEST_PATH: usize = 4096;
/// What a request to open a folder or a photo starts with. Its path comes after it, as its bytes.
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
    /// Another Cerno runs, and it took the request, or refused it for this reason.
    Sent(Result<(), String>),
}

/// The lock and the socket of the Cerno that runs.
#[derive(Debug)]
pub struct Claimed {
    /// Holds the lock until it's dropped. The system drops it when the process ends, even after a crash.
    lock: Locked,
    listener: UnixListener,
    socket: Socket,
}

/// The socket's path, and the file that this Cerno made there.
#[derive(Debug)]
struct Socket {
    path: PathBuf,
    /// The file's device and inode. When the folder is made again while Cerno runs, another Cerno may
    /// put its own socket at the path, and this one then leaves that in place.
    file: (u64, u64),
}

impl Socket {
    fn file_at(path: &Path) -> io::Result<(u64, u64)> {
        let found = fs::symlink_metadata(path)?;
        Ok((found.dev(), found.ino()))
    }

    fn remove(&self) {
        if Socket::file_at(&self.path).is_ok_and(|file| file == self.file) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// Becomes the Cerno that runs, or sends `request` to the one that does. Waits up to `wait` for that
/// Cerno to answer. One that is just starting or just quitting may not answer, and this start then
/// tries again, so that it takes the lock once the other has let go of it. Fails when someone else can
/// open `folder`, so that no other user can reach the socket.
pub fn start(folder: &Path, request: &Request, wait: Duration) -> io::Result<Start> {
    let deadline = Instant::now() + wait;
    loop {
        if let Some(claimed) = claim(folder)? {
            return Ok(Start::First(claimed));
        }
        match send(folder, request, deadline) {
            Ok(reply) => return Ok(Start::Sent(reply)),
            Err(e) if is_between_cernos(&e) && Instant::now() < deadline => {
                thread::sleep(Duration::from_millis(20));
            }
            Err(e) => return Err(e),
        }
    }
}

/// Whether `e` comes from a Cerno that holds the lock but doesn't answer on its socket: it takes the lock
/// just before it listens, and lets go of it just after it stops.
fn is_between_cernos(e: &io::Error) -> bool {
    use io::ErrorKind::*;
    matches!(
        e.kind(),
        NotFound | ConnectionRefused | ConnectionReset | BrokenPipe | UnexpectedEof
    )
}

/// Takes the lock in `folder`, making the folder when it isn't there, and listens on its socket. None
/// when another Cerno holds the lock. A socket whose lock no one holds was left by a Cerno that crashed,
/// and this one takes its place.
fn claim(folder: &Path) -> io::Result<Option<Claimed>> {
    make_private(folder)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(folder.join(LOCK))?;
    let lock = match Locked::new(file) {
        Ok(lock) => lock,
        Err(TryLockError::WouldBlock) => return Ok(None),
        Err(TryLockError::Error(e)) => return Err(e),
    };
    let path = folder.join(SOCKET);
    if let Err(e) = fs::remove_file(&path)
        && e.kind() != io::ErrorKind::NotFound
    {
        return Err(e);
    }
    let listener = UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    let file = Socket::file_at(&path)?;
    Ok(Some(Claimed {
        lock,
        listener,
        socket: Socket { path, file },
    }))
}

/// Makes `folder` with only its user able to open it, or checks that one already there is like that.
fn make_private(folder: &Path) -> io::Result<()> {
    if let Err(e) = DirBuilder::new().mode(0o700).create(folder)
        && e.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(e);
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

impl Request {
    fn to_bytes(&self) -> Vec<u8> {
        match self {
            Request::Front => FRONT.to_vec(),
            Request::Open(path) => [OPEN, path.as_os_str().as_bytes()].concat(),
        }
    }

    /// Reads a request from another program, which may send anything. Gives why it's refused. The reason
    /// leaves out the path, which the sender has and which may be too long for a reply.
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
        if !fs::metadata(path).is_ok_and(|found| found.is_dir() || found.is_file()) {
            return Err("the path doesn't name a folder or a file".into());
        }
        Ok(Request::Open(path.to_path_buf()))
    }
}

/// Answers later starts on a thread of its own, until it's dropped.
#[derive(Debug)]
pub struct Server {
    mailbox: Mailbox,
    stop: Arc<AtomicBool>,
    /// The socket that the thread listens on, to wake it when it's to stop.
    listener: UnixListener,
    socket: Socket,
    lock: Option<Locked>,
}

impl Claimed {
    /// Starts answering on the socket. Each request goes to the server's mailbox, and `wake` is called.
    pub fn serve(self, wake: impl Fn() + Send + 'static) -> io::Result<Server> {
        let mailbox = Mailbox::default();
        let stop = Arc::new(AtomicBool::new(false));
        let listener = self.listener.try_clone()?;
        {
            let (mailbox, stop) = (mailbox.clone(), stop.clone());
            thread::Builder::new()
                .name("cerno socket".into())
                .spawn(move || listen(&self.listener, &mailbox, &stop, wake))?;
        }
        Ok(Server {
            mailbox,
            stop,
            listener,
            socket: self.socket,
            lock: Some(self.lock),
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
    /// Stops answering, removes the socket and lets go of the lock. It doesn't wait for the thread, which
    /// may be held up by a folder on a network drive that doesn't answer.
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the thread, which gets an error from its wait for the next start and sees `stop`.
        let _ = rustix::net::shutdown(&self.listener, rustix::net::Shutdown::Read);
        // Wakes any request waiting for the window to take it, so the sender doesn't wait for its deadline.
        self.mailbox.close();
        // Before the lock is let go, so that a newer Cerno's socket is never removed.
        self.socket.remove();
        drop(self.lock.take());
    }
}

fn listen(listener: &UnixListener, mailbox: &Mailbox, stop: &AtomicBool, wake: impl Fn()) {
    for stream in listener.incoming() {
        if stop.load(Ordering::SeqCst) {
            return;
        }
        match stream {
            Ok(mut stream) => answer(&mut stream, mailbox, stop, &wake),
            // Such as too many open files. It waits a little rather than try again at once.
            Err(_) => thread::sleep(Duration::from_millis(50)),
        }
    }
}

/// Reads one request from `stream`, puts it in the mailbox and wakes the window. Replies only once the
/// window has taken the request. Once this Cerno is quitting, or its window closes the mailbox before
/// taking the request, it gets no reply, and the sender tries again with the next Cerno.
fn answer(stream: &mut UnixStream, mailbox: &Mailbox, stop: &AtomicBool, wake: &impl Fn()) {
    let request = from_this_user(stream)
        .and_then(|()| read_request(stream))
        .and_then(|bytes| Request::from_bytes(&bytes));
    if stop.load(Ordering::SeqCst) {
        return;
    }
    let reply = match request {
        Ok(request) => {
            let Some(waiting) = mailbox.put_waiting(request) else {
                return;
            };
            wake();
            if !waiting.wait() {
                return;
            }
            "ok\n".to_owned()
        }
        Err(why) => format!("no {why}\n"),
    };
    // The sender may have gone, and it's told nothing then.
    let _ = stream.set_write_timeout(Some(READ_WAIT));
    let _ = stream.write_all(reply.as_bytes());
}

/// Whether the program on the other end runs as the same user as this one.
fn from_this_user(stream: &UnixStream) -> Result<(), String> {
    match rustix::net::sockopt::socket_peercred(stream) {
        Ok(peer) if peer.uid == rustix::process::getuid() => Ok(()),
        _ => Err("the request came from another user".into()),
    }
}

/// Reads a request, keeping a byte past the longest so that `Request::from_bytes` can refuse it.
fn read_request(stream: &mut UnixStream) -> Result<Vec<u8>, String> {
    let deadline = Instant::now() + READ_WAIT;
    read_all(stream, OPEN.len() + LONGEST_PATH + 1, deadline).map_err(|e| match e.kind() {
        io::ErrorKind::TimedOut => "the request didn't arrive in time".into(),
        _ => format!("the request can't be read: {e}"),
    })
}

/// Reads what `stream` sends until it ends or `deadline` passes, and gives the first `limit` bytes. The
/// rest is read and dropped, since a socket closed with bytes unread would lose the reply.
fn read_all(stream: &mut UnixStream, limit: usize, deadline: Instant) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut part = [0; 4096];
    loop {
        stream.set_read_timeout(Some(time_left(deadline)?))?;
        match stream.read(&mut part) {
            Ok(0) => return Ok(bytes),
            Ok(n) => {
                let room = limit.saturating_sub(bytes.len());
                bytes.extend_from_slice(&part[..n.min(room)]);
            }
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

/// Sends `request` to the Cerno that runs, and waits for the reply until `deadline`. Gives why that Cerno
/// refused it. No reply at all is an `UnexpectedEof` error.
fn send(folder: &Path, request: &Request, deadline: Instant) -> io::Result<Result<(), String>> {
    let mut stream = UnixStream::connect(folder.join(SOCKET))?;
    stream.set_write_timeout(Some(time_left(deadline)?))?;
    stream.write_all(&request.to_bytes())?;
    stream.shutdown(Shutdown::Write)?;
    let reply = read_all(&mut stream, LONGEST_REPLY, deadline)?;
    if reply.is_empty() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let reply = String::from_utf8_lossy(&reply);
    let reply = reply.strip_suffix('\n');
    match reply.map(|reply| (reply, reply.strip_prefix("no "))) {
        Some(("ok", _)) => Ok(Ok(())),
        Some((_, Some(why))) => Ok(Err(why.to_owned())),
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

    fn take_lock(folder: &Path) -> Claimed {
        claim(folder)
            .unwrap()
            .expect("no other Cerno holds the lock")
    }

    const WAIT: Duration = Duration::from_secs(5);

    /// Sends `request` from a later start, and gives the reply.
    fn sent(folder: &Path, request: &Request) -> Result<(), String> {
        match start(folder, request, WAIT).unwrap() {
            Start::Sent(reply) => reply,
            Start::First(_) => panic!("no Cerno ran to send it to"),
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
        let claimed = take_lock(&folder);
        let mode = fs::metadata(&folder).unwrap().mode();
        assert_eq!(mode & 0o777, 0o700);
        assert_eq!(claimed.socket.path, folder.join(SOCKET));
        UnixStream::connect(&claimed.socket.path).unwrap();
    }

    #[test]
    fn a_start_while_the_lock_is_held_finds_cerno_running() {
        let (_tmp, folder) = runtime();
        let claimed = take_lock(&folder);
        assert!(claim(&folder).unwrap().is_none());
        // Once it's let go, as when that Cerno ends, the next start listens.
        drop(claimed);
        take_lock(&folder);
    }

    /// `kill -9` leaves the socket, and the system drops the lock.
    #[test]
    fn a_socket_left_without_its_lock_is_replaced() {
        let (_tmp, folder) = runtime();
        make_private(&folder).unwrap();
        let left = UnixListener::bind(folder.join(SOCKET)).unwrap();
        // As a program that another test is starting holds until it runs. It would still take the
        // connection if the socket were only closed (#330).
        let _copy = left.try_clone().unwrap();
        rustix::net::shutdown(&left, rustix::net::Shutdown::Read).unwrap();
        drop(left);
        assert!(UnixStream::connect(folder.join(SOCKET)).is_err());
        let claimed = take_lock(&folder);
        UnixStream::connect(&claimed.socket.path).unwrap();
    }

    #[test]
    fn a_folder_that_others_can_open_is_refused() {
        let (_tmp, folder) = runtime();
        fs::create_dir(&folder).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
        let e = claim(&folder).unwrap_err();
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
        let e = claim(&folder).unwrap_err();
        assert!(e.to_string().ends_with("isn't a folder"));
        assert!(!elsewhere.join(LOCK).exists());
    }

    #[test]
    fn a_runtime_folder_that_isnt_there_is_an_error() {
        let (tmp, _) = runtime();
        let folder = tmp.path().join("gone").join("cerno");
        assert_eq!(claim(&folder).unwrap_err().kind(), io::ErrorKind::NotFound);
    }

    /// The Cerno that runs, with how many times it has woken the window.
    fn serve(folder: &Path) -> (Server, Arc<AtomicUsize>) {
        let woken = Arc::new(AtomicUsize::new(0));
        let counter = woken.clone();
        let server = take_lock(folder).serve(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        });
        (server.unwrap(), woken)
    }

    /// Sends `bytes` as they are, and gives the reply.
    fn send_bytes(folder: &Path, bytes: &[u8]) -> String {
        let mut stream = UnixStream::connect(folder.join(SOCKET)).unwrap();
        stream.write_all(bytes).unwrap();
        stream.shutdown(Shutdown::Write).unwrap();
        reply(&mut stream)
    }

    /// The reply on `stream`, failing the test when it doesn't come.
    fn reply(stream: &mut UnixStream) -> String {
        stream.set_read_timeout(Some(WAIT)).unwrap();
        let mut reply = String::new();
        stream.read_to_string(&mut reply).unwrap();
        reply
    }

    fn open_bytes(path: &[u8]) -> Vec<u8> {
        [OPEN, path].concat()
    }

    /// Takes the next request from `mailbox`, waiting up to `WAIT`.
    fn take_soon(mailbox: &Mailbox) -> Option<Request> {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(got) = mailbox.take() {
                return Some(got);
            }
            if Instant::now() >= deadline {
                return None;
            }
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// Sends `request` from a later start while another thread takes it from `mailbox`, and gives the
    /// reply and the request the window took.
    fn send_and_take(
        folder: &Path,
        mailbox: &Mailbox,
        request: &Request,
    ) -> (Result<(), String>, Option<Request>) {
        let (sender_folder, sender_request) = (folder.to_path_buf(), request.clone());
        let sending = thread::spawn(move || sent(&sender_folder, &sender_request));
        let got = take_soon(mailbox);
        (sending.join().unwrap(), got)
    }

    #[test]
    fn a_later_start_hands_its_folder_or_photo_to_the_cerno_that_runs() {
        let (tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        let shoot = tmp.path().join("shoot");
        fs::create_dir(&shoot).unwrap();
        let photo = shoot.join("Été #1 100%.jpg");
        fs::write(&photo, b"").unwrap();
        for (path, times) in [(shoot, 1), (photo, 2)] {
            let open = Request::Open(path);
            let (reply, got) = send_and_take(&folder, &server.mailbox(), &open);
            assert_eq!(reply, Ok(()));
            assert_eq!(got, Some(open));
            assert_eq!(woken.load(Ordering::Relaxed), times);
        }
        assert_eq!(server.mailbox().take(), None);

        let (reply, got) = send_and_take(&folder, &server.mailbox(), &Request::Front);
        assert_eq!(reply, Ok(()));
        assert_eq!(got, Some(Request::Front));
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
    fn a_path_that_names_no_folder_or_file_or_isnt_a_full_path_is_refused() {
        let (tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        // Neither a folder nor a file.
        let socket = folder.join(SOCKET);
        let gone = tmp.path().join("gone");
        let refused = [
            (socket, "the path doesn't name a folder or a file"),
            (gone, "the path doesn't name a folder or a file"),
            ("shoot".into(), "the path isn't a full path"),
            ("".into(), "the path isn't a full path"),
        ];
        for (path, why) in refused {
            assert_eq!(sent(&folder, &Request::Open(path)), Err(why.into()));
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
        assert_eq!(
            send_bytes(&folder, &bytes),
            "no the path doesn't name a folder or a file\n"
        );
        fs::create_dir(&shoot).unwrap();
        let mailbox = server.mailbox();
        let taking = thread::spawn(move || take_soon(&mailbox));
        assert_eq!(send_bytes(&folder, &bytes), "ok\n");
        assert_eq!(taking.join().unwrap(), Some(Request::Open(shoot)));
    }

    #[test]
    fn a_sender_that_stalls_holds_up_the_others_for_a_second_at_most() {
        let (_tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        let mut stalled = UnixStream::connect(folder.join(SOCKET)).unwrap();
        stalled.write_all(b"cerno 1").unwrap();
        let started = Instant::now();
        let (reply_sent, got) = send_and_take(&folder, &server.mailbox(), &Request::Front);
        assert_eq!(reply_sent, Ok(()));
        assert!(started.elapsed() < READ_WAIT + Duration::from_secs(2));
        assert_eq!(
            reply(&mut stalled),
            "no the request didn't arrive in time\n"
        );
        assert_eq!(got, Some(Request::Front));
    }

    #[test]
    fn a_sender_that_trickles_holds_up_the_others_for_a_second_at_most() {
        let (_tmp, folder) = runtime();
        let (server, _) = serve(&folder);
        let mut trickling = UnixStream::connect(folder.join(SOCKET)).unwrap();
        let trickle = {
            let mut trickling = trickling.try_clone().unwrap();
            thread::spawn(move || {
                for byte in OPEN.iter().cycle().take(20) {
                    if trickling.write_all(&[*byte]).is_err() {
                        return;
                    }
                    thread::sleep(Duration::from_millis(200));
                }
            })
        };
        let started = Instant::now();
        let (reply_sent, got) = send_and_take(&folder, &server.mailbox(), &Request::Front);
        assert_eq!(reply_sent, Ok(()));
        assert!(started.elapsed() < READ_WAIT + Duration::from_secs(2));
        assert_eq!(
            reply(&mut trickling),
            "no the request didn't arrive in time\n"
        );
        assert_eq!(got, Some(Request::Front));
        trickle.join().unwrap();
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
            let request = Request::Open(shoot.clone());
            let (reply_sent, got) = send_and_take(&folder, &server.mailbox(), &request);
            assert_eq!(reply_sent, Ok(()));
            assert_eq!(got, Some(request));
        }
        assert_eq!(woken.load(Ordering::Relaxed), 50);
        assert_eq!(server.mailbox().take(), None);
    }

    #[test]
    fn a_start_waits_for_a_cerno_that_has_the_lock_but_isnt_answering_yet() {
        let (_tmp, folder) = runtime();
        let claimed = take_lock(&folder);
        let (tx, rx) = std::sync::mpsc::channel();
        let later = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            let server = claimed.serve(|| {}).unwrap();
            let got = take_soon(&server.mailbox());
            tx.send(got).unwrap();
            server
        });
        assert_eq!(sent(&folder, &Request::Front), Ok(()));
        assert_eq!(rx.recv_timeout(WAIT), Ok(Some(Request::Front)));
        let _server = later.join().unwrap();
    }

    /// A start while the open Cerno quits opens a window of its own once that Cerno has let go of the lock.
    #[test]
    fn a_start_while_cerno_quits_becomes_the_cerno_that_runs() {
        let (_tmp, folder) = runtime();
        let claimed = take_lock(&folder);
        let quitting = thread::spawn(move || {
            thread::sleep(Duration::from_millis(200));
            drop(claimed);
        });
        let started = start(&folder, &Request::Front, WAIT).unwrap();
        assert!(matches!(started, Start::First(_)));
        quitting.join().unwrap();

        // The same goes for a request read just as the server stops.
        drop(started);
        let (server, _) = serve(&folder);
        let mut late = UnixStream::connect(folder.join(SOCKET)).unwrap();
        server.stop.store(true, Ordering::SeqCst);
        late.set_read_timeout(Some(WAIT)).unwrap();
        // Read or not, the request gets no reply, which a later start takes as a Cerno between two. The
        // server may even close the connection before the request is written.
        let mut reply = String::new();
        let written = late.write_all(FRONT);
        let ended = written.and_then(|()| late.shutdown(Shutdown::Write));
        match ended.and_then(|()| late.read_to_string(&mut reply)) {
            Ok(_) => assert_eq!(reply, ""),
            Err(e) => assert!(is_between_cernos(&e), "{e}"),
        }
        assert_eq!(server.mailbox().take(), None);
    }

    /// The window closes first, and its process may take a while to end after that.
    #[test]
    fn a_start_after_the_window_closed_waits_for_its_cerno_to_end() {
        let (_tmp, folder) = runtime();
        let (server, woken) = serve(&folder);
        server.mailbox().close();
        let ending = thread::spawn(move || {
            thread::sleep(Duration::from_millis(300));
            drop(server);
        });
        let started = start(&folder, &Request::Front, WAIT).unwrap();
        assert!(matches!(started, Start::First(_)));
        assert_eq!(woken.load(Ordering::Relaxed), 0);
        ending.join().unwrap();
    }

    #[test]
    fn a_start_with_no_cerno_answering_fails_once_the_wait_is_over() {
        let (_tmp, folder) = runtime();
        let claimed = take_lock(&folder);
        // It holds the lock, but its socket is gone.
        fs::remove_file(&claimed.socket.path).unwrap();
        let wait = Duration::from_millis(100);
        let e = start(&folder, &Request::Front, wait).unwrap_err();
        assert_eq!(e.kind(), io::ErrorKind::NotFound);
    }

    /// `Server::drop` counts on this to stop the thread that waits for the next start.
    #[test]
    fn shutting_the_socket_wakes_a_thread_waiting_for_a_start() {
        let (_tmp, folder) = runtime();
        let claimed = take_lock(&folder);
        let listener = claimed.listener.try_clone().unwrap();
        let (woke, waking) = std::sync::mpsc::channel();
        thread::spawn(move || {
            let _ = woke.send(claimed.listener.accept().is_err());
        });
        thread::sleep(Duration::from_millis(100));
        rustix::net::shutdown(&listener, rustix::net::Shutdown::Read).unwrap();
        assert_eq!(waking.recv_timeout(WAIT), Ok(true));
    }

    /// The window closes after the request reached the mailbox and before it took it (#491).
    #[test]
    fn a_folder_that_reaches_the_mailbox_just_before_it_closes_opens_a_new_window() {
        let (tmp, folder) = runtime();
        let shoot = tmp.path().join("shoot");
        fs::create_dir(&shoot).unwrap();
        let (woke_tx, woke_rx) = std::sync::mpsc::channel();
        let server = take_lock(&folder)
            .serve(move || {
                let _ = woke_tx.send(());
            })
            .unwrap();
        let sender_folder = folder.clone();
        let request = Request::Open(shoot);
        let starting = thread::spawn(move || start(&sender_folder, &request, WAIT).unwrap());
        // The request is in the mailbox now, and the window hasn't taken it.
        woke_rx.recv_timeout(WAIT).unwrap();
        server.mailbox().close();
        drop(server);
        assert!(matches!(starting.join().unwrap(), Start::First(_)));
    }

    /// When the folder is made again while Cerno runs, a newer Cerno's socket stays when the older quits.
    #[test]
    fn a_server_leaves_a_newer_cernos_socket_in_place() {
        let (_tmp, folder) = runtime();
        let (older, _) = serve(&folder);
        fs::remove_dir_all(&folder).unwrap();
        let (newer, _) = serve(&folder);
        drop(older);
        let (reply_sent, got) = send_and_take(&folder, &newer.mailbox(), &Request::Front);
        assert_eq!(reply_sent, Ok(()));
        assert_eq!(got, Some(Request::Front));
    }
}
