//! Checks a downloaded file against its signature from the Release workflow (D-135). The builds
//! have no signature from Apple or anyone else (D-80), so this is what tells Cerno the file is
//! one the workflow built.

use std::fs::File;
use std::io::Read;
use std::path::Path;

use minisign_verify::{PublicKey, Signature};

use crate::Error;

/// Checks that `signature`, the text of a minisign `.minisig` file, is `public_key`'s signature of
/// the file at `path`. The signature must also name the file as `name`, so a signature for another
/// file on the release can't stand in for this one.
pub fn verify(path: &Path, name: &str, signature: &str, public_key: &str) -> Result<(), Error> {
    let bad = |why: String| Error::Signature(why);
    let key = PublicKey::decode(public_key).map_err(|e| bad(format!("Cerno's key: {e}")))?;
    let signature = Signature::decode(signature).map_err(|e| bad(e.to_string()))?;
    let named = signature
        .trusted_comment()
        .split('\t')
        .any(|part| part.strip_prefix("file:") == Some(name));
    if !named {
        return Err(bad(format!("the signature isn't for {name}")));
    }
    let mut verifier = key
        .verify_stream(&signature)
        .map_err(|e| bad(e.to_string()))?;
    let mut file = File::open(path).map_err(Error::Write)?;
    let mut chunk = vec![0; 1 << 16];
    loop {
        match file.read(&mut chunk).map_err(Error::Write)? {
            0 => break,
            n => verifier.update(&chunk[..n]),
        }
    }
    verifier.finalize().map_err(|e| bad(e.to_string()))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::Cursor;

    use minisign::{KeyAlgorithm, KeyPair};

    use super::*;

    /// A key pair made for a test.
    pub(crate) struct Keys(KeyPair);

    impl Keys {
        pub(crate) fn new() -> Keys {
            Keys(KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap())
        }

        /// The public key, as the text of a minisign `.pub` file.
        pub(crate) fn public(&self) -> String {
            self.0.pk.to_box().unwrap().to_string()
        }

        /// The signature of `bytes`, as the text of a `.minisig` file, with `comment` trusted.
        pub(crate) fn sign_with(&self, bytes: &[u8], comment: &str) -> String {
            let KeyPair { pk, sk } = &self.0;
            let signature = minisign::sign(Some(pk), sk, Cursor::new(bytes), Some(comment), None);
            signature.unwrap().to_string()
        }

        /// The signature of `bytes` as the Release workflow makes it for a file called `name`.
        pub(crate) fn sign(&self, bytes: &[u8], name: &str) -> String {
            self.sign_with(bytes, &format!("timestamp:1767000000\tfile:{name}\thashed"))
        }
    }

    const NAME: &str = "Cerno-0.2.0-x86_64.AppImage";

    fn file_with(bytes: &[u8]) -> tempfile::NamedTempFile {
        let file = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(file.path(), bytes).unwrap();
        file
    }

    #[track_caller]
    fn assert_refused(result: Result<(), Error>) {
        assert!(matches!(result, Err(Error::Signature(_))), "{result:?}");
    }

    #[test]
    fn a_file_signed_with_the_key_passes() {
        let keys = Keys::new();
        let bytes = vec![7; 200_000];
        let file = file_with(&bytes);
        verify(file.path(), NAME, &keys.sign(&bytes, NAME), &keys.public()).unwrap();
    }

    #[test]
    fn a_changed_file_fails() {
        let keys = Keys::new();
        let mut bytes = vec![7; 200_000];
        let signature = keys.sign(&bytes, NAME);
        bytes[100_000] = 8;
        let file = file_with(&bytes);
        assert_refused(verify(file.path(), NAME, &signature, &keys.public()));
    }

    #[test]
    fn a_cut_off_file_fails() {
        let keys = Keys::new();
        let bytes = vec![7; 200_000];
        let file = file_with(&bytes[..150_000]);
        assert_refused(verify(
            file.path(),
            NAME,
            &keys.sign(&bytes, NAME),
            &keys.public(),
        ));
    }

    #[test]
    fn another_keys_signature_fails() {
        let (keys, other) = (Keys::new(), Keys::new());
        let bytes = b"Cerno";
        let file = file_with(bytes);
        assert_refused(verify(
            file.path(),
            NAME,
            &other.sign(bytes, NAME),
            &keys.public(),
        ));
    }

    #[test]
    fn a_signature_for_another_file_fails() {
        let keys = Keys::new();
        let bytes = b"Cerno";
        let file = file_with(bytes);
        for comment in [
            "timestamp:1767000000\tfile:Cerno-0.1.0-x86_64.AppImage\thashed",
            "timestamp:1767000000\tfile:Cerno-0.2.0-x86_64.AppImage.old",
            "file:",
            "",
            "Cerno-0.2.0-x86_64.AppImage",
        ] {
            let signature = keys.sign_with(bytes, comment);
            assert_refused(verify(file.path(), NAME, &signature, &keys.public()));
        }
    }

    #[test]
    fn a_trusted_comment_that_was_changed_fails() {
        let keys = Keys::new();
        let bytes = b"Cerno";
        let file = file_with(bytes);
        let signature = keys
            .sign_with(bytes, "file:Cerno-0.1.0-x86_64.AppImage")
            .replace("0.1.0", "0.2.0");
        assert_refused(verify(file.path(), NAME, &signature, &keys.public()));
    }

    #[test]
    fn a_signature_that_isnt_one_fails() {
        let keys = Keys::new();
        let file = file_with(b"Cerno");
        for signature in ["", "not a signature", "untrusted comment: x\nAAAA\n"] {
            assert_refused(verify(file.path(), NAME, signature, &keys.public()));
        }
    }
}
