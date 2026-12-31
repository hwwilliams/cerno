# Cerno: Test plan

How Cerno is checked: the sample files, the automated tests, the speed targets, and the checks done by hand on each platform. The stories are the GitHub issues in the [First build milestone](https://github.com/hwwilliams/cerno/milestone/1). Each one lists its own "Done when" checks, and this page covers what they share.

## Sample files

- `test-photos/` holds the owner's real shoots, and git ignores it (D-20). Tests read these files and never change them. They find the folder through `CERNO_SAMPLES`, or `test-photos/` at the repo root when it isn't set. So a worktree without the samples can point at another copy, by its full path. A test that writes, moves or deletes files works on a copy in a temp folder.
- The set today is thirteen RAF+JPG photos from an X100VI, landscape and portrait. DSCF2446 has D-Range Priority on and Smooth Skin Weak. DSCF2453 has Smooth Skin Weak, and DSCF2460 has Smooth Skin Strong. [Findings](product.md#findings-from-the-sample-files-x100vi) describes them.
- Some cases need files the set doesn't have. Tests make them in a temp folder:
  - **RAF only and JPG only:** copy one file of a pair.
  - **A 3,000-photo shoot:** write 3,000 RAF+JPG pairs over a few subfolders, on the drive being measured. `/tmp` is often held in memory, so it gives no disk reads to time. `target/` works. Each file holds the first 128 KB of a sample, which is all a scan reads. Use separate files rather than links. With links, every read after the first would come from memory.
    - `cargo run --release -p cerno-core --example scan_speed -- <folder>` times a scan of it.
    - To time a scan with an empty cache, first drop the shoot's files from memory. Python's `os.posix_fadvise` with `POSIX_FADV_DONTNEED` on each file does this without root. The folder listings stay in memory.
  - **Mixed-case extensions:** rename copies to `.RAF` and `.JPG`.
- `cargo run --release -p cerno-core --example thumb_speed -- test-photos <output folder>` times the thumbnails of the sample set, from each JPEG's preview and from each RAF's preview. It saves them in the output folder, to check by eye.
- `cargo run --release -p cerno-core --example develop_speed -- test-photos <output folder>` times developing the raws of the sample set at full size, without sharpening and with it. It saves both in the output folder, to compare with the camera JPEGs at 100%.
- `cargo test --release -p cerno-core --test develop_quality -- --ignored --nocapture` develops the raw of each of the thirteen sample pairs and compares it with its camera JPEG. Pairs added to the set later are left out, since the limits were worked out on these. It uses the two measures that tuned the tone curve (D-106) and the sharpening (D-108), as [Findings](product.md#findings-from-the-sample-files-x100vi) describes them. It prints each photo's numbers, so a failure shows which photo moved. It fails when the brightness sum rises more than 5% above 575, or when the median detail falls below 95%. Run it before taking a rawler update, and after a change to the develop code. It develops one raw at a time, since each takes up to 1.2 GB.
- `cargo test --release -p cerno-app --test open_speed -- --ignored --nocapture` times opening a folder of 3,000 photos made from the sample set. It gives the time to the first screen of thumbnails and to the last photo's shot details, with the cache empty and filled. It writes 800 MB under `target/` and deletes it at the end. The run with the files on the disk needs Linux.
- `cargo test --release -p cerno-app --test step_speed -- --ignored --nocapture` times stepping through 3,000 photos linked to the sample set, at fit and at 100%, with clipped highlights off and on. It also gives the most memory the pictures took. It takes about three minutes.
- `cargo test --release -p cerno-app --test copy_speed -- --ignored --nocapture` times each frame while 3,000 RAF+JPG photos are copied into the open folder, in the strip and in the grid. The photos are the starts of the sample set's files, written under `target/`. Each RAF goes up to the end of its preview, and each JPEG has its first 128 KB. That is all Cerno reads to show them there, and it's about 12 GB for each of the two parts instead of 180 GB.
- `cargo test --release -p cerno-app --test export_speed -- --ignored --nocapture` times each frame while the window steps through 3,000 photos and marks some of them, as all 3,000 export behind it. It measures 20 seconds, then presses Stop. The photos link to the sample set, and the links and the exported files are made in `target/`.
- `cargo test --release -p cerno-app --test dialog_speed -- --ignored --nocapture` times each dialog, from the key press or the click that opens it until it shows in full, with 3,000 photos open and half of them marked. It takes about half a minute. What's new isn't timed, because it opens only after an update.
- `MALLOC_MMAP_THRESHOLD_=131072 MALLOC_TRIM_THRESHOLD_=131072 nice cargo test --release -p cerno-app --test soak -- --ignored --nocapture` drives the window for an hour to find leaks (#234). It runs on Linux only, because it counts the open files and the watched folders in `/proc`.
  - The photos are links to the sample set in two folders under `target/`. Some subfolders hold RAF+JPG pairs, one holds JPEGs alone and one holds RAFs alone, so that 100% develops raws.
  - Each round visits both folders in turn. In each one it steps through photos at fit and at 100%. Then it marks photos, changes the filter, opens and closes each dialog, and undoes the marks.
  - The sidecars, the cache and the log go in folders under `target/`. The test has no settings file and no trash, and it never checks for updates.
  - After a round, once a minute in an hour, the test records the memory in use, the texture memory, the open files and the watched folders. It writes them to a CSV file in `target/soak/` to chart. The memory in use counts what is in swap too, since other programs can push some of it there. No GPU draws the pictures, so the texture memory is counted from egui's list of textures. It swings with the photos a round ends on, so each minute's number is the average over all of its rounds. The window idles for a second before each reading, so that a picture still loading gives way first.
  - The two `MALLOC_` settings make the system's allocator give freed memory back, and the test won't run without them. By default the allocator keeps freed memory for later. In a two-minute run on 2026-12-24, that raised the memory in use from about 53 MB to about 400 MB. The amount it keeps changes over an hour, which can look like a leak. A user's Cerno runs without these settings, so it takes more memory than the test records.
  - The test fails when any of the four keeps growing. For an hour, that means the average of minutes 50 to 60 is more than 10% above the average of minutes 10 to 20.
  - `CERNO_SOAK_MINUTES` sets a shorter run, and the two averages then cover the same sixths of it. A run of a few minutes can fail on texture memory by chance, because each average then covers only a few rounds. Developing raws at full size takes up to 1.2 GB at a time, so the run needs that much memory to spare.
- Still to collect:
  - A photo with GPS, to test removing it at export.
  - A RAF+JPG pair shot in Adobe RGB, to check that its export looks the same in another app as the camera JPEG (D-51).
  - A portrait photo with the focus point off centre, to check where its square goes (D-98).
  - A burst from continuous shooting, to check that its frames form one group and that `ImageCount` goes up by one with each (D-99). If it goes up by more, Cerno leaves the first frame out of the group.
  - HEIFs from the X100VI: one alone, one with its RAF, and one of a portrait photo (D-196). They also show whether the focus point, the film recipe and the burst numbers can be read from a HEIF.
  - A HEIC photo and a Display P3 JPEG from an iPhone, to check their colors (D-194, D-198).
  - A DNG edited in Lightroom Classic, to check that it keeps its edits there after Cerno marks it (D-201).
  - A JPEG, a TIFF, a PNG, a WebP and a DNG cropped in Lightroom without a tilt, each with its metadata saved to the file and with its export. Also a JPEG with a tilted crop, and its export. They show how to tell a crop that still has to be applied from one that already was (D-202).
  - Raw files from other cameras and DNG files, from the public-domain files on [raw.pixls.us](https://raw.pixls.us) (D-200, D-201).
  - Sidecars written by Adobe Bridge, digiKam and darktable, to test that Cerno keeps their fields.

## Automated tests

Every pull request passes `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test` before it merges. The Checks workflow (`.github/workflows/checks.yml`) runs all three on Linux on each push to a pull request and to `main`. It also runs clippy on the code that only the Mac app has.

The Mac workflow (`.github/workflows/mac.yml`) runs the tests on a Mac after a merge to `main`. A pull request gets that run while it has the `mac` label, and the Actions tab can start it by hand. The run goes to one of GitHub's Macs, or to the maintainer's MacBook when the repo variable `MAC_RUNNER` is set (D-166). Add the label when a change:

- touches code that only one system builds;
- moves, trashes, watches or writes files;
- adds or updates a dependency.

A pull request with the label has to pass on a Mac before it merges. Never take the label off the pull request that merges next to get past a wait.

In a stack of pull requests, only two carry the label at a time. One is the bottom pull request, which merges next. The other is the top one, because its branch holds the code of every pull request below it. GitHub has few Macs, and the MacBook runs one job at a time. A restack starts a Mac run on every pull request with the label, so a label on each one leaves them all waiting in one queue. A middle pull request that needs the label gets it when it becomes the bottom one, and then it has to pass on a Mac before it merges.

The Audit workflow checks where each dependency comes from and whether it has a known problem. [The dependency check](#the-dependency-check) describes it.

Branch protection on `main` holds these rules (#26, #122). They apply to the repo's admins too.

- Every change reaches `main` through a pull request. The pull request needs no approval, because GitHub doesn't let authors approve their own pull requests. Cerno has one maintainer, so no one else could approve them.
- A pull request merges only when `check (ubuntu-22.04)` and `check (macos)` have passed. A Mac check skipped for want of the label counts as passed.
- Every review conversation on the pull request has to be resolved before it merges.
- The Audit check isn't required. It runs on a pull request only when the dependencies change, so GitHub would wait for it forever on every other pull request.
- The Benchmarks check isn't required either, since its result is information only (D-168).
- The Mutation tests check isn't required either, since its result is information only too (D-170).
- GitHub refuses a force push to `main`. It also refuses to delete `main`.

GitHub checks every pull request in a stack against these rules, as if each one targeted `main`. So when a stack merges, the chosen pull request and every one below it have to pass them.

Unit tests sit next to their code. They cover:

- **Pairing:** each photo kind, mixed-case extensions, and other files in the folder (#1).
- **Folder scan:** the recursive view, folder counts, and sorting by capture time with the file name breaking ties (#2). The background scan sends folders before times, and stops when cancelled.
- **Sidecars:** a mark written and read back, fields from other apps kept, and the rule for deleting an empty sidecar (#3, D-42). A mark, a turn, a crop and a border in one sidecar are each cleared in every order, and the others stay (#314, #318). A border that can't be read counts as none, and it stays byte for byte until a border is saved or removed (#318). A sidecar shaped like Lightroom's gets a new crop and keeps its other settings, and a tilted crop stays as it is.
- **Turns:** each turn written and read back, four turns that remove the field, and a mark and a turn that keep each other (#50, D-105). An ignored test has exiftool read the field and a crop's fields (#314), and needs it installed.
- **Cache:** the size limit, dropping the photos viewed longest ago, and rebuilding after the cache folder is deleted (#4). Emptying and moving it while thumbnails load (#60).
- **The last photo viewed:** each folder returns to it after another folder and after a restart, and to its first photo once the cache is emptied (#49).
- **Settings:** values read back after a restart, comments kept through a save, and a copy of a damaged file (#60). The saved film recipes are read back too, and one with a value that no camera has gives an error (#317). A photo's settings match only a recipe with all of them. These tests use temp folders, never the real settings or cache.
- **Developed raws:** sharpened only when Settings says so. A save that changes it develops the current photo's raw again, and pictures made from JPEGs stay (#54).
- **Shot details:** shutter, aperture, ISO, focal length, lens, film simulation and capture time, each from a RAF and from a JPEG (#8). A photo with no EXIF has no details and gives no error. Every photo in the folder has its details read, the current photo's and those near it first (#44). An ignored test compares every sample file with exiftool, which has to be installed. The shutter speed is written in each of the three ways, and saving another one in Settings changes it in every view at once (#346).
- **Film recipes:** each setting read from maker notes that the tests make, and no recipe from damaged ones or from another camera (#317). An ignored test compares the settings with exiftool's on every sample file. Another compares the toning of black and white photos that the test makes (#415). Two recipes that differ only in their toning each match only their own photos, and a border leaves the toning out. Recipes are saved from the current photo, renamed and removed in Settings. A window test saves one, and its name then shows on the photos with those settings and on no other.
- **The status bar's notes:** the subfolder, the place in a burst, a mark that no key is lit for and the warning about a duplicate name, in a wide window and in the smallest one (#346). Stepping moves none that shows for both photos. The photo's place shows in the smallest window with nine move targets.
- **Focus point:** the point read from a RAF and from a JPEG, turned with the photo, and left out when it isn't on the photo (#51). The square sits on it in every view, and Shift+Z centres on it, after a turn too (#50). F hides the square and leaves the shot details, and I does the opposite. The switch in Settings decides whether the square shows at the start, and saving a change to it acts at once (#311). The ignored test above compares the sample files' points too.
- **Bursts and brackets:** the groups that the numbers form, across folders, with any frame missing, with another burst right after and with numbers still unread (#44). The line and the place in both layouts, with a filter too. Edited copies, by their names and numbers, with the setting off and on (D-131). These use files that the tests make. An ignored test checks the groups in the sample set.
- **Orientation:** portrait photos and their previews come out upright (#4). A turn in the sidecar wins over the files' own orientation, for each photo kind, and a turned photo gets a new thumbnail (#50).
- **Marks:** each key's effect on the sidecar, undo, and a mark that can't be written (#10).
- **Selecting photos:** Ctrl/Cmd+click in both layouts, and what selects no photo: a plain click, Esc, another folder and another filter (#149). A photo that leaves the view leaves the selection, and one that gets or loses its JPEG stays. Window tests check the outlines, the count in the status bar and the room it takes from the mark keys.
- **Marking the selected photos:** each mark key in the strip and the grid, also from the status bar, changes the selected photos and leaves an unselected current photo as it was (#434). A mark in full view or in side by side changes one photo. One undo puts every sidecar back byte for byte, and keeps what another app changed since. When a sidecar can't be written, the others still are. The tests also cover a filter that hides the photos, a photo that another app takes away, a key or an undo pressed before the last writes are done, and closing the window during them. The mark keys read no sidecar on the window's thread once the marks are known, so hundreds of photos don't hold up the window.
- **GIFs:** the first frame of a still and an animated GIF, with see-through areas, a frame smaller or bigger than the picture, and interlaced lines (#360). A damaged GIF and one that claims a huge picture give an error. A GIF can't be marked, turned or exported, and it stays when a photo with its base name moves.
- **PNGs:** pictures in color, in gray and with a palette, with 1, 8 and 16 bits, with see-through areas and with color profiles (#368). One with an orientation shows upright, and an animated one shows its first frame. A damaged PNG and one that claims a huge picture give an error.
- **WebPs:** the same cases as for PNGs, except the different kinds of pixels (#368). Lossy ones are read too, and one whose picture isn't the size that the file says gives an error.
- **BMPs and ICOs:** a BMP with 1, 8, 16, 24 and 32 bits for each pixel, and one with see-through areas (#369). An ICO shows its biggest picture, whichever place it has, whatever size the ICO's list gives, and whether it's a PNG or a bitmap. The part that its mask hides is white, unless the picture has alpha of its own. A damaged file and one that claims a huge picture give an error.
- **SVGs:** a small one fills the view and has sharp edges at each size. A very large or very narrow one still gets a size that can be drawn. A picture inside it shows, and a linked file doesn't. Text shows even when its font isn't on the computer. One saved as Latin-1 or UTF-16 shows too. A damaged one gives an error, and so does one whose parts multiply without end (#368). The app's tests draw in the real helper (D-182), and check that an SVG that takes too long is stopped, and that closing Cerno doesn't wait for one. On Linux, they check the same for one that takes too much memory. There's no fuzz test, because the fuzzer would soon find files that take minutes to draw, which the helper is there to stop.
- **Every view-only file except an SVG:** a big one is read alone for its thumbnail, so a folder of them can't use up the memory (#368).
- **Going to unmarked photos:** U and Shift+U skip marked photos in both layouts and in full view, even ones whose marks haven't been read yet. They also skip photos that can't be marked (#46).
- **Filter by mark:** the photos each filter shows and its count, photos that stay in view after a new mark or an undo, and a mark that can't be written (#11).
- **The turn keys:** the picture and the thumbnail after a turn, after four turns and after a restart, a turn and a mark in the same moment, and a turn that can't be written (#50).
- **Changes by other apps:** photos, folders and sidecars that come, go or change while the folder is open, and a file that is still being written (#48).
- **Right-click menu:** its entries for each photo kind, and how a file's name is passed on (#47). Copy image is tested for each file of a pair, for a turned photo, for a file that can't be read and for several copies in a row (#378). Over the Apply marks plan, the menu's keys and clicks never change the plan or start it (#378). A photo that the system sends back, because Cerno is the default app, leaves the window as it is (D-176). The tests put a call of their own in place of the system's, so they never open another app or change the clipboard.
- **Apply:** the plan built from the marks, photos left out keeping their marks, and moves that never overwrite a file (#12). Moves are also tested with a file that can't follow the others, files changed since the plan, and two Cernos that move one photo at once. On Linux, they also cover a move to another disk and to one that fills up partway. The last one needs a system that lets the test mount a small disk, and is skipped elsewhere. These run on temp copies.
- **The Apply marks dialog:** opening it, leaving out a photo or a group, adding the marks in other folders, and applying (#12). Holding the keys that open it must not apply the plan. While a mark is read again, the dialog and Apply stay where they are, and the old mark is never applied (#307). Enter then leaves the plan open with the same photos left out, and Back and Esc close it (#358). It also does so while the marks are read for the first time. Ticking the marks in other folders moves neither the dialog nor its buttons, also in the smallest window (#365). These use a trash in a temp folder. An ignored test draws the dialog to `target/ui-shots`.
- **How dialogs open:** a dialog fades in within 0.1 seconds, and takes a key or a click before the fade is over (#348).
- **Tab in what scrolls:** Tab and Shift+Tab go all the way around the Export dialog, each section of Settings with nine move targets and nine film recipes, the Apply marks plan and a long folder tree. In the smallest window, each control that gets the focus is in view (#363, #373). The mouse wheel and a click don't scroll to the focus.
- **The keyboard on the button that leaves a dialog:** a left or right click elsewhere in the Apply marks, Export, Clear marks and Update dialogs leaves it there, and Enter then closes the dialog without acting (#388). In the Apply marks plan, it also stays while a mark is read again, and comes back once a photo's menu closes.
- **The Export dialog:** the photos and the size it starts with, Enter and Cancel, a click outside, and the problems that keep Export off. The summary counts the cropped photos and those with a tilted crop (#314). No choice and no problem moves its buttons or its edges, in a large window and in the smallest one (#347).
- **Borders in the Export dialog.** The dimensions and megapixels follow the Add borders checkbox and changes to the first photo's saved border. The checkbox takes focus after Apply crops and leaves the buttons in place when ticked. The summary follows the two checkboxes when it counts crops, borders and sidecars that can't be read (#318).
- **Trash:** a photo in the trash with the note that says where it was, two files with one name, and a file that can't go back (#12). These use a trash in a temp folder, never the user's own. An ignored test has KDE's trash tool restore the files, and needs that tool installed.
- **Saved crops:** the outline over the picture in each view, for a photo stored upright and one stored on its side, and the badge under the thumbnail (#314). I hides the outline with the shot details. A tilted crop has neither. Apply marks takes a crop along with the sidecar.
- **Saved borders.** Cerno reads and forgets the border with the sidecar. The badge sits under the thumbnail in the strip and grid, after the crop badge when both show. The hover text and the thumbnail's accessible label say which edits the photo has (#318).
- **Crop mode:** a free crop and each ratio made, saved, changed and removed, with the mouse and with the keys (#315). Cancel and Esc leave the sidecar the same byte for byte. A ratio on a photo stored on its side is upright. In each view, no label and no button covers the photo, also in the smallest window. A crop keeps the mark, the turn and another app's fields in the sidecar. A photo that can't be cropped gets a message, and a tilted crop stays as it is. Crop mode ends when another photo comes up. A mark or a crop that's read late never replaces a newer one, and an export waits until a new crop is written.
- **Border mode:** a border made, changed, saved and removed, with the mouse and with the keys (#319). The picture has the same colours as the exported file, for each layout and shape, also with a crop and on a turned photo. Cancel and Esc leave the sidecar the same byte for byte. Saving with photos selected gives each one the border, with its own shot details as text. In each view, nothing covers the photo, also in the smallest window and with the colour picker open. A border keeps the mark, the crop and another app's fields in the sidecar. A photo that can't have a border gets a message. The last border saved is there after a restart.
- **Export:** the file each photo kind starts from, the size, a turn and a crop in the sidecar, a crop with the fields Adobe writes on a turned and a mirrored photo, and conversion to sRGB from Adobe RGB or a built-in profile (#146). A size limit lowers the quality until the file fits, and the file is never bigger. An export never writes over the photo's own files, also through a link or another name for one. It never takes a name the next scan would give the photo, and a full disk leaves no file behind. The conversion is tested on made-up files, since no sample is shot in Adobe RGB. Ignored tests export the sample set, check portraits and turned photos are upright, and compare a cropped export with the same part of a whole one. They also check that the photo's own files stay the same byte for byte.
- **Borders:** each layout's text is where the mockup has it, on a landscape, a portrait and a cropped photo (#318). Long names stay inside the border on photos of any width, and no text is on another. Exports of made-up photos with a border in the sidecar have the long side asked for, and their text is the same part of the photo at two sizes. A border counts toward a file size limit, and a photo with a damaged border is exported without one.
- **Exported metadata:** made-up files test what each choice removes, and the default choices (#147). They also cover the rebuilt maker notes, a block that won't read, the corrected size and orientation, and the artist and copyright. Ignored tests give copies of the samples a GPS location, since none has one. They export each source and check the files with exiftool for any location or serial number. They also check that each choice removes only its own tags, that the film simulation still reads, and that exiftool and exiv2 both show the artist and copyright.
- **Clear marks:** the count in the dialog with a filter on and with other folders added, and clear then undo leaving every sidecar byte for byte (#13). That covers a sidecar Cerno deleted (D-42), one another app wrote (D-85), one with a turn, one reached through a link and one another app renamed. A clearing that partly fails gives one message, and its undo can be tried again. While a mark is read again, the dialog and its buttons stay where they are. The mark that was read is the one cleared, and undo brings that one back (#358). Enter leaves the dialog open while marks are read (#365).

- **One Cerno for each user:** a second start hands over its folder or photo, or brings the window to the front, `--new-window` and a missing `$XDG_RUNTIME_DIR` start a window of their own, and a socket left without its lock is replaced (D-140). The socket refuses a folder that others can open, a path that's too long, has a NUL or names no folder or file, and a sender that stalls. A flood of requests leaves the last one. The window opens a folder that arrives once marks are applied, an export ends, or a dialog with unsaved changes closes (D-142). It closes the update dialog, unless an update is downloading or going in place. Each test has a runtime folder of its own in a temp folder, and only `main` reads `$XDG_RUNTIME_DIR`, so a test never reaches a Cerno that's open on the desktop.
- **Starting with no folder:** a save keeps no folder and removes one that was saved before (D-77). The button in the middle opens a folder with the mouse, Enter and Space. The line about drops is left out on Wayland (D-161). After a restart, the tree starts at the top, and the strip and the grid start at the current photo (#308). These tests keep egui's storage in memory, so they never touch the user's own.
- **Starting on the last folder:** with the switch in Settings on, a start opens the folder saved last, and a folder given or sent by the Dock comes first (D-77). One that's gone or can't be read shows the window with no folder and stays saved. Turning the switch off removes it, and a settings file that can't be read doesn't. The tree is back where it was left only when the same folder opens, also when only some of its folders are listed at first (#308).
- **Drops on the window:** the first of several dropped folders opens, and the window doesn't ask to come to the front. A dropped photo, or one the Mac sends, opens its folder at that photo. A drop waits for a dialog with changes to close, and a hint names the folder while something is dragged over the window (D-161).
- **Opening photos from the system:** a start on a photo opens its folder at that photo in the browser view, also when Settings says to open the last folder (D-176). A link to a photo opens the folder that holds the link. The Release workflow checks the rest, on each system that has a package and on a Mac. There, Cerno is in the system's list of apps for a JPEG, a RAF and a folder. Photos opened the way a file manager opens them come up in Cerno, both with Cerno closed and with it open. Their names hold a space, a `#`, a `%` and an accent. The Mac test also checks that no default app changed, which naming the RAF type itself in `Info.plist` would do. The Linux test makes Cerno the default app and checks that Cerno leaves the list when the package is removed.
- **Crash reports:** a panic on the test's thread and on another thread each write a report with the message, the place, the thread, a backtrace and the version (#182). A home folder named in the panic message shows as `~`. The ten newest reports stay, and the last 200 lines of the log end each one. A marker that a running Cerno holds is never read as a crash, and one left by a process that ended gives the right warning. Tests that set off a panic run in a child copy of the test binary, so the panic hook never reaches the other tests. They write to temp folders, never the real state or log folders. The panics set off on purpose exist only in test builds, never in a release. Window tests check the warning and its Show in folder button.

- **The notes of a release:** the script that the Release workflow runs gives a version's changes and then the install steps. It refuses a version with no heading, two headings or no change (D-172).
- **What changed in each version:** an update past two releases lists the changes of both, against a server on the test's own computer (D-173). A draft, a pre-release and a version that isn't offered are left out. When the list of releases can't be read, the update is still offered. Long changes are cut, and odd Markdown and control characters show as plain text or not at all. In the dialog, a long list scrolls and the buttons stay in view.
- **After an update:** the message shows at the first start of a newer version alone (D-174). A first install, a downgrade, a second window, and a file that holds something else or can't be written show none. What's new lists the running version's changes and no others. The tests keep the file in temp folders, and only `main` names the real one.
- **Kills partway through a write:** each write that Cerno makes whole or not at all is killed thousands of times in the middle (#232). The [kill tests](#kill-tests) describe how.

Tests that read the sample photos are marked `#[ignore]`, since git doesn't hold those files. `cargo test -- --ignored` runs them on a machine that has the samples. The long kill tests are marked `#[ignore]` too, and they run only when `CERNO_KILLS` is set.

### Kill tests

The kill tests stop Cerno partway through a write, as `kill -9` does (#232). They live in `crates/cerno-core/src/kills.rs` and the folder beside it. Each write runs in a child copy of the test binary, which the crash report tests start too. The test kills that child with SIGKILL after a random delay, by its own process ID. Then it checks the files. A run without a kill records every state that each file passes through, so after a kill each file has to hold one of those states. A sidecar, `settings.toml` or exported JPEG left half-written under its own name fails the test, and so does a photo's file that has gone. In the Apply tests, each photo's files also have to be in its folder, its move target or the trash. Then the next scan has to open the folder, and the next write has to work.

The tests cover these writes:

- a sidecar with a mark and a turn;
- a settings save over a damaged `settings.toml`;
- Clear marks and its undo;
- Apply with moves and the trash, on one disk and to another, after which Apply runs again and must lose no file either;
- an export from a camera JPEG, and one from the preview in a RAF;
- the log, the marker and a crash report, after which the next start has to read them.

The log, the marker and the crash report hold the time and the process ID. So their test checks only that the next start reads them, without comparing states.

For "another disk", the test uses a folder in `/dev/shm`, which the system holds in memory. It needs no root. The test is skipped when no folder can be made in `/dev/shm` on another disk than the temp folders, as on a Mac.

`cargo test` runs six kills of each write in temp folders. The ignored `many_killed_*` tests run as many as `CERNO_KILLS` says, with their temp folders under `target/kills`, since `/tmp` may be held in memory. Run them one write at a time, such as:

```
CERNO_KILLS=10000 nice cargo test -p cerno-core --lib kills::apply::many_killed_applies -- --exact --ignored --nocapture
```

Each test prints its seed and its window, which `CERNO_KILL_SEED` and `CERNO_KILL_WINDOW` take to run the same delays again. It also prints how many kills came during the writes, and counts what the kills left. A failed kill keeps its files under `target/kills`, and those on the other disk in `/dev/shm`, and prints where they are.

A kill can leave these behind. None of them loses a photo or stops the next scan:

- **A hidden temp file:** a write puts its contents in a hidden file in the same folder before the file gets its name (D-73).
- **A file in a hidden folder:** a file Cerno deletes first goes into a hidden folder, where it's checked before it goes.
- **A pair split between two folders, or a file in both:** a move to another folder takes one file at a time. A move to another disk copies each file before it deletes the original. The next Apply refuses to move that photo, since the target already has some of its files.
- **A sidecar without its photo:** the old sidecar goes last, so its mark stays with whatever files are left. The new one comes first, so a moved file never arrives without its turn. While that new sidecar is in the move target alone, the next Apply refuses to move the photo there.
- **A note in the trash without its file:** the note is written before the file goes to the trash, and it may also be cut short. The next file with that name gets a number in the trash.
- **A cut-off copy of a damaged `settings.toml`:** the damaged file stays as it was, and the next save makes a whole copy beside it.
- **A cut-off line at the end of the log:** the next start's first line follows it on the same line.
- **A cut-off crash report, or one without the end of the log:** the report is written in place, and the end of the log is added to it afterward.
- **A half-made marker:** the next start deletes it once it's a minute old.

A power cut can also lose what the system hasn't written to the disk yet. A kill can't, so these tests don't check that Cerno syncs its files, and review checks the sync calls instead.

### Testing the window

- **Window tests:** `crates/cerno-app/tests/window.rs` drives the window with egui_kittest, and `side_by_side.rs` beside it does the same for side by side. It needs no display. The tests click folders and photos by their labels and check what the list and the bars show.
- **One graphics device for each test binary:** every test in `cerno-app` starts its harness with `one_device::builder` (`crates/cerno-app/tests/one_device/mod.rs`), and clippy refuses the harness's own ways to start (#402). On Linux, the tests that draw then share one device, and they can run side by side. When each test had a device of its own, the test binary sometimes ended with a segmentation fault. The Vulkan loader keeps a list of the devices, and it freed parts of the list while a test on another thread was looking through it. On a Mac, each test that draws has its own device, because drawing doesn't go through that loader there.
- **One way to wait:** a test in `cerno-app` that waits for work in the background uses `waits::until` or, without a window, `waits::until_true` (`crates/cerno-app/tests/waits/mod.rs`, #476). Both try again until what the test waits for is there, and give up after two minutes, so a busy computer has time enough. The failure then says what never came, and `waits::until` adds what the window shows. A test that draws a set number of frames and then expects work from the background to be done can fail on a slow computer, or pass without checking anything (#411).
- **A picture of the window:** `cargo test -p cerno-app --test window -- --ignored` renders it to `target/ui-shots/window.png`.
- **The real program on a virtual screen:** Xvfb gives a screen that no one sees, and xdotool clicks and types on it. Neither touches the desktop.
  - Start the screen with `Xvfb :99 -screen 0 1400x900x24 &`.
  - Run `env -u WAYLAND_DISPLAY DISPLAY=:99 target/release/cerno <folder>`. Without `WAYLAND_DISPLAY`, Cerno draws through X11.
  - Click with `DISPLAY=:99 xdotool mousemove <x> <y> click 1`, and take a picture with `DISPLAY=:99 import -window root shot.png`.
  - Drawing is done in software there, so it shows how the window behaves, not how fast it is.

### Pictures of the window

The window tests check labels, so a panel that moves or a color that changes still passes them. `crates/cerno-app/tests/pictures.rs` catches those changes, because it compares the window with saved pictures in `crates/cerno-app/tests/snapshots/` (#236). It has a picture of each of these:

- the window with no folder open;
- the strip and the grid;
- two photos side by side, in the strip and in full view;
- full view with clipped highlights on, and full view zoomed in;
- crop mode on a photo with a saved crop;
- border mode with the colour picker open;
- the Apply marks dialog, the export dialog and Settings;
- the crash warning.

Every picture has to come out the same on each run and on each computer:

- The photos are made in code by `cerno-test-files`, so no picture holds anything from the sample photos (D-20).
- The top bar shows the path of the open folder. So each test opens its shoot by a relative path, from a folder in cargo's temp folder for tests, and no picture names a temp folder or a user. The folder that holds the shoot counts as the home folder in these tests, so the path shows as `~/shoot`.
- The window is 800 × 520 at a scale of 1. This keeps each picture at 130 KB or less, which matters because the pictures stay in git.
- A test takes its picture once every thumbnail and the current photo show, and the marks and shot details are read. A dialog also has to stay in one place for 20 frames, because it moves while its content changes. So no picture depends on how fast the computer is.

Some of the saved pictures come from a computer that draws on an NVIDIA card, and the others from one that draws in software through Mesa, as GitHub's Linux runner does. The Mac draws through Metal. The tests compare all three with the same pictures, and allow the same difference on each (D-169).

When a test fails, it leaves `<name>.new.png` and `<name>.diff.png` beside the saved picture, and git ignores both. On GitHub, the Checks and Mac workflows then keep the folder for seven days. It's on the run's page as `pictures-linux-<attempt>` or `pictures-macos-<attempt>`.

After a change that's meant to change the window, update the pictures:

```
UPDATE_SNAPSHOTS=1 cargo test -p cerno-app --test pictures
```

This rewrites each picture that fails, and leaves the old one beside it as `<name>.old.png`. Look at each new picture before committing it. It should show no path outside the shoot, no user name and no date that changes. Then commit the pictures with the change.

### Property tests

A property test makes many cases from a few rules, and checks what has to hold in every one of them (#231). The unit tests cover the cases someone thought of, so the property tests look for the rare ones. They use proptest, which runs in `cargo test` on stable Rust. A case that writes files makes only a few small ones, in a temp folder of its own, so the test stays quick while the disk is busy.

- **Apply:** each case makes a shoot of RAF, JPEG, GIF, PNG, WebP, SVG, BMP, ICO and sidecar files in a folder and its subfolder. The names differ in letter case and in extension, and some files are duplicates (D-72). Some photos have marks, and some are left out of the plan. The target folders may hold files already. One target is written two ways, one holds photos, and one is in a home folder of the test's own. The test applies the marks as the window does, with a trash in a temp folder. Afterward, each file is in exactly one place, and no file was written over. Each sidecar is beside its photo's files, and another app's sidecar is as it was before the mark. A photo in the plan stays only when a file in its target folder is in the way. Every folder of a case is on one disk, so the unit tests cover the moves to another disk.
- **Export names:** each case makes a shoot like the one in the Apply test, with files already in the output folders. It picks a name pattern from `{name}`, `{n}`, `{preset}`, `{date}` and some text, and an output folder. The folder may be each photo's own, the export folder, a folder of photos, a link to one, or a full path. It also picks Add a number, Skip or Replace, and whether Settings number repeated names. The test fills in the names as the dialog does, then exports every photo. Afterward, every photo's own files are the same byte for byte. No exported file has the base name of a photo in view in that photo's folder, in any letter case. So the next scan gives each photo the files it had. The photos in the export folder are out of view (D-31), so Replace may take their place. Only Replace takes the place of a file that was there.
- **Pairing:** each case is a list of file names in a folder and its subfolder, without files on disk. A base name may have RAFs, JPEGs, GIFs, PNGs, WebPs, SVGs, BMPs, ICOs and sidecars, with each extension spelled in more than one letter case, such as `raf` and `RAF`. Some base names differ only in letter case. Hidden files and other kinds are mixed in (D-73). The photos that come out are those the pairing decisions give, in the order of their folders and base names (D-01, D-70 to D-72, D-180). The test also checks the order of one base name's photos, and which of `a.xmp` and `a.XMP` is the sidecar. The test checks which file is each photo's RAF, JPEG, view-only file and sidecar. That holds when the files come in another order with extensions in any letter case, which can change which of two JPEGs pairs.
- **Bursts:** each case is a folder of photos as a camera takes them, in bursts and single shots, with or without its image count. Some frames are deleted. Some get an edited copy after them, with or without its number (D-131). Others get a photo renamed from another burst, with the frame's number or another, or one with the frame's name and a digit after it. Some have a duplicate. Once every photo is read, the bursts are those the rules in [Bursts and brackets](ui.md#bursts-and-brackets) give (D-99). With some photos still unread, a run known to be a burst is one of those, and every one of those is inside one run. A burst is known once its photos and the photos on either side are read. When the photo before it may be an edited copy, the frame before that has to be read too. The test makes no copy that sorts after another frame's name, and no image count that starts over. The runs stay the same when the files come in another order with extensions in any letter case.
- **Marks:** each case opens a folder of up to five JPEGs, some with sidecars already. A sidecar may be Cerno's with a mark, or another app's with a rating, where -1 shows as a delete mark (D-87). Settings may go to the next photo after a mark (D-18). The case then takes steps in the window: X, 1, 2 and 0, undo, turns, filters and clicks. Some clicks hold Ctrl or Cmd and select photos, and full view opens and closes, so a key marks the selected photos or only the one shown (D-190). It also opens the Clear marks dialog and presses Enter. After each step, the marks, the photos shown, the current photo and the selected photos are those of a small model written from D-28, D-30, D-127, D-132, D-190, D-191 and [Marking](ui.md#marking). When undo takes back a Clear all or a mark of the selected photos, each sidecar it changed is as it was, byte for byte (D-132, D-190). The docs don't say what a turn since does to those bytes, so the test leaves out a photo turned since. At the end, each sidecar holds the photo's mark and turn in the fields that [XMP sidecars](xmp.md#what-it-holds) gives, and no field of another mark. Another app's rating is kept under a delete mark and comes back when the mark is cleared (D-84). A sidecar that Cerno made is gone once it holds nothing (D-88). The model also covers which photos stay in or out of view while a filter is on, and which photo is current after a filter that showed none ([Show](ui.md#show-filter)).

Each test tries a set number of cases, so that together they add less than 30 seconds to `cargo test` on GitHub. Apply tries 256 cases, export names and marks try 128 each, and pairing and bursts try 1,024 each. On 2026-12-23, these counts made the library tests of `cerno-app` take 26 s on GitHub's Ubuntu runner, up from 19 s before the property tests. Those of `cerno-core` took 14 s, up from 11 s. Each figure is from one run of the Checks workflow. `PROPTEST_CASES` gives every test another number, for a longer run on the desktop:

```
PROPTEST_CASES=20000 cargo test -p cerno-app props
PROPTEST_CASES=50000 cargo test -p cerno-core props
```

When a test fails, proptest shrinks the case to the smallest one that still fails. It saves that case's seed in the crate's `proptest-regressions/` folder. Those files are committed, so each later run tries the saved cases first. Each bug found gets a unit test with the smallest case too.

### Fuzz tests

The fuzz tests feed Cerno's file readers thousands of damaged and unusual files (#156). A test fails on a panic, on a hang, or when it uses too much memory. The tests live in `fuzz/`, a crate outside the workspace, because cargo-fuzz needs nightly Rust and Cerno builds on stable.

- **jpeg** and **raf** read the capture time, the shot details, the thumbnail and the picture from a damaged file. Each reads the file alone, then paired with an intact one.
- **gif**, **png**, **webp**, **bmp** and **ico** read the same from a damaged GIF, PNG, WebP, BMP or ICO (#360, #368, #369).
- **develop** develops the raw in a damaged RAF.
- **sidecar** reads a mark, a turn, a crop and a border from any text, then writes each of them into it. Each has to read back the same. roxmltree, a second XML reader, checks that every byte outside Cerno's fields stays as it was (D-85), and that valid XML stays valid.
- **settings** opens any text as `settings.toml`, saves it and opens it again. The settings it saved have to load back the same.
- **export** exports a damaged JPEG or RAF, alone and then paired with an intact file (#230). The first five bytes of the input pick whether the damaged file is a JPEG or a RAF, and whether a pair starts from its RAF. They pick the metadata to remove, the artist and copyright, the quality, a size limit, whether a developed raw is sharpened, and whether the photo has a crop or a border. They also pick the long side, which is at most 511 px so that the run doesn't spend its time developing big raws. Each exported file has to decode as a JPEG at the size Cerno gives. Then two EXIF readers read it: kamadak-exif, which Cerno uses, and rexif, which Cerno doesn't. Both have to find orientation 1 and the picture's width and height. Neither may find a tag that the choices remove, the names of faces, or a block of the photo's own, such as its FlashPix preview (D-12, D-136). The seeds carry a GPS location, serial numbers, an artist and copyright, and maker notes with face names and a serial number.

On 2026-12-24, the export test ran for an hour on the desktop under `nice` (#230). It tried 180,675 inputs, about 50 a second, with no crash and no hang. It used at most 651 MB, and no input took a second. An earlier version of the test ran for an hour before that, with the same result over 138,793 inputs. When the code that removes the GPS location was taken out on a throwaway branch, the test failed on its first seed. The review of the test found one bug in Cerno, which copied tags that EXIF doesn't define for the GPS IFD (D-136). The runs found none.

cargo-fuzz builds the tests with AddressSanitizer, which stops a test at any read or write outside a buffer. The sanitizer checks Cerno's Rust code and its dependencies, `unsafe` code included. It also checks the C code that the build compiles, which is libjpeg-turbo (D-66) and the SQLite that rusqlite bundles. The `fuzz/fuzz.sh` script builds that C code with clang and libFuzzer's coverage (#238). The fuzzer can then tell which of libjpeg-turbo's code an input reached, and it steers toward code that no input has reached yet. The sanitizer can't check libjpeg-turbo's SIMD assembly. This is why the script sets `JSIMD_FORCENONE=1`, which makes libjpeg-turbo run its C code in place of the assembly. The script changes only the fuzz build, so the normal and release builds still use the assembly.

On 2026-12-24, each fuzz test but **sidecar** ran for an hour on GitHub's runners with libjpeg-turbo built this way, and none of them failed (#238). The **jpeg** test tried 864,861 inputs, the **raf** test 1,221,939 and the **export** test 489,593. None of the three used more than 688 MB. The **sidecar** test failed after about 6.6 million inputs, because it counted the text of an XML comment as part of a rating. Cerno was right to leave the comment out, so the fix was in the test. To see whether the sanitizer catches a bad read, a throwaway copy of libjpeg-turbo's decoder read one byte past a buffer. The **jpeg** test failed on it after 20,011 inputs. The same copy built without the script went through 805,637 inputs, and the test never reached the bad read.

The tests start from small files that the `seeds` example makes, and none comes from the sample photos (D-20). Cerno catches rawler's panics on purpose, so those don't count. Any other panic fails the test, even one that Cerno catches.

To run one, install nightly Rust, clang and cargo-fuzz (`cargo install cargo-fuzz`). Then make the seeds and run the test through `fuzz/fuzz.sh`, which passes its arguments on to cargo-fuzz. Add the test's limits from the Fuzz workflow after `--`:

```
cargo run --manifest-path fuzz/Cargo.toml --example seeds
fuzz/fuzz.sh run sidecar -- -max_total_time=600
```

The Fuzz workflow (`.github/workflows/fuzz.yml`) holds each test's limits for memory, time and input size. It runs each test for five minutes once a week, and on each pull request that changes `fuzz/`, `cerno-core` or the version. A run started by hand takes its time in seconds, up to an hour. A failed run keeps the file that broke the test, to download from the run's page. On a computer, that file lands in `fuzz/artifacts/<test>/`, and `fuzz/fuzz.sh run <test> <file> -- <limits>` runs it again with the same limits. Each bug the fuzz tests find gets a unit test with the smallest file that shows it, so `cargo test` covers it from then on. For the sidecar test, the file that broke it also goes in `fuzz/found/sidecar/`, named for its issue, and in the `FOUND` list in `fuzz/src/sidecar.rs`. The `seeds` example then puts it in the corpus, so each run starts from the bugs found before.

### Mutation tests

cargo-mutants makes small changes to cerno-core's code and runs cerno-core's tests on each one (D-170). A change can flip a condition, swap an operator, delete a match arm, or make a function return a fixed value. A change that every test passes is missed, which means that no test checks what that line does. The settings are in `.cargo/mutants.toml`.

The Mutation tests workflow (`.github/workflows/mutants.yml`) runs on each pull request that changes `crates/cerno-core`, the settings, the summary script or the workflow. It changes only the lines that the pull request touched, which it finds by comparing the pull request's merge commit with its base. A pull request that changes no line cargo-mutants can change still gets a summary, which says so. The run's summary gives the number of changes the tests caught, missed and timed out on, and the number that didn't build. It then lists each missed change and each timeout, with its file and line. cargo-mutants also marks the missed lines with warnings in the pull request's list of changed files. GitHub shows at most ten warnings from one step, so the summary is the full list.

The result is information only. A missed change or a timeout doesn't fail the run. The run fails only when cerno-core's tests fail before any change is made, or when cargo-mutants itself fails. It stops after 100 minutes, and the summary then says that its lists may be short. cerno-app stays out for now, because its window tests draw the whole window.

`cargo test` skips the tests marked `#[ignore]`, so a change to code that only those tests reach would show as missed on every pull request. The settings skip such a change with an entry in `exclude_re`, which names the change and its function, and says which ignored test catches it. Each entry was found the same way. `cargo test` missed the change, and then the ignored tests caught it on the desktop, which has the sample photos and the tools those tests need. An entry covers one kind of change, so the function's other changes still run. A new change that only an ignored test catches gets an entry too.

The workflow runs on Linux, so code that only macOS or Windows builds isn't built there. A change to that code builds and passes every test, which shows as missed. Such a change can't have a test on Linux, so it needs none.

To run it on a branch, install the version of cargo-mutants that the workflow names. Then write the branch's changes to a file and pass it to cargo-mutants:

```
cargo install cargo-mutants --locked --version <the version in mutants.yml>
mkdir -p target
git diff origin/main... > target/branch.diff
cargo mutants --package cerno-core --in-diff target/branch.diff
```

`cargo mutants --package cerno-core --file sidecar.rs` changes one whole file instead. cargo-mutants copies the repository into the system's temp folder for each build, and each copy grows to about 2 GB with its build. On the desktop, `/tmp` is memory that every session shares, so set `TMPDIR` to a folder on disk. The tests' own temp folders still belong in `/tmp`, because the tests that sync files run far slower on disk. On 2026-12-24, cerno-core's tests took 5 s with their temp folders in `/tmp`, and 104 s with them on the desktop's disk. Two options to cargo give the tests `/tmp` back:

```
TMPDIR=~/.cache/mutants cargo mutants --package cerno-core --jobs 3 \
  '--cargo-arg=--config=env.TMPDIR.value="/tmp"' --cargo-arg=--config=env.TMPDIR.force=true
```

A change can also make a test write files without end. On 2026-12-24, one change left 8 GB in `/tmp` after its test was stopped. Look for large `.tmp` folders there during and after a long run, and delete the ones the run left.

cargo-mutants writes its results to `mutants.out/`, which git ignores:

- `missed.txt`, `timeout.txt`, `caught.txt` and `unviable.txt` list each change by file, line and what it changed.
- `diff/` holds each change as a patch. Its first line names the file, and `patch <that file> < <the patch>` puts the change in place to try it by hand. `patch -R` takes it out again.
- `log/` holds each change's build and test output.

A missed change needs a test that fails with it. A timed-out change is usually caught, because it made a loop endless. Still, a busy computer can time out on a change the tests would pass, so run the tests with the change by hand before counting it as caught. A change that didn't build counts for nothing.

### The dependency check

The Audit workflow (`.github/workflows/audit.yml`) runs cargo-deny with the settings in `deny.toml` (D-163). It checks the workspace's `Cargo.lock` and the fuzz crate's own `Cargo.lock`. It runs when a pull request or a push to `main` changes one of them or `deny.toml`. It also runs on Mondays at 06:00 UTC, because the RustSec list of advisories grows while the lock files stay the same. Most pull requests don't run it, so it isn't a required check.

The run fails on any of these:

- a crate with a known vulnerability;
- an unmaintained or unsound crate;
- a yanked version;
- a crate from a git repository, or from a registry other than crates.io;
- a lock file that is out of date;
- an entry in the crates.io index that can't be read, since the check then can't tell whether a version was yanked.

Each Monday, Dependabot opens pull requests that update the lock files, and this check runs on each of them (D-165).

A crate built in two versions gives a warning, and the run still passes. The Notices workflow checks the licences, as [Licence notices](#licence-notices) describes, so cargo-deny's own licence check isn't run.

When the run fails:

- **An advisory:** if a fixed version exists, update to it with `cargo update -p <crate>`. When none does, `cargo tree -i <crate>` shows what brings the crate in. A crate that egui, eframe, wgpu or rawler brings in has to wait for them. So add its advisory's ID to the `ignore` list in `deny.toml`, with the reason and a link to the advisory. A crate that Cerno itself chose gets an issue, and its entry links to that issue. Ask the owner before adding a vulnerability to the list.
- **A git dependency or another registry:** use the crate's release on crates.io.
- **An out-of-date lock file:** a change to cerno-core's dependencies changes the fuzz crate's `Cargo.lock` too. Run `cargo update -p cerno-core --manifest-path fuzz/Cargo.toml`, and commit `fuzz/Cargo.lock`.

cargo-deny warns about an `ignore` entry whose advisory isn't in the workspace's `Cargo.lock`. Remove the entry once neither lock file has its crate. The fuzz crate's run doesn't give that warning, so an entry for a crate that only the fuzz crate has needs a look by hand.

To run the check here, install the version that the Audit workflow names, and run the workflow's two commands from the repository's root. cargo-deny reads yanked versions from cargo's own copy of the crates.io index. So run `cargo update --dry-run` first, which brings that copy up to date without changing `Cargo.lock`:

```
cargo install cargo-deny --locked --version <the version in audit.yml>
cargo update --dry-run
cargo deny --locked check -D index-failure advisories bans sources
cargo deny --locked --manifest-path fuzz/Cargo.toml check -D index-failure -A advisory-not-detected advisories bans sources
```

## Speed targets

Cerno is built for a 3,000-photo shoot on a local SSD or NVMe drive (D-09). The targets below are checked on the desktop (Ryzen 7 9800X3D, 16 threads) with a release build.

| What | Target |
|---|---|
| Step to the next photo at a steady pace | The photo shows with no visible wait. |
| Open a 3,000-photo folder with an empty cache | The first screen of thumbnails within 1 s. Every thumbnail within 30 s. |
| Open the same folder again | The first screen of thumbnails within 0.5 s. |
| Scroll 3,000 thumbnails | Smooth, with no dropped frames at 60 Hz. |
| Copy 3,000 photos into the open folder with another app | The window stays responsive, and the photos join as they arrive. |
| Zoom to 100% on a RAF+JPG photo | The full camera JPEG within 0.2 s. |

The measured decode times behind these targets are under [Findings](product.md#findings-from-the-sample-files-x100vi). A change that touches one of these paths is [compared with `main`](#comparing-a-change-with-main), and its pull request records the result with the date.

### Comparing a change with main

`tools/speed.py` tells whether a change made Cerno slower (D-209). It works on any Linux computer with the sample photos, and a slow computer will do. It needs no desktop and no recorded numbers:

```
tools/speed.py scroll_speed export_speed
```

It builds the speed tests from the commit where the branch left `origin/main`, and then from the checkout with its uncommitted edits. Then it runs the two in turn, up to five times each, and prints both medians with the lowest and highest run. A test stops early once more runs can't change its result. Without a name it runs every test in the table. `--base` compares with another commit.

| Test | Time for all five runs of each side |
|---|---|
| `scroll_speed` | 2 minutes |
| `thumb_speed` | 3 minutes |
| `export_speed` | 5 minutes |
| `open_speed` | 8 minutes |
| `copy_speed` | 12 minutes |
| `develop_speed` | 24 minutes |
| `step_speed` | 35 minutes |

The times are from the server under [Findings](product.md#findings-from-the-sample-files-x100vi). The first build takes several minutes more.

- **What counts as slower:** a number is slower when every run of the change is worse than every run of the base, and the medians differ by at least 10%. A smaller change doesn't show here. The [benchmarks](#benchmarks) find those in cerno-core.
- **Other programs:** the script waits until they take under 5% of the processor, and repeats a run that they disturbed. So no other build or test can run at the same time. It doesn't see how busy the disk is, so stop large copies too. It gives up after an hour of waiting, and `--wait` changes that.
- **The limits in the tests:** a test may fail its own time limit on a slower computer, on both sides. The script says so and still compares the numbers. When a test fails in any other way, on either side, the script can't tell about that test.
- **The exit code** is 1 when something got slower. Otherwise it's 2 when the script can't tell about some test, and 0 when nothing got slower.
- **Equal programs:** both sides are built in the same folder, one after the other, so the same code gives the same program. The script skips a test whose two programs are the same. Built in two folders, the same code gave frames up to 14% slower on one side (2026-12-27).

`python3 tools/test_speed.py` tests what the script concludes, with small scripts in place of the speed tests. Run it after a change to the script, because GitHub doesn't.

The `develop_quality` test isn't part of this, because it measures how a developed raw looks and not how fast it's made.

### Benchmarks

The benchmarks in `crates/cerno-core/benches/slow_paths.rs` count the instructions that the paths behind the speed targets run (D-168). Each benchmark has a name and a case:

- **scan pairs:** a scan of 60 RAF+JPEG pairs in three subfolders, with each photo's sort time.
- **thumbnail jpeg:** a thumbnail from a camera JPEG's 640 × 480 preview, which has black bars.
- **thumbnail raf_preview:** a thumbnail from a RAF's 4416 × 2944 preview.
- **details pair:** the shot details of a RAF+JPEG pair.
- **sidecar new:** a new sidecar with a mark, read back, and then a change to the mark.
- **develop sharpened:** a 600 × 400 px raw developed with sharpening.

Each benchmark writes its files to a temp folder under `target/tmp`, using the builders in `crates/cerno-test-files` (D-20). Each setup but the sidecar's then runs the work once and checks the result, so a benchmark that took a fallback path fails. That run also does the work an open Cerno has already done once, such as rawler loading its list of cameras. The sidecar benchmark checks the mark it reads back instead, because a run in its setup would leave the sidecar it has to create. The count leaves out the setup and the deletion of the folder.

Callgrind runs a program's threads one at a time. Threads that wait on each other make the count change from run to run, so each benchmark runs on one thread. Its work runs in a rayon pool built with `use_current_thread` and one thread, which makes the benchmark's own thread the pool's only worker. The develop, the colour conversion and rawler run their parallel loops in that pool. The scan's worker threads read the sort times in the app, and the benchmark calls the same function for one photo after another. None of this changes the app's code.

gungraun counts only inside the functions whose names hold its wrapper module, `__gungraun_wrapper_mod`, which holds each benchmark. A closure written inside a benchmark puts that name into the generic functions it's passed to, such as rayon's, and the count then stops inside them. This is why a benchmark passes a named function to `Files::run`.

The Benchmarks workflow (`.github/workflows/bench.yml`) runs them on each pull request that changes `crates/cerno-core`, `crates/cerno-test-files`, the summary script or the workflow. A pull request that changes only `Cargo.lock` starts no run. The workflow benchmarks the pull request's base first and then the pull request, on the same runner, so both counts come from the same computer. It then writes a table to the run's summary, with each benchmark's count on the base and on the pull request, and the change. Each side runs its own benchmarks and test files, so a change to a benchmark shows in its count too, and the summary says when one changed. A benchmark with no count on the base is new or renamed, or the base's run stopped before it, and the summary says so. A rise doesn't fail the run. It fails only when a benchmark on the pull request fails, or when Callgrind counts 0 instructions for one. The run uses the ubuntu-24.04 runner. The ubuntu-22.04 runner's Valgrind 3.18 can't read the v0 names that Rust now gives functions, so it counted nothing there (2026-12-23).

To run them on a computer, install Valgrind and gungraun's runner. The runner has to be the version of gungraun in `Cargo.lock`, which `cargo pkgid gungraun-runner` prints after its `@`. Then start the benchmarks:

```
cargo install gungraun-runner --locked --version "$(cargo pkgid gungraun-runner | sed 's/.*@//')"
cargo bench -p cerno-core --bench slow_paths
```

Each run prints the counts and the change from the run before, and keeps its files in `target/gungraun/`. Two runs on the same commit on the desktop gave counts within 0.08% of each other (2026-12-23).

Valgrind can't run AVX-512 instructions, and stops with an illegal instruction when a system library uses them. CachyOS's x86-64-v4 glibc does. On the desktop, the benchmarks ran against Arch's generic `glibc` and `libgcc` packages, unpacked under `target/`. The benchmark was linked to them with `-C link-arg=-Wl,--dynamic-linker=<folder>/ld-linux-x86-64.so.2` and `-C link-arg=-Wl,-rpath,<folder>` in `RUSTFLAGS`, and a `CARGO_TARGET_DIR` of its own.

## Checks by hand

Run on Linux and on macOS (Apple Silicon, D-15) before each release:

- **Trash:** photos sent to the trash by Apply show up in the system trash and can be restored, with RAF, JPEG and sidecar together.
- **Keys:** every key in the [key map](ui.md#key-map-draft) works. Ctrl on Linux is Cmd on macOS.
- **Right-click menu:** the entries work for a RAF and a JPEG whose names hold a space, a `#` and a `%`. "Show in folder" selects the file. "Copy image" on each file of a pair pastes into another app at the size of that file's picture. On Linux, this is checked on Wayland and on X11.
- **Changes by other apps:** photos copied from a card into the open folder join the view. A folder on a network drive opens with the message about other computers' changes.
- **Displays:** thumbnails and text are sharp on a high-density display.
- **Other apps:** open marked photos in Adobe Bridge, digiKam and darktable, and compare with what [XMP sidecars](xmp.md#other-apps) expects.
- **Window size and place:** a window stretched from the top of the screen to the taskbar opens at that size again, with its title bar and its bottom edge in view. A window closed maximized opens maximized. On X11 and on a Mac, a moved window opens where it was closed. Check this at a scale such as 125% too. With Cerno's saved window deleted and the scale so high that the screen is less than 800 points high, the first start shows the whole window (D-181).
- **One Cerno:** with Cerno open, `cerno <another folder>` opens that folder in the same window, on Wayland and on X11 (see [Testing the window](#testing-the-window)). After `kill -9` of the open Cerno, the next start opens normally.
- **Opening on a Mac:** a folder dropped on the Dock icon opens in the window, and so does a folder opened with Cerno from the Finder's Open With menu. `open -a Cerno <folder>` opens the folder, both with Cerno open and with it closed. With it closed and "Open the last folder when Cerno starts" on, the last folder doesn't open first (D-160). `open -a Cerno <photo>` opens the photo's folder at that photo, also for a photo whose name has an accent. Starting `Cerno.app/Contents/MacOS/cerno <folder>` opens the folder once.
- **Opening a photo from the file manager:** in Dolphin on Linux, and in the Finder on a Mac, Cerno is offered for a JPEG and for a RAF (D-176). Before it's picked, both still open in the app they opened in before Cerno was installed. After it's picked as the default, a double-click on a photo opens the photo's folder at that photo, both with Cerno closed and with it open. Try a name with a space, a `#` or an accent too. On Linux, the default is picked in System Settings › Default Applications › File Associations. On a Mac, it's picked with Get Info › Open with › Change All.
- **Dropping on the window:** a folder dragged from the file manager onto the window opens, on X11 and on a Mac. A dropped photo opens its folder at that photo. A hint names the folder while it's dragged over the window (D-161).
- **Crash reports:** after `kill -9` of the open Cerno, the next start says that Cerno didn't close properly. Do this with the AppImage and with `Cerno.app`, which also shows that each can write to its crashes folder. Logging out with Cerno open shows no warning at the next start, on Wayland, on X11 and on a Mac. Quit Cerno on a Mac shows none either. A release build has no way to set off a panic, so the reports themselves are checked by the tests, on Linux and on a Mac.
- **Install:** the AppImage starts on a Linux desktop with no Rust installed, and opens a folder. On a Mac, Cerno installs from the `.dmg` and opens a folder after Open Anyway (D-80).
- **Packages:** on a desktop with Ubuntu, Fedora or Arch, install the package with the command in the release's notes. Cerno shows in the app menu with its icon, and starts from there. Open folder shows the desktop's own dialog. Copy system info in Settings › About copies a text with the line "Installed: package". After an uninstall, Cerno is gone from the app menu, and the settings are still in `~/.config/cerno` (D-175).
- **Update:** install the release before this one, then start it. The AppImage, and `Cerno.app` in Applications, each show "Update to" in the status bar a few seconds after they start. The dialog lists what changed since the installed version. Install downloads the new version. Then "Restart to update" opens the new version on the same folder, and Settings › About names it (D-135). It says "Updated to" with the new version, and What's new lists that version's changes. The start after that shows no message (D-174). `Cerno.app` run from the `.dmg` asks to be moved to Applications first. With no network, Cerno opens a folder as fast as with one, and Check now says it can't reach GitHub.

## Making a release

1. Run `cargo update --dry-run --verbose`. It lists each crate whose newest release is outside its requirement, which Dependabot leaves out (D-167). Update by hand any that this release should take.
2. Set the version in the root `Cargo.toml`, and run `cargo test` so `Cargo.lock` takes the new version too. The release builds use `--locked`, so they fail when the two differ. Run `cargo update -p cerno-core --manifest-path fuzz/Cargo.toml` too, since the fuzz crate keeps a lock file of its own. In `CHANGELOG.md`, move the lines under `## Unreleased` to a new heading for the version, such as `## 0.2.0 – 2027-01-10`. Leave `## Unreleased` above it with nothing under it. When a test build already gave the version a heading, add the lines there and set its date. Commit the four files and merge them to `main`. The Release workflow stops when the version has no heading in the changelog, more than one, or no change under it (D-172).
3. Compare the Rust version named in `packaging/notices/extra/rust-standard-library.txt` with the latest stable Rust, which the release builds use. When they differ, read the new version's `COPYRIGHT-library.html` and correct the file.
4. Push a tag named for that version, such as `v0.1.0`. A tag with a suffix, such as `v0.1.0-rc.1`, makes a test build marked as a pre-release. A test build has the changes listed for its version without the suffix.
5. The Release workflow runs the tests and builds the files. It tries each package on a fresh system. Then it signs the AppImage, the packages and the `.dmg` with the update key from the `UPDATE_SIGNING_KEY` secret (D-171). It attaches them to a draft release with their signatures and the notices file. The release's notes are the version's changes from `CHANGELOG.md`, and then the install steps from `packaging/release-notes.md` (D-78, D-172). The Mac file is built where the Mac workflow runs (D-166). With `MAC_RUNNER` set, `tools/mac-runner/run.sh` has to be running on the MacBook. The same goes for the test builds of a pull request that changes the packaging or the logo.
6. Read the draft's notes, install each file and run the checks by hand above. Then publish the draft. To correct the notes, correct `CHANGELOG.md` and move the tag, because Cerno has the changelog built in. The workflow then replaces the draft's files and notes.

A test build such as `v0.2.0-rc.1` calls itself 0.2.0, because Cerno's version has no suffix. So it never offers the 0.2.0 release. Test the update to a release from the release before it.

The notices file, `Cerno-<version>-notices.txt`, has the licence of every part built into Cerno (D-124). Every download carries a copy.

To build a file on your own machine, run `packaging/linux/build-appimage.sh` or `packaging/linux/build-packages.sh` on Linux, or `packaging/macos/build-dmg.sh` on a Mac. They write to `target/dist`. The packages need `dpkg-deb`, `rpmbuild` and Docker. With Podman, set `CONTAINER=podman`.

### Testing the packages

`packaging/linux/test-package.sh` tests a package on a fresh system (D-175). The Release workflow runs it in containers of Ubuntu 22.04, Fedora, openSUSE and Arch, on a tag and on each pull request that changes the packaging. The script installs an older package first and upgrades it. Then it checks these:

- The package brings every library that the program names. The older package is installed without the packages that it only recommends, so none of them can hide a library that it forgot. Cerno opens most of them while it runs, so `ldd` doesn't list them. A missing one can stop Cerno from starting, or the folder dialog from opening.
- The desktop entry is valid, and its icon is there at each size.
- The system's list of apps has Cerno for a JPEG, a RAF and a folder (D-176).
- With Cerno as the default app, photos opened with `gio` come up in Cerno on a virtual screen, and one window takes them all. The log says that a package installed it.
- Uninstalling leaves no file of the package behind and takes Cerno out of the system's list, and it keeps the files that Cerno wrote in the home folder.

The part that opens the photos is in `packaging/test/open-photos.sh`, which the test of the Mac app shares.

The top of the script shows how to run it by hand. It refuses to run outside a container, because it installs and removes packages. A container has no app menu, so the [checks by hand](#checks-by-hand) cover that. The images are pinned in `release.yml`, and Dependabot doesn't update them. Move the Fedora and openSUSE images to a newer version when theirs is no longer supported.

## Licence notices

`packaging/notices/build-notices.sh` writes the notices to `target/notices/notices.txt`. It runs on every pull request that changes a dependency or the notices, and stops when something needs a person to look at it:

- **A licence that isn't accepted:** check that it can be combined with GPL-3.0, then add it to `packaging/notices/about.toml`. If it can't, use another dependency.
- **A crate without a licence text of its own:** find the text in the crate's repository. Then add a file to `packaging/notices/extra/`.
- **A new version of a crate that a file in `extra/` names:** read the crate's licences again, then correct the file.
- **A warning from `cargo-about`:** a licence file named in `packaging/notices/about.toml` has changed or moved. Read the new one, then correct its path and checksum there.

The script can't tell when a new dependency holds a font, a C library or code under another licence. Look through the source of a new dependency for these, and add a file to `extra/` for each. A font or other file that Cerno itself ships needs one too. The top of the script shows the shape of such a file.
