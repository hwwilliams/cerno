# Cerno

Cerno is a fast photo browser and culling tool for Linux and macOS (Apple Silicon). It's built for getting through large shoots of JPEG and Fujifilm raw (RAF) files quickly, with no Adobe software. You browse a folder, mark the photos to delete or keep, crop a few and export.

![Cerno's window, with the folder tree on the left, one photo in the middle and a strip of thumbnails under it](docs/screenshots/browse.jpg)

Cerno never changes your photo files. Your marks, turns, crops and borders are saved in a small XMP sidecar file beside each photo.

- [Install](#install)
- [Browse your photos](#browse-your-photos)
- [Mark and sort](#mark-and-sort)
- [Crop, border and export](#crop-border-and-export)
- [Settings and keys](#settings-and-keys)
- [Privacy](#privacy)
- [Build from source](#build-from-source)
- [Report a problem](#report-a-problem)

## Install

Download Cerno from the [latest release](https://github.com/hwwilliams/cerno/releases/latest).

### Linux

Cerno runs on x86_64 computers with glibc 2.35 or later, as on Ubuntu 22.04. Pick the file for your system. Then run its command in the folder you downloaded it to, with `<version>` replaced by the version in the file's name.

| System | File | Command |
| --- | --- | --- |
| Debian, Ubuntu | `.deb` | `sudo apt install ./Cerno-<version>-x86_64.deb` |
| Fedora | `.rpm` | `sudo dnf install ./Cerno-<version>-x86_64.rpm` |
| openSUSE | `.rpm` | `sudo zypper install --allow-unsigned-rpm ./Cerno-<version>-x86_64.rpm` |
| Arch | `.pkg.tar.zst` | `sudo pacman -U ./Cerno-<version>-x86_64.pkg.tar.zst` |
| Any other | `.AppImage` | `chmod +x Cerno-<version>-x86_64.AppImage`, then `./Cerno-<version>-x86_64.AppImage` |

The AppImage uses your system's display and graphics libraries. A package lets your file manager offer Cerno for your photos. The AppImage isn't installed, so your system offers it only once you click "Make Cerno the default" in Settings, under About. If the AppImage won't start on a system without FUSE, run it with `--appimage-extract-and-run`.

### macOS

Cerno needs a Mac with Apple Silicon. Open the `.dmg` and drag Cerno to Applications. Cerno isn't signed by Apple, so macOS blocks it the first time:

1. Open Cerno, and close the warning that appears.
2. Open System Settings › Privacy & Security, and scroll down to Security.
3. Click Open Anyway beside Cerno, and confirm.

After that, Cerno opens like any other app.

### Updates

Cerno tells you when a newer version is out, and lists what changed. The AppImage and the Mac app can then install it for you. With a package, you download the new one and install it the same way.

## Browse your photos

### Open a folder

Press **Open folder** to pick a folder of photos. With a Linux package, `cerno <folder>` in a terminal opens one too. You can also drop a folder on the window, except on Wayland. A folder shows its own photos and those in all its subfolders, sorted by the time they were taken. A photo that doesn't record that time is sorted by when its file last changed. A folder without subfolders sorts by name instead. Click a subfolder in the tree to see only that part. The export folder set in Settings is left out of the folders above it, so click it to see your exports.

A RAF and a JPEG with the same name count as one photo, so a mark applies to both. JPEGs can also end in `.jpeg`, `.jpe` or `.jfif`, and JPEGs from other cameras work too. Cerno also shows GIF, PNG, WebP, SVG, BMP and ICO files as still pictures. You can't mark or edit those, so Cerno never moves or deletes one.

Photos that another app adds or changes show up without opening the folder again. Cerno remembers the size of its window and the last photo you viewed in each folder. A setting makes it open the last folder when it starts. You can also open a photo from your file manager, and pick Cerno as the app that opens JPEG and RAF files.

### Strip and grid

The browser view has two layouts, and G switches between them. The strip shows one photo large, with thumbnails under it. The grid shows many thumbnails, with a preview of the current photo under the **Show** list. In both, the status bar shows where you are, such as "31 of 48".

![The grid layout, with rows of thumbnails and a preview of the current photo](docs/screenshots/grid.jpg)

Frames from one burst or bracket share a line under their thumbnails. The status bar shows each frame's place, such as "Burst 2 of 5". Cerno reads this from Fujifilm's own data.

### Full view and zoom

Enter opens full view, where the photo fills the window. Z switches between the whole photo and 100% zoom, and the mouse wheel or a pinch zooms too. Drag to move around a zoomed photo. The top right corner of full view shows how far you've zoomed.

Cerno shows where a Fujifilm camera focused, as a small square on the photo. F shows or hides it, and Shift+Z zooms to 100% on that spot. H paints clipped highlights red.

![Full view of a photo at 100% zoom, with the focus point and the shot details](docs/screenshots/full-view.jpg)

### Shot details

The text at the bottom of the photo shows the file name and the exposure. Settings can add the focal length, lens, film simulation, capture time and more. It also changes how shutter speeds are written. The I key turns the text off and on.

Fujifilm cameras don't store the name of a film recipe, so you can save one in Settings under a name you type. A switch then shows that name on every photo with the same recipe settings.

### Side by side

S puts two photos next to each other, and zoom and pan move both. Select two photos with Ctrl+click (Cmd+click on a Mac) first, or Cerno shows the current photo and the next one. A caption under each side shows its mark and exposure, and underlines what differs. Tab switches the side that the arrow keys and marks act on.

![Two nearly identical photos side by side, each with a caption under it](docs/screenshots/side-by-side.jpg)

## Mark and sort

### Mark photos

| Key | What it does |
| --- | --- |
| X | Mark the photo for delete |
| 1 to 9 | Mark it to be moved to that folder |
| 0 | Clear the mark |
| Ctrl+Z (Cmd+Z) | Take back the last mark |
| U, Shift+U | Go to the next or previous unmarked photo |

In Settings, you give up to nine folders a name and a number key. Press a photo's mark key again to clear the mark. Cerno goes on to the next photo after you add one, unless you turn that off. With several photos selected in the strip or grid, a mark goes to all of them.

A delete mark is saved as a rating of -1, which is the usual "rejected" rating. [XMP sidecars](docs/xmp.md) describes everything Cerno writes.

### Show only some photos

The **Show** list under the folder tree shows all photos, only the unmarked ones, or only those with one mark. Each choice counts its photos.

![The grid showing only the photos marked for one folder](docs/screenshots/filter.jpg)

### Apply the marks

Nothing moves until you say so. Press **Apply** under the **Show** list, or Ctrl+Enter (Cmd+Enter), to see the whole plan first. The plan covers the photos shown, and a box adds the marks in other folders. You can leave out a photo or a whole group. Photos marked for delete go to the system trash, and the others move to their folders. Each photo's XMP sidecar goes with it, and a moved photo loses its move mark. Ctrl+Z (Cmd+Z) can't undo Apply. A photo that you restore from the trash still has its delete mark.

![The Apply marks dialog, listing the photos to delete and the photos to move](docs/screenshots/apply.jpg)

A photo can have other files with its name that Cerno doesn't show, such as the video of a Live Photo. Those stay where they are, and the plan doesn't list them.

### Clear the marks

**Clear all** removes the marks from the photos in view, after you confirm. Crops and borders stay, and Ctrl+Z (Cmd+Z) brings the marks back.

![The Clear marks dialog, which says how many marks it will remove](docs/screenshots/clear.jpg)

## Crop, border and export

### Turn and crop

[ and ] turn a photo by 90°. C starts crop mode. Draw a free crop by dragging, or press C again to pick 3:2, 1:1, 4:5, 3:4 or 16:9 and move that box into place. Enter saves the crop, and it's applied when you export. To remove a saved crop, press Backspace in crop mode.

![Crop mode, with the outside of the crop darkened and the ratios under the photo](docs/screenshots/crop.jpg)

A crop saved by another app, such as Lightroom, shows as a dashed outline. Export applies it too, unless it's tilted.

### Add a border

B starts border mode. Pick a color, width and shape, and the shot details to show as text, in one of four layouts. You see the photo as it will be exported. With several photos selected, Save gives each one the border, with its own shot details. The photo in the preview gets it too, even when it isn't selected. Backspace removes the border from the photo in the preview.

![Border mode, showing a white border with the camera and exposure as text](docs/screenshots/border.jpg)

### Export

E exports this photo, the selected photos or the photos shown, as sRGB JPEGs. You pick a size, and a folder and pattern for the file names. If a file with that name already exists, Cerno adds a number, unless you choose to skip the photo or replace the file. You can also leave out crops or borders with the **Apply crops** and **Add borders** boxes. A RAF and JPEG pair exports from the camera's JPEG, or you can have the RAF converted. Export runs in the background, so you can go on culling.

By default, export removes the GPS location and the serial numbers of the camera and lens. **Metadata** in Settings can keep them or remove more, and it can add your name and a copyright line. The export dialog says what will be removed, so check it before you share.

![The export dialog, with the choices of photos, size and folder](docs/screenshots/export.jpg)

### Copy a photo or find its file

Right-click a photo to copy its picture into another app, open the file with your system's default app, or show it in your file manager.

## Settings and keys

Settings opens with the comma key. It holds your move folders, what the shot details show, the export sizes, the metadata to remove, your film recipes and the cache. The settings are kept in a text file, `settings.toml`, which you can also edit by hand.

![The Settings dialog, showing the move folders](docs/screenshots/settings.jpg)

Press ? to see every key.

![The key list, with the keys grouped by what they do](docs/screenshots/keys.jpg)

## Privacy

Cerno has no account and no telemetry, and it doesn't upload crash reports. The update check is the only connection it makes on its own.

- Each time Cerno starts, it asks GitHub for the latest release. When that one is newer, it also asks for the list of releases, to show what changed.
- The requests say that they come from Cerno, and nothing about you or your photos. GitHub sees your IP address, as any website does.
- The switch in Settings › About turns the check off. Cerno then connects only when you press **Check now**.
- An update installs only when you agree, and only when its signature matches Cerno's key.

Logs and crash reports stay on your computer. They name photos and folders, so read them before you share them.

## Build from source

Install stable Rust, `cmake`, and a C compiler with its linker. On a Mac, the Xcode Command Line Tools give you the compiler and linker. On an x86_64 computer, install `nasm` too. Then get the source, build Cerno and run it, with your folder of photos in place of `~/Pictures`:

```sh
git clone https://github.com/hwwilliams/cerno.git
cd cerno
cargo build --release
target/release/cerno ~/Pictures
```

## Report a problem

[CONTRIBUTING.md](CONTRIBUTING.md) says how to report a bug, suggest an idea or send a change. To report a security problem privately, follow [SECURITY.md](SECURITY.md).

Cerno is in early development. The [changelog](CHANGELOG.md) lists what each version adds, the [product page](docs/product.md) says why Cerno works the way it does, and the [UI page](docs/ui.md) covers every view and key.

## License

Cerno is free software under the GNU General Public License, version 3 or any later version. The full text is in [LICENSE](LICENSE).

<!-- docs-checked: aa1a6fc1 -->
