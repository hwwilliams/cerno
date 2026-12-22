//! Opens a photo's file in the app the system uses for it, and shows it in the file manager
//! (D-102). Its name goes to the system as it is, never through a shell.
//!
//! Paths are absolute. Both calls wait for the system's answer, which may come only when the other
//! app closes. So each belongs on a thread that nothing waits for, unlike a `Task`'s.

use std::io;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};

/// The system's command that opens a file or a folder in its default app.
#[cfg(target_os = "macos")]
const OPENER: &str = "/usr/bin/open";
#[cfg(not(target_os = "macos"))]
const OPENER: &str = "xdg-open";

/// Opens `file` in the default app for its type. On some Linux desktops this waits until that app
/// closes.
pub fn open(file: &Path) -> io::Result<()> {
    // The system's own answer for a file that's gone doesn't say so.
    file.metadata()?;
    run(&mut opener(file), "no app could open it")
}

/// Shows `file` in the file manager, selected. A file manager that can't select it shows its
/// folder.
#[cfg(target_os = "macos")]
pub fn show_in_folder(file: &Path) -> io::Result<()> {
    file.metadata()?;
    run(&mut finder(file), "Finder couldn't show it")
}

/// Shows `file` in the file manager, selected. When none can select it, its folder opens in the
/// default app for folders.
#[cfg(not(target_os = "macos"))]
pub fn show_in_folder(file: &Path) -> io::Result<()> {
    file.metadata()?;
    if select(file).is_ok() {
        return Ok(());
    }
    let folder = file.parent().unwrap_or(file);
    run(&mut opener(folder), "no app could open its folder")
}

fn opener(path: &Path) -> Command {
    let mut command = Command::new(OPENER);
    command.arg(path);
    command
}

#[cfg(target_os = "macos")]
fn finder(file: &Path) -> Command {
    let mut command = Command::new(OPENER);
    command.arg("-R").arg(file);
    command
}

/// Runs `command` until it ends. `failed` is the error when it ends badly.
fn run(command: &mut Command, failed: &str) -> io::Result<()> {
    let ended = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        // Apart from Cerno's own group, so Ctrl+C in Cerno's terminal doesn't end the other app.
        .process_group(0)
        .status()
        .map_err(|e| {
            let program = command.get_program().display();
            io::Error::new(e.kind(), format!("can't run {program}: {e}"))
        })?;
    if ended.success() {
        Ok(())
    } else {
        Err(io::Error::other(failed))
    }
}

/// Asks the file manager to show `file` selected, through the interface that Linux file managers
/// share. One that isn't running starts.
#[cfg(not(target_os = "macos"))]
fn select(file: &Path) -> zbus::Result<()> {
    const NAME: &str = "org.freedesktop.FileManager1";
    /// D-Bus's own usual limit, which zbus doesn't set.
    const LIMIT: std::time::Duration = std::time::Duration::from_secs(25);
    let bus = zbus::blocking::connection::Builder::session()?
        .method_timeout(LIMIT)
        .build()?;
    // The second one is an ID for a startup notification, which Cerno doesn't give.
    let files = (vec![file_uri(file)], "");
    let path = "/org/freedesktop/FileManager1";
    bus.call_method(Some(NAME), path, Some(NAME), "ShowItems", &files)?;
    Ok(())
}

/// The `file:` address of `path`. Every byte that could mean something else there is written as
/// `%` and its number.
#[cfg(not(target_os = "macos"))]
fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = "file://".to_owned();
    for &byte in path.as_os_str().as_encoded_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'.' | b'_' | b'~' => {
                uri.push(byte.into());
            }
            _ => write!(uri, "%{byte:02X}").expect("writing to a string"),
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A name with everything a shell or an address would read as something else.
    const ODD: &str = "/shoots/été 'a' \"b\" #1 100%20 $(x);&/写真?.RAF";

    fn args(command: &Command) -> Vec<&str> {
        command
            .get_args()
            .map(|arg| arg.to_str().unwrap())
            .collect()
    }

    #[test]
    fn a_name_is_given_as_it_is() {
        assert_eq!(args(&opener(Path::new(ODD))), [ODD]);
        #[cfg(target_os = "macos")]
        assert_eq!(args(&finder(Path::new(ODD))), ["-R", ODD]);
    }

    #[cfg(not(target_os = "macos"))]
    #[test]
    fn an_address_keeps_every_byte_of_the_name() {
        assert_eq!(file_uri(Path::new("/a/B-1_2.~jpg")), "file:///a/B-1_2.~jpg");
        assert_eq!(
            file_uri(Path::new(ODD)),
            "file:///shoots/%C3%A9t%C3%A9%20%27a%27%20%22b%22%20%231%20100%2520%20%24%28x%29%3B%26\
             /%E5%86%99%E7%9C%9F%3F.RAF"
        );
        // A name that isn't UTF-8.
        use std::os::unix::ffi::OsStrExt;
        let odd = std::ffi::OsStr::from_bytes(b"/a\xff.jpg");
        assert_eq!(file_uri(Path::new(odd)), "file:///a%FF.jpg");
    }

    #[test]
    fn a_file_thats_gone_says_so() {
        let tmp = tempfile::tempdir().unwrap();
        let gone = tmp.path().join("gone.jpg");
        for call in [open, show_in_folder] {
            assert_eq!(call(&gone).unwrap_err().kind(), io::ErrorKind::NotFound);
        }
    }

    #[test]
    fn a_command_that_fails_gives_the_reason() {
        run(&mut Command::new("true"), "why").unwrap();
        let failed = run(&mut Command::new("false"), "why").unwrap_err();
        assert_eq!(failed.to_string(), "why");
        let missing = run(&mut Command::new("cerno-has-no-such-command"), "why");
        let missing = missing.unwrap_err().to_string();
        assert!(missing.starts_with("can't run cerno-has-no-such-command: "));
    }
}
