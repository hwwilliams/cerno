//! Records the commit Cerno is built from as `CERNO_COMMIT`, for its system details (D-162). A
//! build can set that variable itself, such as one from a source tarball. Outside git and with no
//! variable, it's empty, and the details say "unknown".

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=CERNO_COMMIT");
    let given = std::env::var("CERNO_COMMIT").ok();
    let commit = match given.as_deref().map(str::trim) {
        Some(given) if !given.is_empty() => given.to_owned(),
        _ => from_git().unwrap_or_default(),
    };
    println!("cargo:rustc-env=CERNO_COMMIT={commit}");
}

/// The commit checked out, shortened to 12 characters. None when git or the repository isn't there.
fn from_git() -> Option<String> {
    let here = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR")?);
    let commit = git(&here, &["rev-parse", "--short=12", "HEAD"])?;
    // Built again when HEAD moves: when another branch is checked out, or a commit is made on this
    // one, which changes its own file or the packed refs.
    let mut watched = vec!["HEAD".to_owned(), "packed-refs".to_owned()];
    watched.extend(git(&here, &["symbolic-ref", "-q", "HEAD"]));
    for name in watched {
        if let Some(path) = git(&here, &["rev-parse", "--git-path", &name]) {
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
