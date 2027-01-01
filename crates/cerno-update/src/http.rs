//! Cerno's HTTPS client. It tells the server only what a request has to: the computer's address,
//! and "Cerno" as the program asking, which GitHub requires (D-134).

use std::sync::Arc;
use std::time::Duration;

use ureq::tls::{RootCerts, TlsConfig, TlsProvider};

use crate::Error;

/// The longest the name lookup may take, and then the longest the connection may take to open.
const CONNECT: Duration = Duration::from_secs(10);

/// The longest the server may go quiet while it answers.
const QUIET: Duration = Duration::from_secs(20);

/// Makes requests for the update steps. Its first HTTPS request reads the system's certificates,
/// so make requests off the window's thread.
#[derive(Debug, Clone)]
pub struct Client {
    agent: ureq::Agent,
}

impl Client {
    /// A client that only talks HTTPS, and trusts the certificates the system trusts.
    pub fn new() -> Client {
        Client::with(true)
    }

    /// A client that also talks plain HTTP, for tests against a server on this computer. It never
    /// goes through a proxy, so a test's requests stay on this computer.
    pub fn plain() -> Client {
        Client::with(false)
    }

    fn with(https_only: bool) -> Client {
        // A proxy set in the environment is used, as ureq does by default.
        let proxy = if https_only {
            ureq::Proxy::try_from_env()
        } else {
            None
        };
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
            .proxy(proxy)
            .user_agent("Cerno")
            .timeout_resolve(Some(CONNECT))
            .timeout_connect(Some(CONNECT))
            .timeout_recv_response(Some(QUIET))
            .timeout_per_read(Some(QUIET))
            // Connections aren't kept, since the next request may be hours away.
            .max_idle_connections(0)
            .build()
            .new_agent();
        Client { agent }
    }

    /// The answer to a GET of `url`, sent with `accept` as the kind of answer wanted. None when
    /// the server says there's nothing there (404). `total` limits the time for the whole
    /// request, the answer's body included.
    pub(crate) fn get(
        &self,
        url: &str,
        accept: &str,
        total: Option<Duration>,
    ) -> Result<Option<Response>, Error> {
        let request = self.agent.get(url).config().timeout_global(total).build();
        match request.header("Accept", accept).call() {
            Ok(response) => Ok(Some(response)),
            Err(ureq::Error::StatusCode(404)) => Ok(None),
            Err(e) => Err(error(e)),
        }
    }
}

/// An answer from a server.
pub(crate) type Response = ureq::http::Response<ureq::Body>;

/// The whole body of `response`, which may be up to `most` bytes long.
pub(crate) fn read_small(response: &mut Response, most: u64) -> Result<Vec<u8>, Error> {
    let body = response.body_mut().with_config().limit(most);
    body.read_to_vec().map_err(error)
}

impl Default for Client {
    fn default() -> Client {
        Client::new()
    }
}

/// The update step's error for `e`, a failed request or answer.
fn error(e: ureq::Error) -> Error {
    use ureq::Error as E;
    match e {
        E::StatusCode(code) => Error::Answer(format!("the server answered {code}")),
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
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    use std::thread;

    /// An answer the server gives.
    #[derive(Debug, Clone)]
    pub(crate) struct Answer {
        pub status: u16,
        pub body: Vec<u8>,
        /// The length the answer claims, when it isn't the body's own.
        pub claimed_length: Option<usize>,
        /// A flag to set when the answer is asked for, before it's given.
        pub sets: Option<Arc<AtomicBool>>,
    }

    impl Answer {
        pub(crate) fn ok(body: impl Into<Vec<u8>>) -> Answer {
            Answer::status(200, body)
        }

        pub(crate) fn status(status: u16, body: impl Into<Vec<u8>>) -> Answer {
            Answer {
                status,
                body: body.into(),
                claimed_length: None,
                sets: None,
            }
        }
    }

    /// A request the server was sent: its first line, and its headers in the order sent.
    #[derive(Debug, Clone)]
    pub(crate) struct Request {
        pub line: String,
        pub headers: Vec<String>,
    }

    impl Request {
        /// The path asked for.
        pub(crate) fn path(&self) -> &str {
            self.line.split(' ').nth(1).unwrap_or_default()
        }
    }

    #[derive(Default)]
    struct Shared {
        answers: Mutex<HashMap<String, Answer>>,
        asked: Mutex<Vec<Request>>,
    }

    /// The server. It answers each path with the answer given for it, and anything else with
    /// 404. Its thread runs until the tests end.
    pub(crate) struct Server {
        base: String,
        shared: Arc<Shared>,
    }

    impl Server {
        pub(crate) fn start() -> Server {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let shared = Arc::<Shared>::default();
            let server = shared.clone();
            thread::spawn(move || {
                for stream in listener.incoming().flatten() {
                    let shared = server.clone();
                    thread::spawn(move || serve(stream, &shared));
                }
            });
            Server { base, shared }
        }

        /// Answers `path` with `answer` from now on.
        pub(crate) fn answer(&self, path: &str, answer: Answer) {
            let mut answers = self.shared.answers.lock().unwrap();
            answers.insert(path.into(), answer);
        }

        /// Sets `flag` when `path` is asked for from now on. It needs an answer already.
        pub(crate) fn set_when_asked(&self, path: &str, flag: Arc<AtomicBool>) {
            let mut answers = self.shared.answers.lock().unwrap();
            answers.get_mut(path).unwrap().sets = Some(flag);
        }

        /// The full address of `path` on this server.
        pub(crate) fn url(&self, path: &str) -> String {
            format!("{}{path}", self.base)
        }

        /// The requests sent so far, in order.
        pub(crate) fn asked(&self) -> Vec<Request> {
            self.shared.asked.lock().unwrap().clone()
        }

        /// The paths asked for so far, in order.
        pub(crate) fn paths(&self) -> Vec<String> {
            self.asked().iter().map(|r| r.path().to_owned()).collect()
        }
    }

    fn serve(mut stream: TcpStream, shared: &Shared) {
        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
        let Some(Ok(line)) = lines.next() else {
            return;
        };
        let headers = lines
            .map_while(Result::ok)
            .take_while(|header| !header.is_empty())
            .collect();
        let request = Request { line, headers };
        let path = request.path().to_owned();
        shared.asked.lock().unwrap().push(request);
        let answer = shared.answers.lock().unwrap().get(&path).cloned();
        let answer = answer.unwrap_or_else(|| Answer::status(404, "Not Found"));
        if let Some(flag) = &answer.sets {
            flag.store(true, Ordering::Relaxed);
        }
        let head = format!(
            "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            answer.status,
            answer.claimed_length.unwrap_or(answer.body.len())
        );
        let _ = stream.write_all(head.as_bytes());
        let _ = stream.write_all(&answer.body);
    }
}
