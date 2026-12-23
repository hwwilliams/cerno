//! Asks GitHub for the latest published release and says whether it's newer than this Cerno
//! (D-134).

use std::time::Duration;

use crate::http::{self, Client};
use crate::{Error, Release, Version};

/// GitHub's address for Cerno's latest release. It never gives a draft or a pre-release.
pub const LATEST: &str = "https://api.github.com/repos/hwwilliams/cerno/releases/latest";

/// The most of GitHub's answer that's read. A release's description runs to a few kilobytes.
const MOST: u64 = 1 << 20;

/// The longest a check may take, the answer included.
const TOTAL: Duration = Duration::from_secs(60);

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Checked {
    /// A release newer than this Cerno.
    Newer(Release),
    /// Nothing newer, or no release at all yet.
    UpToDate,
}

/// Asks `url`, GitHub's address for the latest release, whether there is one newer than
/// `current`.
pub fn check(client: &Client, url: &str, current: Version) -> Result<Checked, Error> {
    // GitHub answers 404 when the repository has no published release.
    let Some(mut response) = client.get(url, "application/vnd.github+json", Some(TOTAL))? else {
        return Ok(Checked::UpToDate);
    };
    let release = Release::from_json(&http::read_small(&mut response, MOST)?)?;
    Ok(if release.version > current {
        Checked::Newer(release)
    } else {
        Checked::UpToDate
    })
}

#[cfg(test)]
mod tests {
    use std::net::TcpListener;

    use super::*;
    use crate::http::server::{Answer, Server};
    use crate::release::tests::release_json;

    const PATH: &str = "/repos/hwwilliams/cerno/releases/latest";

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
        check(&Client::plain(), &server.url(PATH), v("0.1.0"))
    }

    #[track_caller]
    fn assert_unreachable(checked: Result<Checked, Error>) {
        assert!(matches!(checked, Err(Error::Unreachable(_))), "{checked:?}");
    }

    #[test]
    fn a_newer_release_is_offered() {
        let server = server_with("v0.2.0");
        let checked = check_from_0_1(&server).unwrap();
        let Checked::Newer(release) = checked else {
            panic!("{checked:?}");
        };
        assert_eq!(release.version, v("0.2.0"));
        assert_eq!(server.paths(), [PATH]);
    }

    #[test]
    fn the_same_or_an_older_release_isnt_offered() {
        let server = server_with("v0.2.0");
        for current in ["0.2.0", "0.3.0", "1.0.0"] {
            let checked = check(&Client::plain(), &server.url(PATH), v(current));
            assert_eq!(checked.unwrap(), Checked::UpToDate, "{current}");
        }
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
        let url = format!("http://127.0.0.1:{port}{PATH}");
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
        let checked = check(&Client::new(), &server.url(PATH), v("0.1.0"));
        assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
        assert!(server.asked().is_empty());
    }

    #[test]
    fn the_real_client_talks_tls() {
        // The server speaks plain HTTP, so the handshake fails after rustls and the system's
        // certificates are set up.
        let server = server_with("v0.2.0");
        let url = server.url(PATH).replace("http://", "https://");
        assert_unreachable(check(&Client::new(), &url, v("0.1.0")));
    }

    #[test]
    fn the_request_names_cerno_and_nothing_else() {
        let server = Server::start();
        check_from_0_1(&server).unwrap();
        let [request] = &server.asked()[..] else {
            panic!("{:?}", server.asked());
        };
        assert_eq!(request.line, format!("GET {PATH} HTTP/1.1"));
        let mut headers = request.headers.clone();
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
