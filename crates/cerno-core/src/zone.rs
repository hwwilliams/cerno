//! The computer's own time zone, found as chrono's `Local` found it before Cerno moved to jiff
//! (D-164).

use std::cell::Cell;
use std::ffi::OsStr;
use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use jiff::tz::TimeZone;
use jiff::{Timestamp, ZonedDateTime};

/// How long jiff keeps the zone it found before Cerno asks it to look again. jiff alone keeps it
/// for five minutes.
const RECHECK: Duration = Duration::from_secs(1);

thread_local! {
    /// When this thread last asked jiff to look for the zone again.
    static CHECKED: Cell<Option<Instant>> = const { Cell::new(None) };
}

/// The computer's time zone. It comes from `TZ`, or from `/etc/localtime` when `TZ` isn't set or
/// names no zone. Then it comes from the name in `/etc/timezone`, and it's UTC when none of them
/// gives a zone. A change to any of them shows within about a second.
pub(crate) fn local() -> TimeZone {
    CHECKED.with(|checked| {
        let now = Instant::now();
        if checked.get().is_none_or(|at| now - at >= RECHECK) {
            jiff::tz::reset_system_time_zone_cache();
            checked.set(Some(now));
        }
    });
    TimeZone::try_system().unwrap_or_else(|_| {
        let tz = std::env::var_os("TZ");
        fallback(tz.as_deref(), Path::new("/etc/timezone"))
    })
}

/// The time now in the computer's time zone.
pub(crate) fn now() -> ZonedDateTime {
    Timestamp::now().to_zoned_datetime(local())
}

/// The zone when jiff finds none with `tz` as the value of `TZ`. jiff gives up when `TZ` names no
/// zone, and it doesn't read `names`, a file holding a zone's name, such as `/etc/timezone`.
fn fallback(tz: Option<&OsStr>, names: &Path) -> TimeZone {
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
        let system = fallback(None, &missing);
        assert_eq!(fallback(Some(OsStr::new("Not/A_Zone")), &missing), system);
        let berlin = fallback(Some(OsStr::new("Europe/Berlin")), &missing);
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
        assert_eq!(local(), fallback(tz.as_deref(), &tmp.path().join("none")));
    }
}
