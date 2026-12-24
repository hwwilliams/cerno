//! The window's side of updating: the check when Cerno starts, and Check now in Settings (D-134).
//! The steps themselves are in the cerno-update crate.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cerno_update::{Checked, Client, Error, Newer, RELEASES, Version};
use eframe::egui;

use crate::task::Task;

/// The storage key for when a check last reached GitHub, in seconds since 1970.
pub const CHECKED_AT: &str = "update_checked_at";

/// The changelog on GitHub, for a person to read (D-172).
pub const CHANGELOG_PAGE: &str = concat!(env!("CARGO_PKG_REPOSITORY"), "/blob/main/CHANGELOG.md");

/// What a dialog's link to it says.
pub(crate) const CHANGELOG_LINK: &str = "See the changelog on GitHub";

/// The storage key for the newer release that check found and the changes up to it, as JSON.
pub const FOUND: &str = "update_found";

/// How long after a check that reached GitHub the next start checks again (D-134).
const DAY: u64 = 24 * 60 * 60;

/// How long the window is open before the check at start, so the first screen of thumbnails
/// never waits on it (D-09).
const START_AFTER: Duration = Duration::from_secs(3);

/// Asks whether there's a release newer than this Cerno.
pub type Checker = Arc<dyn Fn() -> Result<Checked, Error> + Send + Sync>;

/// The check against Cerno's releases on GitHub.
pub fn github() -> Checker {
    Arc::new(|| cerno_update::check(&Client::new(), RELEASES, Version::current()))
}

/// What the About section says about the last Check now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    Checking,
    UpToDate,
    Newer(Version),
    /// It failed, and why.
    Failed(String),
}

/// What Cerno knows about newer versions.
pub struct Updates {
    /// None in a window that never checks, such as a test's.
    checker: Option<Checker>,
    /// The newest release found that's newer than this Cerno, with the changes up to it.
    newer: Option<Newer>,
    /// When a check last reached GitHub, in seconds since 1970.
    checked_at: Option<u64>,
    /// A check on its own thread. It holds no files, so it's left to end by itself when the window
    /// closes.
    running: Option<Task<Result<Checked, Error>>>,
    /// How the last Check now went. Checking while one runs, so it shows what that one finds.
    line: Option<Line>,
    /// The check at start has started, or wasn't wanted.
    started: bool,
    /// How long the window is open before the check at start. A field, so a test needn't wait.
    pub(crate) start_after: Duration,
    /// The time now, in seconds since 1970. A field, so a test can set the clock.
    pub(crate) clock: fn() -> u64,
}

impl Default for Updates {
    fn default() -> Updates {
        Updates {
            checker: None,
            newer: None,
            checked_at: None,
            running: None,
            line: None,
            started: false,
            start_after: START_AFTER,
            clock: now,
        }
    }
}

impl Updates {
    /// Checks with `checker` from now on.
    pub fn set_checker(&mut self, checker: Checker) {
        self.checker = Some(checker);
    }

    /// Takes what the last check found from `storage`. A release that isn't newer than this Cerno
    /// any more, such as after an update, is dropped.
    pub fn load(&mut self, storage: &dyn eframe::Storage) {
        self.checked_at = storage.get_string(CHECKED_AT).and_then(|t| t.parse().ok());
        self.newer = storage
            .get_string(FOUND)
            .and_then(|json| Newer::from_json(&json, Version::current()));
    }

    pub fn save(&self, storage: &mut dyn eframe::Storage) {
        match self.checked_at {
            Some(time) => storage.set_string(CHECKED_AT, time.to_string()),
            None => storage.remove_string(CHECKED_AT),
        }
        match &self.newer {
            Some(newer) => storage.set_string(FOUND, newer.to_json()),
            None => storage.remove_string(FOUND),
        }
    }

    /// Takes in a check that has ended, and starts the check at start once the window has been
    /// open a while. That check runs only when `wanted` and a day has passed since the last one
    /// that reached GitHub. Call it each frame.
    pub fn update(&mut self, ctx: &egui::Context, wanted: bool) {
        self.poll();
        if self.started {
            return;
        }
        let open_for = Duration::from_secs_f64(ctx.input(|i| i.time).max(0.0));
        if open_for < self.start_after {
            ctx.request_repaint_after(self.start_after - open_for);
            return;
        }
        self.started = true;
        let now = (self.clock)();
        // A clock set back counts as a day gone by.
        let recent = self
            .checked_at
            .is_some_and(|time| time <= now && now - time < DAY);
        // Check now has taken its place, when it was pressed first.
        if wanted && !recent && self.line.is_none() {
            self.start(ctx);
        }
    }

    /// Leaves out the check at start, for when Cerno can't tell whether it's wanted (D-134).
    pub fn skip_check_at_start(&mut self) {
        self.started = true;
    }

    /// Checks now, for the Check now button. A check already running is shown when it ends.
    pub fn check_now(&mut self, ctx: &egui::Context) {
        if self.checker.is_none() {
            self.line = Some(Line::Failed("this Cerno doesn't check for updates".into()));
            return;
        }
        self.line = Some(Line::Checking);
        if self.running.is_none() {
            self.start(ctx);
        }
    }

