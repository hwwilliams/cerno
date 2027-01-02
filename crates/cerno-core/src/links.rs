//! Follows the photo files and sidecars that are links. The system tells of a change to a link, and
//! not of one to the file it leads to, which can be anywhere. Watching those files' folders could
//! reach the system's limit on watched folders, so Cerno looks at the files now and then.
//!
//! A link can lead to a drive that stops answering, as a network drive does, and whatever asks it
//! for a file then waits with it. So each drive has threads of its own for that, and the thread that
//! follows the tree waits for them only so long.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::ffi::OsString;
use std::fs::Metadata;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jiff::Timestamp;

use crate::capture::read_sort_time;
use crate::export::Found;
use crate::mounts;
use crate::pairing::Photo;

/// How long until Cerno looks again at the files that links lead to. It's longer after a look that
/// took long, as on a slow network drive.
const LOOK: Duration = Duration::from_secs(5);

/// A drive that has said nothing for this long isn't waited for any more, until it answers.
pub(crate) const PATIENCE: Duration = Duration::from_secs(2);

/// The file a link leads to, as far as it's known. None until the drive of the link has answered, and
/// `Some(None)` when there's no file, or it can't be looked at.
pub(crate) type Followed = Option<Option<Metadata>>;

/// The links among the photos and sidecars of the folders read so far, and the drives they lead to.
pub(crate) struct Links {
    /// Those of each folder that has any.
    folders: HashMap<PathBuf, HashMap<PathBuf, Noted>>,
    /// The drives by their top folders.
    drives: HashMap<PathBuf, Drive>,
    /// The same drives again, for sort times. Reading one can wait on a second drive, which mustn't
    /// hold up the looks at this one.
    timers: HashMap<PathBuf, Drive>,
    /// The photos whose times were asked for again while a read for the same link went on.
    retime: HashMap<PathBuf, Photo>,
    answers: Receiver<Answer>,
    answer: Sender<Answer>,
    wake: Arc<Wake>,
    /// The most threads that a drive gets.
    most: usize,
    /// The links that lead to another file than before, to a changed one, or to none any more.
    changed: BTreeSet<PathBuf>,
    /// The sort times that have come.
    times: Vec<Timed>,
}

/// The sort time of the photo at `key`, read for `link`.
struct Timed {
    link: PathBuf,
    key: PathBuf,
    time: Timestamp,
    /// Whether one of the photo's files couldn't be read for lack of permission.
    refused: bool,
}

/// A link as last followed.
struct Noted {
    drive: PathBuf,
    file: Followed,
}

/// One drive, and the threads that ask it.
struct Drive {
    jobs: Sender<Job>,
    queue: Arc<Mutex<Receiver<Job>>>,
    threads: usize,
    /// What it has been asked and hasn't answered.
    asked: HashSet<PathBuf>,
    /// When it last answered, or was asked with nothing else to answer.
    heard: Instant,
    /// The look at its links that goes on.
    looking: Option<Look>,
    /// When to look at its links next.
    look_at: Instant,
}

#[derive(Default)]
struct Look {
    /// The links it hasn't asked about yet.
    rest: Vec<PathBuf>,
    /// How long its answers have taken together.
    busy: Duration,
}

/// What a drive is asked: the file a link leads to, or the sort time of a photo with that link.
struct Job {
    link: PathBuf,
    photo: Option<Photo>,
}

struct Answer {
    drive: PathBuf,
    link: PathBuf,
    said: Said,
}

enum Said {
    File(io::Result<Option<Metadata>>),
    /// The photo's key, its sort time, and whether one of its files was refused, as `read_sort_time`
    /// says.
    Time(PathBuf, Timestamp, bool),
}

/// Wakes the thread that follows the tree, once for the answers that wait.
struct Wake {
    woken: AtomicBool,
    wake: Box<dyn Fn() + Send + Sync>,
}

impl Links {
    /// `wake` is called when an answer waits for `look`.
    pub(crate) fn new(wake: impl Fn() + Send + Sync + 'static) -> Links {
        let (answer, answers) = mpsc::channel();
        let wake = Arc::new(Wake {
            woken: AtomicBool::new(false),
            wake: Box::new(wake),
        });
        Links {
            folders: HashMap::new(),
            drives: HashMap::new(),
            timers: HashMap::new(),
            retime: HashMap::new(),
            answers,
            answer,
            wake,
            most: thread::available_parallelism().map_or(4, |n| n.get()),
            changed: BTreeSet::new(),
            times: Vec::new(),
        }
    }

    /// Follows the links that `folder` holds now, and notes them. Gives the file each one leads to.
    /// For one whose drive doesn't answer, it's what was known before.
    pub(crate) fn follow(&mut self, folder: &Path, links: &[PathBuf]) -> Vec<Followed> {
        // What has changed since a link was noted is news already, from taking in the answer.
        let followed = self.ask(links);
        self.folders.remove(folder);
        if !links.is_empty() {
            let noted = links.iter().zip(&followed).map(|(link, (drive, file))| {
                let (drive, file) = (drive.clone(), file.clone());
                (link.clone(), Noted { drive, file })
            });
            self.folders.insert(folder.to_path_buf(), noted.collect());
        }
        followed.into_iter().map(|(_, file)| file).collect()
    }

