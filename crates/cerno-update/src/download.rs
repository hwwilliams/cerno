//! Downloads a release file and its signature, and checks one against the other (D-135).

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::http::{self, Client};
use crate::signature::Checker;
use crate::{Asset, Download, Error};

/// The largest release file Cerno downloads. Its AppImage and `.dmg` are tens of megabytes.
const LARGEST: u64 = 1 << 30;

/// The largest signature Cerno reads. An Ed25519 signature from minisign is under 400 bytes, and
/// one from its post-quantum key, SLH-DSA, is about 11 kB as a `.minisig` file (D-171).
const SIGNATURE_MOST: u64 = 1 << 14;

/// The longest the signature's download may take.
const SIGNATURE_TOTAL: Duration = Duration::from_secs(60);

/// Downloads `download`'s file to `to` and checks it against its signature and `public_key`. A file
/// already at `to` is deleted first. `stop` stops the download when set. `progress` hears how many
/// bytes have arrived so far. After any failure there's no file at `to`, so the running copy is all
/// there is.
pub fn fetch(
    client: &Client,
    download: Download<'_>,
    to: &Path,
    public_key: &str,
    stop: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<(), Error> {
    // Cerno's own, such as one a panic left.
    let _ = fs::remove_file(to);
    let asset = download.file;
    if asset.size > LARGEST {
        return Err(Error::Download(format!(
            "{} is {} bytes, more than Cerno downloads",
            asset.name, asset.size
        )));
    }
    // The signature first, since it's small and a release without a good one is no use.
    stopped(stop)?;
    let signature = fetch_signature(client, download.signature)?;
    let checker = Checker::new(&signature, &asset.name, public_key)?;
    // Again, since the window may have closed while the signature was on its way. Closing doesn't
    // wait for the download, and Cerno may end before it could delete a file made now.
    stopped(stop)?;
    let file = File::create_new(to).map_err(Error::Write)?;
    let result = save(client, asset, file, &checker, stop, progress);
    if result.is_err() {
        let _ = fs::remove_file(to);
    }
    result
}

/// The text of the signature file `asset`.
fn fetch_signature(client: &Client, asset: &Asset) -> Result<String, Error> {
    let mut response = client
        .get(
            &asset.url,
            "application/octet-stream",
            Some(SIGNATURE_TOTAL),
        )?
        .ok_or_else(|| missing(asset))?;
    let bytes = http::read_small(&mut response, SIGNATURE_MOST)?;
    String::from_utf8(bytes).map_err(|_| Error::Signature("the signature isn't text".into()))
}

/// Saves `asset` in `file`, which is empty, and checks the bytes with `checker` as they arrive.
/// The file may be left cut off when this fails.
fn save(
    client: &Client,
    asset: &Asset,
    mut file: File,
    checker: &Checker,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), Error> {
    let mut check = checker.start()?;
    stopped(stop)?;
    let mut response = client
        .get(&asset.url, "application/octet-stream", None)?
        .ok_or_else(|| missing(asset))?;
    // One byte more than the release says, so a longer file shows.
    let body = response.body_mut().with_config().limit(asset.size + 1);
    let mut reader = body.reader();
    let mut chunk = vec![0; 1 << 16];
    let mut arrived = 0;
    loop {
        stopped(stop)?;
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(read_error(e)),
        };
        check.update(&chunk[..n]);
        file.write_all(&chunk[..n]).map_err(Error::Write)?;
        arrived += n as u64;
        progress(arrived);
    }
    if arrived != asset.size {
        return Err(Error::Download(format!(
            "{} arrived with {arrived} of its {} bytes",
            asset.name, asset.size
        )));
    }
    file.sync_all().map_err(Error::Write)?;
    let checked = check.finalize();
    checked.map_err(|e| Error::Signature(e.to_string()))
}

