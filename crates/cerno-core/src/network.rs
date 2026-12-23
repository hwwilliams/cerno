//! Tells whether a folder is on a network drive, where the system doesn't say what other computers
//! change.

use std::path::Path;

/// Whether `folder` is on a network drive. False when the system can't say.
#[cfg(target_os = "linux")]
pub(crate) fn is_network(folder: &Path) -> bool {
    // The list has real paths, without links.
    let (Ok(folder), Ok(mounts)) = (
        std::fs::canonicalize(folder),
        std::fs::read("/proc/self/mountinfo"),
    ) else {
        return false;
    };
    listed_as_network(&mounts, &folder)
}

#[cfg(target_os = "macos")]
pub(crate) fn is_network(folder: &Path) -> bool {
    /// `MNT_LOCAL` in macOS's `sys/mount.h`: the drive is in this computer or plugged into it.
    const LOCAL: u32 = 0x1000;
    rustix::fs::statfs(folder).is_ok_and(|drive| drive.f_flags & LOCAL == 0)
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(crate) fn is_network(_: &Path) -> bool {
    false
}

/// The file systems that show another computer's files, as Linux names them.
#[cfg(target_os = "linux")]
const NETWORK: [&str; 15] = [
    "9p",
    "afs",
    "ceph",
    "cifs",
    "coda",
    "davfs",
    "fuse.davfs2",
    "fuse.glusterfs",
    "fuse.gvfsd-fuse",
    "fuse.rclone",
    "fuse.s3fs",
    "fuse.sshfs",
    "nfs",
    "nfs4",
    "smb3",
];

/// Whether the drive that holds `folder` is a network one, going by the lines of
/// `/proc/self/mountinfo`.
#[cfg(target_os = "linux")]
fn listed_as_network(mounts: &[u8], folder: &Path) -> bool {
    let drives = mounts.split(|&b| b == b'\n').filter_map(|line| {
        // The mount point is the fifth word. The file system is the first after a lone dash.
        let mut words = line.split(|&b| b == b' ');
        let point = unescaped(words.nth(4)?);
        let system = words.skip_while(|word| *word != b"-").nth(1)?;
        folder.starts_with(&point).then_some((point, system))
    });
    // The deepest one holds the folder. Of two on one point, the later one covers the other.
    drives
        .max_by_key(|(point, _)| point.components().count())
        .is_some_and(|(_, system)| NETWORK.iter().any(|name| name.as_bytes() == system))
}

/// A path from that list, which writes a space, a tab, a line break and a backslash as a backslash
/// and three octal digits.
#[cfg(target_os = "linux")]
fn unescaped(word: &[u8]) -> std::path::PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut path = Vec::with_capacity(word.len());
    let mut rest = word;
    while let [first, after @ ..] = rest {
        let digits = after.get(..3).filter(|_| *first == b'\\');
        let byte = digits
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        path.push(byte.unwrap_or(*first));
        rest = if byte.is_some() { &after[3..] } else { after };
    }
    std::ffi::OsString::from_vec(path).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "linux")]
    #[test]
    fn the_deepest_drive_that_holds_the_folder_counts() {
        let mounts = br"22 1 0:20 / / rw,relatime shared:1 - ext4 /dev/sda1 rw
40 22 0:44 / /mnt/nas rw shared:2 - autofs systemd-1 rw
41 40 0:45 / /mnt/nas rw shared:3 master:1 - cifs //server/share rw
42 41 0:46 / /mnt/nas/local rw - btrfs /dev/sdb1 rw
43 22 0:47 / /mnt/two\040words rw - fuse.sshfs me@server:/ rw
44 22 0:48 / /mnt/card rw - fuseblk /dev/sdc1 rw
";
        let network = |folder: &str| listed_as_network(mounts, Path::new(folder));
        assert!(network("/mnt/nas"));
        assert!(network("/mnt/nas/2026"));
        assert!(network("/mnt/two words/a"));
        assert!(!network("/mnt/nas/local/a"));
        assert!(!network("/mnt/nas2"));
        assert!(!network("/mnt/card"));
        assert!(!network("/home/me"));
        assert!(!listed_as_network(b"", Path::new("/home")));
    }

    #[test]
    fn this_folder_isnt_on_a_network_drive() {
        assert!(!is_network(&std::env::temp_dir()));
        assert!(!is_network(Path::new("/no/such/folder")));
    }
}
