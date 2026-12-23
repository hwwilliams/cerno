//! Records the commit Cerno is built from as `CERNO_COMMIT`, for its system details (D-162). A
//! build can set that variable itself, such as one from a source tarball. Outside git and with no
//! variable, it's empty, and the details say "unknown".

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CERNO_COMMIT");
    let given = std::env::var("CERNO_COMMIT").ok();
    // Only letters and digits, since anything else could break the line below.
    let commit = match given.as_deref().map(str::trim) {
        Some(given) if !given.is_empty() && given.chars().all(|c| c.is_ascii_alphanumeric()) => {
            given.to_owned()
        }
        _ => from_git().unwrap_or_default(),
    };
    println!("cargo:rustc-env=CERNO_COMMIT={commit}");
}

/// The commit checked out, shortened to 12 characters. None when git isn't there, or when Cerno's
/// source isn't the top of the repository, as with a source tarball unpacked inside another one.
fn from_git() -> Option<String> {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let top = PathBuf::from(git(&here, &["rev-parse", "--show-toplevel"])?);
    let workspace = here.join("../..");
    if top.canonicalize().ok()? != workspace.canonicalize().ok()? {
        return None;
    }
    let commit = git(&here, &["rev-parse", "--short=12", "HEAD"])?;
    // Built again when HEAD moves. Its log takes a line at each commit, checkout and reset, even on a
    // branch whose ref is packed. HEAD itself changes when a commit is checked out.
    for name in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&here, &["rev-parse", "--git-path", name]) {
            let path = here.join(path);
            if path.exists() {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    Some(commit)
}

/// What `git args` prints in `dir`, trimmed. None when it fails or prints nothing.
fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(args)
        .current_dir(dir)
        .output()
        .ok()?;
    let text = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}