    /// Follows each link. Gives the drive it leads to, and its file.
    pub(crate) fn ask(&mut self, links: &[PathBuf]) -> Vec<(PathBuf, Followed)> {
        if links.is_empty() {
            return Vec::new();
        }
        let mounts = mounts::points();
        let mut own = (PathBuf::new(), PathBuf::new());
        let drives: Vec<PathBuf> = links
            .iter()
            .map(|link| {
                let folder = link.parent().unwrap_or(link);
                if folder != own.0 {
                    let real = mounts::real(folder).unwrap_or_else(|| folder.to_path_buf());
                    own = (folder.to_path_buf(), real);
                }
                drive_of(link, &own.1, &mounts).0
            })
            .collect();
        let jobs = links.iter().zip(&drives).map(|(link, drive)| {
            let link = link.clone();
            (drive.clone(), Job { link, photo: None })
        });
        let mut fresh = self.ask_drives(jobs.collect(), false);
        std::iter::zip(links, drives)
            .map(|(link, drive)| {
                let noted = || self.noted(link).and_then(|noted| noted.file.clone());
                let file = fresh.remove(link).map(Some).unwrap_or_else(noted);
                (drive, file)
            })
            .collect()
    }

    /// Reads the sort times of photos that have a linked file, each on the drive of that link. They
    /// come from `take_times`, those of a drive that doesn't answer later.
    pub(crate) fn read_times(&mut self, photos: &[(PathBuf, Photo)]) {
        let jobs = photos.iter().filter_map(|(link, photo)| {
            let drive = self.noted(link)?.drive.clone();
            let photo = Some(photo.clone());
            let link = link.clone();
            Some((drive, Job { link, photo }))
        });
        self.ask_drives(jobs.collect(), true);
    }

    /// The first of the photo's image files that is a link, in the order the sort time reads them.
    pub(crate) fn link_of(&self, photo: &Photo) -> Option<PathBuf> {
        let images = [photo.jpg(), photo.raf(), photo.view_only_file()];
        let mut images = images.into_iter().flatten();
        images
            .find(|file| self.noted(file).is_some())
            .map(Path::to_path_buf)
    }

    /// Takes in the answers that wait, and starts a look at the links of each drive whose time has
    /// come.
    pub(crate) fn look(&mut self) {
        self.drain();
        let now = Instant::now();
        let is_due = |drive: &Drive| drive.looking.is_none() && drive.look_at <= now;
        if !self.drives.values().any(is_due) {
            return;
        }
        let links = self.folders.values().flatten();
        let due: Vec<(PathBuf, PathBuf)> = links
            .filter(|(_, noted)| self.drives.get(&noted.drive).is_some_and(is_due))
            .map(|(link, noted)| (noted.drive.clone(), link.clone()))
            .collect();
        let mut tops = BTreeSet::new();
        for (top, link) in due {
            if let Some(drive) = self.drives.get_mut(&top) {
                drive.looking.get_or_insert_default().rest.push(link);
                tops.insert(top);
            }
        }
        for top in tops {
            self.look_on(&top);
        }
    }

    /// Asks the drive at `top` about the next links of the look at it, no more at once than it has
    /// threads for. So whatever else is asked of it meanwhile doesn't wait for the whole look.
    fn look_on(&mut self, top: &Path) {
        loop {
            let Some(drive) = self.drives.get_mut(top) else {
                return;
            };
            if drive.asked.len() >= self.most {
                return;
            }
            let Some(link) = drive.looking.as_mut().and_then(|look| look.rest.pop()) else {
                return;
            };
            self.push(top, Job { link, photo: None });
        }
    }

    /// When `look` has something to do next. None when there are no links, or every drive that has
    /// some is being looked at.
    pub(crate) fn due(&self) -> Option<Instant> {
        if !self.changed.is_empty() || !self.times.is_empty() {
            return Some(Instant::now());
        }
        let links = self.folders.values().flat_map(HashMap::values);
        let drives = links.filter_map(|noted| self.drives.get(&noted.drive));
        let idle = drives.filter(|drive| drive.looking.is_none());
        idle.map(|drive| drive.look_at).min()
    }

    /// The links that are news since the last call.
    pub(crate) fn take_changed(&mut self) -> Vec<PathBuf> {
        std::mem::take(&mut self.changed).into_iter().collect()
    }

    /// The sort times that have come since the last call, and the keys of the photos among them with a
    /// file that was refused.
    pub(crate) fn take_times(&mut self) -> (Vec<(PathBuf, Timestamp)>, Vec<PathBuf>) {
        let (mut times, mut refused) = (Vec::new(), Vec::new());
        for timed in std::mem::take(&mut self.times) {
            // The time of a link that has gone since may be older than that of what took its place.
            if self.noted(&timed.link).is_none() {
                continue;
            }
            if timed.refused {
                refused.push(timed.key.clone());
            }
            times.push((timed.key, timed.time));
        }
        (times, refused)
    }

    /// Forgets the links of `folder`.
    pub(crate) fn remove(&mut self, folder: &Path) {
        self.folders.remove(folder);
    }

    pub(crate) fn clear(&mut self) {
        self.folders.clear();
    }

    fn noted(&self, link: &Path) -> Option<&Noted> {
        self.folders.get(link.parent()?)?.get(link)
    }