    /// The newest release found that's newer than this Cerno, with the changes up to it.
    pub fn newer(&self) -> Option<&Newer> {
        self.newer.as_ref()
    }

    /// What the About section says about the last Check now. None before the first.
    pub fn line(&self) -> Option<&Line> {
        self.line.as_ref()
    }

    fn start(&mut self, ctx: &egui::Context) {
        if let Some(checker) = self.checker.clone() {
            self.running = Some(Task::start_detached(ctx, "update check", move || checker()));
        }
    }

    fn poll(&mut self) {
        let Some(result) = self.running.as_mut().and_then(Task::poll) else {
            return;
        };
        self.running = None;
        if matches!(result, Ok(Ok(_) | Err(Error::Answer(_)))) {
            self.checked_at = Some((self.clock)());
        }
        let line = match result {
            Ok(Ok(Checked::Newer(newer))) => {
                let line = Line::Newer(newer.release.version);
                self.newer = Some(match &self.newer {
                    Some(kept) => newer.or_kept(kept, Version::current()),
                    None => newer,
                });
                line
            }
            Ok(Ok(Checked::UpToDate)) => {
                self.newer = None;
                Line::UpToDate
            }
            Ok(Err(e)) => Line::Failed(e.to_string()),
            Err(_) => Line::Failed("the check stopped partway".into()),
        };
        // A check at start that fails shows nothing (D-134).
        if self.line == Some(Line::Checking) {
            self.line = Some(line);
        }
    }
}