/// The error for `e`, a failed read of the file's body. A dropped connection fails the download,
/// wherever it happened.
fn read_error(e: io::Error) -> Error {
    match e.downcast::<ureq::Error>() {
        Ok(ureq::Error::BodyExceedsLimit(_)) => {
            Error::Download("the file is longer than the release says".into())
        }
        Ok(e) => Error::Download(e.to_string()),
        Err(e) => Error::Download(e.to_string()),
    }
}

/// An error once `stop` is set.
fn stopped(stop: &AtomicBool) -> Result<(), Error> {
    if stop.load(Ordering::Relaxed) {
        Err(Error::Stopped)
    } else {
        Ok(())
    }
}

/// The error for a file that the release lists and the server doesn't have.
fn missing(asset: &Asset) -> Error {
    Error::Download(format!("{} isn't on the server", asset.name))
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Arc;

    use super::*;
    use crate::http::server::{Answer, Server};
    use crate::signature::tests::Keys;

    const NAME: &str = "Cerno-0.2.0-x86_64.AppImage";

    /// A server with a release file of `bytes` and its signature, the release's assets for them,
    /// the public key Cerno checks with, and a temporary folder for the download.
    struct Setup {
        server: Server,
        file: Asset,
        signature: Asset,
        key: String,
        tmp: tempfile::TempDir,
    }

    impl Setup {
        fn new(bytes: &[u8]) -> Setup {
            Setup::with(bytes, None)
        }

        /// The same, with a signature by another key than the one Cerno checks with.
        fn signed_by_another_key(bytes: &[u8]) -> Setup {
            Setup::with(bytes, Some(Keys::new()))
        }

        fn with(bytes: &[u8], signer: Option<Keys>) -> Setup {
            let keys = Keys::new();
            let signature = signer.as_ref().unwrap_or(&keys).sign(bytes, NAME);
            Setup::signed(bytes, signature, keys.public())
        }

        /// The same, with `signature` and `key` as they are.
        fn signed(bytes: &[u8], signature: String, key: String) -> Setup {
            let server = Server::start();
            server.answer("/file", Answer::ok(bytes));
            server.answer("/file.minisig", Answer::ok(signature.clone()));
            let file = Asset {
                name: NAME.into(),
                url: server.url("/file"),
                size: bytes.len() as u64,
            };
            let signature = Asset {
                name: format!("{NAME}.minisig"),
                url: server.url("/file.minisig"),
                size: signature.len() as u64,
            };
            let tmp = tempfile::tempdir().unwrap();
            Setup {
                server,
                file,
                signature,
                key,
                tmp,
            }
        }

        fn to(&self) -> PathBuf {
            self.tmp.path().join("new")
        }

        fn fetch_with(&self, stop: &AtomicBool, progress: impl FnMut(u64)) -> Result<(), Error> {
            let download = Download {
                file: &self.file,
                signature: &self.signature,
            };
            fetch(
                &Client::plain(),
                download,
                &self.to(),
                &self.key,
                stop,
                progress,
            )
        }

        fn fetch(&self) -> Result<(), Error> {
            self.fetch_with(&AtomicBool::new(false), |_| {})
        }

        /// Checks that the download failed as `matches` says, and left no file.
        #[track_caller]
        fn assert_failed(&self, matches: fn(&Error) -> bool) {
            let e = self.fetch().unwrap_err();
            assert!(matches(&e), "{e:?}");
            assert!(!self.to().exists(), "{e:?} left a file");
        }
    }

    #[test]
    fn a_signed_file_downloads_whole() {
        let bytes: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let setup = Setup::new(&bytes);
        fs::write(setup.to(), b"one that a panic left").unwrap();
        let mut heard = Vec::new();
        setup
            .fetch_with(&AtomicBool::new(false), |n| heard.push(n))
            .unwrap();
        assert_eq!(fs::read(setup.to()).unwrap(), bytes);
        assert_eq!(heard.last(), Some(&(bytes.len() as u64)));
        assert!(heard.is_sorted());
    }

    /// The file, its signature and the key are from minisign 2's own tool, with a throwaway
    /// SLH-DSA key, as the Release workflow signs (D-171). The signature is a full-size one, so
    /// this also shows that the limit on its size leaves room.
    #[test]
    fn a_file_signed_by_minisign_2_downloads() {
        let bytes = include_bytes!("../testdata/minisign2/file");
        let signature = include_str!("../testdata/minisign2/file.minisig");
        let key = include_str!("../testdata/minisign2/key.pub");
        let setup = Setup::signed(bytes, signature.into(), key.into());
        setup.fetch().unwrap();
        assert_eq!(fs::read(setup.to()).unwrap(), bytes);
    }

    #[test]
    fn a_file_with_another_keys_signature_isnt_downloaded() {
        let setup = Setup::signed_by_another_key(b"Cerno");
        setup.assert_failed(|e| matches!(e, Error::Signature(_)));
        assert_eq!(setup.server.paths(), ["/file.minisig"]);
    }

    #[test]
    fn a_changed_file_is_removed() {
        let setup = Setup::new(b"Cerno 0.2.0");
        setup.server.answer("/file", Answer::ok("Cerno 0.2.1"));
        setup.assert_failed(|e| matches!(e, Error::Signature(_)));
    }

    #[test]
    fn a_cut_off_download_is_removed() {
        let bytes = vec![1; 100_000];
        let setup = Setup::new(&bytes);
        let answer = Answer {
            claimed_length: Some(bytes.len()),
            ..Answer::ok(&bytes[..60_000])
        };
        setup.server.answer("/file", answer);
        setup.assert_failed(|e| matches!(e, Error::Download(_)));
    }

    #[test]
    fn a_file_of_another_size_than_listed_is_removed() {
        for listed in [999, 1001] {
            let mut setup = Setup::new(&[1; 1000]);
            setup.file.size = listed;
            setup.assert_failed(|e| matches!(e, Error::Download(_)));
        }
    }

    #[test]
    fn a_file_much_longer_than_listed_stops_at_the_limit() {
        let mut setup = Setup::new(&[1; 100_000]);
        setup.file.size = 10;
        let e = setup.fetch().unwrap_err();
        assert!(
            e.to_string().contains("longer than the release says"),
            "{e}"
        );
        assert!(!setup.to().exists());
    }

    #[test]
    fn stop_before_the_start_asks_for_nothing_and_leaves_no_old_file() {
        let setup = Setup::new(b"Cerno");
        fs::write(setup.to(), b"one that a panic left").unwrap();
        let result = setup.fetch_with(&AtomicBool::new(true), |_| {});
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
        assert!(setup.server.paths().is_empty());
        assert!(!setup.to().exists());
    }

    #[test]
    fn stop_while_the_signature_is_on_its_way_makes_no_file() {
        let setup = Setup::new(b"Cerno");
        let stop = Arc::new(AtomicBool::new(false));
        setup.server.set_when_asked("/file.minisig", stop.clone());
        // Without its folder, making the file would fail the download another way.
        fs::remove_dir_all(setup.tmp.path()).unwrap();
        let result = setup.fetch_with(&stop, |_| {});
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
    }

    #[test]
    fn a_missing_file_or_signature_downloads_nothing() {
        for path in ["/file", "/file.minisig"] {
            let setup = Setup::new(b"Cerno");
            setup.server.answer(path, Answer::status(404, "Not Found"));
            setup.assert_failed(|e| matches!(e, Error::Download(_)));
        }
    }

    #[test]
    fn a_huge_listed_file_isnt_asked_for() {
        let mut setup = Setup::new(b"Cerno");
        setup.file.size = LARGEST + 1;
        setup.assert_failed(|e| matches!(e, Error::Download(_)));
        assert!(setup.server.paths().is_empty());
    }

    #[test]
    fn stop_ends_the_download_and_removes_the_file() {
        let setup = Setup::new(&[1; 500_000]);
        let stop = AtomicBool::new(false);
        let result = setup.fetch_with(&stop, |_| stop.store(true, Ordering::Relaxed));
        assert!(matches!(result, Err(Error::Stopped)), "{result:?}");
        assert!(!setup.to().exists());
    }
}
