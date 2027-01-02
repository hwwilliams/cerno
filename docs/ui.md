# Cerno: UI

## Look

- **Colours:** each one has one meaning (D-109). Blue shows where you are: the current photo, the active side and the focused control. Red marks a photo for delete. Yellow marks it for a move. Orange is for warnings, and a warning triangle comes with it. Everything else is a neutral grey with no tint, so the colours around a photo don't change how it looks. Cerno is always dark, whatever the system is set to (D-118).
- **Where you are:** the current photo has a blue outline, and selected photos have a white one. A photo that is both has the blue outline with a white edge around it. In side by side, the other side's photo has a dashed blue outline. A thin dark gap keeps the outline apart from the photo. The current folder and filter have a blue bar on their left edge (D-119).
- **Contrast:** text has at least 4.5 to 1, and the outlines of text boxes and menus have at least 3 to 1 (D-120).
- **Type:** Atkinson Hyperlegible, in regular and bold (D-110). Its digits differ in width, so the photo's place in the view and each note about the photo in the status bar have a fixed slot. They stay put while stepping. A note too long for the window is cut short, so the mark counts always show. Border text keeps its own typeface, Instrument Sans.
- **The photo's own colors:** a JPEG or RAF photo in a wider color space than sRGB, such as an iPhone's, is converted to sRGB. Its thumbnail isn't, so the two can differ a little (D-194).
- **Nothing covers the photo while you edit or compare** (D-113). The crop bar and the border bar take the place of the strip. Side by side captions sit under the pictures.

## Views

### Window size and place

The window opens at 1200 × 800 the first time. After that, it opens as it was closed. What comes back depends on the system:

| System | Size | Place | Maximized |
|---|---|---|---|
| Linux with Wayland | Yes | No. The system places the window, and an app can't choose or find out where. | Yes |
| Linux with X11 | Yes | Yes | Yes |
| macOS | Yes | Yes | Yes |

A window that was closed maximized also keeps the size it had before that, and goes back to it when it's no longer maximized.

A size that doesn't fit on the screen is made smaller, so the title bar and the bottom edge both show (D-181). This can happen at the first start on a small screen, or after a move to a smaller one.

### Top bar

The top bar has Cerno's logo at its left end, and then the Open folder button. The path of the open folder comes after them. These buttons are at the right end (D-177):

| Button | What it does | Key |
|---|---|---|
| Strip, Grid | Switches to that layout. The one in use is lit. | G |
| Side by side | Shows two photos side by side, or goes back to one. It's lit while two show. | S |
| Full view | Opens full view | Enter |
| Crop | Starts crop mode. In crop mode, goes on to the next ratio. | C |
| Border | Opens border mode. In border mode, leaves it as Cancel does. | B |
| Export | Opens the export dialog | E |
| Settings | Opens Settings | , |
| Keys | Opens the key list | ? |

- The logo is the C and its blue dot, without the icon's square (D-96). The dot is part of the logo, so its blue doesn't show where you are. The logo is drawn at the screen's own pixel size, so it's sharp at any display scale. Screen readers call it "Cerno".
- The home folder shows as `~` in the path, such as `~/Pictures/Iceland`. Pointing at such a path shows all of it, with the home folder written out.
- Each button does what its key does. Pointing at the button shows the key.
- Side by side, Full view, Crop, Border and Export are off while no folder is open, because their keys do nothing then.
- In crop mode, Crop is lit. In border mode, Border is lit. Strip, Grid, Side by side and Full view are off in both modes, and so is the other mode's button, because the view stays as it is until the mode ends.
- The buttons keep their place whatever the path is. In a narrow window, the path is cut short first, and then the name of the filter. Pointing at a cut path shows all of it.
- In a narrow window, the buttons stand closer together, which leaves the path some room. The number of photos can also lose its word there, so "998 photos" shows as "(998)".
- The window gets no smaller than 720 × 480, so every button fits. Where the system makes it narrower anyway, or Ctrl/Cmd and + make everything bigger, the buttons scroll sideways.
- Full view has no top bar.

### No folder open

Cerno starts with no folder open, unless it's given a folder or a photo, or Settings says to open the last one (D-77). An Open folder button then shows in the middle of the window too, and it does what the one in the top bar does. Where the window takes drops, a line under the button says that a folder can also be dropped on it (D-161).

- The folder tree and the filter show once a folder opens.
- Tab reaches each button, and Enter or Space presses it.
- The keys that act on photos do nothing.

With "Open the last folder when Cerno starts" on in Settings, Cerno saves which folder is open and starts on it. A folder or a photo given on the command line, by the file manager or by the Dock comes first. When the last folder is gone or can't be read, Cerno starts with no folder open. Turning the switch off removes the saved folder. It stays saved when the settings file can't be read, because Cerno doesn't know then whether the switch is on.

### Folder tree

Clicking a folder shows every photo in it and in all of its subfolders, sorted together (D-31). Clicking a subfolder narrows the view to that subfolder and the folders under it.

The tree starts at a top folder picked with the Open folder button, given on the command line, or dropped on the window (D-77, D-161). On a Mac, a folder dropped on the Dock icon opens too (D-160). The system can also open a photo in Cerno, which opens its folder at that photo in the browser view (D-176). Hidden folders and links to folders are left out (D-74, D-75).

The tree of a folder starts at its top. The one exception is the last folder with the switch for it on (D-77). When Cerno starts on that folder again, its tree is scrolled to where it was left. That waits until enough folders are listed, and it's left out once the user does something in the tree.

