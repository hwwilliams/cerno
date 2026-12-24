//! The computer's own time zone, found as chrono's `Local` found it before Cerno moved to jiff
//! (D-164).

use std::cell::Cell;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// How long a zone is used before Cerno checks whether `TZ` or `/etc/localtime` has changed.
const RECHECK: Duration = Duration::from_secs(1);

/// The zone last found, and what it was found from.
struct Found {
    checked: Instant,
    source: Source,
    zone: TimeZone,
}

/// What the zone is found from: the value of `TZ`, and when `/etc/localtime` last changed. The
/// zone is looked up again when either changes, as chrono did.
#[derive(PartialEq)]
struct Source {
    tz: Option<OsString>,
    localtime: Option<SystemTime>,
}

impl Source {
    fn now() -> Source {
        Source {
            tz: std::env::var_os("TZ"),
            localtime: fs::symlink_metadata("/etc/localtime")
                .and_then(|meta| meta.modified())
                .ok(),
        }
    }

    fn zone(&self) -> TimeZone {
        find(self.tz.as_deref(), Path::new("/etc/timezone"))
    }
}

static FOUND: Mutex<Option<Found>> = Mutex::new(None);

thread_local! {
    /// Whether this thread holds `FOUND`. It stays set when a panic comes from inside, so the
    /// panic hook doesn't wait for a lock that its own thread holds.
    static HOLDING: Cell<bool> = const { Cell::new(false) };
}

/// The computer's time zone. It comes from `TZ`, or from `/etc/localtime` when `TZ` isn't set or
/// names no zone. Then it comes from the name in `/etc/timezone`, and it's UTC when none of them
/// gives a zone. A change to `TZ` or `/etc/localtime` shows within about a second.
pub(crate) fn local() -> TimeZone {
    if HOLDING.get() {
        return Source::now().zone();
    }
    HOLDING.set(true);
    let zone = kept(&mut FOUND.lock().unwrap_or_else(PoisonError::into_inner));
    HOLDING.set(false);
    zone
}

/// The zone in `found`, looked up again when it's a second old and its source has changed.
fn kept(found: &mut Option<Found>) -> TimeZone {
    let now = Instant::now();
    if let Some(last) = found
        && now - last.checked < RECHECK
    {
        return last.zone.clone();
    }
    let source = Source::now();
    if let Some(last) = found
        && last.source == source
    {
        last.checked = now;
        return last.zone.clone();
    }
    let zone = source.zone();
    *found = Some(Found {
        checked: now,
        source,
        zone: zone.clone(),
    });
    zone
}

/// The time now in the computer's time zone.
pub(crate) fn now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(local())
}

/// The zone with `tz` as the value of `TZ`. jiff alone gives up when `TZ` names no zone, and it
/// doesn't read `names`, a file holding a zone's name, such as `/etc/timezone`. It also keeps the
/// zone it finds for five minutes, which this way of asking skips.
fn find(tz: Option<&OsStr>, names: &Path) -> TimeZone {
    TimeZone::try_system_with_tz_env(tz.map(OsStr::as_encoded_bytes))
        .or_else(|_| TimeZone::try_system_with_tz_env(None))
        .ok()
        .or_else(|| named_in(names))
        .unwrap_or(TimeZone::UTC)
}

/// The zone named in the file at `path`, such as `Europe/Berlin`.
fn named_in(path: &Path) -> Option<TimeZone> {
    TimeZone::get(fs::read_to_string(path).ok()?.trim()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tz_that_names_no_zone_leaves_the_systems_zone() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("timezone");
        let system = find(None, &missing);
        assert_eq!(find(Some(OsStr::new("Not/A_Zone")), &missing), system);
        let berlin = find(Some(OsStr::new("Europe/Berlin")), &missing);
        assert_eq!(berlin.iana_name(), Some("Europe/Berlin"));
    }

    #[test]
    fn a_zone_can_come_from_its_name_in_a_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("timezone");
        assert_eq!(named_in(&file), None);
        fs::write(&file, "America/New_York\n").unwrap();
        let zone = named_in(&file).unwrap();
        assert_eq!(zone.iana_name(), Some("America/New_York"));
        fs::write(&file, "Nowhere\n").unwrap();
        assert_eq!(named_in(&file), None);
    }

    #[test]
    fn the_local_zone_is_the_systems() {
        let tmp = tempfile::tempdir().unwrap();
        let tz = std::env::var_os("TZ");
        assert_eq!(local(), find(tz.as_deref(), &tmp.path().join("none")));
    }
}
