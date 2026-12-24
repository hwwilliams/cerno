//! Checks a downloaded file against its signature from the Release workflow (D-135). The builds
//! have no signature from Apple or anyone else (D-80), so this is what tells Cerno the file is
//! one the workflow built.

use minisign_verify::{PublicKey, Signature, StreamVerifier};

use crate::Error;

/// The public half of the key the Release workflow signs each file with (D-135). It's a minisign
/// SLH-DSA key, and its private half is in the repository's secrets (D-171).
pub const RELEASE_KEY: &str = include_str!("../../../packaging/update-key.pub");

/// A signature, ready to check the bytes of a file as they arrive.
pub struct Checker {
    key: PublicKey,
    signature: Signature,
}

impl Checker {
    /// A check of the file called `name` against `signature`, the text of a minisign `.minisig`
    /// file, and `public_key`. The signature must name the file, so a signature for another file
    /// on the release can't stand in for this one.
    pub fn new(signature: &str, name: &str, public_key: &str) -> Result<Checker, Error> {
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
        // Checks the key and the kind of signature now, before anything is downloaded.
        let checker = Checker { key, signature };
        checker.start()?;
        Ok(checker)
    }

    /// A check that takes the file's bytes in order, through `update`, and says at `finish`
    /// whether they match.
    pub fn start(&self) -> Result<Stream<'_>, Error> {
        let verifier = self.key.verify_stream(&self.signature);
        Ok(Stream(
            verifier.map_err(|e| Error::Signature(e.to_string()))?,
        ))
    }
}

/// A check under way.
pub struct Stream<'a>(StreamVerifier<'a>);

impl Stream<'_> {
    /// Takes the next bytes of the file.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// Whether the bytes taken match the signature.
    pub fn finish(mut self) -> Result<(), Error> {
        self.0
            .finalize()
            .map_err(|e| Error::Signature(e.to_string()))
    }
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
            Keys::of(KeyAlgorithm::Ed25519)
        }

        /// A key pair of the kind `algorithm`.
        pub(crate) fn of(algorithm: KeyAlgorithm) -> Keys {
            Keys(KeyPair::generate_unencrypted_keypair(algorithm).unwrap())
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

    /// Checks `bytes`, in two parts, against `signature` and `keys`.
    fn check(bytes: &[u8], signature: &str, keys: &Keys) -> Result<(), Error> {
        let checker = Checker::new(signature, NAME, &keys.public())?;
        let mut stream = checker.start()?;
        let (a, b) = bytes.split_at(bytes.len() / 3);
        stream.update(a);
        stream.update(b);
        stream.finish()
    }

    #[track_caller]
    fn assert_refused(result: Result<(), Error>) {
        assert!(matches!(result, Err(Error::Signature(_))), "{result:?}");
    }

    #[test]
    fn a_file_signed_with_the_key_passes() {
        let keys = Keys::new();
        let bytes = vec![7; 200_000];
        check(&bytes, &keys.sign(&bytes, NAME), &keys).unwrap();
    }

    #[test]
    fn a_file_signed_with_an_slh_dsa_key_passes_and_fails_once_changed() {
        let keys = Keys::of(KeyAlgorithm::SlhDsa);
        let mut bytes = vec![7; 200_000];
        let signature = keys.sign(&bytes, NAME);
        check(&bytes, &signature, &keys).unwrap();
        bytes[100_000] = 8;
        assert_refused(check(&bytes, &signature, &keys));
    }

    /// The release key reads, and it's an SLH-DSA key (D-171): a signature of that kind from
    /// another key passes the check of the kind, and fails only on the key's ID.
    #[test]
    fn the_release_key_is_an_slh_dsa_key() {
        let key = PublicKey::decode(RELEASE_KEY).unwrap();
        let other = Keys::of(KeyAlgorithm::SlhDsa).sign(b"Cerno", NAME);
        let other = Signature::decode(&other).unwrap();
        assert!(matches!(
            key.verify_stream(&other).err(),
            Some(minisign_verify::Error::UnexpectedKeyId)
        ));
    }

    /// The release notes tell people how to check a file with the release key, so they have to
    /// give the same key.
    #[test]
    fn the_release_notes_give_the_release_key() {
        let notes = include_str!("../../../packaging/release-notes.md");
        let key = RELEASE_KEY.lines().nth(1).unwrap();
        assert!(notes.contains(&format!("minisign -V -P {key} ")), "{key}");
    }

    #[test]
    fn a_changed_file_fails() {
        let keys = Keys::new();
        let mut bytes = vec![7; 200_000];
        let signature = keys.sign(&bytes, NAME);
        bytes[100_000] = 8;
        assert_refused(check(&bytes, &signature, &keys));
    }

    #[test]
    fn a_cut_off_file_fails() {
        let keys = Keys::new();
        let bytes = vec![7; 200_000];
        assert_refused(check(&bytes[..150_000], &keys.sign(&bytes, NAME), &keys));
    }

    #[test]
    fn another_keys_signature_fails_before_any_bytes() {
        let (keys, other) = (Keys::new(), Keys::new());
        let signature = other.sign(b"Cerno", NAME);
        assert_refused(Checker::new(&signature, NAME, &keys.public()).map(drop));
    }

    #[test]
    fn a_signature_for_another_file_fails_before_any_bytes() {
        let keys = Keys::new();
        for comment in [
            "timestamp:1767000000\tfile:Cerno-0.1.0-x86_64.AppImage\thashed",
            "timestamp:1767000000\tfile:Cerno-0.2.0-x86_64.AppImage.old",
            "file:",
            "",
            "Cerno-0.2.0-x86_64.AppImage",
        ] {
            let signature = keys.sign_with(b"Cerno", comment);
            assert_refused(Checker::new(&signature, NAME, &keys.public()).map(drop));
        }
    }

    #[test]
    fn a_trusted_comment_that_was_changed_fails() {
        let keys = Keys::new();
        let signature = keys
            .sign_with(b"Cerno", "file:Cerno-0.1.0-x86_64.AppImage")
            .replace("0.1.0", "0.2.0");
        assert_refused(check(b"Cerno", &signature, &keys));
    }

    #[test]
    fn a_signature_that_isnt_one_fails() {
        let keys = Keys::new();
        for signature in ["", "not a signature", "untrusted comment: x\nAAAA\n"] {
            assert_refused(check(b"Cerno", signature, &keys));
        }
    }
}
