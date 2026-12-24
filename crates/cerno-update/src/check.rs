//! Asks GitHub for the latest published release and says whether it's newer than this Cerno
//! (D-134). When it is, a second request reads what changed in the versions between (#184).

use std::time::Duration;

use serde_json::Value;

use crate::changes::{self, Changes};
use crate::http::{self, Client};
use crate::{Error, Newer, Release, Version, release};

/// GitHub's address for Cerno's releases. The latest one is under `/latest` there, which never
/// gives a draft or a pre-release.
pub const RELEASES: &str = "https://api.github.com/repos/hwwilliams/cerno/releases";

/// The most of GitHub's answer about one release that's read. A release's description runs to a
/// few kilobytes.
const MOST: u64 = 1 << 20;

/// The longest that request may take, the answer included.
const TOTAL: Duration = Duration::from_secs(60);

/// How many releases the list is asked for, the newest ones. GitHub gives up to 100 at a time.
const LISTED: usize = 30;

/// The most of the list that's read. GitHub limits a description to 125,000 characters.
const MOST_LISTED: u64 = 4 << 20;

/// The longest the list may take. The update is offered without it, so it isn't waited for long.
const LIST_TOTAL: Duration = Duration::from_secs(20);

const ACCEPT: &str = "application/vnd.github+json";

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// A release newer than this Cerno.
    Newer(Newer),
    /// Nothing newer, or no release at all yet.
    UpToDate,
}

/// Asks `releases`, GitHub's address for the releases, whether the latest is newer than `current`.
/// When it is, it also asks for the changes in the versions between them. The newer release is
/// given even when that list can't be read.
pub fn check(client: &Client, releases: &str, current: Version) -> Result<Checked, Error> {
    // GitHub answers 404 when the repository has no published release.
    let latest = client.get(&format!("{releases}/latest"), ACCEPT, Some(TOTAL))?;
    let Some(mut response) = latest else {
        return Ok(Checked::UpToDate);
    };
    let release = Release::from_json(&http::read_small(&mut response, MOST)?)?;
    if release.version <= current {
        return Ok(Checked::UpToDate);
    }
    // An error gives no other version, and says that the list isn't whole.
    let (others, whole) = list(client, releases, current).unwrap_or_default();
    let newer = Newer::new(release, others, whole, current);
    Ok(Checked::Newer(newer))
}

