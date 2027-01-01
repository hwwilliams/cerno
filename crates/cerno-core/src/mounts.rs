//! Which disks should be connected, and which are. Linux lists both. On macOS a disk's folder goes
//! away with the disk, so there is nothing to look up.

use std::path::{Path, PathBuf};

/// The place of a disk that `/etc/fstab` lists and that isn't connected, when `folder` is on it. The
/// disk's empty folder stays there, so what's put in it would land on another disk, and be hidden once
/// the right one is back. A photo that is in that folder itself, `from`, can move around in it.
#[cfg(target_os = "linux")]
pub(crate) fn missing_disk(folder: &Path, from: &Path) -> Option<PathBuf> {
    let listed = std::fs::read("/etc/fstab").ok()?;
    let mounted = std::fs::read("/proc/self/mountinfo").ok()?;
    missing(&real(folder)?, &real(from)?, &listed, &mounted)
}

#[cfg(not(target_os = "linux"))]
pub(crate) fn missing_disk(_folder: &Path, _from: &Path) -> Option<PathBuf> {
    None
}

/// The top folders of the disks that are connected.
pub(crate) fn points() -> Vec<PathBuf> {
    #[cfg(target_os = "linux")]
    let points = std::fs::read("/proc/self/mountinfo")
        .map(|mounted| places(&mounted, 4).collect::<Vec<_>>())
        .unwrap_or_default();
    // macOS puts every other disk there. Listing it asks none of them for anything.
    #[cfg(not(target_os = "linux"))]
    let points = std::fs::read_dir("/Volumes")
        .map(|disks| disks.flatten().map(|disk| disk.path()).collect::<Vec<_>>())
        .unwrap_or_default();
    #[cfg(any(test, feature = "test-drives"))]
    let points = [points, crate::links::test_drives::points()].concat();
    points
}

/// `folder` with its links followed, as far as it's there.
pub(crate) fn real(folder: &Path) -> Option<PathBuf> {
    folder.ancestors().find_map(|there| {
        let real = std::fs::canonicalize(there).ok()?;
        Some(real.join(folder.strip_prefix(there).ok()?))
    })
}

/// The top folder of the disk that `folder` is on, from the text of `/proc/self/mountinfo`. `folder`
/// has no links in it.
#[cfg(target_os = "linux")]
pub(crate) fn top_of(folder: &Path, mounted: &[u8]) -> Option<PathBuf> {
    deepest(places(mounted, 4), folder)
}

/// The deepest of the `places` that holds `path`.
pub(crate) fn deepest(places: impl Iterator<Item = PathBuf>, path: &Path) -> Option<PathBuf> {
    let holds = places.filter(|place| path.starts_with(place));
    holds.max_by_key(|place| place.components().count())
}

/// Does what `missing_disk` does, from the text of the two files. `folder` and `from` have no links in
/// them.
#[cfg(target_os = "linux")]
pub(crate) fn missing(
    folder: &Path,
    from: &Path,
    listed: &[u8],
    mounted: &[u8],
) -> Option<PathBuf> {
    // The place is the second field in one, and the fifth in the other.
    let mounted: Vec<PathBuf> = places(mounted, 4).collect();
    places(listed, 1).find(|place| {
        // Looked at first, since following the links of a network disk that doesn't answer would wait.
        if !place.is_absolute() || mounted.contains(place) {
            return false;
        }
        // The other paths have no links in them.
        let real = real(place).unwrap_or_else(|| place.clone());
        folder.starts_with(&real) && !from.starts_with(&real) && !mounted.contains(&real)
    })
}

/// The path in one field of each line, counted from 0. Comments have none.
#[cfg(target_os = "linux")]
fn places(text: &[u8], field: usize) -> impl Iterator<Item = PathBuf> {
    text.split(|b| *b == b'\n').filter_map(move |line| {
        let mut fields = line
            .split(|b| b.is_ascii_whitespace())
            .filter(|field| !field.is_empty())
            .peekable();
        if fields.peek()?.starts_with(b"#") {
            return None;
        }
        // Compared as paths, so a slash at the end makes no difference.
        fields.nth(field).map(unescaped)
    })
}

