//! Cerno's HTTPS client. It tells the server only what a request has to: the computer's address,
//! and "Cerno" with its version as the program asking (D-134).

use std::sync::Arc;
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::{Error, Version};

/// The longest a connection may take to open, the name lookup included.
const CONNECT: Duration = Duration::from_secs(10);

/// The longest the server may go quiet while it answers.
const QUIET: Duration = Duration::from_secs(20);

/// Makes requests for the update steps.
#[derive(Debug, Clone)]
pub struct Client {
    agent: ureq::Agent,
}

impl Client {
    /// A client that only talks HTTPS, and trusts the certificates the system trusts.
    pub fn new() -> Client {
        Client::with(true)
    }

    /// A client that also talks plain HTTP, for tests against a server on this computer.
    pub fn plain() -> Client {
        Client::with(false)
    }

    fn with(https_only: bool) -> Client {
        // rustls marks ring as deprecated because it has no post-quantum key exchange. Its other
        // provider, aws-lc, has a licence that can't be combined with GPL-3.0 (D-124). Nothing
        // sent or fetched here is secret, and each download's signature is checked on top.
        #[allow(deprecated)]
        let crypto = rustls::crypto::ring::default_provider();
        let tls = TlsConfig::builder()
            .provider(TlsProvider::Rustls)
            .unversioned_rustls_crypto_provider(Arc::new(crypto))
            .root_certs(RootCerts::PlatformVerifier)
            .build();
        let agent = ureq::Agent::config_builder()
            .tls_config(tls)
            .https_only(https_only)
            .user_agent(format!("Cerno/{}", Version::current()))
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(QUIET))
            .timeout_per_read(Some(QUIET))
            // Connections aren't kept, since the next request may be a day away.
            .max_idle_connections(0)
            .build()
            .new_agent();
        Client { agent }
    }

    /// The answer to a GET of `url`, sent with `accept` as the kind of answer wanted. An answer
    /// other than 2xx is `ureq::Error::StatusCode`.
    pub(crate) fn get(
        &self,
        url: &str,
        accept: &str,
    ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
        self.agent.get(url).header("Accept", accept).call()
    }
}

impl Default for Client {
    fn default() -> Client {
        Client::new()
    }
}

/// The update step's error for `e`, a failed request or answer.
pub(crate) fn error(e: ureq::Error) -> Error {
    use ureq::Error as E;
    match e {
        E::StatusCode(code) => Error::Unreachable(format!("the server answered {code}")),
        E::Io(_)
        | E::Timeout(_)
        | E::HostNotFound
        | E::ConnectionFailed
        | E::Tls(_)
        | E::Rustls(_)
        | E::ConnectProxyFailed(_)
        | E::BodyStalled => Error::Unreachable(e.to_string()),
        e => Error::Answer(e.to_string()),
    }
}

#[cfg(test)]
pub(crate) mod server {
    //! A server on this computer that stands in for GitHub, so the tests never go online.

    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// An answer the server gives.
    #[derive(Debug, Clone)]
    pub(crate) struct Answer {
        pub status: u16,
        pub headers: Vec<(String, String)>,
        pub body: Vec<u8>,
        /// The length the answer claims, when it isn't the body's own.
        pub claimed_length: Option<usize>,
    }

    impl Answer {
        pub(crate) fn ok(body: impl Into<Vec<u8>>) -> Answer {
            Answer::status(200, body)
        }

        pub(crate) fn status(status: u16, body: impl Into<Vec<u8>>) -> Answer {
            Answer {
                status,
                headers: Vec::new(),
                body: body.into(),
                claimed_length: None,
            }
        }
    }

    /// The server. It answers each path with the answer given for it, and anything else with
    /// 404. It stops when the test ends.
    pub(crate) struct Server {
        pub base: String,
        answers: Arc<Mutex<HashMap<String, Answer>>>,
        asked: Arc<Mutex<Vec<String>>>,
    }

    impl Server {
        pub(crate) fn start() -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let answers = Arc::<Mutex<HashMap<String, Answer>>>::default();
            let asked = Arc::<Mutex<Vec<String>>>::default();
            let (a, b) = (answers.clone(), asked.clone());
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let (answers, asked) = (a.clone(), b.clone());
                    thread::spawn(move || serve(stream, &answers, &asked));
                }
            });
            Server {
                base,
                answers,
                asked,
            }
        }

        /// Answers `path` with `answer` from now on.
        pub(crate) fn answer(&self, path: &str, answer: Answer) {
            self.answers.lock().unwrap().insert(path.into(), answer);
        }

        /// The full address of `path` on this server.
        pub(crate) fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }

        /// The paths asked for so far, in order.
        pub(crate) fn asked(&self) -> Vec<String> {
            self.asked.lock().unwrap().clone()
        }
    }

    fn serve(
        stream: TcpStream,
        answers: &Mutex<HashMap<String, Answer>>,
        asked: &Mutex<Vec<String>>,
    ) {
        let mut reader = BufReader::new(stream.try_clone().unwrap());
        let mut line = String::new();
        if reader.read_line(&mut line).is_err() {
            return;
        }
        let path = line.split(' ').nth(1).unwrap_or_default().to_owned();
        // The rest of the request, up to the blank line.
        loop {
            let mut header = String::new();
            match reader.read_line(&mut header) {
                Ok(0) | Err(_) => break,
                Ok(_) if header == "\r\n" => break,
                Ok(_) => {}
            }
        }
        asked.lock().unwrap().push(path.clone());
        let answer = answers.lock().unwrap().get(&path).cloned();
        let answer = answer.unwrap_or_else(|| Answer::status(404, "Not Found"));
        let mut head = format!(
            "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n",
            answer.status,
            answer.claimed_length.unwrap_or(answer.body.len())
        );
        for (name, value) in &answer.headers {
            head.push_str(&format!("{name}: {value}\r\n"));
        }
        head.push_str("\r\n");
        let mut stream = stream;
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&answer.body);
    }
}
