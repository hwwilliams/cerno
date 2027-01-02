# Changelog

This page lists what changed in each version of Cerno, with the newest version first. A change that isn't in a release yet is under Unreleased.

## Unreleased

### Changed

- The pages in Settings now leave some space under the last setting, so it no longer sits against the line above Save and Cancel.

### Fixed

- When a photo or its sidecar is a link to a drive that has stopped answering, Stop and closing Cerno now work while Cerno applies marks or exports. Cerno gives up on that photo after about five seconds and names it. Opening a link to a photo on such a drive no longer freezes the window.

## 0.1.1 – 2027-01-02

### Added

- A button in Settings, under About, makes Cerno the default app for JPEG and Fujifilm RAF files. With the AppImage, it also adds Cerno to your system's list of apps.

### Fixed

- When a photo's sidecar is a link to a drive that has stopped answering, you can still mark your other photos, and a mark key on that photo no longer freezes the window. A message names the photo while its mark waits for the drive. The thumbnails, pictures and shot details of your other photos load too, and closing Cerno doesn't wait for the drive.
- A progressive JPEG of about 100 megapixels now shows, and so does its thumbnail. Cerno said that it couldn't show it. Cameras don't write such a JPEG, but another app that saves a photo again can.
- When you zoom in on a photo whose raw won't develop, Cerno now says "Can't develop the raw". Before, the photo showed soft with no reason.
- When the JPEG of a RAF and JPEG pair won't load, Cerno shows the RAF's preview. Once you zoom to the size of that preview, it now says "Can't load the JPEG".
- A photo whose raw won't develop no longer takes the memory of the raw when Cerno counts what it can load ahead. So more of the photos around it can stay ready.
- Replace no longer overwrites a file that another app saves just after you press Export.
- Replace no longer overwrites a file that another app saves while Cerno writes the export.
- Cerno no longer overwrites a sidecar that another app saves while Cerno writes it.
- Cerno no longer overwrites an edit to the settings file that you save while Cerno saves it.
- On a network drive whose clock is behind your computer's, Replace no longer overwrites a file saved after you pressed Export.
- When an editor turns the JPEG of a RAF and JPEG pair upright and leaves out its orientation or writes 1, the photo no longer shows on its side. Its thumbnail no longer comes from the small preview that the editor kept.
- On a JPEG that an editor turned upright, the focus square and Shift+Z no longer miss the spot. Without a RAF beside it, such a JPEG has no focus square.
- On a cropped JPEG, the focus square and Shift+Z no longer miss the spot. A JPEG that was edited, or that Cerno exported, now has a square only when it shows the whole photo and its RAF is beside it.
- Cerno no longer turns an upright JPEG a second time after a crop to a square. Nor does it after a half turn or a crop back to the camera's shape, when the files show that an editor saved the JPEG again.
- When the RAF of such a JPEG is gone or damaged, its crop and turn in the sidecar now stay in place, as long as the JPEG's thumbnail still shows the camera's turn.
- Replace now also keeps an old export that another app writes into while Cerno replaces it.
- When a photo is a link to a file in another folder, its thumbnail and picture now follow that file. Before, they stayed as they were until you opened the folder again.
- When a photo or a sidecar is a link to a drive that has stopped answering, the folder now opens without waiting for that drive. Changes to your other photos still show.
- With photos selected, the key of a mark that they all have now clears it, also on a busy computer, once Cerno has read their marks.
- After 0 and then undo, the key of a mark that the photos have again clears it.
- After 0 and then undo, 0 on one of those photos clears its mark, also while Cerno is still writing the marks back. Before, the mark could come back.
- A photo that Cerno left in a hidden folder, because it was stopped during a move, now gets its name back when you open the folder again.
- On a disk such as an exFAT card on a Mac, stopping Cerno during a move no longer leaves part of a photo under its name.
- With photos selected, Save in border mode no longer gives a border to a photo whose picture can't be shown. The message counts it with the other selected files that can't have one.
- When Replace meets a link to the photo itself under the export's name, the message now says that the name is one of the photo's own files. It said that a new file in the folder has that name.
- When an export can't read a photo's shot details, it now names the photo whose border lacks them. The photo is still exported.
- When Cerno couldn't read a photo's sidecar, such as for lack of permission, it now reads it once you put that right. The mark, turn, crop and border show without opening the folder again.
- When Cerno could read only one file of a RAF and JPEG pair for lack of permission, the picture now loads again once you put that right.
- A thumbnail that showed on its side because its RAF couldn't be read now turns upright once you put the RAF's permissions right. A focus square that was missing for the same reason shows then too.
- A JPEG that another app cropped without saving it again, as jpegtran does, now gets a thumbnail of the crop. It showed the whole photo. Cerno makes all thumbnails again once after this update, so that the ones it kept are right too.
- In a folder with subfolders, a photo that Cerno couldn't read for lack of permission now moves to the place of the time it was taken once you put that right.
- Undo for a photo that's gone now stays on the current photo when that photo's folder is already open. It went to the first photo in the folder.
- Undo for a photo whose folder is gone now stays on the current folder and photo. It switched to the folder that was gone.
- Holding the key that opens the key list no longer closes it again at once.
- The example in the Copyright box in Settings no longer has a year in it.
- A JPEG from a 100 MP camera is now sharp at 100%. It was stretched from a smaller picture, and beside a RAF it showed the RAF's preview.
- When the graphics card can't hold a photo at its full size, Cerno now says that it's too big to show sharp.
- Copy image now works for a JPEG from a 100 MP camera. It said that the picture was too big to load whole.
- A RAF without a JPEG from a 100 MP camera is now sharp at 100% and exports at its full size. It showed and exported only the smaller preview inside the file.
- With more than 300 photos on screen, all of their thumbnails now stay. Some went missing, and Cerno made them again and again.
- Closing Cerno while it downloads an update no longer leaves part of the download behind as a hidden file.
- When another app leaves an empty move target in a sidecar that Cerno made, removing the photo's last border, crop or turn now deletes the file. Before, the file stayed.