    /// Asks each job of its drive, and waits for the answers as long as the drives give them. Gives
    /// the files that came. The jobs are all for sort times, or none is.
    fn ask_drives(
        &mut self,
        jobs: Vec<(PathBuf, Job)>,
        times: bool,
    ) -> HashMap<PathBuf, Option<Metadata>> {
        self.drain();
        // What each drive still owes of these.
        let mut owed: HashMap<PathBuf, HashSet<PathBuf>> = HashMap::new();
        for (top, job) in jobs {
            owed.entry(top.clone())
                .or_default()
                .insert(job.link.clone());
            self.push(&top, job);
        }
        let mut fresh = HashMap::new();
        loop {
            let now = Instant::now();
            let mut until = None;
            for (top, _) in owed.iter().filter(|(_, owed)| !owed.is_empty()) {
                let drives = if times { &self.timers } else { &self.drives };
                let end = drives.get(top).map(|drive| drive.heard + PATIENCE);
                until = until.max(end.filter(|end| *end > now));
            }
            let Some(until) = until else {
                return fresh;
            };
            let Ok(answer) = self.answers.recv_timeout(until - now) else {
                continue;
            };
            let is_owed = times == matches!(answer.said, Said::Time(..));
            if let Some(owed) = owed.get_mut(&answer.drive).filter(|_| is_owed) {
                owed.remove(&answer.link);
            }
            if let Said::File(file) = &answer.said {
                let file = file.as_ref().ok().cloned().flatten();
                fresh.insert(answer.link.clone(), file);
            }
            self.take_in(answer);
        }
    }

    fn push(&mut self, top: &Path, job: Job) {
        let drives = match job.photo {
            Some(_) => &mut self.timers,
            None => &mut self.drives,
        };
        let drive = drives.entry(top.to_path_buf()).or_insert_with(|| {
            let (jobs, queue) = mpsc::channel();
            Drive {
                jobs,
                queue: Arc::new(Mutex::new(queue)),
                threads: 0,
                asked: HashSet::new(),
                heard: Instant::now(),
                looking: None,
                look_at: Instant::now() + LOOK,
            }
        });
        if drive.asked.is_empty() {
            drive.heard = Instant::now();
        }
        if !drive.asked.insert(job.link.clone()) {
            // The read that goes on may give an old time by now.
            if let Some(photo) = job.photo {
                self.retime.insert(job.link, photo);
            }
            return;
        }
        let _ = drive.jobs.send(job);
        if drive.threads < self.most.min(drive.asked.len()) {
            let (top, queue) = (top.to_path_buf(), drive.queue.clone());
            let (answer, wake) = (self.answer.clone(), self.wake.clone());
            let work = move || work(&top, &queue, &answer, &wake);
            let started = thread::Builder::new().name("links".into()).spawn(work);
            drive.threads += usize::from(started.is_ok());
        }
    }

    fn drain(&mut self) {
        self.wake.woken.store(false, Ordering::SeqCst);
        while let Ok(answer) = self.answers.try_recv() {
            self.take_in(answer);
        }
    }

    fn take_in(&mut self, answer: Answer) {
        let Answer { drive, link, said } = answer;
        let drives = match said {
            Said::Time(..) => &mut self.timers,
            Said::File(_) => &mut self.drives,
        };
        if let Some(asked) = drives.get_mut(&drive) {
            asked.asked.remove(&link);
            if let Some(look) = &mut asked.looking {
                look.busy += asked.heard.elapsed().min(PATIENCE);
            }
            asked.heard = Instant::now();
        }
        match said {
            Said::File(file) => {
                self.look_on(&drive);
                if let Some(drive) = self.drives.get_mut(&drive)
                    && drive.asked.is_empty()
                    && let Some(look) = drive.looking.take()
                {
                    drive.look_at = Instant::now() + LOOK.max(4 * look.busy);
                }
                self.note(link, file);
            }
            Said::Time(key, time, refused) => match self.retime.remove(&link) {
                Some(photo) => {
                    let photo = Some(photo);
                    self.push(&drive, Job { link, photo });
                }
                None => self.times.push(Timed {
                    link,
                    key,
                    time,
                    refused,
                }),
            },
        }
    }

    /// Takes in what a link leads to now. An error is no news, as when a network drive doesn't answer.
    /// The file is news once it can be looked at again, since it may have been read meanwhile. The
    /// first answer about a link is news too, since it may have counted as a file until then.
    fn note(&mut self, link: PathBuf, file: io::Result<Option<Metadata>>) {
        let folder = link
            .parent()
            .and_then(|folder| self.folders.get_mut(folder));
        let Some(noted) = folder.and_then(|links| links.get_mut(&link)) else {
            return;
        };
        let Ok(file) = file else {
            if let Some(known) = &mut noted.file {
                *known = None;
            }
            return;
        };
        let found = |file: &Option<Metadata>| file.as_ref().map(Found::new);
        let is_news = (noted.file.as_ref()).is_none_or(|old| found(old) != found(&file));
        noted.file = Some(file);
        if is_news {
            self.changed.insert(link);
        }
    }
}

/// Asks the drive at `top` for one job after another, until the `Links` is dropped.
fn work(top: &Path, queue: &Mutex<Receiver<Job>>, answer: &Sender<Answer>, wake: &Wake) {
    loop {
        let job = queue.lock().unwrap_or_else(PoisonError::into_inner).recv();
        let Ok(Job { link, photo }) = job else {
            return;
        };
        let said = match photo {
            None => Some(Said::File(linked_file(&link))),
            Some(photo) => photo.key().map(|key| {
                let (time, refused) = read_sort_time(&photo);
                Said::Time(key.to_path_buf(), time, refused)
            }),
        };
        let Some(said) = said else {
            continue;
        };
        let drive = top.to_path_buf();
        if answer.send(Answer { drive, link, said }).is_err() {
            return;
        }
        if !wake.woken.swap(true, Ordering::SeqCst) {
            (wake.wake)();
        }
    }
}

/// The file that the link at `path` leads to. None when there's none.
pub(crate) fn linked_file(path: &Path) -> io::Result<Option<Metadata>> {
    wait_for_drive(path);
    match std::fs::metadata(path) {
        Ok(meta) => Ok(Some(meta).filter(Metadata::is_file)),
        Err(e) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
            _ => Err(e),
        },
    }
}

