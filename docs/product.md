# Cerno: product

## Purpose

A fast photo browser and culling tool for Linux and macOS (Apple Silicon), built for getting through large shoots of JPEG and Fujifilm raw (RAF) files quickly, with no Adobe software involved.

Cerno stays small and simple. It isn't a raw editor or a library manager: you browse a folder, cull it, crop a few frames and export.

The other pages are the [UI](ui.md), the [XMP sidecars](xmp.md) and the [test plan](test-plan.md). The stories are [GitHub issues](https://github.com/hwwilliams/cerno/issues).

## Why it exists

- FastStone had the right feel (fast, simple, two layouts), but it runs only on Windows.
- Lightroom is Adobe.
- darktable does far more than culling, and its size makes it confusing for this job.

## Decisions

| ID | Decision |
|---|---|
| D-01 | A RAF and a JPEG with the same base name count as one photo. Marks, moves and deletes apply to both. D-70 to D-72 cover extensions, letter case and duplicates. |
| D-02 | For speed, show the camera JPEG, or the preview built into the RAF, instead of rendering the raw. Keep a thumbnail cache and preload the neighboring frames. |
| D-03 | Marks are staged and applied in one step after a review. Deletes go to the system trash, never straight to permanent deletion. |
| D-04 | Crops don't change the original. They're saved in the XMP sidecar and applied only at export. |
| D-05 | Marks and crops live in XMP sidecars next to the photos. Any database is only a cache that can be thrown away. Other apps (darktable, Lightroom) should be able to read the marks where a standard field exists. |
| D-06 | Built in Rust with a GPU-backed UI. Spikes picked the UI toolkit (D-68) and the imaging libraries (D-66). |
| D-07 | Cerno is a folder browser with marks. Search, keywords and ratings across the whole library are out of scope for now. |
| D-08 | The name is Cerno. |
| D-09 | Speed target: a 3,000-frame shoot on a local SSD or NVMe drive. |
| D-10 | Move targets are user-defined, not one fixed folder. |
| D-11 | Card import is out of scope. Photos come off the card through Rapid Photo Downloader. It may be added later. |
| D-12 | Export removes GPS location by default, and a setting can keep it. Size presets, the default output folder and file names, and which other metadata to remove are set in Settings too. The camera writes a serial number inside the Fujifilm maker notes, which goes with the other serial numbers. A file that is resized or turned leaves out the focus point and the face positions, since they're measured on the picture as the camera stored it. |
| D-13 | Both browser layouts are available: a thumbnail strip under the picture, and a FastStone-style grid. |
| D-14 | Cerno has its own key map, not FastStone's. |
| D-15 | macOS support is Apple Silicon only. |
| D-16 | One sidecar per pair, named `DSCF1234.xmp` (Adobe's naming). A delete mark is `xmp:Rating -1` (rejected). Move marks go in a `cerno:` namespace. Crops use Lightroom's `crs:Crop*` fields. Cerno never writes into the JPEG itself. darktable won't pick these up without a manual import, which is accepted. [XMP sidecars](xmp.md) has the details. |
| D-17 | Move targets use number keys 1–9. Each key points at a folder set in Settings, either inside the shoot (`./picks`) or a fixed path. |
| D-18 | After you mark a photo, Cerno moves to the next one. This is on by default, with a setting to turn it off. |
| D-19 | The UI toolkit is chosen by a spike that runs egui and iced on the same test: scroll 3,000 thumbnails, then step through full-size frames. egui won (D-68). |
| D-20 | Sample files live in `test-photos/`, which git ignores. |
| D-21 | Applying marks covers the photos in view, which includes subfolders (D-31). A checkbox in the apply dialog adds the marks in other folders. |
| D-22 | Zooming in on a photo that has only a RAF shows the RAF's built-in preview right away. Cerno develops the full raw in the background and swaps it in when it's ready (D-67). |
| D-23 | Export from a RAF+JPEG pair starts from the camera JPEG by default. The camera JPEG keeps the film simulation. Converting the RAF is an option in the export dialog. |
| D-24 | A and D also step to the previous and next photo. |
| D-25 | Crop has two kinds that share one view: the whole photo, with the outside of the crop darkened. Free is the default and the only kind drawn by hand. A drag sizes the box in one motion, and then its edges and corners resize it. The fixed ratios (3:2, 1:1, 4:5, 3:4, 16:9) set the largest centered box of that shape. Enter saves either kind. |
| D-26 | Side by side shows the two photos selected with Ctrl/Cmd+click in the strip or grid. With no such selection, it shows the current photo and the next. |
| D-27 | The plan in the apply dialog can be edited before it runs. A whole group or a single photo can be left out, and Cerno neither deletes nor moves what's left out. |
| D-28 | Photos left out of an apply keep their marks for a later apply. 0 clears a mark. |
| D-29 | In side by side, one side is active. The arrow keys and A/D step only the active side, and marks go to its photo. The other side stays put. |
| D-30 | A Clear all button (D-112) removes every mark from the photos in view, after a confirmation. A checkbox adds other folders, and undo brings the marks back. |
| D-31 | The folder view is recursive. A folder shows its own photos and those in all its subfolders, and a subfolder narrows the view to its own level. Photos in the export folder set in Settings (D-45) show only when that folder or one inside it is picked. Otherwise each exported copy would show next to its original, and the next export would copy it again. |
| D-32 | When a view spans several folders, photos sort by capture time from EXIF. The file name breaks ties. D-76 covers photos with no capture time. |
| D-33 | A recursive view has no size limit. The list fills in while the scan runs, and thumbnails load only for the rows on screen. |
| D-34 | A ratio crop can move. A drag moves the box within the photo, and its size stays the largest that fits. Arrows inside the box, in both kinds of crop, show which ways it can still move. |
| D-35 | Panning stops at the photo's edges, so the view never shows past them. A plain drag pans outside crop mode. |
| D-36 | Crop mode zooms like the rest of Cerno, with the mouse wheel, a pinch and Z (D-122). A middle-button drag pans in any mode. |
| D-37 | A Show section under the folder tree filters the strip or grid by mark: all photos, unmarked, marked for delete, or marked for one move target. A photo whose mark changes stays in view until the filter or the folder changes. |
| D-38 | With a filter on, Apply marks and Clear all act only on the photos shown. |
| D-39 | A dialog closes on a click outside it when nothing in it has changed. If something changed, it stays open and asks you to save or cancel. |
| D-40 | How dark the outside of a crop shows is a setting, from 0% (the whole photo shows) to 100% (only the crop shows). The default is 60%. |
| D-41 | A move mark stores the target's folder as written in Settings (`./picks`), not its key number. |
| D-42 | When the last mark or crop on a photo is cleared, Cerno removes its own fields from the sidecar. It deletes the file only if Cerno created it and nothing else is left in it. |
| D-43 | Stepping back to Free clears the box, so a free crop always starts with a drag. |
| D-44 | The export dialog offers this photo, the selected photos, each Show group that has photos (unmarked, marked for delete, each move target), and all photos in view. |
| D-45 | An export folder that starts with `./` is inside each photo's own folder. When a file with the export name already exists, a number is added by default. Skip and Replace are the other choices. Replace never overwrites a photo's own files. |
| D-46 | Export file names come from a pattern in Settings. When two photos would get the same name, a setting decides whether a number is added to the end or the export is blocked. |
| D-47 | Export runs in the background with a progress bar, so culling can go on. A Stop button beside the bar finishes the photo it's on and keeps the files already saved. Closing Cerno does the same. One export runs at a time, and it can hold any number of photos. |
| D-48 | The starting size presets are 24 MP (6000 px long side, quality 90), Full size (quality 85), Under 10 MB (full size, quality 95, at most 10 MB), 4K (3840 px, quality 90), Share (2048 px, quality 85) and Instagram (1440 px, quality 90). The measured sizes are under [Findings](#findings-from-the-sample-files-x100vi). |
| D-49 | A preset's JPEG quality is from 50 to 100. A preset can set a maximum file size. Export then lowers the quality until the file fits, to 50 at the lowest. A photo that is still too big isn't saved, and Cerno says so. |
| D-50 | The crop ratios include 3:4, the shape Instagram uses for portrait posts. |
| D-51 | Export saves sRGB JPEGs. Adobe RGB and Display P3 come later, with a default in Settings and a choice in the export dialog. |
| D-52 | Settings can add an artist name and a copyright line to exported files. |
| D-53 | In crop mode, C steps through Free, 3:2, 1:1, 4:5, 3:4 and 16:9. R has no use, so there is one crop key to learn. |
| D-54 | Settings has seven sections, picked from a list on the left: Marking, Viewing, Export, Metadata, Recipes, Cache and About (user, 2026-12-23). It opens on the section used last. |
| D-55 | The cache holds a 512 px thumbnail and the shot details of each photo, with no full-size previews. A 3,000-photo shoot takes about 100–150 MB. The default limit is 1 GB, and the photos viewed longest ago are dropped first when it is full. Settings takes the limit in whole megabytes, 100 or more. The measured sizes are under [Findings](#findings-from-the-sample-files-x100vi). |
| D-56 | A photo can have a border, which can hold shot details as text. It is saved in the sidecar and added at export, around the crop if there is one. A border can be added before or after cropping. |
| D-57 | A border can be any colour, with white and black one click away. Its width runs from 0% to 12% of the long side, 4% by default. Its shape is even, or padded out to 1:1, 4:5 or 3:4. Its text is any of camera, exposure, recipe name, film simulation, recipe settings, date and file name. The camera name has a line to itself. The other pieces have a dot between them and wrap onto more lines, and the bottom border grows to hold them, like a Polaroid. D-59 sets how the lines are arranged. Saving with photos selected gives them all the same border. |
| D-58 | Settings keeps a list of named film recipes. A recipe is saved from a photo's settings, since the camera doesn't store the name. A photo whose settings match a saved recipe shows its name in the overlay and the border. D-69 says which settings count. |
| D-59 | Border text has layouts to pick from. Tiers is the default: each group gets its own line. Two columns puts the recipe on the right. On a portrait photo the exposure wraps and the text shrinks to fit. Recipe card shows the recipe settings as a label and value table. Outside Two columns, the date and file name sit in the bottom corners. Two columns and Recipe card put the settings in a grid with a fixed slot per setting, so it keeps its shape from photo to photo. |
| D-60 | In side by side, each side's label shows the file name, the mark, and the shutter, aperture and ISO. Values that differ between the two sides are underlined. |
| D-61 | The key list (?) groups the keys: moving around, viewing, marking, crop and border, and other. |
| D-62 | In full view, the "Exit full view" button and the pointer fade out after two seconds without mouse movement. Moving the mouse brings them back. |
| D-63 | Border text has a fourth layout, Bottom bar, in the style of the Leica frames on Xiaomi phones. It is a two-line bar that never grows: camera name over date and file name on the left, exposure over recipe name and film on the right. It leaves out the recipe settings. |
| D-64 | Border text comes in two sizes in every layout. The camera name and exposure are full size, and everything else is smaller and lighter. |
| D-65 | Borders carry no brand logos. The camera name is plain text. |
| D-66 | Cerno decodes and encodes JPEGs with libjpeg-turbo and resizes with fast_image_resize, with no libvips. It decodes raw files with rawler, which is written in Rust and develops 2.5 times faster than LibRaw. The spike's numbers are under [Findings](#findings-from-the-sample-files-x100vi). |
| D-67 | A photo with only a RAF exports from the RAF's 4416 px preview when the chosen size is no larger, which keeps the camera's look and film simulation. That covers every preset except Full size and 24 MP. Bigger exports, and zooming in past the preview, develop the raw with a tone curve and the DR brightness added (D-106). The developed raw has no film simulation. |
| D-68 | The UI is built with egui (D-19). In the spike both egui and iced were smooth for the views as designed, and egui used about half the memory. It drops one frame when a 40 MP photo first shows at 100% zoom. The numbers are under [Findings](#findings-from-the-sample-files-x100vi). |
| D-69 | Recipe matching (D-58) compares D-Range Priority along with the other recipe settings. It ignores Smooth Skin. |
| D-70 | `.jpeg` counts as a JPEG extension, like `.jpg`. Extensions match in any case. |
| D-71 | A RAF and a JPEG pair only when their base names match exactly, letter case included. `DSCF1234.RAF` and `dscf1234.jpg` are two photos. |
| D-72 | When two RAFs or two JPEGs in one folder share a base name (`x.jpg` and `x.JPG`, or `x.jpg` and `x.jpeg`), the first in byte order pairs. Byte order puts capitals first. The other shows as a photo of its own with no sidecar, and the status bar warns about it. The others come right after the photo that paired, the RAFs first, each in byte order. |
| D-73 | Files whose names start with a dot are hidden and never count as photos or sidecars. That leaves out the `._DSCF0001.JPG` files macOS writes on memory cards. |
| D-74 | Folders whose names start with a dot are hidden, and the folder tree skips them with everything inside. |
| D-75 | The folder tree doesn't follow links to folders, so a link back up the tree can't make it loop. A link to a file still counts as that file. |
| D-76 | A photo with no capture time in its EXIF sorts by the file's modified time instead (D-32). |
| D-77 | An Open folder button picks the top folder of the tree with the system's folder picker. A folder given on the command line opens the same way. Cerno reopens the last top folder at start. |
| D-78 | Release builds come from GitHub Actions when a version tag such as `v0.1.0` is pushed. The workflow attaches them to a draft GitHub Release. The owner publishes it after trying the files. |
| D-79 | The Linux build is an AppImage for x86_64. |
| D-80 | The macOS build is a `.dmg` holding `Cerno.app`, for Apple Silicon (D-15). It isn't signed or notarized, so macOS blocks the first launch. The user then clicks Open Anyway in System Settings › Privacy & Security. Since macOS 15, right-click, Open no longer gets past this block. |
| D-81 | The README on GitHub describes every feature, with screenshots of the app. It is written at the end of the First build and kept up to date as features land. |
| D-82 | Cerno's icon was a placeholder until the designed logo replaced it (D-96). |
| D-83 | The `cerno:` namespace URI in sidecars is `https://github.com/hwwilliams/cerno/xmp/1.0/`. |
| D-84 | A delete mark on a photo that another app rated keeps the old rating in `cerno:RatingBefore`. Clearing the mark puts the rating back. |
| D-85 | Cerno reads and edits sidecars with quick-xml. It changes only its own fields and leaves every other byte of the file as it was. |
| D-86 | A duplicate (D-72) can't be marked, since it has no sidecar of its own. The UI says why. |
| D-87 | When a sidecar holds both `xmp:Rating -1` and a move target, Cerno shows the move mark, since applying a move loses nothing. Setting a new mark clears both. |
| D-88 | A sidecar that Cerno creates carries `cerno:Created="True"`. That field is how Cerno knows it may delete the file (D-42). |
| D-89 | Cerno's licence is GPL-3.0-or-later, and the full text is in `LICENSE`. Anyone who shares a changed version of Cerno must publish its source under the same licence. |
| D-90 | When Cerno declares the `xmp:` namespace for its rating, it records that in `cerno:AddedXmp`. Clearing the mark removes only a declaration Cerno added, so another app's stays. When another app has declared the same namespace next to Cerno's, both stay. A turn (D-105) does the same for `tiff:`, in `cerno:AddedTiff`. |
| D-91 | A sidecar that is a link to a file is written through the link, so the link stays a link. Cerno never deletes a sidecar through a link. When it would delete one it created (D-88), it empties the file instead. A link to a file that isn't there is left alone, and the photo can't be marked. |
| D-92 | Cerno doesn't change a read-only sidecar. Marking its photo fails, and the UI says why. |
| D-93 | On a disk that ignores letter case, two photos whose base names differ only in case would share one sidecar (D-71). Cerno then refuses to mark the second photo, so the first one's marks stay. The rule is the same on Linux and macOS, and only the disk decides when it applies. |
| D-94 | libjpeg-turbo is built into Cerno from its source, so the AppImage and the `.app` need no copy of it on the user's machine (D-66). Building Cerno needs `cmake` and `nasm`. |
| D-95 | The cache (D-55) is an SQLite database, built into Cerno through rusqlite. By default it lives in the system's cache folder: `~/.cache/cerno` on Linux and `~/Library/Caches/cerno` on macOS. Settings can pick another folder (D-115). The file is named `cerno-cache.db`. Windows leaves a `Thumbs.db` in photo folders, so the cache keeps clear of that name. A thumbnail is kept against the path, size and time saved of the file it came from (the JPEG, or the RAF when there is no JPEG), so a changed file gets a new one. The turn in the photo's sidecar (D-105) counts too, so a turned photo gets a new thumbnail. A JPEG with no orientation goes by its RAF's, so its thumbnail is made again when that RAF is changed or removed. |
| D-96 | Cerno's logo is a C around a blue dot. `assets/logo/` holds it as SVG, as PNG at several sizes, and as icon files for macOS (`cerno.icns`) and Windows (`cerno.ico`). `cerno-icon` is the app icon, on a dark rounded square. `cerno-mark` is the C and its dot without the square, and `cerno-lockup` adds the name beside it. It replaces the placeholder icon (D-82). |
| D-97 | In the browser view, the picture of a RAF+JPG pair is the RAF's 4416 px preview, decoded at the scale that fits its space, so stepping from photo to photo is quick. The imaging spike found it looks the same as the camera JPEG. A JPEG-only photo shows its JPEG, and zooming to 100% shows the camera JPEG. |
| D-98 | With shot details on, a small square marks where the camera focused. Cerno reads the point from `FocusPixel` in the Fujifilm maker notes. Shift+Z zooms to 100% centred on that point. A photo with no focus point shows no square, and Shift+Z then zooms like Z. |
| D-99 | Frames from one burst or bracket are grouped in the strip and grid. Cerno groups them by `SequenceNumber` in the Fujifilm maker notes. The next photo in the same folder joins a group when its number is higher than the one before. The frames that are left stay a group when the first one is gone (user, 2026-12-22). `ImageCount`, the camera's own count of its photos, tells one burst from the next. D-131 covers edited copies. The status bar shows a grouped frame's place, such as "Burst 2 of 5". |
| D-100 | H shows clipped highlights. A pixel whose red, green and blue are all at full brightness shows in solid red. It reads the picture on screen, and stays on while stepping until H is pressed again. |
| D-101 | U goes to the next unmarked photo in view, and Shift+U to the previous one. Both pass over a duplicate, since it can't be marked (D-86). The filter stays as it is. When no unmarked photo is left in that direction, the photo stays and a message at the bottom of the window says so. |
| D-102 | Right-clicking the picture or a thumbnail opens a menu. It has "Open with the default app" and "Show in folder" for each file of the photo, so a pair lists its RAF and its JPEG. "Show in folder" selects the file where the file manager supports it. |
| D-103 | Cerno watches the folders in view. A photo that another app adds joins the strip or grid in its sorted place, and one that another app removes leaves it. A sidecar that another app changes is read again, and the photo's mark and turn follow it. A photo file that another app changes gets a new picture and a new thumbnail. |
| D-104 | Cerno keeps the last photo viewed in each folder in the cache (D-95). Selecting the folder again, or starting Cerno on it, returns to that photo. When that photo is gone or the cache was emptied, the view starts at the first photo. |
| D-105 | [ and ] turn a photo 90° left and right. The turn is saved in the sidecar as `tiff:Orientation`, and the photo files never change. The picture, the thumbnail and the export all show the turn. A saved crop turns with the photo. |
| D-106 | A developed raw (D-67) gets back the brightness that the camera's dynamic range setting held back. That is one stop for DR200 and two for DR400. Cerno reads the setting from `DevelopmentDynamicRange` in the Fujifilm maker notes. With the setting on Auto, the camera's choice is in `AutoDynamicRange` instead. With D-Range Priority on, Weak counts as DR200 and Strong as DR400. An S-curve on top of sRGB gamma then gives the contrast. It leaves a dark grey (an encoded 0.175) in place, darkens below it and lightens above it. The curve is the same for every photo, tuned so the samples' developed raws match their camera JPEGs in brightness and contrast. A raw always holds the whole sensor, so a photo shot in a shape such as 1:1 is cut to its preview's shape, from the middle. |
| D-107 | Cerno loads photos before they're asked for: the next three in the direction last stepped, and the one behind (D-02). At the first or last photo, it loads the three on the only side there is. When full view is zoomed in, the photo on each side loads at that zoom too, so two frames compare at once. Loaded pictures stay within about 800 MB, and the current photo is always kept. A raw (D-67) is developed only for the current photo, one at a time. Holding a step key in the strip or in full view steps only once the current photo's picture shows. In the grid it steps without waiting. |
| D-108 | Settings has a "Sharpen developed raws" switch under Viewing, on by default. It sharpens a developed raw (D-67) both on screen and at export. A developed raw is otherwise softer than the camera JPEG at 100%. With the switch on or off, the missing colours of an X-Trans raw are filled in with Markesteijn's filter, which keeps fine detail that a simpler one loses. |
| D-109 | Each colour has one meaning. Blue shows where you are, red marks a photo for delete, and yellow marks it for a move. Orange is for warnings, which also have a warning triangle. The rest of the window is a neutral grey with no tint. Text on red is white, so it stays readable. |
| D-110 | The typeface is Atkinson Hyperlegible, in regular and bold. Border text (D-57) keeps its own typeface. |
| D-111 | A line under each thumbnail holds the end of the file name, the badges, and the key and name of a move target. The thumbnail itself carries only the delete mark. By default that is a red dot with a thin white ring, in the corner of a dimmed photo. Settings can show a red cross with a thin dark edge over the photo instead. |
| D-112 | Apply marks and Clear all sit in the Show section, under the counts they act on. The status bar has a key with a name for each mark, and the current photo's is lit. When the names don't all fit, every key keeps its place whichever is lit, and the lit mark's name shows after the last key. |
| D-113 | No control or caption covers the photo while you crop, add a border or compare two photos. The crop bar and the border bar take the place of the strip, or of the grid. |
| D-114 | Settings are kept in a text file, `settings.toml`, which can be read and edited by hand. It is in `~/.config/cerno` on Linux and `~/Library/Application Support/cerno` on macOS. Saving from Settings keeps the comments in it. A file Cerno can't read is copied to `settings.toml.bak` before a new one takes its place. When that name is taken, the copy is `settings.toml.bak2`, and so on. |
| D-115 | Settings can put the cache (D-95) in another folder, and a button goes back to the default one. A change of folder starts a new cache there and deletes the old one. When Cerno can't use the new folder, it says why and keeps the cache where it was. |
| D-116 | The button that empties the cache works at once. It doesn't ask first, and it doesn't wait for Save. Marks are in the sidecars (D-05), so none are lost. |
| D-117 | The overlay shows the file name, shutter, aperture and ISO by default. Settings can add the other details, or hide these. |
| D-118 | Cerno is always dark, even when the system is set to light. It has no colour themes, because a photo viewer shouldn't distract from the photo. |
| D-119 | The current photo has a blue outline in the strip and the grid, and the selected photos have a white one. A thin dark gap keeps the outline apart from the photo. The current folder and the current filter have a blue bar on their left edge. |
| D-120 | Text has a contrast of at least 4.5 to 1 against what's behind it. The outlines of text boxes and menus have at least 3 to 1. The lines between areas of the window are fainter. A control that is off is exempt. |
| D-121 | A move target that is changed or removed in Settings leaves its marks as they were. A marked photo whose folder no target has then shows that folder in the line under its thumbnail, as it was saved, such as `./picks`. No key comes with it. |
| D-122 | In full view, a pinch on a trackpad zooms around the pointer, within the same limits as the mouse wheel. Scrolling with Ctrl or Cmd held zooms too. On macOS, moving two fingers across the trackpad pans a zoomed photo and does nothing at fit. A Magic Mouse does the same, because Cerno can't tell the two apart. On Linux, Cerno can't tell a trackpad from a mouse wheel, so scrolling with either one zooms. |
| D-123 | On macOS, the menu bar has a Window menu with Minimise (Cmd+M), Close (Cmd+W) and Toggle Full Screen (Ctrl+Cmd+F). Closing the window quits Cerno, which has only one window. |
| D-124 | Each release ships a notices file with the licence of every part built into Cerno. The list of licences Cerno accepts holds only those that can be combined with GPL-3.0 (D-89). A pull request that brings in a dependency with another licence fails its checks. Font licences are accepted for fonts only. |
| D-125 | When Cerno can't read `settings.toml`, the Settings dialog shows the settings Cerno is using now. Saving writes those, with the changes made in the dialog. A typo made in the file while Cerno runs then never loses the move targets. The file that couldn't be read is still copied first (D-114). |
| D-126 | Cerno can show its text in languages other than English, so photographers who don't read English well can use it. The first version makes all the text translatable and ships one more language. Each further language is added on its own. An agent drafts a translation, and someone who speaks the language checks it before it ships. |
| D-127 | The filter (D-37) stays on when another folder is picked. Picking a filter keeps the current photo when the filter shows it, and otherwise starts at the first photo shown. Undo goes back to its photo even when the filter hides it. That photo then stays in view until the filter or the folder changes. |
| D-128 | A photo moves with all of its files or not at all. It stays where it is and keeps its mark when the target folder has a file with its base name, or when one of its files is a link or is locked in the macOS Finder. The same goes for a photo whose files or mark changed after the plan was made. |
| D-129 | A move target that starts with `./` is inside the folder each photo is in, and Cerno makes it when it isn't there. For a full path or one that starts with `~/`, Cerno makes only the last folder in it. When a disk isn't connected, a move to it then fails, and nothing is written to the place where the disk would be. On Linux, that also holds for a disk in `/etc/fstab`, whose empty folder stays when the disk goes. |
| D-130 | A deleted photo goes to the trash of the disk it's on, where the system's own trash shows it and can restore it. When that disk has no trash and Cerno can't make one there, the photo stays where it is and Cerno says why. A trash that other users can look into is closed to them first, so a photo from a private folder stays private. When that can't be done and the trash is on another disk than the photo, the photo stays where it is too. So does one whose trash is on a disk that isn't connected. Its files go to the trash together or not at all, like those of a move (D-128). |
| D-131 | A burst or bracket (D-99) carries on past an edited copy of a frame. A copy is a photo named after the frame before it, with more after the name, such as "DSCF0002-edit". It has the frame's number, or none. When both have the camera's count of its photos (D-99), the counts are the same too. Settings has a "Show edited copies as part of a burst" switch under Viewing, off by default. With it off, the copy has no line and isn't counted. With it on, the copy has the line and counts as one of the photos (user, 2026-12-22). |
| D-132 | Undo after Clear all (D-30) puts back every mark the clearing took off, in every folder, as one step. The view stays on the folder and the photo it shows. Each sidecar comes back as it was before, byte for byte. When another app has changed a sidecar since, only its mark comes back. |
| D-133 | Cerno's text follows the system's language (D-126). It's in English when Cerno doesn't have that language. Settings has a choice under Viewing for anyone who wants another one (user, 2026-12-23). |
| D-134 | Cerno checks for a newer version when it starts, at most once a day. It asks GitHub for the latest published release. That tells GitHub the computer's IP address and nothing else. Drafts and pre-releases are never offered (D-78). A switch in Settings turns the check off (user, 2026-12-23). Cerno then connects only when you press Check now. When the settings file can't be read, or there's no home folder to keep it in, Cerno can't tell whether the switch is off. So it doesn't check at start. |
| D-135 | Cerno asks before it installs a newer version, and the new version runs once Cerno restarts (user, 2026-12-23). Install downloads the file for this system and checks its signature. Then it replaces the AppImage or `Cerno.app` with that file. The builds have no signature from Apple or anyone else (D-80), so the Release workflow signs each file with a key of Cerno's own. Cerno carries the public half of that key, and it never installs a file that fails the check. |
| D-136 | An export copies the EXIF of the JPEG its picture comes from. That's the camera JPEG, or the RAF's built-in preview for a photo converted from its RAF. Only the tags in one of D-12's groups are copied, along with those that stay true of the export. The camera's own artist and copyright are copied when Settings gives none (D-52). Any other tag is left out. Cerno writes the new size, orientation 1 and the sRGB colour space itself. The camera's thumbnail is left out. Removing the capture time removes the GPS date and time too. Removing the camera or the lens also removes their tags in the Fujifilm maker notes. The names and birthdays a camera keeps for face recognition are never copied. |
| D-137 | When Cerno can't read a block of the photo's metadata, the export leaves the block out and never copies it as it is. Maker notes that aren't Fujifilm's or won't read whole are left out, and the rest of the EXIF is copied. An EXIF block that won't parse is left out whole, and so is one that won't write back or grows too big for a JPEG. The file then has only the EXIF that Cerno writes itself. Either way the photo is still saved, and the message at the end says so. A single tag of a type Cerno doesn't know is left out on its own. |
| D-138 | An export doesn't copy the photo's own XMP. Cerno can't read another app's XMP well enough to remove the details chosen in Settings (D-12), so it leaves the block out (D-137). The camera's XMP holds only a rating. The artist and copyright (D-52) go in the EXIF, and in a new XMP block as `dc:creator` and `dc:rights`. XMP holds them as UTF-8, which the EXIF's text fields don't promise. |
| D-139 | The artist and copyright are cleaned before an export writes them. Each run of control characters becomes one space, line breaks and NUL among them. Spaces at either end are removed. Text that ends up empty adds nothing. Text longer than 1,000 characters stops the export with an error that names it. |
| D-140 | Only one Cerno runs for each user on Linux. The first one listens on a socket in `$XDG_RUNTIME_DIR/cerno`, a folder that only its user can open. A later `cerno <folder>` sends the folder's full path there and quits. The open window then opens that folder as the Open folder button does (D-77), and comes to the front. `cerno` with no folder only brings the open window to the front. `cerno --new-window` starts a window of its own, as before, and so does every start when `$XDG_RUNTIME_DIR` isn't set. On Wayland, the desktop decides whether a window may come to the front, so it may only mark the window as wanting attention (D-154). |
| D-141 | The socket takes a request only from the same user. Cerno checks that the folder `cerno` belongs to that user and that no one else can open it, and it checks the user ID of the program on the other end. A request holds only a folder's full path, or none. A path longer than 4,096 bytes, one with a NUL in it, or one that names no folder is refused, and the start that sent it says why. Requests that come faster than the window takes them leave only the last one, but a request to come to the front leaves a folder that's waiting. A lock on a file in the folder shows whether the socket's owner still runs. The system drops that lock when a process ends, so a socket left by a Cerno that crashed doesn't block the next start. A start while the open Cerno quits waits until that Cerno lets go of the lock, and then it opens a window of its own. |
| D-142 | A folder sent by another start waits while Cerno applies marks or exports, and it opens once that's done. It also waits while Settings, Apply marks or Export has unsaved changes (D-39), or while Settings shows a problem, and it opens after that dialog closes. A message says what the folder waits for. Any other open dialog closes, and the folder opens at once. When several folders arrive while Cerno is busy, only the last one opens. A folder picked with Open folder meanwhile takes the place of the one that waits. |
| D-146 | Cerno talks HTTPS through rustls, with the cryptography from *ring*. Both are built into Cerno, so the AppImage and the `.app` need no TLS library on the user's machine (D-94). rustls can also use aws-lc, but aws-lc's licence can't be combined with GPL-3.0 (D-124). Cerno trusts the certificates the system trusts. On Linux they are files, and on macOS they are in the keychain, so no library is needed to read them. The list of Mozilla's certificates that could be built in has a licence that isn't on the accepted list (D-124). On a system with no certificates, Check now says it can't reach GitHub. |
| D-147 | Cerno writes what it does to a log file, so a problem can be looked into after the warning on screen has gone. There is one file a day, such as `cerno-2027-01-05.log`. The folder is `$XDG_STATE_HOME/cerno/logs` on Linux, or `~/.local/state/cerno/logs` when that variable isn't set. On macOS it's `~/Library/Logs/Cerno`. Settings has a Show logs button under About, which opens that folder in the file manager. |
| D-148 | Log files older than 14 days are deleted when Cerno starts. So are files dated after today, which only a wrong clock can leave. All the log files together stay under 50 MB. When they reach that, the oldest are deleted first. When the day's file alone reaches 50 MB, Cerno stops writing to it until the next day or the next start. |
| D-149 | Each line of the log has the time, the level and the message. `error` means that something the user asked for failed. `warn` means that Cerno went on, but not as it should. `info` covers the steps a user would recognize, and `debug` gives the details needed to see why something happened. The files keep `info` and above. The `log_level` key in `settings.toml` can change that, and Settings has no control for it. Other libraries' messages are kept from `warn` up, or from the level set when that is higher. |
| D-150 | At `info`, each log file starts with Cerno's version and the system's details (D-162), and the log has the folder that opened. Then it has the settings file's path, and whether Cerno could read it (D-125). It names each photo that Apply moved or trashed, and each one it couldn't, with the reason. It has each export and its result, every warning shown on screen, and the update check and its result (D-134). At `debug`, it adds how long each picture took to load and to develop, and what the cache added and dropped. |
| D-151 | The path of the home folder shows as `~` in every line of the log. That holds for Cerno's own lines and other libraries' lines, error messages included. The log still names photos and folders, so the user can read it before sending it to anyone. |
| D-152 | Lines go to the log file on a background thread, so culling never waits on the disk (D-09). A `debug` line costs next to nothing when the level is `info`. When the disk falls so far behind that the queue fills, new lines are dropped, and the file then says how many were lost. |
| D-153 | Cerno doesn't pass on the Wayland activation token that a later start was given (user, 2026-12-23). winit can't bring a window that's already open to the front with a token from elsewhere, so Cerno would have to make the Wayland calls itself with unsafe code. Cerno waits for winit instead. Until then, the open window asks for attention, and the desktop decides whether it comes to the front (D-140). |
| D-154 | When Cerno hits an internal error (a Rust panic), it writes a crash report to a file such as `crash-2027-01-05-143012.txt`. The folder is `$XDG_STATE_HOME/cerno/crashes` on Linux, or `~/.local/state/cerno/crashes` when that variable isn't set. On macOS it's `~/Library/Logs/Cerno/crashes`. A panic on any thread writes a report, whether or not it closes Cerno. Each place in the code writes one report in a run, and a later panic at the same place goes only to the log. That way a folder of damaged files can't push the other reports out of the ten that are kept. The report starts with Cerno's version and the system's details (D-162). Then it has the error's message, the file and line where it happened, the thread's name and a backtrace. It ends with the last 200 lines of the newest log file (D-147). The usual message still goes to standard error, and nothing is sent anywhere. Cerno keeps the ten reports written last. It deletes older ones when it starts and after each new report. |
| D-155 | The path of the home folder shows as `~` everywhere in a crash report, in the message and the backtrace too (D-151). The report still names photos and folders, so the user can read it before sending it to anyone. Writing a report never waits for a lock that the failing thread may hold. The backtrace is taken on the failing thread, and then a thread of its own writes the file. The failing thread waits for it two seconds at most. The report's parts go in one at a time, so a report that runs out of time still has the error, and then the backtrace. Before the report reads the log, it logs the error and waits for the log's thread to write the lines still queued (D-152). It skips that wait when the error is on the log's own thread. |
| D-156 | While Cerno runs, it keeps a marker file named `.running-` and its process ID in the crashes folder, and it holds a lock on that file. Each Cerno with a window has a marker of its own, so a Cerno started with `--new-window` never takes another's marker for a crash. A start that hands its folder to the open Cerno and quits (D-140) makes no marker and reads none. The marker lists each report that its Cerno writes. A normal close marks it closed, and the next start deletes it. A crash in the graphics driver or a forced quit leaves the marker without that mark. The system drops the lock when the process ends, as with the socket's lock (D-141). So the next start reads only the markers that no running Cerno holds. |
| D-157 | A close counts as normal when the window closes, when Quit Cerno is chosen on a Mac, or when the system asks Cerno to quit. On macOS, a logout or shutdown quits Cerno the way Quit Cerno does, and eframe calls the app's `on_exit` first. On Wayland, the window's connection ends with the session, and eframe's event loop returns. SIGTERM counts as normal too. On Linux, so do SIGHUP and SIGINT, unless they were ignored when Cerno started, as `nohup` ignores SIGHUP. Cerno then marks its marker closed and quits at once, as those signals made it do before. macOS doesn't say which signals were ignored, so Cerno leaves SIGHUP and SIGINT alone there. On X11, Xlib ends the process when the X server goes away, and Cerno gets no call first. A logout that ends the X server before it closes the window therefore leaves the marker, which is a known gap. A window that a graphics error closes doesn't count as closed normally. |
| D-158 | While an export runs, a slim bar along the bottom of full view shows its count and a Stop button (user, 2026-12-23). The bar sits under the picture, and it goes away when the export ends. The user picked it over leaving full view as it was, and over a count with no Stop. |
| D-159 | At the next start, a warning near the bottom of the window says how the last Cerno ended. A marker that lists a report and wasn't closed gives "Cerno closed on an error last time, and saved a report." A closed marker that lists a report gives "Cerno hit an error last time, and saved a report." A marker with no report gives "Cerno didn't close properly last time." The first two have a Show in folder button, which selects that Cerno's newest report in the file manager (D-102). The warning stays until the user closes it. When several Cernos left markers, the warning shows the first of those three that applies. |
| D-160 | On a Mac, a folder dropped on Cerno's Dock icon opens in the window, as a folder from a later start does on Linux (D-140, D-142). So does a folder opened with Cerno from the Finder's Open With menu, or given to `open -a Cerno`. When Cerno isn't open, it starts on that folder. The system sends these folders in an Open Documents event, and Cerno takes that event with a handler of its own (user, 2026-12-23). The handler needs unsafe code, so it lives in a crate of its own (`cerno-mac-open`), and the workspace forbids unsafe code everywhere else. Cerno leaves winit's app delegate in place, because winit stops when the delegate isn't its own. A file given this way opens as a file dropped on the window does (D-161). `Cerno.app` says that it opens folders, so the Dock and the Finder offer it. |
| D-161 | A folder dropped on the window opens as one picked with Open folder does (D-77). It waits on the same things as a folder from a later start (D-142). A dropped photo opens its folder and shows that photo. The photo shows even when the filter would leave it out, until another filter is picked (D-127). Any other file opens its folder at the photo last viewed there (D-104). When several things are dropped together, only the first one opens. While something is dragged over the window, a hint names the folder it would open. winit gives no drops on Wayland, so there the window takes none until winit does. |
| D-162 | A bug report needs Cerno's version and the system's details, which Cerno writes as plain text with one fact a line. The first line has the version and the commit Cerno was built from, or "unknown" for a build outside git. The next lines say how Cerno was installed: the AppImage, `Cerno.app`, a package, or built from source. Then come the system's name and version, the processor type and its cores, and the memory. On Linux, a line gives the desktop and whether the session is Wayland or X11, from `$XDG_CURRENT_DESKTOP` and `$XDG_SESSION_TYPE`. Then come the graphics card and driver that the window draws with, and the number of screens with the scale of each. Those two lines say they aren't known until the window opens. The last lines give the language of Cerno's text (D-133), and the cache's size and limit (D-55). The text never holds a folder or file name, a user or host name, or any other setting. The same text starts each crash report (D-154), and each log file whenever Cerno opens it, at each start and at each new day (D-150). A log file that is nearly full for the day gets the line without the details (D-148). The Copy system info button in Settings › About copies the same text, with the screens read again and the cache counted at that moment. |
| D-163 | Cerno's dependencies come from crates.io only (#237). The Audit workflow fails when a dependency has a known vulnerability, is unmaintained or unsound, or is a yanked version. A crate that no update fixes gets an entry in `deny.toml`, with its reason and a link. A crate built in two versions only gives a warning. The Notices workflow keeps the licences (D-124). |
| D-164 | Cerno's dates use jiff in place of chrono, because chrono is no longer maintained (#245). The local time zone comes from `TZ`, or from `/etc/localtime` when `TZ` isn't set or names no zone. Then it comes from the name in `/etc/timezone`, and it's UTC when none of them gives a zone. Those are the places chrono looked. Cerno checks for a change of zone about once a second, as chrono did. The time zones come from the system's own database, and Cerno has no copy of it built in. The `time` crate was the other choice. On Unix it picks up a change of zone only while the program has one thread, and it has no time zones of its own. |
| D-165 | Dependabot looks for version updates each Monday at 05:00 UTC, and opens at most three pull requests. One updates the workspace's `Cargo.lock`, one updates the fuzz crate's `Cargo.lock`, and one updates the actions that the workflows use. Each pull request holds every update of its kind, including the crates that Cerno's dependencies bring in. A crate update changes only a lock file, so a release that needs a new requirement in a `Cargo.toml` waits to be updated by hand (D-167). A move from eframe 0.38 to 0.39 is one of these. This way, the workspace's pull request never changes cerno-core's requirements, which would leave the fuzz crate's lock file out of date. The workspace's pull request carries the `mac` label, because a dependency update has to pass on a Mac. Dependabot's security updates are on too. Each advisory with a fix gets a pull request of its own on any day, and it carries the same labels. Dependabot doesn't read the workflows' `run` lines, so the versions of cargo-deny, cargo-fuzz and the nightly toolchain that they install are updated by hand. |
| D-166 | The Mac jobs run on GitHub's Macs, or on the maintainer's MacBook when the repo variable `MAC_RUNNER` is set (#264). GitHub has few Macs, and a job can wait a long time for one or be canceled before it starts. On the MacBook, each job runs in a new macOS VM, which is deleted when the job ends. The VMs are made with Tart. A script on the MacBook starts a VM only when a job is waiting, and registers a runner in it for that one job (user, 2026-12-23). The script's GitHub token never enters the VM, and Softnet keeps the VM off the local network. A pull request from any outside contributor waits for the maintainer's approval before its workflows run. Without that, a fork could change a workflow to run its own code on the MacBook. The `mac` label and branch protection work as before (user, 2026-12-23). The runner can also serve the maintainer's other repos, which a file on the MacBook lists (#276). It registers a runner in a repo only while that repo requires the same approval (user, 2026-12-24). The image also holds the tools those repos' jobs need, starting with captare's (#280). [The Mac runner](../tools/mac-runner/README.md) says how to set up the MacBook. |
| D-167 | Each release starts with a look for the crate releases that Dependabot leaves out (D-165). `cargo update --dry-run --verbose` lists each crate whose newest release is outside its requirement in a `Cargo.toml`. Each one is then updated by hand, or left for a later release (user, 2026-12-23). |
| D-168 | Cerno's benchmarks count the instructions that its slow paths run, under Valgrind's Callgrind (#233). Timings on GitHub's shared computers vary too much to compare, and an instruction count comes out nearly the same on every run. The benchmarks use the gungraun crate, which is iai-callgrind under a new name. It is maintained, and it passes the dependency check (D-163). Gungraun is a dev-dependency of cerno-core on Linux only, because Valgrind runs only there, so none of it is built into the app. A workflow runs them on each pull request that changes cerno-core. Its result is information only, so it never blocks a merge. The [test plan](test-plan.md#benchmarks) describes the benchmarks. |

## Scope

| Tier | Feature |
|---|---|
| First build | Browser view in both layouts (strip and grid), with a recursive folder tree (D-31) |
| First build | Full view; next and previous with preloading; fit and 100% zoom |
| First build | RAF and JPEG pairing (D-01) |
| First build | Mark for delete or for a move target; filter by mark; review and edit the plan; apply in one step; trash; clear marks |
| First build | Cerno's own look: colours, typeface, thumbnail line, mark keys, outlines and contrast (D-109 to D-112, D-118 to D-121) |
| First build | Shot details on screen (shutter speed, aperture, ISO, focal length, lens) |
| First build | Release builds for Linux and macOS, with a licence notices file (D-78, D-79, D-80, D-124) |
| First build | Update Cerno from inside the app, so every published copy can (D-134, D-135) |
| First build | A log file on disk (D-147 to D-152) |
| First build | Crash reports (D-154 to D-159), and a button that copies the system details for a bug report |
| First build | The changes in each version, shown in the update dialog |
| First build | Open a folder in the Cerno that's already open, or drop it on the window or the Dock icon (D-140 to D-142, D-160, D-161) |
| First build | Linux packages for Debian, Fedora and Arch, beside the AppImage |
| First build | A guide to reporting a bug or sending a change, with issue forms |
| First build | README with screenshots (D-81) |
| Next | Export: shrink JPEGs to a size preset; convert RAF to JPEG; remove GPS and other metadata |
| Next | Crop, free or by ratio, saved in XMP, applied at export |
| Next | Two photos side by side: the next one, or any two selected |
| Next | Border, with shot details as text (D-56) |
| Later | Ratings and color labels |
| Later | Collage: combine the selected photos into one image |
| Later | Border text beside the photo, in a wide left or right border |
| Later | Refine the border text layouts |
| Later | Card import |
| Later | Export in Adobe RGB or Display P3 (D-51) |
| Later | An AppImage for ARM64 Linux |
| Later | Show the focus point, and zoom to it (D-98) |
| Later | Group bursts and brackets in the strip and grid (D-99, D-131) |
| Later | Show clipped highlights (D-100) |
| Later | Go to the next unmarked photo (D-101) |
| Later | Open a photo in another app, or show it in its folder (D-102) |
| Later | Pick up photos and sidecars that other apps add or change (D-103) |
| Later | Return to the last photo viewed in each folder (D-104) |
| Later | Turn a photo 90° (D-105) |
| Later | Sharpen developed raws (D-108) |
| Later | Show Cerno in other languages (D-126, D-133) |
| Out of scope | Library-wide catalog and search; raw editing beyond conversion |

## Open decisions

A new question gets the next O-xx number, with a recommendation.

| ID | Question | Recommendation |
|---|---|---|
| O-17 | The first language besides English (D-126) | German. The typeface (D-110) has all its letters, and its long words show early where the window lacks room for a translation. |

## Findings from the sample files (X100VI)

Measured on 2026-12-20 with command-line tools on the desktop (Ryzen 7 9800X3D, 16 threads), unless a bullet says otherwise.

- **Sizes:** the full image is 7728 × 5152 (40 MP). The camera JPEG is 15–26 MB and the RAF is 35–53 MB (lossless compressed).
- **Previews inside the files:**
  - The RAF holds a 4416 × 2944 JPEG (13 MP) and a 160 × 120 thumbnail.
  - The camera JPEG holds a 640 × 480 preview, which has black bars because it is 4:3, and a 160 × 120 thumbnail. The preview is a 36–44 KB JPEG near the start of the file, in a FlashPix block named `/FUJIFILM/Preview`.
  - The RAF preview is sRGB and carries the same orientation tag as the file. At 1200 px it matches the camera JPEG (PSNR 35–48 dB).
  - The 640 × 480 preview has no tags of its own and is stored unrotated. Cerno rotates it by the file's orientation tag.
- **Decode times:** measured inside a Rust program on 2026-12-21 (the imaging spike in `spikes/imaging`, D-66), one thread, files already in memory. Medians over the eleven samples:
  - Full camera JPEG with libjpeg-turbo: 156 ms. zune-jpeg, a decoder written in Rust: 150 ms.
  - The camera JPEG at 1/2, 1/4 and 1/8 size: 135, 121 and 110 ms. Scaled decoding saves little, because most of the time goes to reading the 25 MB of compressed data.
  - The camera JPEG's 640 × 480 preview: 0.5 ms (Pillow with libjpeg-turbo).
  - The RAF's 4416 × 2944 preview: 34 ms in full, 22 ms at 1/8 size.
  - Resizing with fast_image_resize (Lanczos3): full size to 2560 px in 58 ms, from the half-size decode in 19 ms, and to 512 px from the 1/8 decode in under 1 ms.
  - Encoding a JPEG with libjpeg-turbo at quality 85: 52 ms at full size. Resizing to 2048 px and encoding takes 37 ms.
  - libvips (`vipsthumbnail`) is no faster: about 140 ms for a 512 px thumbnail and 190 ms for 2560 px, after taking off its 20 ms start-up.
- **Raw decode times** (same spike):
  - rawler: 128 ms to unpack and 530 ms to develop to RGB, so about 0.66 s in total. It reads all eleven RAF files.
  - LibRaw 0.22.3: 150 ms to unpack and 1.7 s to develop at full size. At half size the develop takes 46 ms.
  - Neither looks like the camera JPEG. Both lack Fujifilm's tone curve, the extra stop of brightness that DR 200% expects, and the film simulation. rawler's result is also darker than LibRaw's.
- **Tone curve for a developed raw** (D-106): tuned on 2026-12-21 against all thirteen sample pairs, each developed by rawler and shrunk to 600 or 800 px.
  - The measure is how far the brightness at 5%, 25%, 50%, 75% and 95% of each picture's pixels lies from its camera JPEG's, summed over the pairs.
  - With the DR brightness and sRGB gamma alone, the developed raws have lighter shadows and darker highlights than the JPEGs, and the sum is 1355 levels.
  - An S-curve that leaves 0.5 in place hardly helps, at best 1344. Leaving 0.175 in place brings it to 582.
  - More brightness on top of the DR stops helps little. The best, 0.75 stops more, brings it to 575.
  - On 2026-12-24 the `develop_quality` test measured the sum again on Cerno's develop, with the curve at 0.175 and no extra stops. It came to 565.
  - The camera's DR setting is read from `DevelopmentDynamicRange` when set by hand, as on DSCF2460 (400). On Auto it's in `AutoDynamicRange` (200 or 100 on the samples). DSCF2446, with D-Range Priority Strong, has neither.
- **Sharpness of a developed raw** (D-108): measured on 2026-12-22 against all thirteen sample pairs at 100%. The measure is how much fine detail the most detailed 400 px square of each photo holds, as a share of the same square in its camera JPEG. The numbers are medians. They were measured on copies of the developed raws saved as JPEG at quality 95.
  - rawler's own develop steps fill in the X-Trans colours with a bilinear filter. The picture holds 20% of the JPEG's finest detail. Patterns such as the weave of a cloth are gone, and sharpening doesn't bring them back.
  - rawler's Markesteijn filter with one pass brings that to 78%. Three passes take about 0.85 s longer and look the same. The white balance has to come before the filter, or coloured specks show along bright edges.
  - Sharpening brings it to 104%. It adds the detail that a 1 px blur takes away, and keeps each pixel between the darkest and the lightest of its neighbours. That leaves no bright or dark lines along edges.
  - On the develop's own pixels, the `develop_quality` test measured 77% without sharpening and 98% with it on 2026-12-24. Saving as JPEG adds noise that counts as fine detail, which is why the copies came out higher.
  - The camera JPEGs have less grain, since the camera removes noise. Cerno doesn't. Sharpening adds about a third to the finest grain in plain areas.
  - Developing at full size takes about 0.9 s, against 0.57 s with the bilinear filter. Sharpening is 0.05 s of that. It peaks at 1.2 GB of memory (the `develop_speed` example, samples already in memory).
- **Thumbnails with every core busy** (16 threads, same spike): 110 a second from the full camera JPEG at 1/8 size, which is 27 s for 3,000 photos. From the RAF preview: 513 a second, or 5.8 s for 3,000 photos. One thread manages 9 and 43 a second.
- **Cerno's thumbnails** (the `thumb_speed` example on 2026-12-21, two runs with the samples already in memory): 1.4–2.3 ms a photo from the camera JPEG's 640 × 480 preview on one thread, and about 5,500–5,900 a second on 16 threads. From the RAF preview at 1/8 size: 22–27 ms on one thread, and about 375 a second on 16.
- **Stepping through photos** (the `step_speed` test on 2026-12-22, D-107): 3,000 photos linked to the thirteen sample pairs, in full view at 1920 × 1080. The samples were already in memory, and nothing was drawn on a GPU.
  - Four photos a second at fit: 200 of 200 showed in the first frame.
  - Four photos a second at 100%: 40 of 40 showed at full size in the first frame.
  - Holding →: 60 photos a second, on a test that draws 60 frames a second. None were skipped.
  - The pictures and thumbnails took 33 MB at most at fit, and 470 MB at 100%.
- **Opening a folder** (the `open_speed` test on 2026-12-22, D-99): 3,000 photos in one folder, in the grid at 1400 × 900, five runs each. Nothing was drawn on a GPU. Cerno reads every photo's shot details in the background, which delays the first screen of thumbnails by a few milliseconds at most.
  - With an empty cache and the files on the NVMe drive, the first screen showed in 71–78 ms, and in 66–70 ms without reading the details. The last photo's details came in 0.83–0.86 s.
  - With an empty cache and the files in memory, the first screen showed in 68–71 ms, and in 65–73 ms without the details. The last photo's details came in about 0.2 s.
  - With the cache filled, the first screen showed in 31–33 ms, and in 31–37 ms without the details. The last photo's details came in about 50 ms.
- **UI toolkit:** egui 0.38 and iced 0.14 ran the same scripted test on 2026-12-21 (the toolkit spike in `spikes/toolkit`, D-19). Both draw with wgpu. The window was 1600 × 1000 at 1.45 scaling on a 4K 60 Hz screen, with an RTX 5070 Ti under KDE Wayland. Each app ran three or four times.
  - **Scrolling 3,000 thumbnails** at 2,400 px a second: both held 60 fps with no frame over 25 ms. 93–94% of the visible cells had their thumbnail while scrolling.
  - **Full view with the 40 MP camera JPEG:** egui drops about one frame each time it uploads a new photo (31–34 slow frames over 30 photos). iced dropped 0–2.
  - **Full view with the 13 MP RAF preview:** both kept up, even stepping every 50 ms, and showed 59 of 60 photos. egui had 1–4 slow frames and iced had none.
  - **Memory:** egui peaked at 570 MB with the preview and 1.15 GB with the full JPEG. iced peaked at 1.05 GB and 1.7 GB.
  - **First frame:** 270–480 ms after start for both.
  - **Code:** each test app is about 120 lines. egui's scroll area builds only the visible rows by itself. iced needed that done by hand.
- **What this means for the design:**
  - Stepping through photos needs preloading: about 160 ms per full JPEG is too slow to do on demand.
  - Thumbnails can come from the camera JPEG's 640 × 480 preview, with the bars cut off. Cerno then reads only the start of each file, not all 25 MB.
  - For a RAF+JPEG pair, the RAF preview shows five times faster than the camera JPEG and looks the same. Show it first, and swap in the full JPEG when it's ready or when you zoom.
  - Full raw decode is for exports above 4416 px, and for zooming in on a photo that has only a RAF (D-22, D-67).
- **Orientation:** portrait shots are tagged "Rotate 270 CW". Cerno must apply the EXIF orientation tag to the picture, thumbnails and crops.
- **Extensions:** the files use lowercase `.raf` and `.jpg`, so pairing must ignore the case of the extension.
- **GPS:** none of the samples carry GPS. Testing the GPS strip needs a sample that has it.
- **Colour space:** the camera JPEGs are sRGB.
- **Lens:** read with exiftool on 2026-12-22. The X100VI, whose lens is fixed, writes no lens name, so the overlay shows no lens for its photos.
- **Film recipe:** read with exiftool on 2026-12-20. The Fujifilm maker notes hold every setting of a film recipe:
  - film simulation, dynamic range, highlight and shadow tone, colour (saturation), sharpness, noise reduction and clarity
  - grain effect, colour chrome effect and colour chrome FX blue
  - white balance and its red and blue shift
  - The recipe's name is not stored anywhere in the file. The ten samples from 2026-12-20 all use the owner's recipe "LECIA X": Classic Chrome, highlight −1, shadow 0, colour +4, colour chrome effect and FX blue Strong, and white balance Auto with a red and blue shift.
  - exiftool shows the white balance shift as Red +20, Blue −40. The camera shows the same shift as R+1, B−2, so Cerno divides the stored values by 20.
  - D-Range Priority was read from one test shot (DSCF2446) on 2026-12-21. With it on, the maker notes hold `DRangePriority` (Fixed) and `DRangePriorityAuto` (Strong), and they leave out the dynamic range setting. Highlight and shadow tone both read 0.
  - Smooth Skin is the unnamed tag 0x104A, which exiftool doesn't decode. It reads 0 for Off, 32 for Weak (DSCF2446 and DSCF2453) and 64 for Strong (DSCF2460).
- **Focus point:** read with exiftool on 2026-12-21 from all thirteen samples (D-98).
  - The Fujifilm maker notes hold `FocusPixel`, the focus point as x and y in pixels.
  - In the RAF the point is measured on the 4416 × 2944 preview. In the camera JPEG it is measured on the full 7728 × 5152 image. DSCF2453 reads 1899 1778 in the RAF and 3324 3113 in the JPEG.
  - Eleven samples have the point at the centre, every portrait among them.
  - The point is measured on the image as it's stored, before the orientation tag turns it. A portrait's JPEG is stored 7728 px wide and 5152 px high, and its centre point reads 3863 2575 (read again on 2026-12-22). No sample is a portrait with the point off centre, so this hasn't been checked against one.
  - An editor can resize a JPEG and leave the maker notes as they were. ImageMagick does, and it writes the new size into the EXIF (checked on a copy of 2026-12-20_0003 on 2026-12-22). Nothing in the EXIF then shows that the point no longer fits, so Cerno puts it in the wrong place.
- **Bursts and brackets:** read with exiftool on 2026-12-21 (D-99).
  - `SequenceNumber` reads 0 on a single shot. Through an auto bracket (`AutoBracketing` On) it counts 1, 2, 3. 2026-12-20_0022 and 0024 read 1 and 3, taken 0.44 s apart.
  - `ImageCount` goes up by one with each photo, through a bracket too. 0022 and 0024 read 1215 and 1217 (read on 2026-12-22).
  - 2026-12-20_0032 and 0034 also read 1 and 3. 2026-12-20_0037 and DSCF2446 read 1, and the sample set lacks the rest of their brackets (read again on 2026-12-22).
  - `DriveMode` reads Single on every sample, bracketed ones too.
  - None of the samples comes from continuous shooting. Testing D-99 on a burst needs such a sample.
- **Export sizes:** three camera JPEGs (15.6, 25.5 and 26.1 MB) were resized with Pillow (Lanczos) and saved again on 2026-12-20. The results:
  - Full size at quality 85: 2.7–9.1 MB.
  - 6000 px long edge (24 MP) at quality 90: 2.9–8.6 MB.
  - 3840 px at quality 90: 1.4–4.2 MB.
  - 2048 px at quality 85: 0.4–1.0 MB.
  - 1080 px at quality 85: 0.1–0.3 MB.
- **Cache entry sizes:** four camera JPEGs were resized with Pillow on 2026-12-20.
  - A 256 px thumbnail at quality 80 is 9–14 KB.
  - A 512 px thumbnail at quality 80 is 24–53 KB.
  - A 2560 px preview at quality 85 is 0.3–1.5 MB. Previews for a 3,000-photo shoot would take about 0.8–4.4 GB.