/// The time now, in seconds since 1970.
fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Instant;

    use cerno_update::Release;
    use eframe::Storage;

    use super::*;

    /// A release of `version`, with no files.
    fn release(version: &str) -> Newer {
        Newer::from(Release {
            version: Version::parse(version).unwrap(),
            page: format!("https://github.com/hwwilliams/cerno/releases/tag/v{version}"),
            changes: "- Something new.".into(),
            files: Vec::new(),
        })
    }

    /// A checker that gives `answer`, and the number of times it was asked.
    fn checker(answer: fn() -> Result<Checked, Error>) -> (Checker, Arc<AtomicUsize>) {
        let asked = Arc::new(AtomicUsize::new(0));
        let count = asked.clone();
        let checker: Checker = Arc::new(move || {
            count.fetch_add(1, Ordering::Relaxed);
            answer()
        });
        (checker, asked)
    }

    fn newer() -> Result<Checked, Error> {
        Ok(Checked::Newer(release("99.0.0")))
    }

    fn up_to_date() -> Result<Checked, Error> {
        Ok(Checked::UpToDate)
    }

    fn offline() -> Result<Checked, Error> {
        Err(Error::Unreachable("no network".into()))
    }

    fn refused() -> Result<Checked, Error> {
        Err(Error::Answer("the server answered 403".into()))
    }

    const NOW: u64 = 1_800_000_000;

    fn updates(checker: Checker) -> Updates {
        Updates {
            start_after: Duration::ZERO,
            clock: || NOW,
            checker: Some(checker),
            ..Updates::default()
        }
    }

    /// Runs frames until no check is running.
    fn settle(updates: &mut Updates, ctx: &egui::Context, wanted: bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        updates.update(ctx, wanted);
        while updates.running.is_some() {
            assert!(Instant::now() < deadline, "the check never ended");
            std::thread::sleep(Duration::from_millis(1));
            updates.update(ctx, wanted);
        }
    }

    #[test]
    fn the_check_at_start_finds_a_newer_release_and_says_nothing_in_about() {
        let (checker, asked) = checker(newer);
        let mut updates = updates(checker);
        settle(&mut updates, &egui::Context::default(), true);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert_eq!(updates.newer(), Some(&release("99.0.0")));
        assert_eq!(updates.checked_at, Some(NOW));
        assert_eq!(updates.line(), None);
    }

    #[test]
    fn with_the_switch_off_nothing_is_asked_until_check_now() {
        let (checker, asked) = checker(newer);
        let mut updates = updates(checker);
        let ctx = egui::Context::default();
        for _ in 0..5 {
            settle(&mut updates, &ctx, false);
        }
        assert_eq!(asked.load(Ordering::Relaxed), 0);
        updates.check_now(&ctx);
        assert_eq!(updates.line(), Some(&Line::Checking));
        settle(&mut updates, &ctx, false);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert_eq!(
            updates.line(),
            Some(&Line::Newer(release("99.0.0").release.version))
        );
    }

    #[test]
    fn the_check_at_start_waits_for_the_window() {
        let (checker, asked) = checker(up_to_date);
        let mut updates = Updates {
            start_after: Duration::from_secs(3600),
            ..updates(checker)
        };
        updates.update(&egui::Context::default(), true);
        assert!(!updates.started);
        assert_eq!(asked.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_check_within_a_day_isnt_repeated_and_its_release_is_kept() {
        let (checker, asked) = checker(newer);
        let mut first = updates(checker.clone());
        settle(&mut first, &egui::Context::default(), true);
        let mut storage = MemoryStorage::default();
        first.save(&mut storage);

        let mut next = Updates {
            clock: || NOW + DAY - 1,
            ..updates(checker.clone())
        };
        next.load(&storage);
        settle(&mut next, &egui::Context::default(), true);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert_eq!(next.newer(), Some(&release("99.0.0")));

        let mut day_after = Updates {
            clock: || NOW + DAY,
            ..updates(checker)
        };
        day_after.load(&storage);
        settle(&mut day_after, &egui::Context::default(), true);
        assert_eq!(asked.load(Ordering::Relaxed), 2);
    }

    #[test]
    fn a_clock_set_back_checks_again() {
        let (checker, asked) = checker(up_to_date);
        let mut storage = MemoryStorage::default();
        storage.set_string(CHECKED_AT, (NOW + 60).to_string());
        let mut updates = updates(checker);
        updates.load(&storage);
        settle(&mut updates, &egui::Context::default(), true);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn a_failed_check_at_start_shows_nothing_and_tries_again_next_time() {
        let (checker, _) = checker(offline);
        let mut updates = updates(checker);
        settle(&mut updates, &egui::Context::default(), true);
        assert_eq!(updates.line(), None);
        assert_eq!(updates.newer(), None);
        assert_eq!(updates.checked_at, None);
    }

    #[test]
    fn an_answer_that_cant_be_used_still_counts_as_the_check_of_the_day() {
        let (checker, _) = checker(refused);
        let mut updates = updates(checker);
        settle(&mut updates, &egui::Context::default(), true);
        assert_eq!(updates.checked_at, Some(NOW));
        assert_eq!(updates.line(), None);
    }

    #[test]
    fn check_now_pressed_before_the_check_at_start_takes_its_place() {
        let (checker, asked) = checker(offline);
        let mut updates = Updates {
            start_after: Duration::from_secs(3600),
            ..updates(checker)
        };
        let ctx = egui::Context::default();
        updates.check_now(&ctx);
        settle(&mut updates, &ctx, true);
        updates.start_after = Duration::ZERO;
        settle(&mut updates, &ctx, true);
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert!(matches!(updates.line(), Some(Line::Failed(_))));
    }

    #[test]
    fn a_skipped_check_at_start_leaves_check_now_working() {
        let (checker, asked) = checker(up_to_date);
        let mut updates = updates(checker);
        updates.skip_check_at_start();
        let ctx = egui::Context::default();
        settle(&mut updates, &ctx, true);
        assert_eq!(asked.load(Ordering::Relaxed), 0);
        updates.check_now(&ctx);
        settle(&mut updates, &ctx, true);
        assert_eq!(updates.line(), Some(&Line::UpToDate));
    }

    #[test]
    fn check_now_says_when_it_cant_reach_github() {
        let (checker, _) = checker(offline);
        let mut updates = updates(checker);
        let ctx = egui::Context::default();
        updates.check_now(&ctx);
        settle(&mut updates, &ctx, false);
        let Some(Line::Failed(why)) = updates.line() else {
            panic!("{:?}", updates.line());
        };
        assert!(why.contains("can't reach GitHub"), "{why}");
    }

    #[test]
    fn up_to_date_drops_a_release_found_before() {
        let (checker, _) = checker(up_to_date);
        let mut updates = updates(checker);
        updates.newer = Some(release("99.0.0"));
        let ctx = egui::Context::default();
        updates.check_now(&ctx);
        settle(&mut updates, &ctx, true);
        assert_eq!(updates.newer(), None);
        assert_eq!(updates.line(), Some(&Line::UpToDate));
    }

    #[test]
    fn a_kept_release_that_isnt_newer_any_more_is_dropped() {
        let mut storage = MemoryStorage::default();
        let old = release(&Version::current().to_string());
        storage.set_string(FOUND, old.to_json());
        let mut updates = Updates::default();
        updates.load(&storage);
        assert_eq!(updates.newer(), None);
    }

    #[test]
    fn a_window_without_a_checker_never_checks() {
        let mut updates = Updates {
            start_after: Duration::ZERO,
            ..Updates::default()
        };
        let ctx = egui::Context::default();
        updates.update(&ctx, true);
        assert!(updates.running.is_none());
        updates.check_now(&ctx);
        assert!(matches!(updates.line(), Some(Line::Failed(_))));
    }

    #[test]
    fn a_checker_that_panics_fails() {
        let (checker, _) = checker(|| panic!("on purpose"));
        let mut updates = updates(checker);
        let ctx = egui::Context::default();
        updates.check_now(&ctx);
        settle(&mut updates, &ctx, false);
        assert!(matches!(updates.line(), Some(Line::Failed(_))));
    }

    /// eframe's storage, in memory.
    #[derive(Default)]
    struct MemoryStorage(std::collections::HashMap<String, String>);

    impl eframe::Storage for MemoryStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.into(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }
}