/// In a test, waits as long as `path` is on a made-up drive that has stopped, or links to it. Whatever
/// reads a file that may be a link calls it, so that a test finds what waits.
pub(crate) fn wait_for_drive(path: &Path) {
    #[cfg(any(test, feature = "test-drives"))]
    test_drives::wait(path);
    #[cfg(not(any(test, feature = "test-drives")))]
    let _ = path;
}

/// Whether `path` is a file, or a link to one. A link with a photo's name that leads to another drive
/// counts as one without asking that drive, which may never answer (#623).
pub fn is_file(path: &Path) -> bool {
    if path.is_symlink() && crate::pairing::file_type(path).is_some() {
        let folder = crate::file::folder_of(path);
        if !ends_away(folder, &[path.to_path_buf()]).is_empty() {
            return true;
        }
    }
    wait_for_drive(path);
    path.is_file()
}

/// Asks for a file in `folder`, and returns once its drive answers, which a drive that has stopped
/// never does.
pub fn ask_folder(folder: &Path) {
    // A name of its own, so the drive is asked and nothing kept from before answers for it.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |time| time.as_nanos());
    let name = folder.join(format!(".cerno-{}-{nanos}-here", std::process::id()));
    wait_for_drive(&name);
    let _ = name.symlink_metadata();
}

/// The top folders of the drives that the photo's links lead to, other than the drive of its own
/// folder: those of its files and of its sidecar. Such a drive can stop answering, so whatever reads
/// or writes the photo does it where that holds up nothing else. Nothing on those drives is looked at.
pub fn linked_drives(photo: &Photo) -> Vec<PathBuf> {
    let drives: BTreeSet<PathBuf> = linked_ends(photo).into_iter().map(|end| end.0).collect();
    drives.into_iter().collect()
}

/// The folders on other drives that the photo's links lead into. Asking in one of them reaches the
/// drive that holds it, even a drive that sits inside another's folder. Nothing on those drives is
/// looked at.
pub fn linked_folders(photo: &Photo) -> Vec<PathBuf> {
    let folders: BTreeSet<PathBuf> = linked_ends(photo).into_iter().map(|end| end.1).collect();
    folders.into_iter().collect()
}

/// What `ends_away` gives for the photo's links.
fn linked_ends(photo: &Photo) -> Vec<(PathBuf, PathBuf)> {
    let Some(folder) = photo.images().next().and_then(Path::parent) else {
        return Vec::new();
    };
    let sidecar = photo
        .sidecar()
        .filter(|path| path.symlink_metadata().is_ok());
    // With none there, one may have come since the scan, with the extension in any letter case. A
    // photo that can't be marked has none, and one of its name is another photo's.
    let others = (sidecar.is_none() && photo.can_be_marked())
        .then(|| crate::sidecar::spellings(folder, photo.base(), "xmp"));
    let paths = photo.images().chain(sidecar).map(Path::to_owned);
    let paths = paths.chain(others.into_iter().flatten());
    let links: Vec<PathBuf> = paths.filter(|path| path.is_symlink()).collect();
    ends_away(folder, &links)
}

/// For each of `links` in `folder` that leads to another drive than the folder's own: the top folder
/// of that drive, and the folder there that the link leads into.
fn ends_away(folder: &Path, links: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    if links.is_empty() {
        return Vec::new();
    }
    let mounts = mounts::points();
    let real = mounts::real(folder).unwrap_or_else(|| folder.to_path_buf());
    let own = mounts::deepest(mounts.iter().cloned(), &real).unwrap_or_default();
    let ends = links.iter().map(|link| drive_of(link, &real, &mounts));
    let away = ends.filter(|(drive, _)| *drive != own);
    away.map(|(drive, mut end)| {
        end.pop();
        (drive, end)
    })
    .collect()
}

/// The top folder of the drive that the link at `link` leads to, going by the drives' top folders in
/// `mounts`, and what it leads to there. `own` is the link's folder, with no links in it. Nothing on
/// another drive is looked at, since that drive may not answer.
fn drive_of(link: &Path, own: &Path, mounts: &[PathBuf]) -> (PathBuf, PathBuf) {
    let mut at = own.to_path_buf();
    // The parts still to walk, the next one last.
    let mut left = Vec::new();
    let follow = |at: &mut PathBuf, left: &mut Vec<OsString>, to: &Path| {
        if to.is_absolute() {
            *at = PathBuf::from("/");
        }
        left.extend(to.components().rev().filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_owned()),
            Component::ParentDir => Some("..".into()),
            _ => None,
        }));
    };
    follow(
        &mut at,
        &mut left,
        &std::fs::read_link(link).unwrap_or_default(),
    );
    // As many links as the system follows.
    let mut hops = 40;
    let mut drive = None;
    while let Some(part) = left.pop() {
        if part == ".." {
            at.pop();
            continue;
        }
        at.push(part);
        if drive.is_none() && mounts.contains(&at) && !own.starts_with(&at) {
            drive = Some(at.clone());
        }
        // Once it's on another drive, the rest is taken as it's written.
        if drive.is_none()
            && hops > 0
            && let Ok(to) = std::fs::read_link(&at)
        {
            hops -= 1;
            at.pop();
            follow(&mut at, &mut left, &to);
        }
    }
    let drive = drive.or_else(|| mounts::deepest(mounts.iter().cloned(), &at));
    (drive.unwrap_or_default(), at)
}

#[cfg(all(test, unix))]
mod tests {
    use std::fs;
    use std::os::unix::fs::symlink;