/// A path as those files write it: a space, a tab, a line break and a backslash are three octal digits
/// after a backslash.
#[cfg(target_os = "linux")]
pub(crate) fn unescaped(field: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    let mut path = Vec::with_capacity(field.len());
    let mut rest = field;
    while let [first, after @ ..] = rest {
        rest = after;
        match after {
            [
                a @ b'0'..=b'3',
                b @ b'0'..=b'7',
                c @ b'0'..=b'7',
                after @ ..,
            ] if *first == b'\\' => {
                path.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                rest = after;
            }
            _ => path.push(*first),
        }
    }
    std::ffi::OsString::from_vec(path).into()
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    const FSTAB: &str = "# <file system> <mount point>\n\
        #UUID=0 /mnt/off ext4 defaults 0 0\n\
        UUID=1 / btrfs defaults 0 0\n\
        UUID=2 /mnt/photos/ ext4 defaults 0 0\n\
        UUID=3\t/mnt/two\\040words  ext4 defaults 0 0\n\
        //nas/pictures /mnt/nas cifs x-systemd.automount 0 0\n\
        UUID=4 none swap defaults 0 0\n\n";

    const ROOT: &str = "42 1 0:35 /@ / rw shared:1 - btrfs /dev/a rw\n\
        43 42 0:40 / /mnt/nas rw shared:2 - autofs systemd-1 rw\n";

    #[test]
    fn a_disk_that_is_listed_and_not_connected_is_missing() {
        let missing = |folder: &str, mounted: &str| {
            let from = Path::new("/home/me/shoot");
            missing(
                Path::new(folder),
                from,
                FSTAB.as_bytes(),
                mounted.as_bytes(),
            )
        };
        for (folder, disk) in [
            ("/mnt/photos", Some("/mnt/photos")),
            ("/mnt/photos/2026/picks", Some("/mnt/photos")),
            ("/mnt/two words/picks", Some("/mnt/two words")),
            // On the disk that's always there, in a folder whose name only starts the same.
            ("/mnt/photos-old/picks", None),
            ("/home/me/none", None),
            ("/mnt/off/picks", None),
            // The system connects this one when something looks at it.
            ("/mnt/nas/picks", None),
        ] {
            assert_eq!(missing(folder, ROOT), disk.map(PathBuf::from), "{folder}");
        }
        let all = format!(
            "{ROOT}44 42 8:1 / /mnt/photos rw - ext4 /dev/b rw\n\
             45 42 8:2 / /mnt/two\\040words rw - ext4 /dev/c rw\n"
        );
        assert_eq!(missing("/mnt/photos/picks", &all), None);
        assert_eq!(missing("/mnt/two words/picks", &all), None);
    }

    #[test]
    fn a_photo_in_an_empty_disk_folder_can_move_around_in_it() {
        let photos = Path::new("/mnt/photos");
        let missing = |from: &Path| {
            missing(
                &photos.join("picks"),
                from,
                FSTAB.as_bytes(),
                ROOT.as_bytes(),
            )
        };
        assert_eq!(missing(&photos.join("2026")), None);
        assert_eq!(missing(Path::new("/mnt")), Some(photos.into()));
    }

    #[test]
    fn the_connected_disks_are_where_they_are_mounted() {
        assert!(points().contains(&PathBuf::from("/proc")));
    }

    #[test]
    fn the_top_of_a_disk_is_the_deepest_place_that_holds_the_folder() {
        let top = |folder: &str| top_of(Path::new(folder), ROOT.as_bytes());
        for (folder, disk) in [
            ("/mnt/nas/2026", "/mnt/nas"),
            ("/mnt/nas", "/mnt/nas"),
            ("/mnt/nas-old", "/"),
        ] {
            assert_eq!(top(folder), Some(disk.into()), "{folder}");
        }
    }

    #[test]
    fn a_disk_listed_through_a_link_is_missing_too() {
        let tmp = tempfile::tempdir().unwrap();
        let top = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir_all(top.join("run/photos")).unwrap();
        std::os::unix::fs::symlink("run", top.join("link")).unwrap();
        let listed = format!("UUID=1 {}/link/photos ext4 defaults 0 0\n", top.display());
        let missing = |mounted: &str| {
            let folder = top.join("run/photos/picks");
            missing(
                &folder,
                Path::new("/"),
                listed.as_bytes(),
                mounted.as_bytes(),
            )
        };
        assert_eq!(missing(ROOT), Some(top.join("link/photos")));
        // The system lists it without the link.
        let line = format!(
            "44 42 8:1 / {}/run/photos rw - ext4 /dev/b rw\n",
            top.display()
        );
        assert_eq!(missing(&format!("{ROOT}{line}")), None);
    }

    #[test]
    fn links_are_followed_as_far_as_the_folder_is_there() {
        let tmp = tempfile::tempdir().unwrap();
        let top = std::fs::canonicalize(tmp.path()).unwrap();
        std::fs::create_dir(top.join("disk")).unwrap();
        std::os::unix::fs::symlink("disk", top.join("link")).unwrap();
        let folder = real(&top.join("link/new/deep")).unwrap();
        assert_eq!(folder, top.join("disk/new/deep"));
    }

    #[test]
    fn the_temp_folder_is_on_no_missing_disk() {
        assert_eq!(missing_disk(&std::env::temp_dir(), Path::new("/")), None);
    }
}
