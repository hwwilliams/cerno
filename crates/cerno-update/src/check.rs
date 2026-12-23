//! Asks GitHub for the latest published release and says whether it's newer than this Cerno
//! (D-134).

use crate::http::{self, Client};
use crate::{Error, Release, Version};

/// GitHub's address for Cerno's latest release. It never gives a draft or a pre-release.
pub const LATEST: &str = "https://api.github.com/repos/hwwilliams/cerno/releases/latest";

/// The most of GitHub's answer that's read. A release's description runs to a few kilobytes.
const MOST: u64 = 1 << 20;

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
    let response = client.get(url, "application/vnd.github+json");
    let mut response = match response {
        // GitHub's answer when the repository has no published release.
        Err(ureq::Error::StatusCode(404)) => return Ok(Checked::UpToDate),
        result => result.map_err(http::error)?,
    };
    let json = response
        .body_mut()
        .with_config()
        .limit(MOST)
        .read_to_vec()
        .map_err(http::error)?;
    let release = Release::from_json(&json)?;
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

    fn server_with(tag: &str) -> Server {
        let server = Server::start();
        server.answer(PATH, Answer::ok(release_json(tag, &[])));
        server
    }

    #[test]
    fn a_newer_release_is_offered() {
        let server = server_with("v0.2.0");
        let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0")).unwrap();
        let Checked::Newer(release) = checked else {
            panic!("{checked:?}");
        };
        assert_eq!(release.version, v("0.2.0"));
        assert_eq!(server.asked(), [PATH]);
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
        let server = Server::start();
        let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0"));
        assert_eq!(checked.unwrap(), Checked::UpToDate);
    }

    #[test]
    fn a_pre_release_is_never_offered() {
        let mut json: serde_json::Value =
            serde_json::from_str(&release_json("v0.2.0", &[])).unwrap();
        json["prerelease"] = true.into();
        let server = Server::start();
        server.answer(PATH, Answer::ok(json.to_string()));
        let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0"));
        assert!(matches!(checked, Err(Error::Answer(_))), "{checked:?}");
    }

    #[test]
    fn a_server_that_refuses_or_fails_is_unreachable() {
        for status in [403, 500, 503] {
            let server = Server::start();
            server.answer(PATH, Answer::status(status, "no"));
            let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0"));
            assert!(
                matches!(checked, Err(Error::Unreachable(_))),
                "{status}: {checked:?}"
            );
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
        let checked = check(&Client::plain(), &url, v("0.1.0"));
        assert!(matches!(checked, Err(Error::Unreachable(_))), "{checked:?}");
    }

    #[test]
    fn an_answer_cut_short_is_unreachable() {
        let server = Server::start();
        let json = release_json("v0.2.0", &[]);
        server.answer(
            PATH,
            Answer {
                claimed_length: Some(json.len() + 100),
                ..Answer::ok(json)
            },
        );
        let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0"));
        assert!(matches!(checked, Err(Error::Unreachable(_))), "{checked:?}");
    }

    #[test]
    fn a_huge_answer_isnt_read() {
        let server = Server::start();
        server.answer(PATH, Answer::ok(vec![b' '; MOST as usize + 1]));
        let checked = check(&Client::plain(), &server.url(PATH), v("0.1.0"));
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
    fn the_request_names_cerno_and_nothing_else() {
        // The server records only paths, so this reads the request itself.
        use std::io::{BufRead, BufReader, Write};
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}{PATH}", listener.local_addr().unwrap());
        let reader = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut lines = Vec::new();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                lines.push(line.trim_end().to_owned());
            }
            let mut stream = stream;
            stream
                .write_all(b"HTTP/1.1 404 X\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .unwrap();
            lines
        });
        check(&Client::plain(), &url, v("0.1.0")).unwrap();
        let mut lines = reader.join().unwrap();
        lines.sort();
        let host = url.split('/').nth(2).unwrap();
        let mut want = vec![
            format!("GET {PATH} HTTP/1.1"),
            "accept: application/vnd.github+json".to_owned(),
            format!("host: {host}"),
            format!("user-agent: Cerno/{}", Version::current()),
        ];
        want.sort();
        // ureq may name the encodings it takes, which tells nothing about the computer.
        lines.retain(|line| !line.starts_with("accept-encoding:"));
        assert_eq!(lines, want);
    }
}