    use super::test_drives::Drive as Nas;
    use super::*;
    use crate::pairing::pair;
    use crate::scan::{list_with, readable};
    use crate::watch::tests::shoot;

    fn links() -> (Links, Receiver<()>) {
        let (send, heard) = mpsc::channel();
        (Links::new(move || _ = send.send(())), heard)
    }

    /// Lists `folder` and follows its links, as the watch thread does.
    fn read(links: &mut Links, folder: &Path) {
        list_with(folder, |found| links.follow(folder, found)).unwrap();
    }

    /// Looks at every drive now, and gives the links that are news once all have answered.
    fn look(links: &mut Links, heard: &Receiver<()>) -> Vec<PathBuf> {
        links
            .drives
            .values_mut()
            .for_each(|drive| drive.look_at = Instant::now());
        links.look();
        while links.drives.values().any(|drive| drive.looking.is_some()) {
            let timeout = Duration::from_secs(20);
            heard.recv_timeout(timeout).expect("the look never ended");
            links.drain();
        }
        links.take_changed()
    }

    /// A folder with a photo, `shoot`, and one with a sidecar for it, `away`.
    fn apart() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let tmp = shoot(&["shoot/a.jpg", "away/a.xmp"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        (tmp, root, away)
    }

    /// `apart`, with a link in `shoot` to each of these sidecars in `away`.
    fn linked(names: &[&str]) -> (tempfile::TempDir, PathBuf, PathBuf, Vec<PathBuf>) {
        let (tmp, root, away) = apart();
        let links = names.iter().map(|name| {
            fs::write(away.join(name), b"").unwrap();
            symlink(away.join(name), root.join(name)).unwrap();
            root.join(name)
        });
        let links = links.collect();
        (tmp, root, away, links)
    }

    fn drive(links: &mut Links) -> &mut super::Drive {
        links.drives.values_mut().next().unwrap()
    }

    #[test]
    fn a_drive_that_has_stopped_is_asked_once_and_keeps_what_it_gave() {
        let (_tmp, root, away, found) = linked(&["a.xmp"]);
        let nas = Nas::at(&away);
        let (mut links, _heard) = links();
        read(&mut links, &root);
        nas.stop();
        for _ in 0..2 {
            let files = links.follow(&root, &found);
            assert!(
                matches!(files[0], Some(Some(_))),
                "the file it led to before"
            );
        }
        nas.start();
        let first = links.answers.recv_timeout(Duration::from_secs(20));
        assert!(first.is_ok());
        let more = links.answers.recv_timeout(Duration::from_millis(200));
        assert!(more.is_err(), "it was asked twice");
    }

    #[test]
    fn a_drive_that_answers_is_waited_for_and_no_longer_than_that() {
        let (_tmp, root, away, found) = linked(&["a.xmp"]);
        let (mut links, _heard) = links();
        links.most = 2;
        read(&mut links, &root);
        read(&mut links, &root);
        assert_eq!(drive(&mut links).threads, 1, "one link takes one thread");
        // It has said nothing for a long time, with nothing to answer.
        drive(&mut links).heard = Instant::now() - Duration::from_secs(60);
        links.remove(&root);
        let began = Instant::now();
        assert!(matches!(links.follow(&root, &found)[0], Some(Some(_))));
        assert!(began.elapsed() < PATIENCE);
        for name in ["b.xmp", "c.xmp"] {
            symlink(away.join("a.xmp"), root.join(name)).unwrap();
        }
        read(&mut links, &root);
        assert_eq!(drive(&mut links).threads, 2);
    }

    #[test]
    fn a_look_waits_for_its_time_and_for_every_answer() {
        let (_tmp, root, away, found) = linked(&["a.xmp", "b.xmp"]);
        let nas = Nas::at(&away);
        let (mut links, _heard) = links();
        read(&mut links, &root);
        links.look();
        assert!(drive(&mut links).looking.is_none(), "it isn't time yet");
        nas.stop();
        drive(&mut links).look_at = Instant::now();
        links.look();
        drive(&mut links).heard = Instant::now() - Duration::from_secs(60);
        let top = links.drives.keys().next().unwrap().clone();
        let answer = |link: &PathBuf| Answer {
            drive: top.clone(),
            link: link.clone(),
            said: Said::File(Ok(None)),
        };
        links.take_in(answer(&found[0]));
        assert!(drive(&mut links).looking.is_some(), "one is still to come");
        assert!(drive(&mut links).heard.elapsed() < PATIENCE);
        // What has changed is news at once.
        assert!(links.due().unwrap() <= Instant::now());
        links.take_changed();
        links.take_in(answer(&found[1]));
        links.take_changed();
        // The long silence counts only as long as the drive was waited for.
        let next = links.due().unwrap();
        assert!(next > Instant::now() + LOOK + Duration::from_secs(1));
        assert!(next < Instant::now() + 4 * PATIENCE + Duration::from_secs(1));
    }

    #[test]
    fn answers_that_wait_together_wake_once_and_a_quick_look_is_followed_by_a_pause() {
        let (_tmp, root, _away, _found) = linked(&["a.xmp", "b.xmp"]);
        let (mut links, heard) = links();
        read(&mut links, &root);
        while heard.recv_timeout(Duration::from_millis(200)).is_ok() {}
        links.drain();
        drive(&mut links).look_at = Instant::now();
        links.look();
        heard.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(heard.recv_timeout(Duration::from_millis(200)).is_err());
        links.drain();
        assert!(drive(&mut links).asked.is_empty());
        assert!(links.due().unwrap() > Instant::now() + LOOK - Duration::from_secs(1));
    }

    #[test]
    fn links_that_are_gone_are_forgotten() {
        let (_tmp, root, _away, found) = linked(&["a.xmp"]);
        let (mut links, _heard) = links();
        read(&mut links, &root);
        fs::remove_file(&found[0]).unwrap();
        read(&mut links, &root);
        assert_eq!(links.due(), None);
        symlink("gone", &found[0]).unwrap();
        read(&mut links, &root);
        assert!(links.due().is_some());
        links.clear();
        assert_eq!(links.due(), None);
    }

    /// Both are used on the thread that follows the tree, which no drive may hold up.
    #[test]
    fn neither_a_listing_nor_a_check_that_a_folder_opens_asks_a_drive_again() {
        let (_tmp, root, away, found) = linked(&["a.xmp"]);
        let nas = Nas::at(&away);
        let (mut links, _heard) = links();
        let listing = list_with(&root, |found| links.follow(&root, found)).unwrap();
        nas.stop();
        let (send, done) = mpsc::channel();
        thread::spawn(move || {
            let is_open = readable(&root).is_ok();
            send.send(is_open && listing.stamp(&found[0]).is_some())
        });
        assert_eq!(done.recv_timeout(Duration::from_secs(20)), Ok(true));
    }

    /// An error is no news, and the file is news once it can be looked at again.
    #[test]
    fn a_linked_sidecar_is_news_once_its_file_can_be_read_again() {
        let (tmp, root, away) = apart();
        let (link, between) = (root.join("a.xmp"), tmp.path().join("between"));
        symlink(between.join("a.xmp"), &link).unwrap();
        // The sidecar's file stays as it is all along. Only the way there changes.
        let lead_to = |to: &Path| {
            _ = fs::remove_file(&between);
            symlink(to, &between).unwrap();
        };
        lead_to(&away);
        let (mut links, heard) = links();
        read(&mut links, &root);
        let nothing = [""; 0].map(PathBuf::from);
        assert_eq!(look(&mut links, &heard), nothing);

        // A link to itself gives an error, as a drive that fails does.
        lead_to(&between);
        assert_eq!(look(&mut links, &heard), nothing);
        assert_eq!(look(&mut links, &heard), nothing);
        lead_to(&away);
        assert_eq!(look(&mut links, &heard), [link.as_path()]);
        assert_eq!(look(&mut links, &heard), nothing);

        // Its folder is read again meanwhile, which leaves the sidecar out.
        lead_to(&tmp.path().join("none"));
        read(&mut links, &root);
        lead_to(&away);
        read(&mut links, &root);
        assert_eq!(look(&mut links, &heard), [link.as_path()]);

        // A file in the place of a folder on the way.
        lead_to(&away.join("a.xmp"));
        assert_eq!(look(&mut links, &heard), [link]);
    }

    #[test]
    fn only_folders_with_links_are_looked_at_and_one_look_at_a_time() {
        let (_tmp, root, away) = apart();
        // A link whose name is no photo's or sidecar's isn't looked at.
        symlink("a.jpg", root.join("c.txt")).unwrap();
        let (mut links, heard) = links();
        read(&mut links, &root);
        assert_eq!(links.due(), None);
        let link = root.join("a.xmp");
        symlink(away.join("a.xmp"), &link).unwrap();
        read(&mut links, &root);
        let due = links.due().unwrap();
        // Reading the folder again doesn't put the next look off.
        read(&mut links, &root);
        assert_eq!(links.due(), Some(due));

        let drive = links.drives.values_mut().next().unwrap();
        drive.look_at = Instant::now();
        links.look();
        assert_eq!(links.due(), None, "it's looking");
        // The drive took long to answer.
        let drive = links.drives.values_mut().next().unwrap();
        drive.heard = Instant::now() - Duration::from_secs(60);
        answers(&mut links, &heard, |links| {
            links.drives.values().all(|drive| drive.looking.is_none())
        });
        assert!(links.due().unwrap() > Instant::now() + LOOK + Duration::from_secs(1));
        // What is found of a link that's gone by then doesn't count.
        links.remove(&root);
        assert_eq!(links.due(), None);
        links.note(link, Ok(None));
        assert_eq!(links.take_changed(), [""; 0].map(PathBuf::from));
    }

    /// The photo named `base` in `folder`, as its files are now.
    fn photo(folder: &Path, base: &str) -> Photo {
        let photos = crate::scan::scan_folder(folder).unwrap();
        photos.into_iter().find(|p| p.base() == base).unwrap()
    }

    /// Takes in answers until `done`.
    #[track_caller]
    fn answers(links: &mut Links, heard: &Receiver<()>, done: impl Fn(&Links) -> bool) {
        links.drain();
        while !done(links) {
            let timeout = Duration::from_secs(20);
            heard.recv_timeout(timeout).expect("no answer came");
            links.drain();
        }
    }

    #[test]
    fn a_sort_time_on_a_stopped_drive_holds_up_no_look_at_another() {
        let tmp = shoot(&["shoot/b.jpg", "near/a.jpg", "far/a.raf"]);
        let root = tmp.path().join("shoot");
        let (near, far) = (tmp.path().join("near"), tmp.path().join("far"));
        symlink(near.join("a.jpg"), root.join("a.jpg")).unwrap();
        symlink(far.join("a.raf"), root.join("a.raf")).unwrap();
        let (_near, far) = (Nas::at(&near), Nas::at(&far));
        let (mut links, heard) = links();
        read(&mut links, &root);
        let a = photo(&root, "a");
        far.stop();
        links.read_times(&[(links.link_of(&a).unwrap(), a)]);
        fs::write(tmp.path().join("near/a.jpg"), b"other").unwrap();
        links
            .drives
            .values_mut()
            .for_each(|drive| drive.look_at = Instant::now());
        links.look();
        // The JPEG's drive answers, though the RAF's doesn't.
        answers(&mut links, &heard, |links| !links.changed.is_empty());
        assert_eq!(links.take_changed(), [root.join("a.jpg")]);
        assert!(links.due().is_some(), "another look is to come");
    }

    #[test]
    fn a_sort_time_of_a_link_that_is_gone_is_dropped() {
        let tmp = shoot(&["shoot/b.jpg", "away/a.jpg"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        symlink(away.join("a.jpg"), root.join("a.jpg")).unwrap();
        let (mut links, _heard) = links();
        read(&mut links, &root);
        let a = photo(&root, "a");
        links.read_times(&[(links.link_of(&a).unwrap(), a)]);
        // A file takes the link's place before its time is taken.
        fs::remove_file(root.join("a.jpg")).unwrap();
        fs::write(root.join("a.jpg"), b"new").unwrap();
        read(&mut links, &root);
        assert_eq!(links.take_times().0, []);
    }

    #[test]
    fn a_sort_time_asked_for_again_meanwhile_is_read_again() {
        let tmp = shoot(&["shoot/b.jpg", "away/a.raf"]);
        let (root, away) = (tmp.path().join("shoot"), tmp.path().join("away"));
        symlink(away.join("a.raf"), root.join("a.raf")).unwrap();
        let nas = Nas::at(&away);
        let (mut links, heard) = links();
        read(&mut links, &root);
        let alone = photo(&root, "a");
        nas.stop();
        links.read_times(&[(root.join("a.raf"), alone)]);
        // A JPEG comes next to the link, which gives the photo another key.
        fs::write(root.join("a.jpg"), b"new").unwrap();
        // A scan would follow the link, and wait with its drive.
        let pair = pair([root.join("a.jpg"), root.join("a.raf")]).remove(0);
        links.read_times(&[(root.join("a.raf"), pair)]);
        nas.start();
        answers(&mut links, &heard, |links| !links.times.is_empty());
        let keys: Vec<PathBuf> = links
            .take_times()
            .0
            .into_iter()
            .map(|(key, _)| key)
            .collect();
        assert_eq!(keys, [root.join("a.jpg")]);
    }

    #[test]
    fn a_look_asks_no_more_than_the_threads_of_a_drive_can_take() {
        let names = ["a.xmp", "b.xmp", "c.xmp", "d.xmp", "e.xmp"];
        let (_tmp, root, away, found) = linked(&names);
        let nas = Nas::at(&away);
        let (mut links, heard) = links();
        links.most = 2;
        read(&mut links, &root);
        for name in names {
            fs::write(away.join(name), b"new").unwrap();
        }
        nas.stop();
        drive(&mut links).look_at = Instant::now();
        links.look();
        // Whatever is asked next waits behind these alone.
        assert_eq!(drive(&mut links).asked.len(), 2);
        nas.start();
        answers(&mut links, &heard, |links| {
            links.changed.len() == found.len()
        });
        assert_eq!(links.take_changed(), found);
    }

    #[test]
    fn a_photo_says_which_other_drives_its_links_lead_to() {
        let (tmp, root, away) = apart();
        let _nas = Nas::at(&away);
        let photo = photo(&root, "a");
        assert_eq!(linked_drives(&photo), Vec::<PathBuf>::new());
        // A sidecar that has come since the scan, in another letter case.
        symlink(away.join("a.xmp"), root.join("a.XMP")).unwrap();
        let away = fs::canonicalize(away).unwrap();
        assert_eq!(linked_drives(&photo), std::slice::from_ref(&away));
        // A view-only file of the same name has no sidecar, so that one isn't its own.
        fs::write(root.join("a.png"), b"").unwrap();
        let view_only = crate::pair([root.join("a.png")]).remove(0);
        assert_eq!(linked_drives(&view_only), Vec::<PathBuf>::new());
        // A link that stays on the folder's own drive says nothing.
        fs::remove_file(root.join("a.XMP")).unwrap();
        fs::write(tmp.path().join("near.jpg"), b"").unwrap();
        fs::remove_file(root.join("a.jpg")).unwrap();
        symlink(tmp.path().join("near.jpg"), root.join("a.jpg")).unwrap();
        assert_eq!(linked_drives(&photo), Vec::<PathBuf>::new());
        fs::remove_file(root.join("a.jpg")).unwrap();
        symlink(away.join("a.xmp"), root.join("a.jpg")).unwrap();
        assert_eq!(linked_drives(&photo), [away]);
    }

    #[test]
    fn a_linked_folder_is_the_one_on_a_drive_inside_another() {
        let (_tmp, root, away) = apart();
        fs::create_dir_all(away.join("share/shoot")).unwrap();
        fs::write(away.join("share/shoot/a.jpg"), b"").unwrap();
        fs::remove_file(root.join("a.jpg")).unwrap();
        symlink(away.join("share/shoot/a.jpg"), root.join("a.jpg")).unwrap();
        let (_outer, _inner) = (Nas::at(&away), Nas::at(&away.join("share")));
        let photo = pair([root.join("a.jpg")]).remove(0);
        assert_eq!(linked_drives(&photo), std::slice::from_ref(&away));
        assert_eq!(linked_folders(&photo), [away.join("share/shoot")]);
    }

    #[test]
    fn a_photos_link_to_another_drive_is_a_file_without_asking_that_drive() {
        let (_tmp, root, away) = apart();
        fs::create_dir(away.join("folder")).unwrap();
        let nas = Nas::at(&away);
        // A link of another name is asked about, as it may lead to a folder.
        symlink(away.join("folder"), root.join("folder")).unwrap();
        assert!(!is_file(&root.join("folder")));
        // So is a photo's link that stays on the folder's own drive.
        symlink(root.join("gone.jpg"), root.join("b.jpg")).unwrap();
        assert!(!is_file(&root.join("b.jpg")));
        symlink(away.join("a.jpg"), root.join("c.jpg")).unwrap();
        nas.stop();
        assert!(is_file(&root.join("c.jpg")));
    }

    #[test]
    fn a_link_leads_to_the_deepest_drive_on_its_way() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        for folder in ["shoot", "nas/deep/share", "disk"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        let mounts = [
            PathBuf::from("/"),
            root.join("nas"),
            root.join("nas/deep/share"),
            root.join("disk"),
        ];
        symlink(root.join("disk"), root.join("shortcut")).unwrap();
        let drive = |to: &str| {
            let link = root.join("shoot/a.jpg");
            _ = fs::remove_file(&link);
            symlink(to, &link).unwrap();
            drive_of(&link, &root.join("shoot"), &mounts).0
        };
        assert_eq!(drive("b.jpg"), Path::new("/"));
        // Nothing under the first drive is looked at, so what is under it makes no difference.
        assert_eq!(drive("../nas/deep/share/a.jpg"), root.join("nas"));
        assert_eq!(drive("./../disk/a.jpg"), root.join("disk"));
        assert_eq!(drive("../shortcut/a.jpg"), root.join("disk"));
        let absolute = root.join("shortcut/a.jpg");
        assert_eq!(drive(absolute.to_str().unwrap()), root.join("disk"));
        // A link to itself.
        assert_eq!(drive("a.jpg"), Path::new("/"));
        // A folder on the same drive as the link's own is walked on past.
        let own = root.join("nas/deep");
        fs::remove_file(root.join("shoot/a.jpg")).unwrap();
        symlink("share/a.jpg", own.join("a.jpg")).unwrap();
        symlink(own.join("share/a.jpg"), own.join("b.jpg")).unwrap();
        for link in ["a.jpg", "b.jpg"] {
            let found = drive_of(&own.join(link), &own, &mounts).0;
            assert_eq!(found, root.join("nas/deep/share"), "{link}");
        }
    }
}

/// Drives made up for tests, which can stop answering, as a network drive does.
#[cfg(any(test, feature = "test-drives"))]
pub mod test_drives {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
    use std::time::{Duration, Instant};

    use crate::mounts;

    /// A made-up drive, as `DRIVES` keeps it.
    struct State {
        folder: PathBuf,
        stopped: bool,
        /// How many threads wait for it.
        waiting: usize,
    }

    static DRIVES: Mutex<Vec<State>> = Mutex::new(Vec::new());
    static CHANGED: Condvar = Condvar::new();
    /// How long a thread waits for a stopped drive before it panics. Longer than a test waits.
    const LONGEST: Duration = Duration::from_secs(180);

    fn drives() -> MutexGuard<'static, Vec<State>> {
        // A test that failed while it held the lock leaves the list whole.
        DRIVES.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// A folder that counts as a drive of its own, until this is dropped.
    pub struct Drive(PathBuf);

    impl Drive {
        /// # Panics
        /// When the folder isn't there.
        pub fn at(folder: &Path) -> Drive {
            let folder = fs::canonicalize(folder).expect("the folder is there");
            drives().push(State {
                folder: folder.clone(),
                stopped: false,
                waiting: 0,
            });
            Drive(folder)
        }

        /// Whatever asks the drive for a file waits from now on.
        pub fn stop(&self) {
            self.set(true);
        }

        pub fn start(&self) {
            self.set(false);
        }

        /// How many threads wait for it.
        pub fn waiting(&self) -> usize {
            let drives = drives();
            let drive = drives.iter().find(|drive| drive.folder == self.0);
            drive.map_or(0, |drive| drive.waiting)
        }

        fn set(&self, stopped: bool) {
            if let Some(drive) = drives().iter_mut().find(|drive| drive.folder == self.0) {
                drive.stopped = stopped;
            }
            CHANGED.notify_all();
        }
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            drives().retain(|drive| drive.folder != self.0);
            CHANGED.notify_all();
        }
    }

    /// The made-up drives' top folders.
    pub(crate) fn points() -> Vec<PathBuf> {
        drives().iter().map(|drive| drive.folder.clone()).collect()
    }

    /// Waits as long as the file at `path`, or the one it links to, is on a drive that has stopped.
    pub(crate) fn wait(path: &Path) {
        let to = fs::read_link(path).map(|to| path.parent().unwrap_or(path).join(to));
        let to = to.unwrap_or_else(|_| path.to_owned());
        let to = mounts::real(&to).unwrap_or(to);
        let mut drives = drives();
        // The drive that holds it, while it's stopped.
        let stopped = |drives: &[State]| {
            let holds = |drive: &State| drive.stopped && to.starts_with(&drive.folder);
            drives.iter().position(holds)
        };
        // A test that lets this wait for good would hang, so it fails instead.
        let until = Instant::now() + LONGEST;
        while let Some(i) = stopped(&drives) {
            let folder = drives[i].folder.clone();
            let left = until.saturating_duration_since(Instant::now());
            assert!(!left.is_zero(), "{} never started", folder.display());
            drives[i].waiting += 1;
            drives = CHANGED
                .wait_timeout(drives, left)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
            if let Some(drive) = drives.iter_mut().find(|drive| drive.folder == folder) {
                drive.waiting -= 1;
            }
        }
    }
}