/// The changes in the newest releases at `releases`, and whether they go back as far as `current`.
/// Drafts, pre-releases and tags that aren't versions are left out.
fn list(client: &Client, releases: &str, current: Version) -> Result<(Vec<Changes>, bool), Error> {
    let url = format!("{releases}?per_page={LISTED}");
    let mut response = client
        .get(&url, ACCEPT, Some(LIST_TOTAL))?
        .ok_or_else(|| Error::Answer("there's no list of releases".into()))?;
    let json = http::read_small(&mut response, MOST_LISTED)?;
    let listed: Vec<Value> =
        serde_json::from_slice(&json).map_err(|e| Error::Answer(e.to_string()))?;
    let changes = |value: &Value| {
        let text = |key: &str| value.get(key).and_then(Value::as_str);
        Some(Changes {
            version: Version::parse(text("tag_name")?)?,
            text: changes::of_release(text("body").unwrap_or_default()),
        })
    };
    let published = listed.iter().filter(|value| release::is_published(value));
    let changes: Vec<Changes> = published.filter_map(changes).collect();
    // The list goes by date, so a late fix to an older version says nothing about the rest.
    let whole = listed.len() < LISTED || changes.iter().any(|c| c.version == current);
    Ok((changes, whole))
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::http::server::{Answer, Server};
    use crate::release::tests::release_json;

    const RELEASES: &str = "/repos/hwwilliams/cerno/releases";
    const PATH: &str = "/repos/hwwilliams/cerno/releases/latest";
    const LIST: &str = "/repos/hwwilliams/cerno/releases?per_page=30";

    fn v(text: &str) -> Version {
        Version::parse(text).unwrap()
    }

    /// A server whose latest release is `tag`.
    fn server_with(tag: &str) -> Server {
        server_answering(Answer::ok(release_json(tag, &[])))
    }

    fn server_answering(answer: Answer) -> Server {
        let server = Server::start();
        server.answer(PATH, answer);
        server
    }

    /// What a check of `server` finds, from Cerno 0.1.0.
    fn check_from_0_1(server: &Server) -> Result<Checked, Error> {
        check(&Client::plain(), &server.url(RELEASES), v("0.1.0"))
    }

    #[track_caller]
    fn assert_unreachable(checked: Result<Checked, Error>) {
        assert!(matches!(checked, Err(Error::Unreachable(_))), "{checked:?}");
    }

    #[test]
    fn a_newer_release_is_offered() {
        let server = server_with("v0.2.0");
        let checked = check_from_0_1(&server).unwrap();
        let Checked::Newer(newer) = checked else {
            panic!("{checked:?}");
        };
        assert_eq!(newer.release.version, v("0.2.0"));
        assert_eq!(server.paths(), [PATH, LIST]);
    }

    /// A release of `tag` whose notes list `change` above the install steps.
    fn with_change(tag: &str, change: &str) -> Value {
        let mut release: Value = serde_json::from_str(&release_json(tag, &[])).unwrap();
        release["body"] = format!("### Added\n\n- {change}\n\n## Install\n\nDownload it.").into();
        release
    }

    /// The versions a check from Cerno 0.1.0 lists with their changes, and whether those are all.
    #[track_caller]
    fn listed(server: &Server) -> (Vec<(String, String)>, bool) {
        let checked = check_from_0_1(server).unwrap();
        let Checked::Newer(newer) = checked else {
            panic!("{checked:?}");
        };
        let versions = newer.versions();
        let versions = versions.map(|(version, text)| (version.to_string(), text.to_owned()));
        (versions.collect(), newer.whole)
    }

    fn change(version: &str, change: &str) -> (String, String) {
        (version.into(), format!("### Added\n\n- {change}"))
    }

    #[test]
    fn an_update_past_two_releases_brings_the_changes_of_both() {
        let server = server_answering(Answer::ok(with_change("v0.3.0", "Third.").to_string()));
        let mut draft = with_change("v0.2.5", "Draft.");
        draft["draft"] = true.into();
        let mut test_build = with_change("v0.2.6", "Test build.");
        test_build["prerelease"] = true.into();
        // Its files don't matter here, since only the latest is installed.
        let mut second = with_change("v0.2.0", "Second.");
        second["assets"] = Value::Null;
        let list = Value::from(vec![
            draft,
            with_change("v0.4.0", "Not offered."),
            second,
            with_change("v0.3.0", "Third."),
            test_build,
            with_change("v0.3.0-rc.1", "Not a version."),
            with_change("v0.1.0", "First."),
        ]);
        server.answer(LIST, Answer::ok(list.to_string()));
        let expected = vec![change("0.3.0", "Third."), change("0.2.0", "Second.")];
        assert_eq!(listed(&server), (expected, true));
    }

    #[test]
    fn a_list_that_cant_be_read_still_offers_the_release_with_its_own_changes() {
        let latest = with_change("v0.3.0", "Third.").to_string();
        let mut huge = b"[]".to_vec();
        huge.resize(MOST_LISTED as usize + 1, b' ');
        let cut_short = Answer {
            claimed_length: Some(100),
            ..Answer::ok("[]")
        };
        for answer in [
            Answer::status(404, "no"),
            Answer::status(403, "no"),
            Answer::status(500, "no"),
            Answer::ok("{}"),
            Answer::ok("not json"),
            Answer::ok(huge),
            cut_short,
        ] {
            let server = server_answering(Answer::ok(latest.clone()));
            server.answer(LIST, answer);
            let expected = vec![change("0.3.0", "Third.")];
            assert_eq!(listed(&server), (expected, false));
        }
    }

    #[test]
    fn a_full_list_that_ends_before_this_version_isnt_the_whole_one() {
        let latest = with_change("v0.99.0", "Latest.").to_string();
        // A late fix to an older version doesn't make it whole.
        for (oldest, whole) in [("v0.2.0", false), ("v0.0.5", false), ("v0.1.0", true)] {
            let server = server_answering(Answer::ok(latest.clone()));
            let mut list: Vec<_> = (1..LISTED)
                .map(|n| with_change(&format!("v0.{}.0", 99 - n), "Older."))
                .collect();
            list.push(with_change(oldest, "Oldest."));
            server.answer(LIST, Answer::ok(Value::from(list).to_string()));
            assert_eq!(listed(&server).1, whole, "{oldest}");
        }
    }

    #[test]
    fn the_same_or_an_older_release_isnt_offered() {
        let server = server_with("v0.2.0");
        for current in ["0.2.0", "0.3.0", "1.0.0"] {
            let checked = check(&Client::plain(), &server.url(RELEASES), v(current));
            assert_eq!(checked.unwrap(), Checked::UpToDate, "{current}");
        }
        // The list isn't asked for.
        assert_eq!(server.paths(), [PATH; 3]);
    }

    #[test]
    fn no_release_at_all_is_up_to_date() {
        let checked = check_from_0_1(&Server::start());
        assert_eq!(checked.unwrap(), Checked::UpToDate);
    }

    #[test]
    fn an_answer_that_isnt_a_release_is_passed_on() {
        let checked = check_from_0_1(&server_answering(Answer::ok("{}")));
        assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
    }

    #[test]
    fn a_server_that_refuses_or_fails_gives_an_answer_that_cant_be_used() {
        for status in [403, 500, 503] {
            let checked = check_from_0_1(&server_answering(Answer::status(status, "no")));
            assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
        }
    }

    #[test]
    fn a_closed_port_is_unreachable() {
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let url = format!("http://127.0.0.1:{port}{RELEASES}");
        assert_unreachable(check(&Client::plain(), &url, v("0.1.0")));
    }

    #[test]
    fn an_answer_cut_short_is_unreachable() {
        let json = release_json("v0.2.0", &[]);
        let answer = Answer {
            claimed_length: Some(json.len() + 100),
            ..Answer::ok(json)
        };
        assert_unreachable(check_from_0_1(&server_answering(answer)));
    }

    #[test]
    fn a_huge_answer_isnt_read() {
        // A newer release, padded past the limit with spaces that JSON allows.
        let mut json = release_json("v0.2.0", &[]).into_bytes();
        json.resize(MOST as usize + 1, b' ');
        let answer = Answer::ok(json);
        let checked = check_from_0_1(&server_answering(answer));
        assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
    }

    #[test]
    fn the_real_client_never_sends_plain_http() {
        let server = server_with("v0.2.0");
        let checked = check(&Client::new(), &server.url(RELEASES), v("0.1.0"));
        assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
        assert!(server.asked().is_empty());
    }

    #[test]
    fn the_real_client_talks_tls() {
        // The server speaks plain HTTP, so the handshake fails after rustls and the system's
        // certificates are set up.
        let server = server_with("v0.2.0");
        let url = server.url(RELEASES).replace("http://", "https://");
        assert_unreachable(check(&Client::new(), &url, v("0.1.0")));
    }

    #[test]
    fn the_requests_name_cerno_and_nothing_else() {
        let server = server_with("v0.2.0");
        check_from_0_1(&server).unwrap();
        let asked = server.asked();
        let lines: Vec<_> = asked.iter().map(|request| &request.line).collect();
        assert_eq!(
            lines,
            [
                &format!("GET {PATH} HTTP/1.1"),
                &format!("GET {LIST} HTTP/1.1")
            ]
        );
        for request in asked {
            let mut headers = request.headers;
            // ureq may name the encodings it takes, which tells nothing about the computer.
            headers.retain(|header| !header.starts_with("accept-encoding:"));
            headers.sort();
            let host = server.url("").replace("http://", "");
            assert_eq!(
                headers,
                [
                    "accept: application/vnd.github+json".to_owned(),
                    format!("host: {host}"),
                    "user-agent: Cerno".to_owned(),
                ]
            );
        }
    }
}
