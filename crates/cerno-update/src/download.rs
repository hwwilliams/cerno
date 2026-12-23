//! Downloads a release file and its signature, and checks one against the other (D-135).

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::http::{self, Client};
use crate::{Asset, Download, Error, signature};

/// The largest release file Cerno downloads. Its AppImage and `.dmg` are tens of megabytes.
const LARGEST: u64 = 1 << 30;

/// The largest signature Cerno reads. A minisign signature is under 400 bytes.
const SIGNATURE_MOST: u64 = 4096;

/// The longest the signature's download may take.
const SIGNATURE_TOTAL: Duration = Duration::from_secs(60);

/// Downloads `download`'s file to `to`, a new file, and checks it against its signature and
/// `public_key`. `stop` stops the download when set. `progress` hears how many bytes have
/// arrived so far. On any failure the file the download made is gone, so the running copy is all
/// there is. A file already at `to` is an error, and stays as it is.
pub fn fetch(
    client: &Client,
    download: Download<'_>,
    to: &Path,
    public_key: &str,
    stop: &AtomicBool,
    progress: impl FnMut(u64),
) -> Result<(), Error> {
    // The signature first, since it's small and a release without one is no use.
    let signature = fetch_signature(client, download.signature)?;
    let asset = download.file;
    if asset.size > LARGEST {
        return Err(Error::Download(format!(
            "{} is {} bytes, more than Cerno downloads",
            asset.name, asset.size
        )));
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(to)
        .map_err(Error::Write)?;
    let result = save(client, asset, file, stop, progress)
        .and_then(|()| signature::verify(to, &asset.name, &signature, public_key));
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

/// Saves `asset` in `file`, which is empty. The file may be left cut off when this fails.
fn save(
    client: &Client,
    asset: &Asset,
    mut file: File,
    stop: &AtomicBool,
    mut progress: impl FnMut(u64),
) -> Result<(), Error> {
    let mut response = client
        .get(&asset.url, "application/octet-stream", None)?
        .ok_or_else(|| missing(asset))?;
    // One byte more than the release says, so a longer file shows.
    let body = response.body_mut().with_config().limit(asset.size + 1);
    let mut reader = body.reader();
    let mut chunk = vec![0; 1 << 16];
    let mut arrived = 0;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Error::Stopped);
        }
        let n = match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            // A dropped connection fails the download, wherever it happened.
            Err(e) => {
                return Err(match http::read_error(e) {
                    Error::Unreachable(why) => Error::Download(why),
                    e => e,
                });
            }
        };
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
    file.sync_all().map_err(Error::Write)
}

