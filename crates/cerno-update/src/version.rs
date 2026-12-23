//! Cerno's version numbers, such as 0.2.0, and which of two is newer.

use std::fmt;

/// A version of Cerno: three numbers, compared from the left.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Version {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
}

impl Version {
    /// The version of this Cerno.
    pub fn current() -> Version {
        Version::parse(env!("CARGO_PKG_VERSION")).expect("Cargo.toml has a plain version")
    }

    /// The version `text` names, as in `0.2.0` or a tag such as `v0.2.0`. None for anything else,
    /// a test build such as `0.2.0-rc.1` included, since those are never offered (D-78).
    pub fn parse(text: &str) -> Option<Version> {
        let text = text.strip_prefix('v').unwrap_or(text);
        let mut numbers = text.split('.').map(|part| {
            // No sign, space or leading zero, which `parse` would take.
            let plain = !part.is_empty()
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part == "0" || !part.starts_with('0'));
            plain.then(|| part.parse().ok()).flatten()
        });
        let version = Version {
            major: numbers.next()??,
            minor: numbers.next()??,
            patch: numbers.next()??,
        };
        numbers.next().is_none().then_some(version)
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(major: u64, minor: u64, patch: u64) -> Version {
        Version {
            major,
            minor,
            patch,
        }
    }

    #[test]
    fn a_version_and_a_tag_read_the_same() {
        assert_eq!(Version::parse("0.2.0"), Some(v(0, 2, 0)));
        assert_eq!(Version::parse("v0.2.0"), Some(v(0, 2, 0)));
        assert_eq!(Version::parse("v10.20.30"), Some(v(10, 20, 30)));
    }

    #[test]
    fn test_builds_and_other_text_are_not_versions() {
        for text in [
            "",
            "v",
            "0.2",
            "0.2.0.1",
            "0.2.0-rc.1",
            "v0.2.0-beta",
            "0.2.x",
            "0.02.0",
            "+0.2.0",
            "0. 2.0",
            "vv0.2.0",
            "0..2",
            "99999999999999999999.0.0",
        ] {
            assert_eq!(Version::parse(text), None, "{text:?}");
        }
    }

    #[test]
    fn versions_compare_number_by_number() {
        assert!(v(0, 10, 0) > v(0, 9, 9));
        assert!(v(1, 0, 0) > v(0, 99, 99));
        assert!(v(0, 2, 1) > v(0, 2, 0));
        assert_eq!(v(0, 2, 0), v(0, 2, 0));
    }

    #[test]
    fn this_cerno_has_a_version() {
        assert_eq!(Version::current().to_string(), env!("CARGO_PKG_VERSION"));
    }
}
