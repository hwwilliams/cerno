# Changelog

This page lists what changed in each version of Cerno, with the newest version first. A change that isn't in a release yet is under Unreleased.

## Unreleased

### Added

- Cerno starts with no folder open, and an Open folder button in the middle of the window. You can also drop a folder on the window, except on Wayland. A switch in Settings opens the last folder instead.
- Browse a folder and all of its subfolders together, as a strip or a grid. A RAF and a JPEG of the same photo show as one photo. A JPEG can also end in `.jpeg`, `.jpe` or `.jfif`.
- GIF, PNG, WebP, SVG, BMP and ICO files show too, as still pictures. You can't mark, turn, crop or export them, so Cerno never moves or deletes one.
- Look at photos in full view, zoom to 100%, and see the clipped highlights, the focus point and the shot details.
- Compare two photos side by side with S or the Side by side button. Zoom and pan move both. A caption under each one shows its mark and exposure, and underlines what differs. Tab or a click picks the side that the arrow keys and marks act on.
- Open a photo in Cerno from your file manager, or pick Cerno as the app that opens JPEG and Fujifilm RAF files. On Linux, this needs one of the packages, because the system doesn't know about an AppImage.
- Shutter speeds show with their unit, such as 1/250 s and 2.5 s. Settings has two other ways to write them.
- The status bar shows the current photo's place among the photos in view, such as 31 of 48. The file name and the exposure show in one place, the shot details over the picture.
- A photo marked for a move shows the number of its target under its thumbnail. Point at the thumbnail to see the target's name.
- Full view shows that place too, at the right end of the shot details. The I key shows and hides them together.
- Full view shows how far a photo is zoomed, such as 100%, in its top right corner.
- F shows or hides the square that marks where the camera focused. A switch in Settings decides whether it shows when Cerno starts.
- Mark photos for delete, or to move to one of nine folders. Cerno shows the whole plan before it changes a file, and photos marked for delete go to the system trash.
- Marks are kept in XMP sidecars beside the photos.
- With photos selected in the strip or the grid, the mark keys act on all of them, and one undo takes it back. In full view and side by side, they still mark one photo.
- Right-click a photo and pick Copy image to paste its picture into another app. A RAF and JPEG pair has one entry for each file.
- Show only the photos with one mark, or go straight to the next unmarked photo.
- Photos taken in a burst or a bracket show as a group.
- Turn a photo by 90°.
- Crop a photo with C or the Crop button. Draw the crop by hand, or pick 3:2, 1:1, 4:5, 3:4 or 16:9 and move it into place. The photo's own files never change, and the crop is applied when you export. A setting decides how dark the outside of the crop shows.
- A crop saved in a photo's XMP sidecar, such as one from Lightroom, shows as a dashed outline over the picture and as a badge under the thumbnail. Export applies it, unless you turn off Apply crops. A tilted crop isn't applied.
- Add a border to a photo with B or the Border button. Pick its colour, width and shape, and the shot details it shows as text, in one of four layouts. The picture shows the photo as it will be exported. With photos selected, Save gives each one the same border, with its own shot details.
- A border saved in a photo's XMP sidecar shows as a badge under the thumbnail. At export, it goes around the photo or its crop and shows the shot details as text. Turn off Add borders to export without it.
- The top bar shows Cerno's logo, and the path of the open folder with your home folder as `~`. Point at the path to see all of it.
- Buttons in the top bar for the strip, the grid, side by side, full view, cropping, borders, export, Settings and the key list. Point at one to see its key.
- Export photos as JPEGs at a size you choose, and leave out the location and the serial numbers of the camera and lens.
- The window opens at the size it was closed at, and maximized if it was. When that size doesn't fit on the screen, it opens smaller. It also opens in the same place, except on Wayland, where the system places it.
- Save the film recipe of a Fujifilm photo in Settings, under a name you type. A switch in Settings then shows that name in the shot details of every photo with the same recipe settings. The toning of a black and white photo counts as one of those settings.
- Photos and marks that another app adds or changes show without opening the folder again. A folder that can't be read shows its photos once it can be read again. So does the open folder when it disappears and comes back, as on a drive you unplug.
- Cerno looks for a newer version when it starts, at most once a day. It lists what changed since yours, and installs the new version when you ask. A switch in Settings turns the check off. After an update, What's new shows the changes once more.
- A log and crash reports, which stay on your computer.
- Packages for Debian, Ubuntu, Fedora, openSUSE and Arch, and an AppImage for any other Linux (all x86_64). A disk image for Macs with Apple Silicon.

### Fixed

- The export summary and the end message now say how many photos were exported whole because their crop can't be read, and how many could be missing a saved turn because their sidecar or turn can't be read (#488).
- A key pressed at the same moment as a click changes the photo you meant. Before, a mark or a turn could go to the first photo of the filter you clicked, or to the other photo in side by side.
- Stop in the update dialog always keeps the new version out. Before, an update stopped just before it was installed could still be installed. Closing the window at that moment could cut the install short.
- After another app replaces a photo, Cerno shows that photo's own mark, thumbnail and shot details. Before, the old ones could stay.
- When Cerno is the default app for photos, opening two of them in another app within a few seconds no longer takes you to another folder.
- With Apply crops and Add borders both off, the export dialog says how many photos have a sidecar that can't be read. A turn you saved could be missing from them, and nothing said so before.
- An export that replaces files never overwrites a photo that arrives in the folder while the export runs.
- Crop mode says when the crop saved in a photo's sidecar can't be read, and Remove crop deletes it.
- Marking selected photos for a move folder leaves alone a photo whose sidecar already names the same folder another way, such as `./picks/` and `./picks`. Before, Cerno rewrote that photo's sidecar and counted it as changed when it hadn't read the photo yet.
- A sidecar can be a link to a file in another folder. When another app changes that file, Cerno shows the new mark, turn, crop and border within a few seconds. Before, the old ones stayed.
- A photo whose file Cerno wasn't allowed to read shows once you put its permissions right. Before, you had to open the folder again.