- A folder's count in the tree includes its subfolders.
- The export folder set in Settings is in the tree. The folders above it leave its photos out of their views and counts (D-31).
- The top bar gives the folder's path, the number of photos, and how many subfolders the view includes.
- The status bar names the subfolder of a photo that isn't directly in the selected folder, such as "in day1".
- Marking, applying and clearing all work on the photos in view.
- Selecting a folder returns to the photo last viewed in it (D-104).
- Cerno watches the folders in view (D-103). Photos that another app adds or removes join or leave the view, and the counts follow. When another app changes a sidecar, Cerno reads it again.
  - A photo or a sidecar can be a link to a file in another folder, and the system doesn't say when that file changes. This is why Cerno looks at the files that links lead to every five seconds. A change there shows up to about seven seconds later. It takes longer when the look itself took long, as on a slow network drive. When the drive a link leads to stops answering, Cerno waits two seconds for it and then goes on without it, so changes to other files still show. A photo or a sidecar there keeps what Cerno last saw of it. For one that Cerno never saw, it depends on the folder. When the folder holds another file of the same photo, such as a JPEG next to a linked RAF, the link counts as a file, so the photo keeps all its files. Otherwise, it is left out until the drive answers.
  - A drive that stops answering doesn't hold up your other photos. Cerno reads and writes the sidecar of a photo with a link to that drive apart from the others (#587). It also loads the thumbnail, pictures and shot details of such a photo apart from the others, and closing Cerno doesn't wait for them. When a change to it has waited five seconds, a message names the photo and says to keep Cerno open. Cerno writes the change once the drive answers. When you close Cerno while the drive still doesn't answer, that change is lost, and the log names the photo. Until Cerno has read such a sidecar, the photo can't be cropped or bordered. Apply and Export start only once every change to a sidecar is written. While they wait for that drive, Stop or closing Cerno ends the wait, and no file is moved or exported. When the drive stops answering once they run, Stop or closing Cerno waits five seconds for it and then gives up on the photo (#623). The message names the photo. A drive that stopped answering partway through that photo can still finish it once it answers. When you close Cerno before then, that photo can be left partway.
  - A new photo joins once its file is whole. That is when the app copying it closes the file, or when the file hasn't changed for a second.
  - When the current photo goes, the next one takes its place.
  - Cerno tries a folder that can't be read again by itself, until it can be read or is gone. The first try comes after a second. Each wait after that is twice as long as the one before, up to 30 seconds. It's longer when the try itself took long, as on a network drive that doesn't answer. When the folder you open can't be read at the start, Cerno says why and doesn't try it again.
  - When the open folder itself disappears later, as when its drive is unplugged, Cerno shows no photos and says that the folder isn't there any more. It looks for the folder again after the same waits. When a folder with that name is back, its photos show and Cerno watches it again.
  - The system doesn't say when a drive is mounted over the open folder, or when a folder above it is renamed. This is why Cerno checks every five seconds whether the folder's path still leads to the same folder. When another folder is there, as when a drive is back at a fixed mount point, the photos of that one show. When no folder is there, as after the rename, Cerno says that the folder isn't there any more. On a network drive, only a folder on another drive counts as another one, because some of those drives give the same folder a new number.
  - When another app changes a photo's file, its picture, thumbnail and shot details load again. A photo that is zoomed in goes back to fit when its size changed.
  - A photo whose file can't be read loads once its permissions are put right (#473). Its size in the export dialog shows then too. A photo that already shows doesn't load again when only its permissions change. A sidecar that couldn't be read is read again then too, and its mark, turn, crop and border show. A RAF and JPEG pair shows even when Cerno may not read one of its two files. That photo's picture loads again once the permissions change. A photo whose time couldn't be read then goes to the place of the time it was taken.
  - On a network drive, the system tells Cerno only what this computer changes. A message then says that changes from other computers may not show until the folder is opened again. A message also says when the system won't let Cerno watch a folder, and why. It says that Cerno tries again by itself, or to open the folder again when Cerno doesn't. On a network drive, only the first message shows, unless Cerno has stopped trying.
  - When one folder can't be watched, Cerno goes on watching the others. It tries that folder again after the same waits as for a folder that can't be read. Once the folder can be watched, what changed there meanwhile shows. When the system's limit on watched folders is reached, Cerno stops trying, because every other folder would fail too.

### Show (filter)

The Show section sits under the folder tree. It filters the strip or grid by mark (D-37). The choices are All, Unmarked, Delete, and one entry for each move target set in Settings. Each choice shows its count, which follows the marks as they change. In the strip and the grid layout, the section stays in view below the tree while the tree scrolls. In a short window, the section scrolls too.

**Apply marks** and **Clear all** sit under the list (D-112). The Apply button counts the marks it will act on, such as "Apply 10 marks", and opens the plan. In a panel too narrow for that, it reads "Apply 10". Both buttons are off only when no photo shown and no photo in another folder has a mark. Until Cerno has read the marks in the other folders, the buttons stay on.

- The top bar names the filter while it's on.
- The filter stays on when you pick another folder (D-127).
- Picking a filter keeps the current photo when the filter shows it. Otherwise the first photo shown becomes the current one.
- While the filter shows no photo, Cerno keeps the photo that was current before. When photos come into view again, that photo becomes current if it's shown. Otherwise the first photo shown becomes the current one.
- Navigation, side by side and full view step only through the photos shown.
- A photo whose mark changes stays in view until you change the filter or the folder, also when another app changed it. That way a photo doesn't vanish while you're looking at it.
- In the same way, a hidden photo whose mark comes to fit the filter stays hidden until you change the filter or the folder. This holds for the marks that undo puts back after Clear all too.
- While the filter shows no photo, each photo shows when its mark fits the filter. So a photo whose mark changes can come into view then.
- A photo marked for a folder that no target has any more (D-121) shows only under All. So does one whose sidecar can't be read.
- When the filter's target is removed or gets another folder in Settings, the filter goes back to All.
- When the filter shows no photo, the window says so.
- Apply marks and Clear all act only on the photos shown (D-38).

### Dragging in the picture

What a drag does depends on the mode.

| Where you are | A drag with the left button |
|---|---|
| Fit to the window, not cropping | Nothing. In full view, a click on the left or right quarter steps to the previous or next photo. |
| Zoomed in, not cropping | Pans the photo. Panning stops at the photo's edges (D-35). |
| Free crop | Draws a box, resizes it from an edge or corner, or moves it from inside. |
| Ratio crop | Moves the box, wherever the drag starts (D-34). |

A drag with the middle button pans whenever the photo is zoomed in, in every mode.

### Browser view, strip layout

```
┌─────────────┬─────────────────────────────────────────┐
│ ▸ 2026      │                                         │
│  ▾ 12-14    │            picture (fit)                │
│    shoot-a  │                                         │
│    shoot-b  ├─────────────────────────────────────────┤
│ Show        │ [ ][ ][■][ ][✕][ ][ ][ ]  thumbnails    │
│ [Apply]     │ 31 32 33 34 35 36 2                     │
├─────────────┴─────────────────────────────────────────┤
│                    [X] Delete [1] Picks [0]  31 of 48 │
└───────────────────────────────────────────────────────┘
```

### Browser view, grid layout (FastStone style)

```
┌─────────────┬─────────────────────────────────────────┐
│ ▸ 2026      │ [ ] [ ] [ ] [■] [ ] [ ]                 │
│  ▾ 12-14    │ 31  32  33  34  35  36                  │
│ Show        │ [✕] [ ] [ ] [ ] [ ] [ ]                 │
│ [Apply]     │ 37  38  39  40  2                       │
├─────────────┤ [ ] [ ] [✕] [ ] [ ] [ ]                 │
│   preview   │ 43  44  45  46  47  48                  │
│  (selected) │                                         │
├─────────────┴─────────────────────────────────────────┤
│                    [X] Delete [1] Picks [0]  31 of 48 │
└───────────────────────────────────────────────────────┘
```

A line under each thumbnail holds the last four characters of the file name (D-111). It also holds a badge for a view-only file (D-180), such as "PNG", and for a photo with only a RAF or only a JPEG, and one each for a crop and a border. A photo marked for a move shows the target's key there, such as "2". Hovering over the thumbnail shows the target's name too. When no target in Settings has the mark's folder, the line shows that folder instead (D-121). A folder too long for the line shows only its end, such as "…/picks".

A photo marked for delete shows dimmed, with a red dot in its corner that holds a ✕ (D-111). The dot has a thin white ring.

The status bar has a key for each mark: X Delete, one for each move target, and 0 No mark (D-112). The key for the current photo's mark is lit. When there are more than five targets, or the window is narrow, the keys have no names. The lit mark's name then shows after the last key, and every key stays in its place whichever is lit.

- A click on a key does what the key does.
- Hovering over a key without its name, or over a name that is cut, shows the key and its whole name.
- The keys sit near the right end of the bar, before the photo's place. They take the same width for every photo, so stepping doesn't move the text beside them (D-110).
- In a window too narrow for all the keys beside the photo's place and notes, only the lit one shows. In a narrower one still, it has no name.
- When no target has the mark's folder, no key is lit (D-121). The status bar then says where the photo moves to, after [its other notes](#notes-about-the-photo). A narrow window cuts that short or leaves it out, but the line under the thumbnail still shows the folder.
- No key is lit until Cerno has read the photo's mark, or when it can't be read.

The current photo's place in the view comes after the keys, such as "31 of 48" (#313).
- It counts the photos shown. With a filter on, those are only the photos that the filter shows. When no photo shows, there's no place.
- It takes the same width for every photo in the folder, whatever the filter shows. So the keys stay where they are while stepping.
- It gets its room before the names of the keys, and before the keys that aren't lit (D-179).
- It's left out only where it has no room beside the lit key. That can happen when a narrow window also shows the count of selected photos and an export.

#### Notes about the photo

The left end of the status bar has what the [shot details](#shot-details) don't say about the current photo (D-179). Most photos have none of these notes, and the space is then empty.
- The photo's subfolder comes first, such as "in day1".
- Its place in its burst comes next, such as "Burst 2 of 5". A photo with a duplicate name has the warning "duplicate name, not paired" there instead, in orange and with a triangle (D-72, D-109).
- A mark that no key is lit for comes last (D-121).
- Each note starts at the same place for every photo in the folder. So a note that shows for two photos stays where it is while stepping between them.
- The names of the mark keys leave room for the subfolder, the burst and the warning. The keys that aren't lit leave enough to show each of these cut short.
- In a narrow window, the last note is cut short first, and the subfolder next. Hovering over a note that is cut shows all of it.

### Bursts and brackets

Frames from one burst or bracket share a line under their thumbnails, in both layouts (D-99). The status bar shows a grouped frame's place, such as "Burst 2 of 5".

- The place counts the frames that are in the folder. When the second of three frames was deleted, the third is "Burst 2 of 2".
- The filter doesn't change a group. The place still counts the hidden frames, and the line runs under the frames that show.
- A group stays within one folder, so it's the same when a folder above is selected. There, a photo from another folder can come between two frames by its capture time. The line breaks at that photo.
- One frame alone isn't a group. It has no line and no place.
- When the first frame is gone, the others stay a group. Two are enough.
- When two bursts meet, the camera's own count of its photos tells them apart, even with the second one's first frames gone. A camera that doesn't write that count can leave the two as one group. That happens only when the numbers go on rising from the first burst to the second.
- An edited copy of a frame doesn't end the group (D-131). By default the copy has no line and no place, and the line breaks there. The place counts only the frames. With "Show edited copies as part of a burst" on in Settings, the line runs under the copy too, and the copy counts as one of the photos.
- Cerno takes a photo for an edited copy by its name and its number. The name is the frame's name with more after it, such as "DSCF0002-edit" or "DSCF0002 (1)". A digit right after the frame's name makes it another photo. The number is the frame's own, or missing, since some editors leave it out. When the copy and the frame both have the camera's count of its photos, the two counts are the same too.
- A copy has to sort right after its frame, or after another copy of it. Files can be named so that other frames come in between, such as "101500", "101500-1", "101500-2" and then the copy "101500-edit". Cerno takes that copy for a photo of its own.
- A copy whose original is gone is a frame like the others when it kept its number.
- Any other photo with no number ends the group. The frames after it can form a group of their own.
- A duplicate or a view-only file is in no group and doesn't end one. The line breaks at one that sits between two frames.
- Cerno reads the numbers in the background after a folder opens. All the groups show at once, when it has read every photo in the folder and its subfolders. So a group doesn't grow on screen as numbers come in. When a photo joins or leaves the folder, or changes, the groups stay as they were until Cerno has read every number.

### Selecting photos

Ctrl/Cmd+click selects a photo in the strip or the grid, or takes it out of the selection. The current photo stays where it is. The export dialog offers the selected photos (D-44), and side by side uses them (D-26). Save in border mode gives them the border (D-57).

- The status bar says how many photos are selected, such as "2 selected".
- A click without Ctrl/Cmd makes the photo current and selects no photo.
- Esc selects no photo. It leaves zoom and side by side first, and full view after.
- Picking another folder or another filter selects no photo. So does undo when it picks another folder.
- A photo that leaves the view leaves the selection. One that gets or loses its JPEG stays selected.
- The selection stays when the layout changes.
- In the strip and the grid, a mark goes to every selected photo and to no other (D-190). The current photo changes only when it's selected too.
  - When every selected photo already has the mark, its key clears it from all of them. Otherwise, the key gives it to all of them.
  - A message says how many photos changed. Photos that can't be marked are left out, and the message counts them too. The picture doesn't show the mark, because it can be of a photo that isn't selected.
  - When some of the sidecars can't be written, the other photos still change. A warning says how many failed and why.
  - Ctrl/Cmd+Z takes back the change to all of them in one step. The current photo stays when it's one of those that the key changed. Otherwise, Cerno goes back to the last one that it changed. Those that the filter hides show again, as after the undo of a single mark (D-127).
  - When Settings says to go on after a mark, Cerno goes to the photo after the last selected one and selects none (D-18, D-190). Otherwise, it stays on the current photo and keeps the selection. The view stays where it is then, also when the current photo is out of view. Clearing always stays.
- In full view, a mark goes only to the photo shown, because the selection can't be seen there. The selection is still there after full view, unless Esc was pressed. The first Esc there selects no photo, and the next one leaves full view.
- Screen readers say that a photo is selected.

### Marking

X marks the current photo for delete, and 1–9 mark it for a move target. Cerno then goes to the next photo, unless Settings turn that off (D-18). With photos selected, the keys act on [the selected photos](#selecting-photos). The key for the mark the photo already has clears it, and so does 0. Clearing a mark stays on the photo.

- The mark shows for a moment in the middle of the picture, in its own colour. Full view has no thumbnails, so this is what shows there that the key worked.
- A key held down marks one photo.
- Some keyboards need Shift to type a digit, such as a French one. The digit keys mark without Shift there too.
- Ctrl/Cmd+Z takes back the last mark, or the last clearing. It goes back to that photo, and picks the photo's own folder in the tree when the photo isn't in the selected folder. The tree opens to show that folder. When the photo is gone, the view stays where it is if the photo's folder is gone too or is already open. A photo that the filter hides shows again, until you change the filter or the folder (D-127). Pressing it again takes back the mark before that. Undo starts afresh when another folder is opened with the Open folder button.
- After Clear all, Ctrl/Cmd+Z puts back every mark it took off, in one step. The view stays where it is (D-132).
- The mark shows before the sidecar is written. When the write fails, Cerno says why, and the photo shows the mark its sidecar holds. An undo that couldn't be written can be tried again. When the photo isn't there any more, or has become a duplicate, undo goes on to the marks of other photos first.
- 0 on a photo whose sidecar can't be read says why.
- A key with no target says so. So does one whose target can't be used, such as two targets with the same folder.

A message like these shows near the bottom of the window and goes away by itself. A warning has the warning triangle and stays longer. A later message doesn't replace it, and up to three warnings show at once. When the window has no room for them all, the older ones wait until there is.

### Right-click menu

Right-clicking the picture or a thumbnail opens a menu (D-102). The thumbnails in the Apply marks plan have it too:
- **Copy image** puts the file's picture on the clipboard, to paste into another app (D-183). A JPEG gives its full size, and a RAF gives the preview that the camera saved inside it. The picture is turned the way Cerno shows it. The copy is made in the background, so culling can go on. A message says when the picture is copied, and a warning says why it can't be. When another copy starts before the first one is ready, the last one is what ends up on the clipboard.
- **Open with the default app** opens the file in the app the system uses for its type. When that app is Cerno, the window stays as it is and a message says so (D-176).
- **Show in folder** opens the file manager at the photo's folder, with the file selected where the file manager supports it.

Each entry appears once for each file of the photo, so a pair lists its RAF and its JPEG. In a pair's menu, RAF or JPG stands over each file's entries. The menu of a photo with one file has only the entries.

- The menu opens in full view too.
- It belongs to the photo that was clicked. The current photo stays the same.
- A left click outside the menu closes it, and does nothing else.
- While it's open, the keys don't act on the photos. ↑ and ↓, or Tab, move through the entries, Enter picks one, and Esc closes the menu.
- In a window too short for the whole menu, it scrolls.
- Cerno doesn't wait for the other app, so culling can go on. When a file can't be opened or shown, a warning near the bottom of the window says why. It goes away by itself.

### Full view

```
┌───────────────────────────────────────────────────────┐
│                                                  100% │ ← only while zoomed
│              picture fills the window                 │
│                                                       │
│ DSCF1234  1/250 s  f/2.8  ISO 400   Delete   31 of 48 │ ← overlay, can be hidden
└───────────────────────────────────────────────────────┘
```

An "Exit full view" button sits in the top left corner. It shows when the mouse moves and fades out after two seconds without movement, as in a video player. The pointer hides with it. The button stays while the pointer is over it (D-62).

While the photo is zoomed, the zoom level sits in the top right corner (#313). At 100%, one pixel of the photo takes one pixel of the screen. So do a 100 MP camera JPEG and the developed raw of a 100 MP camera. A progressive JPEG of that size shows too, which no camera writes but another app can. Decoding one takes up to about 1.4 GB of memory, so Cerno decodes one of them at a time. Some photos are still too big for that, and then a note under the level says "Too big to show sharp". It happens when the graphics card can't hold a picture as long as the photo is, and with a JPEG of more than 134 million pixels. A raw over that isn't developed, so its preview counts as its full size.

The note also says when a broken file is why a photo isn't sharp (#609, #589). For a raw that won't develop, it says "Can't develop the raw" once the photo is zoomed past the size of the camera's preview. For a pair whose JPEG won't load, the RAF's preview shows, and the note says "Can't load the JPEG" once the photo is zoomed to that preview's size. When the photo is also too big, the note says that instead.

The level doesn't show at fit, and it doesn't fade out with the button. It stays while stepping, because the next photo has the same zoom. While a photo's picture is still loading, its thumbnail shows at fit, so there's no level. Clicks, drags and the mouse wheel go through it to the picture.

While an export runs, a slim bar along the bottom of full view shows its count and a Stop button. They work as they do in the status bar (D-158). The picture fits above the bar, so the bar covers neither the picture nor the shot details overlay. The pointer doesn't hide while it rests on the bar. The bar goes away when the export ends.

### Shot details

The shot details are the one place that shows the current photo's file name and exposure (D-179). They're an overlay of light text along the bottom of the picture, on a dark shade that fades out above it. The overlay shows in the browser view and in full view.
- It is on when Cerno starts, and I turns it off and on.
- Settings picks its details (D-117). A detail the photo doesn't have is left out.
- The recipe name shows when the photo's settings match a film recipe saved in Settings (D-58).
- All of the details, the file name included, have the same font, size and color (#377).
- The shutter speed shows with its unit, such as "1/250 s" or "2.5 s". Settings can write it in two other ways (D-178).
- In full view, the photo's mark sits at the right end of the last line, such as "2 Family" or "Delete". In the browser view, the status bar's lit key shows the mark instead (D-203).
- In full view, the photo's place in the view comes after the mark, such as "31 of 48" (#339). Its text is dimmer than the details, as in the status bar. Full view has no status bar, so the overlay shows the place there. It counts the photos as [the status bar does](#browser-view-grid-layout-faststone-style). It stays where it is while stepping, whether the photo has a mark or not. It gets a line of its own when it has no room beside the details.
- In full view, the mark and the place show even when Settings has no detail picked.
- The text is smaller on a narrow picture, such as the preview in the grid layout. Lines that don't fit in the picture's height are left out.
- Clicks and drags go through it to the picture.
- In side by side, [the captions](#side-by-side) take its place. I then shows and hides only the outline of a saved crop.

### Focus and highlights

These work in the browser view and in full view.
- **Focus point:** a small square marks where the camera focused (D-98). F shows or hides it, and it stays that way while stepping, until F is pressed again. Settings decides whether it shows when Cerno starts, and saving a change to that shows or hides it at once. It's smaller on a narrow picture, such as the preview in the grid layout. In full view, Shift+Z zooms to 100% centred on the point, from fit or from any zoom, and also while the square is hidden. Near the photo's edges the point sits off centre, since the view stops there (D-35). A photo with no focus point shows no square, and Shift+Z zooms like Z.
- **Clipped highlights:** H paints every pixel whose red, green and blue are all at full brightness in solid red (D-100). It stays on while stepping, until H is pressed again.

### Turning a photo

[ turns the photo 90° to the left, and ] turns it 90° to the right (D-105). The turn is saved in the sidecar at once, and the photo files never change. The picture, the thumbnail and the export all show it. A saved crop turns with the photo.
- The view stays on the photo. The picture and the thumbnail show the photo as it was until the turned ones load. The focus point turns with them, and Shift+Z does nothing until the turned picture is there.
- In full view, a zoomed photo goes back to fit as it turns.
- On a Mac, the keys also work with Option held, since many keyboards need it to type [ and ].
- Undo takes back marks only. The other key turns the photo back.
- When the turn can't be written, Cerno says why, and the photo stays as it was. A duplicate or a view-only file can't be turned, and Cerno says so (D-86, D-180).

### Side by side

S shows two photos next to each other (D-26, D-29), and so does the Side by side button. If exactly two photos are selected with Ctrl/Cmd+click in the strip or grid, those two are shown, in the order they have in the view. Otherwise it shows the current photo and the next one. When the current photo is the last one, a message says that there's no next photo.

- One side is active, with a colored outline, and its photo is the current one. At the start, that's the side with the photo that was current (D-208). When neither photo was, it's the left side.
- Tab or a click on the other side makes it active. So does a click on its photo in the strip or the grid.
- The arrow keys, A and D step the active side through the shoot. The other side stays put, and the steps pass over its photo.
- Marks go only to the active side's photo, also when both photos are selected (D-190). After a mark, the active side steps to the next photo, unless Settings turn that off (D-18).
- In the strip or grid, the active photo has a solid outline and the other photo a dashed one.
- It works in the browser view and in full view. In the grid layout, the two photos take the grid's place, with the strip under them. In the browser view, G ends side by side and shows the grid. S and Esc go back to the layout from before.
- Crop mode and border mode open on the active side's photo alone. The two photos come back when the mode ends.
- S or Esc goes back to one photo, which is the active side's. This also happens when a photo leaves the view, because another filter is picked or the file is gone. The photo that is left then shows alone.

**Zoom:** zoom and pan stay in step on both sides, in the browser view too. One pixel of a photo is always as big on one side as on the other. The two photos can differ in size or shape, such as a landscape photo beside a portrait one. Panning then goes on until the edge of the larger photo, and the smaller one stops at its own edge (D-208).

**Captions:** a caption under each side shows the file name, its mark, and its shutter, aperture and ISO (D-60). A value that differs from the other side is underlined, so a change of exposure stands out. The captions sit below the photos and never cover them (D-113).
- While the photos are zoomed, each caption shows the zoom level too. When a side's photo can't show sharp at that zoom, its caption says why in place of the level, in [full view's words](#full-view). Crop mode says it in its bar.
- What has too little room is cut short, and a very narrow caption leaves the zoom level out. The caption is as high for every photo, so the pictures keep their size while stepping.
- In full view, the captions replace the shot details overlay, the photo's place in the view and the Exit full view button.

### Crop

C starts crop mode (D-25). Crop mode has two kinds of crop, and both show the same view: the whole photo, with the outside of the crop darkened. How dark is a setting (D-40). Arrows inside the box point the ways it can still move (D-34).

**Free** is the default, and the only kind you draw by hand.
- A new free crop starts as a drag across the picture, which draws the box in one motion. Until the box is drawn, the picture is dimmed and the crop bar says to drag.
- Once the box is drawn, its edges and corners have handles that resize it.
- Dragging inside the box moves it. Dragging outside it draws a new box.

**Ratios** set the box for you. In crop mode, C steps from Free through 3:2, 1:1, 4:5, 3:4 and 16:9, then back to Free (D-53).
- Each ratio sets the largest centered box of that shape. The box has no handles.
- A drag anywhere moves the box. Its size stays the same.
- The ratio follows the photo's orientation, so 3:2 on a portrait photo is 2:3.
- Stepping back to Free clears the box, so a free crop always starts with a drag (D-43).

In both kinds, the mouse wheel, a pinch and Z zoom, and a middle-button drag pans (D-36). Esc leaves zoom first, then crop mode.

The crop bar takes the place of the strip, or of the grid, while crop mode is on (D-113). It has the ratios and three buttons:
- **Save** (Enter) writes the crop to the sidecar and leaves crop mode. While the photo's picture is still loading, Save changes nothing, and a message says so.
- **Cancel** (Esc) leaves crop mode and drops the changes made since C was pressed. A crop saved earlier stays as it was.
- **Remove crop** (Backspace) deletes the crop saved in the sidecar, so the photo goes back to its full frame. The button shows only when the photo has a saved crop. It's there for one that can't be read too (#471).

The bar also says what a drag does, and how far the photo is zoomed in. While the photo can't show sharp at that zoom, the bar says why in place of what a drag does, in [full view's words](#full-view). When the bar is too narrow for one row, its buttons wrap onto more rows.

- **A saved crop opens as a free crop**, with its box and its handles, whichever kind it was made with.
- **A saved crop that can't be read** opens with no box, because the photo shows whole. The bar says that the crop can't be read. Remove crop then deletes it, and Save writes a new crop in its place. A crop that another app has switched off counts as no crop.
- **Nothing else is drawn over the photo.** The shot details, the focus point, the clipped highlights and full view's buttons are hidden until crop mode ends. A message shows over the crop bar, and goes away by itself. The warnings that stay until you close them wait until crop mode ends.
- **Only the crop's own keys and the zoom keys act on the photo.** Marking, Clear all, turning, undo and moving to another photo wait until crop mode ends. Settings, the key list, Export and Apply marks still open.
- **Crop mode ends when another photo becomes the current one**, such as after a click on a folder. The changes are dropped, as with Cancel. The same happens when another app tilts the photo's crop, and a warning says so.
- **When another app changes the saved crop** while crop mode is open, the box changes with it, unless you have changed the box.
- **Saving with no box** leaves the saved crop as it is. A box that holds the whole photo is the same as no crop, so saving it removes the saved crop. A message says so when there was none.
- **A photo that can't be cropped** gets a message that says why, and crop mode doesn't open. This holds for a duplicate (D-86), a view-only file (D-180), a photo whose picture can't be shown and one whose sidecar can't be read. It also holds for a photo with a tilted crop from another app, because Cerno leaves that crop as it is (D-184).

Outside crop mode, a saved crop shows as a dashed outline when shot details are on. A tilted crop has no outline and no badge (D-184).

### Border

B opens border mode (D-56). The picture shows the photo as it will be exported: cropped if it has a crop, inside the border. It fits the room above the bar and follows each change at once. Border mode has no zoom.

The border bar takes the place of the strip, or of the grid, while border mode is on (D-113). It holds (D-57):
- **Colour:** White, Black or Other colour. Other colour opens a colour picker in the bar, with a slider each for the hue, the saturation and the brightness. It also has a field for the colour's code, such as `#204060`. White, greys and black have no hue, so moving the hue slider on one of them also gives it a colour. The text turns dark on a light border and light on a dark one.
- **Width:** a slider from 0% to 12% of the photo's long side. The default is 4%.
- **Shape:** Even adds no padding, so every side has the same width until the text needs a wider bottom. 1:1, 4:5 and 3:4 pad the border out to that shape, for posting to Instagram.
- **Text:** any of camera, exposure, recipe name, film simulation, recipe settings, date and file name.
  - The recipe name shows only when the photo matches a recipe saved in Settings (D-58). The recipe settings are dynamic range, highlight, shadow, colour, sharpness, clarity, noise reduction, grain, colour chrome, FX blue and white balance. When D-Range Priority is on, it shows in place of dynamic range. The toning of a black and white photo is left out (D-59).
  - The date is the day the photo was taken, such as `2026-12-20`. The file name has no extension. The shutter speed has the unit chosen in Settings (D-186).
  - A detail that the photo doesn't have is left out.
  - A letter that Instrument Sans lacks, such as a Japanese one, shows as an empty box (D-110).
  - Pieces on one line have a dot between them, including the focal length, aperture, shutter and ISO. The camera name never has dots.
  - Two text sizes (D-64). The camera name and exposure are full size. Everything else is smaller and lighter.
  - There are no brand logos (D-65). The camera name is plain text.
  - Pieces that don't fit on one line wrap onto the next, and the bottom border grows to hold every line, like a Polaroid. Bottom bar is the exception. The text size is a fixed share of the photo's long side, so it looks the same at every export size. Two columns and Bottom bar shrink it on a photo too narrow for their sides to fit. Tiers and Recipe card shrink it only on a very narrow photo.
  - A name too long for a line breaks between words, or inside a word that is too long itself. The date and the file name take a line each when they don't fit on one. Bottom bar shrinks its text instead. So no name is cut off by the border's edge.
- **Layout** (D-59, D-63): how the text is arranged. Tiers is the default.
  - **Tiers:** each group starts its own centred line, in this order: camera, exposure, recipe name and film, then recipe settings. The date sits in the bottom-left corner and the file name in the bottom-right, small and light.
  - **Two columns:** camera, exposure, date and file name on the left. Recipe name and film on the right, with the recipe settings in a grid under them. The left column is as wide as its longest line. When the recipe doesn't fit beside it, as on a portrait photo, the exposure wraps two pieces to a line. If the recipe still doesn't fit, the text shrinks until it does.
  - **Recipe card:** like Tiers, but the recipe settings sit in a grid of label and value, two pairs to a row, with white balance on a row of its own.
  - **Bottom bar:** one bar of two lines under the photo, in the style of the Leica frames on Xiaomi phones. On the left, the camera name sits over the date and file name. On the right, after a thin line, the exposure sits over the recipe name and film. The bar never grows. The recipe settings don't fit, so their button is turned off in this layout. Cerno remembers whether they were on for when another layout is picked. On a narrow photo the text shrinks until both sides fit on one line.
  - The recipe settings grid has a fixed slot for each setting. Its columns fit the longest value each slot can hold, so the grid keeps the same shape on every photo.
- **Save** (Enter), **Cancel** (Esc) and **Remove border** (Backspace) work as they do in crop mode. Remove border takes the border off the current photo only.

When the bar is too narrow for one row, its buttons wrap onto more rows. In a low window, the settings in the bar scroll, so the picture keeps its room and the three buttons at the end always show.

- **With photos selected, Save gives all of them and the current photo the same border.** Each photo gets its own shot details as text. The bar says how many photos Save changes. Photos that can't have a border are left out, and a message says how many. That includes a selected photo whose picture can't be shown. Cerno finds that out in the background as it saves, so the number in the bar can still count such a photo.
- **A new border starts from the last one saved**, also after Cerno is closed and opened again. The first one is a white border of 4% with Tiers.
- **Nothing is drawn over the photo.** The shot details, the focus point, the clipped highlights and full view's buttons are hidden until border mode ends. Messages show over the border bar.
- **Only the border's own keys act on the photo.** Marking, Clear all, turning, undo, zooming, cropping and moving to another photo wait until border mode ends. Settings, the key list, Export and Apply marks still open.
- **In the field for the colour's code**, the keys type. Esc leaves the field first, and then border mode.
- **Border mode ends when another photo becomes the current one**, as crop mode does. The changes are dropped, as with Cancel.
- **When another app changes the saved border** while border mode is open, the border changes with it, unless you have changed it.
- **A photo that can't have a border** gets a message that says why, and border mode doesn't open. This holds for a duplicate (D-86), a view-only file (D-180), a photo whose picture can't be shown and one whose sidecar can't be read.

A photo with a border has a small square badge under its thumbnail.

### After a crash

When the last Cerno closed on an error, or didn't close properly, a warning shows near the bottom of the window at the next start (D-159). It has the warning triangle, and it stays until its Close button closes it. When the last Cerno saved a crash report, the warning's Show in folder button selects the report in the file manager (D-102). The report is a text file that the user can read before sending it to anyone (D-154, D-155).

Cerno checks a file in a hidden folder beside it before deleting it, so a kill at that moment leaves the file there. The next time you open that folder, or one that holds it, Cerno gives the file its name back (D-211). When it can't, for example because another file has taken the name, a warning says where the hidden file is, and the log names each such file.

### After an update

The first start after an update shows the message "Updated to 0.2.0" near the bottom of the window (D-174). It stays until its Close button closes it. Its What's new button closes it too, and opens that version's release page on GitHub. When a warning about a crash shows at the same start, the message waits until that is closed.

### Dialogs

A click outside a dialog closes it when nothing in it has changed (D-39). If you changed something, the dialog stays open and asks you to save or cancel. For the apply dialog, a change means leaving a group or a photo out of the plan. Esc always closes a dialog, except while it saves or applies marks.

A dialog fades in over 0.1 seconds (#348). It takes keys and clicks from the start, so nobody has to wait for the fade. Menus and tooltips fade in as fast, and a folder in the tree opens and closes in the same time.

### Apply marks (dialog)

Ctrl/Cmd+Enter opens a plan of what will change, before anything changes. The plan groups photos by action: "Move to the trash", then one group per move target. Each group shows its photo and file counts and a thumbnail of every photo in it.

- The plan covers the photos in view, which includes subfolders. A checkbox adds the marks in other folders. When the plan spans more than one folder, or holds photos that aren't in view, each group names its folder (D-21).
- Files named after a marked photo that Cerno doesn't show stay where they are (D-195). Their name is the photo's base name or one of its file names, followed by another extension. Examples are a Live Photo's `IMG_1234.MOV` and darktable's `DSCF1234.RAF.xmp`. A line in the group counts them and names the first ones, and hovering over it names them all.
- Unticking a group leaves the whole group out. Clicking a thumbnail leaves that one photo out (D-27).
- Right-clicking a thumbnail opens the photo's menu over the plan (D-102). The plan stays as it is, and Enter and Esc act only on the menu until it closes.
- When the filter is on, the plan covers only the photos shown (D-38). A line at the top says so and names the filter. The checkbox still adds every mark in other folders.
- The Apply button counts the marks it will act on. It stays off until the scan has finished and every mark is read.
- When another app changes a photo, Cerno may have to read its mark again. The photo then keeps its place in the plan, with a spinner on it, so the dialog and its buttons don't move. Its group says "reading…" in place of the counts. The plan changes only once the mark is read, and an old mark is never applied.
- Enter presses Apply once the plan is ready. Holding Ctrl/Cmd+Enter doesn't.
- The dialog keeps its size once every mark is read, and its buttons stay in place, also when the box for the other folders is ticked (#365). So a short plan opens with a little space under it when other folders have marks. A plan that needs more room scrolls.
- While marks are read, Enter does nothing, because Back would throw away which photos were left out (#358, #365). When Apply is off for another reason, Back has the keyboard and Enter presses it. When you move the keyboard to Back yourself, it stays there and Enter presses it. Esc and a click on Back always work.
- While the marks are applied, the dialog stays open with a progress bar and a Stop button. Stop finishes the photo it's on, and the rest keep their marks.
- A message then says how many photos went where. When some couldn't be moved or trashed, one message counts them and gives the reason for the first.

### Export (dialog)

E opens the export dialog. Nothing is written until Export is pressed.
- **Photos:** this photo, the selected photos, or the photos shown (D-44). The last choice follows the filter, so an export never takes a photo that the filter hides. A photo marked after the filter was picked stays in view, so it's still among the photos shown. View-only files are left out of the choices and their counts (D-180). When one is the current photo, nothing is chosen unless there is a selection or a filter. The dialog then says that files of its format can't be exported. The selection is chosen first when there is one, then the photos shown when a filter is on.
- **Size:** one of the presets from Settings (D-48), or Custom. Each choice shows its pixel size and megapixels. These are the sizes of the first photo, and they are worked out again when another app changes that photo.
  - The long side sets the resolution, which is how many pixels the photo has. It includes the border when one is added (D-185). A photo smaller than the chosen size keeps its own size, and its border goes around that.
  - The JPEG quality sets the compression, which is how much detail is thrown away to make the file smaller.
  - A preset can also set a maximum file size. Export then lowers the quality until the file fits. A photo that is still too big at quality 50 isn't saved (D-49).
- **From a RAF+JPEG pair:** the camera JPEG, or the RAF converted (D-23). A photo with only a RAF exports from the RAF's built-in preview up to 4416 px, and from the developed raw above that (D-67). A photo with only a JPEG always uses the JPEG.
- **Apply crops** and **Add borders** are on by default. With Apply crops on, the sizes in the dialog are those of the cropped photo. With Add borders on, the sizes include any saved border. A crop that another app tilted (D-184) or that's damaged leaves the photo whole. Export never takes a photo whose sidecar can't be read, because it might have a turn, a crop or a border.
- **Metadata:** a line lists what is removed and what is added. Both are chosen in Settings (D-12, D-52).
- **Output folder:** a path that starts with `./` is inside each photo's own folder (D-45). Any other path is one folder for all photos.
- **File names:** a pattern built from `{name}`, `{preset}`, `{date}` and `{n}` (D-46). When two photos would get the same name, a number is added to the end, and the summary says so.
  - `{name}` is the photo's base name.
  - `{preset}` is the size's name in lower case, with a `-` for each run of spaces, such as `under-10-mb`. A custom size gives `custom`.
  - `{date}` is the day the photo was taken, such as `2026-12-20`. A photo with no capture time in its EXIF gets the day its file was saved, which is how the views sort it (D-76).
  - `{n}` counts the photos of the export in the order of the view, starting at `001`. It has as many digits as the number of photos in the export, and at least three. So an export of 1,200 photos starts at `0001`.
- **If a file with that name exists:** add a number (`_2`, `_3`), skip that photo, or replace the file. Adding a number is the default. Replace never overwrites a photo's own files (D-45), or a file that is new in the folder since Export was pressed (#490). The system can record a file's time a little earlier than it was saved, so a file saved a moment before the press counts as new too. That moment is a tenth of a second. On a disk that keeps times in whole seconds, it can be a few seconds. A network drive stamps files with its server's clock, which may be behind this computer's. So Cerno makes a hidden file in each output folder and deletes it, which tells what time the drive has. A file that another app saves while Cerno writes the export is kept too. The export and the old file swap names, and Cerno then checks that the old one hasn't changed. It compares the old file's bytes too, because an app can save into a file and leave its size and time as they were. Some disks can't swap two files. There Cerno moves the old file aside first, and gives the export its name only while no other file has it. The exception is the kind of disk that D-210 describes. On a disk that can't swap, Cerno also compares the old file again before it deletes it. What an app writes into the old file after that last look is lost.

The summary at the bottom gives the number of photos and the export size. It also gives the number converted from RAF and the first file name. With Apply crops on, it counts the photos with a crop, and those with a crop that Cerno can't apply. With Add borders on, it counts the photos with a border. It also counts the photos that export leaves out because their sidecars can't be read. Files are saved as sRGB JPEGs (D-51). The export runs in the background with a progress bar in the footer, so culling can go on (D-47). A Stop button beside the bar finishes the photo it's on and keeps the files already saved. At the end, a message says how many photos were exported and where. When some weren't, it counts them and gives the reason for the first. It also counts the photos saved without a block of metadata that Cerno couldn't read (D-137) and those saved whole because Cerno can't apply their crop. When a photo's border lacks shot details that Cerno couldn't read, the message names it. With several such photos, it counts them and names the first. A border that shows no shot details is never named. Export stays off until a running export finishes.

The dialog keeps its size while it's open, and its buttons stay in place, whatever is picked or typed (#347). So it opens with a little space over the summary, which the custom size's fields and longer text can take. When that isn't enough, the choices scroll.

### Clear marks (dialog)

The Clear all button in the Show section removes every mark from the photos in view, after a confirmation (D-30). Crops stay, and so do ratings from other apps. Ctrl/Cmd+Z brings the cleared marks back (D-132).

- The dialog says how many marks it clears. A checkbox adds the marks in other folders, with their count.
- When the filter is on, it clears only the photos shown (D-38). The photos it clears stay in view until the filter or the folder changes.
- Clear marks stays off until the scan has finished and every mark is read. Until then the dialog says it's reading.
- The dialog keeps its size and its buttons stay in place while a mark is read again, whatever is read (#358), and when the box for the other folders is ticked (#365). Undo brings back the mark that a sidecar held as it was cleared, even one that another app wrote a moment before.
- Enter presses Clear marks once it's on. While marks are read, it does nothing, unless you move the keyboard to Cancel (#365). Esc, Cancel and a click outside close the dialog.
- A message then says how many marks were cleared. When some couldn't be, one message counts them and gives the reason for the first.

### Update (dialog)

When a newer version is out, an "Update to 0.2.0" button shows at the right end of the status bar, a few seconds after Cerno starts (D-134). It opens the update dialog, which names the version, links to its release page and lists what changed. Install downloads the new version and checks its signature. Cerno then replaces the running copy with it (D-135). The status bar button then says "Restart to update". A restart closes Cerno the way closing the window does. Then the new version opens on the same folder. Not now closes the dialog and leaves the button in the status bar.

- The list has the changes of every version newer than the running one, with the newest first (D-173). Each version's changes are under its number, as in the [changelog](../CHANGELOG.md). A long list scrolls with the mouse, Page Up, Page Down, Home and End, and the buttons stay in view. The list starts at its top each time the dialog opens. When changes may be missing, a line above the list says so and links to the changelog on GitHub. A release that lists no change shows no list.
- While the download runs, a bar shows how much has arrived, and Stop ends it. Esc and a click outside leave the dialog open, so a download never goes on unseen. Once the file is checked, Cerno puts it in place, which can't be stopped.
- When the download fails, its signature doesn't match, the disk is full or Cerno can't write the file, the running version stays as it is. A warning says why.
- The dialog keeps its size while the update downloads, goes in place or fails, and its buttons stay at the same height (#365). So it opens with room for two lines above the list of changes. A longer warning takes more room from the list, and scrolls when the list has none to give.
- On Linux only an AppImage in a folder Cerno can write to can update itself. Any other Cerno on Linux, such as one from a package or built from source, has a button that opens the release page in place of Install (D-175).
- On a Mac, Cerno can't replace itself while it runs from the `.dmg` or another place it can't write to. The dialog then asks you to move Cerno to Applications first.
- A check at start that can't reach GitHub shows nothing.

## Key map (draft)

? opens the key list, which shows these keys in groups: moving around, viewing, marking, crop and border, and other (D-61).

| Key | Action |
|---|---|
| ← / → or A / D | Previous / next photo |
| ↑ / ↓ | Previous / next row (grid) |
| Home / End | First / last photo |
| Enter | Switch between browser view and full view. In crop mode or border mode, save the crop or the border |
| Esc | Leave zoom, crop mode or border mode, side by side, the selection or full view, in that order |
| Backspace | In crop mode or border mode, remove the saved crop or border |
| Ctrl/Cmd+click | Select photos in the strip or grid |
| G | Switch between the strip and grid layouts |
| Z | Switch between fit and 100% zoom in full view and side by side, centered on the mouse |
| Shift+Z | Zoom to 100% centred on the focus point (D-98). Without one, the same as Z |
| F | Show or hide the focus point (D-98) |
| H | Show or hide clipped highlights (D-100) |
| Mouse wheel / drag | Zoom / pan when zoomed in. Panning stops at the photo's edges (D-35) |
| Pinch, or Ctrl/Cmd+scroll | Zoom around the pointer in full view and side by side (D-122) |
| Two-finger swipe | On a Mac's trackpad, pan when zoomed in. On Linux, zoom (D-122) |
| Middle-button drag | Pan when zoomed in, also in crop mode |
| I | Show or hide the shot details overlay |
| X | Mark for delete (press again to clear) |
| 1–9 | Mark for move target 1–9 (press again to clear) |
| 0 | Clear the mark |
| U / Shift+U | Next / previous unmarked photo, passing over duplicates and view-only files, which can't be marked (D-101) |
| [ / ] | Turn the photo 90° left / right (D-105) |
| Ctrl/Cmd+Z | Undo the last mark |
| Ctrl/Cmd+Enter | Review and apply marks |
| B | Border. In border mode, leave it without saving (see [Border](#border)) |
| C | Crop. In crop mode, step through Free, 3:2, 1:1, 4:5, 3:4 and 16:9 (see [Crop](#crop)) |
| S | Two photos side by side, or back to one |
| Tab | In side by side, make the other side active |
| E | Export |
| , | Settings |
| ? | Key map |
| Cmd+M / Cmd+W | On macOS, minimise the window / quit Cerno (D-123) |
| Ctrl+Cmd+F | On macOS, switch full screen on or off (D-123) |

In full view at fit, a click on the left or right quarter of the picture goes to the previous or next photo, and a double-click in the middle leaves full view. Zoomed in, the left button only pans.

A click and a key can reach Cerno in the same frame. They then act in the order they came in (#469). A click that brings in other photos, such as one on a filter or a folder, is the exception, and so is one that leaves full view. There, the key acts before the click, so it changes the photo that was on screen when it was pressed. When such a click ends crop mode or border mode, the key does nothing. A key pressed between two clicks in one frame does nothing either.

When Tab or Shift+Tab moves the keyboard focus to a control that is scrolled out of view, Cerno scrolls to it (#363, #373). This holds in the dialogs, the folder tree and the filters. A click or the mouse wheel never makes the view jump back to the focus.

A dialog that asks before it acts has one button that finishes it, such as Apply, and one that leaves it, such as Back. When you move the keyboard to the button that leaves, it stays there until you move it elsewhere, with Tab, an arrow key or a click in a text field. Any other click in the dialog leaves it there (#388). A photo's menu takes the keyboard while it's open, and gives it back to that button when it closes. This holds in the Apply marks, Export, Clear marks and Update dialogs.

Holding a step key steps again and again. In the strip and in full view each step waits until the current photo's picture shows (D-107).

## Settings

Settings opens on the section used last. A list on the left switches between seven sections (D-54). Save keeps the changes, and Cancel drops them. They are kept in a file that can also be edited by hand (D-114). When that file can't be read, the dialog says so and shows the settings Cerno is using now (D-125). A value that can't be used shows its problem beside it, and its section shows a warning sign in the list. Save stays off until it's corrected.

A crash during a save leaves either the old file or the new one. When another app saves the file while Cerno saves it, that app's file stays, and Cerno makes its changes on top of it. Some disks can't swap two files in one step, such as many network drives. There the file's name is missing for a moment during a save. A Cerno that is killed in that moment leaves the file in a hidden folder beside it. The file gets its name back the next time Cerno reads the settings. When it can't, Cerno says where the file is, and runs with the default settings.

| Section | What it holds |
|---|---|
| Marking | Move targets 1–9, each with a name and a folder (D-41). The folder is typed, or picked with a Browse button. Empty targets after the last one in use stay hidden until "Add a target". Whether to go to the next photo after a mark, which is the default (D-18). |
| Viewing | Darkness outside the crop, from 0% to 100% (D-40). Which shot details the overlay shows: file name, file kind, shutter, aperture and ISO, focal length, lens, recipe name, film simulation, and capture date and time. The file name, shutter, aperture and ISO show by default (D-117). How shutter speeds are written: "1/250 s" and "2.5 s", which is the default, "1/250 sec" and "2.5 sec", or `1/250` and `2.5"` (D-178). Whether the focus point shows when Cerno starts, on by default (D-98). Whether to sharpen developed raws, on by default (D-108). Whether to show edited copies as part of a burst, off by default (D-131). Whether Cerno opens the last folder when it starts, off by default (D-77). |
| Export | Size presets, each with a name, a long side in pixels, a JPEG quality and an optional maximum file size (D-48, D-49). The default output folder and file-name pattern, which the export dialog starts from. |
| Metadata | What to remove from exported files: GPS location and the serial numbers of the camera and lens (both on by default), camera make and model, lens, shutter, aperture and ISO, capture date and time, and the Fujifilm maker notes (D-12). An artist name and a copyright line to add (D-52). Export refuses either one when it's longer than 1,000 characters (D-139). |
| Recipes | Named film recipes, each listed with its settings (D-58). One with an Acros or Monochrome film simulation also lists its toning, such as "Toning WC+2 MG−3" (D-69). WC goes from cool to warm and MG from magenta to green, as on the camera. Each has a field to rename it and a button to remove it. The current photo's settings, with a button that saves them as a new recipe under a name you type. Save adds it too once a name is typed. The button hides when the photo already matches a saved recipe. A photo with no settings that Cerno can read, such as one from another camera, has nothing to save. |
| Cache | The folder the cache is in, which only the settings file can change (D-115). Its size limit in megabytes, which is 1 GB by default (D-55). How much it holds now, and a button that empties it at once (D-116). It holds thumbnails, shot details and the last photo viewed in each folder (D-104). |
| About | The version of Cerno in use, with a What's new link beside it that opens the changelog on GitHub (D-172). A Show logs button next to that opens the log folder (D-147). Beside those, a Copy system info button copies Cerno's version and the system's details for a bug report (D-162). A short message at the bottom of the window then says they were copied. A "Make Cerno the default" button makes Cerno the default app for JPEG and Fujifilm RAF files at once, without Save, and then says whether it worked (D-176). It shows with a Linux package, the AppImage and `Cerno.app`. Whether to check for a newer version when Cerno starts, on by default (D-134). A Check now button, which says when it can't reach GitHub. |

The settings file also has keys that Settings has no control for. `log_level` sets which lines the log keeps: `"error"`, `"warn"`, `"info"` or `"debug"`, which is `"info"` by default (D-149). It goes at the top of the file, before the first section:

```toml
log_level = "debug"
```

`folder` under `[cache]` names another folder for the cache, with a full path that starts with `/`. Cerno uses it from its next start (D-115). The old folder keeps its cache until you delete it:

```toml
[cache]
folder = "/mnt/ssd/cerno"
```

A move target's folder starts with `./` when it's inside the shoot. A full path starts with `~/` or `/`. Cerno makes a target's folder during a move when it isn't there (D-129). Two targets can't have the same folder, because a mark stores only the folder (D-41). A target with no name is called by its number, such as "Target 2".

Size presets can be added, removed, and moved up or down. A preset with a long side of 0 keeps the photo's full size. An empty maximum file size means no limit.