/// The error for a file that the release lists and the server doesn't have.
fn missing(asset: &Asset) -> Error {
    Error::Download(format!("{} isn't on the server", asset.name))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::http::server::{Answer, Server};
    use crate::signature::tests::Keys;

    const NAME: &str = "Cerno-0.2.0-x86_64.AppImage";

    /// A server with a release file of `bytes` and its signature by `keys`, and the release's
    /// assets for them.
    fn serve(keys: &Keys, bytes: &[u8]) -> (Server, Asset, Asset) {
        let server = Server::start();
        let signature = keys.sign(bytes, NAME);
        server.answer("/file", Answer::ok(bytes));
        server.answer("/file.minisig", Answer::ok(signature.clone()));
        let file = Asset {
            name: NAME.into(),
            url: server.url("/file"),
            size: bytes.len() as u64,
        };
        let sig = Asset {
            name: format!("{NAME}.minisig"),
            url: server.url("/file.minisig"),
            size: signature.len() as u64,
        };
        (server, file, sig)
    }

    fn fetch_to(to: &Path, file: &Asset, signature: &Asset, keys: &Keys) -> Result<(), Error> {
        let download = Download { file, signature };
        let stop = AtomicBool::new(false);
        let client = Client::plain();
        fetch(&client, download, to, &keys.public(), &stop, |_| {})
    }

    #[test]
    fn a_signed_file_downloads_whole() {
        let keys = Keys::new();
        let bytes: Vec<u8> = (0..300_000u32).map(|i| i as u8).collect();
        let (_server, file, signature) = serve(&keys, &bytes);
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        let mut heard = Vec::new();
        let download = Download {
            file: &file,
            signature: &signature,
        };
        let stop = AtomicBool::new(false);
        fetch(
            &Client::plain(),
            download,
            &to,
            &keys.public(),
            &stop,
            |n| heard.push(n),
        )
        .unwrap();
        assert_eq!(fs::read(&to).unwrap(), bytes);
        assert_eq!(heard.last(), Some(&(bytes.len() as u64)));
        assert!(heard.is_sorted());
    }

    /// Checks that `result` failed as `matches` says, and that nothing is left at `to`.
    #[track_caller]
    fn assert_failed(result: Result<(), Error>, to: &Path, matches: fn(&Error) -> bool) {
        let e = result.unwrap_err();
        assert!(matches(&e), "{e:?}");
        assert!(!to.exists(), "{e:?} left a file");
    }

    #[test]
    fn a_file_with_a_wrong_signature_is_removed() {
        let (keys, other) = (Keys::new(), Keys::new());
        let (_server, file, signature) = serve(&other, b"not Cerno");
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        let result = fetch_to(&to, &file, &signature, &keys);
        assert_failed(result, &to, |e| matches!(e, Error::Signature(_)));
    }

    #[test]
    fn a_cut_off_download_is_removed() {
        let keys = Keys::new();
        let bytes = vec![1; 100_000];
        let (server, file, signature) = serve(&keys, &bytes);
        server.answer(
            "/file",
            Answer {
                claimed_length: Some(bytes.len()),
                ..Answer::ok(&bytes[..60_000])
            },
        );
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        let result = fetch_to(&to, &file, &signature, &keys);
        assert_failed(result, &to, |e| matches!(e, Error::Download(_)));
    }

    #[test]
    fn a_file_of_another_size_than_listed_is_removed() {
        let keys = Keys::new();
        let bytes = vec![1; 1000];
        for listed in [999, 1001] {
            let (_server, mut file, signature) = serve(&keys, &bytes);
            file.size = listed;
            let tmp = tempfile::tempdir().unwrap();
            let to = tmp.path().join("new");
            let result = fetch_to(&to, &file, &signature, &keys);
            assert_failed(result, &to, |e| matches!(e, Error::Download(_)));
        }
    }

    #[test]
    fn a_missing_file_or_signature_downloads_nothing() {
        let keys = Keys::new();
        for path in ["/file", "/file.minisig"] {
            let (server, file, signature) = serve(&keys, b"Cerno");
            server.answer(path, Answer::status(404, "Not Found"));
            let tmp = tempfile::tempdir().unwrap();
            let to = tmp.path().join("new");
            let result = fetch_to(&to, &file, &signature, &keys);
            assert_failed(result, &to, |e| matches!(e, Error::Download(_)));
        }
    }

    #[test]
    fn a_huge_listed_file_isnt_asked_for() {
        let keys = Keys::new();
        let (server, mut file, signature) = serve(&keys, b"Cerno");
        file.size = LARGEST + 1;
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        let result = fetch_to(&to, &file, &signature, &keys);
        assert_failed(result, &to, |e| matches!(e, Error::Download(_)));
        assert_eq!(server.paths(), ["/file.minisig"]);
    }

    #[test]
    fn a_file_already_there_is_left_alone() {
        let keys = Keys::new();
        let (_server, file, signature) = serve(&keys, b"Cerno");
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        fs::write(&to, b"someone else's").unwrap();
        let result = fetch_to(&to, &file, &signature, &keys);
        assert!(matches!(result, Err(Error::Write(_))), "{result:?}");
        assert_eq!(fs::read(&to).unwrap(), b"someone else's");
    }

    #[test]
    fn stop_ends_the_download_and_removes_the_file() {
        let keys = Keys::new();
        let bytes = vec![1; 500_000];
        let (_server, file, signature) = serve(&keys, &bytes);
        let tmp = tempfile::tempdir().unwrap();
        let to = tmp.path().join("new");
        let stop = Arc::new(AtomicBool::new(false));
        let download = Download {
            file: &file,
            signature: &signature,
        };
        let result = fetch(
            &Client::plain(),
            download,
            &to,
            &keys.public(),
            &stop,
            |_| stop.store(true, Ordering::Relaxed),
        );
        assert_failed(result, &to, |e| matches!(e, Error::Stopped));
    }
}