## 0.1.0 – 2027-01-01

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
- Crop a photo with C or the Crop button. Draw the crop by hand, or pick 3:2, 1:1, 4:5, 3:4 or 16:9 and move it into place. When a crop saved earlier can't be read, crop mode says so, and Remove crop deletes it. The photo's own files never change, and the crop is applied when you export. A setting decides how dark the outside of the crop shows.
- A crop saved in a photo's XMP sidecar, such as one from Lightroom, shows as a dashed outline over the picture and as a badge under the thumbnail. Export applies it, unless you turn off Apply crops. A tilted crop isn't applied.
- Add a border to a photo with B or the Border button. Pick its colour, width and shape, and the shot details it shows as text, in one of four layouts. The picture shows the photo as it will be exported. With photos selected, Save gives each one the same border, with its own shot details.
- A border saved in a photo's XMP sidecar shows as a badge under the thumbnail. At export, it goes around the photo or its crop and shows the shot details as text. Turn off Add borders to export without it.
- The top bar shows Cerno's logo, and the path of the open folder with your home folder as `~`. Point at the path to see all of it.
- Buttons in the top bar for the strip, the grid, side by side, full view, cropping, borders, export, Settings and the key list. Point at one to see its key.
- Export photos as JPEGs at a size you choose, and leave out the location and the serial numbers of the camera and lens.
- The window opens at the size it was closed at, and maximized if it was. When that size doesn't fit on the screen, it opens smaller. It also opens in the same place, except on Wayland, where the system places it.
- Save the film recipe of a Fujifilm photo in Settings, under a name you type. A switch in Settings then shows that name in the shot details of every photo with the same recipe settings. The toning of a black and white photo counts as one of those settings.
- Photos and marks that another app adds or changes show without opening the folder again. A folder that can't be read shows its photos once it can be read again. So does the open folder when it disappears and comes back, as on a drive you unplug.
- Cerno looks for a newer version when it starts. It lists what changed since yours, and installs the new version when you ask. A switch in Settings turns the check off. After an update, What's new opens the page on GitHub that lists the changes.
- A log and crash reports, which stay on your computer.
- Packages for Debian, Ubuntu, Fedora, openSUSE and Arch, and an AppImage for any other Linux (all x86_64). A disk image for Macs with Apple Silicon.
