# State machines

This page describes the parts of Cerno that move between states: what the states are, what always holds, and what moves each part from one state to the next. Some of these states are an enum in the code. Others are only implied by several fields that change together, and those are marked as implicit. The [UI page](ui.md) says what the user sees, and the [product page](product.md) holds the decisions (D-xx).

Update this page in the same pull request as a change to one of these states or transitions. Each rule names a test that guards it where one test does. An event that a table doesn't list for a state leaves that state as it is.

- [Shared parts](#shared-parts): [background task](#background-task), [generations](#generations)
- [Reading the folder](#reading-the-folder): [scan](#scan), [a file being written](#a-file-being-written), [a folder that can't be read or watched](#a-folder-that-cant-be-read-or-watched), [a link](#a-link)
- [What Cerno knows of a photo](#what-cerno-knows-of-a-photo): [sidecar](#sidecar), [undo](#undo), [thumbnail](#thumbnail), [shot details](#shot-details), [picture](#picture), [SVG helper](#svg-helper)
- [The view](#the-view): [open folder](#open-folder), [current photo](#current-photo), [selection](#selection), [filter](#filter), [view and modes](#view-and-modes), [dragging a crop](#dragging-a-crop), [border preview](#border-preview)
- [Dialogs and long jobs](#dialogs-and-long-jobs): [dialogs](#dialogs), [focus in a dialog about marks](#focus-in-a-dialog-about-marks), [Clear marks](#clear-marks), [Apply marks](#apply-marks), [moving or trashing one photo](#moving-or-trashing-one-photo), [export](#export), [Settings](#settings), [cache](#cache), [Copy image](#copy-image)
- [Updates](#updates): [check](#check), [install](#install), [What's new](#whats-new)
- [Starting and closing](#starting-and-closing): [one Cerno for each user](#one-cerno-for-each-user), [a folder from outside](#a-folder-from-outside), [a file given to another app](#a-file-given-to-another-app), [crash marker](#crash-marker), [closing the window](#closing-the-window)
- [Known gaps](#known-gaps)

## Shared parts

### Background task

`Task` in `crates/cerno-app/src/task.rs` runs one piece of work on a thread of its own.

| From | Event | To |
|---|---|---|
| Running | The work ends or panics | Ended, with the result waiting |
| Ended | `poll` or `wait` | Taken |
| Running | The task is dropped | Waits for the work to end, unless the task is detached |

- The result is given once. A panic counts as an error, so no task stays running forever because of one (`a_task_that_panics_gives_an_error`).
- Work that changes files is never detached, except an update's install, which has [its own rule](#install).

### Generations

`Generations` in `crates/cerno-app/src/generations.rs` tells a late result from a current one. Each photo has a number, and work carries the number it was asked for with. A result with another number is dropped. This is implicit, because each photo's state is a number and a flag.

| From | Event | To |
|---|---|---|
| Cache trusted | The photo changes or turns | Next number, cache not trusted |
| Cache not trusted | The photo changes or turns again | Next number, cache still not trusted |
| Cache not trusted | A read of the current number works | Cache trusted |
| Cache not trusted | A read fails | Cache not trusted |
| Any | The folder is opened again | Next number, and the trust in the cache stays as it was |

- While the cache isn't trusted, a thumbnail or shot details are made from the photo's file. The cache can't tell by itself when a changed file kept its size and time.
- What the cache kept of a changed photo is deleted before the photo is read, also when its file is missing. So it can't come back after a restart, unless the cache can't be written at that moment (`what_was_kept_of_a_photo_goes_even_when_its_file_is_missing`).
- Only a read that worked makes the cache trusted again (`a_changed_photo_that_failed_once_still_goes_past_the_cache`, in both `thumbs.rs` and `details.rs`).

## Reading the folder

### Scan

`Scan` in `crates/cerno-core/src/stream.rs` holds what was found, and `Follower` in `watch.rs` finds it on a thread of its own.

| From | Event | To |
|---|---|---|
| Listing | A folder is read | Listing, with its photos |
| Listing | The top folder can't be read at first | Failed |
| Listing | Every folder is read | Listed |
| Listed | Every sort time is read | Following |
| Following | Files change | Following, with the changed folders and photos |
| Following | The top folder disappears or can't be read | Following, with an error on that folder |
| Following | The permissions change for a photo whose sort time was read while one of its files couldn't be | Following, with that time read again |
| Any but Failed | The scan is dropped | Stopped |

- `Failed` comes only from the first read. Later trouble with the top folder is an error on a folder, which goes away once the folder can be read again.
- A changed folder and its changed photos arrive together, so the window never sees a new photo under an old photo's name.
- A folder comes before its subfolders.
- A sort time that was read with all of a photo's files stays when only the permissions change (`a_photo_goes_to_the_place_of_its_own_time_once_its_file_can_be_read`).

### A file being written

`Unsettled` in `crates/cerno-core/src/watch.rs` holds a file back until it's whole.

| From | Event | To |
|---|---|---|
| Not held | The file is written, or is new enough to still be on its way | Held |
| Held | Its size or time changes | Held, and the wait starts over |
| Held | It was closed after writing or renamed into place, and it's there | Settled |
| Held | It stays the same for the settling time | Settled, or gone when it's missing |
| Held | Cerno itself says that it's done with the folder | Settled |

- The first scan shows every file it finds at once, and holds the recent ones only to look at them again. A file that comes later isn't shown while it's held. A file that's missing for a moment stays part of its photo until it settles.

### A folder that can't be read or watched

`Failing` in `crates/cerno-core/src/watch.rs` keeps the folders to try again, with one list for reading and one for watching.

| From | Event | To |
|---|---|---|
| Working | Reading or watching fails | Failing, tried again after 1 second |
| Failing | A try fails | Failing, with a longer wait of up to 30 seconds, or more when a try is slow |
| Failing | A try works | Working, and the folder's changes are looked for |
| Any | The system's limit on watched folders is reached | Given up, with no more tries |
| Given up | The top folder becomes another folder | Working |

- The window hears of each reason once, when the reason changes.

### A link

A photo file or a sidecar can be a link. The system tells of a change to the link, and not of one to the file it leads to. So `Links` in `crates/cerno-core/src/links.rs` looks at those files every five seconds.

| From | Event | To |
|---|---|---|
| To a file | The file is written, or its permissions change | To a file, and the link counts as changed |
| To a file | The file goes | To nothing, and the link counts as changed |
| To nothing | A file is there, or can be reached again | To a file, and the link counts as changed |
| Either | The file can't be looked at | To nothing, with no news |
| Unknown, which is how a link starts | The first answer about it comes | To a file or to nothing, and the link counts as changed |

- A link that counts as changed is held like a [file being written](#a-file-being-written), and then its folder is read again.
- A photo file that is a link to nothing is left out of its folder. A sidecar that is one stays, as a sidecar that can't be read (D-91).
- A change of permissions behind a link counts as a change to the photo's files, so it is loaded again (`a_change_of_the_permissions_behind_a_photo_link_is_found`).

A link can lead to a drive that stops answering, as a network drive does. So each drive has threads of its own that follow its links, and the watch thread waits for them only so long. A drive is a mount point that links lead to (`a_link_leads_to_the_deepest_drive_on_its_way`). On macOS, only what is mounted in `/Volumes` counts as one. Whether it answers is implicit in what the drive was last heard to say (`heard`) and what it was asked and hasn't answered (`asked`). Sort times have their own threads and the same two states, because reading one can wait on a second drive (`a_sort_time_on_a_stopped_drive_holds_up_no_look_at_another`).

| From | Event | To |
|---|---|---|
| Answering | Something waits for it, and it says nothing for two seconds | Not answering |
| Not answering | An answer comes | Answering |

- While a drive doesn't answer, nothing waits for it. Changes elsewhere still show, and so do changes to linked files on other drives (`a_drive_that_doesnt_answer_holds_up_no_other_news`, `linked_files_on_other_drives_are_still_looked_at`).
- A link on that drive keeps the file it led to before. One that is still unknown counts as a file when the folder holds another file of its photo, so the photo keeps all its files (`a_photo_keeps_every_file_while_the_drive_of_a_link_doesnt_answer`). Otherwise, it is left out until the drive answers (`a_folder_opens_while_the_drive_of_a_link_doesnt_answer`).
- A look asks a drive about no more links at once than it has threads for, so anything else asked of it waits for those alone (`a_look_asks_no_more_than_the_threads_of_a_drive_can_take`).
- A sort time that the drive gives late moves its photo to its place then.

## What Cerno knows of a photo

### Sidecar

`Marks` in `crates/cerno-app/src/marks.rs` keeps each photo's mark, crop, border and turn. One worker thread reads and writes the sidecars, and it does every write before the next read. This is implicit in `asked`, `marks` and the numbers of the writes.

A photo with a link to another drive has a worker of that drive instead, because such a drive can stop answering (#587). The first worker hands each of its reads and writes on, so each photo's keep their order (`undo_goes_back_past_the_link_that_a_sidecar_got`). When a photo's links change, it leaves the old drive's worker once no change to it waits there (`a_photo_whose_link_has_gone_is_marked_while_its_old_drive_doesnt_answer`). Writes to other photos don't wait for it (`other_photos_are_marked_while_the_drive_of_a_linked_sidecar_doesnt_answer`).

| From | Event | To |
|---|---|---|
| Unasked | The photo comes into view, or a dialog needs it | Asked |
| Unasked or asked | A key needs the mark now | Known, unless a linked drive doesn't answer in a tenth of a second |
| Unasked or asked | The user marks it as one of the selected photos | Writing |
| Asked | The worker's read arrives | Known |
| Known | The user sets a mark, a crop or a border | Writing, which shows the new value at once |
| Writing | The newest write ends | Known, with what the sidecar holds now |
| Writing | An older write ends | Writing |
| Writing | A read arrives | Writing, and the value being written stays |
| Known | The sidecar changes | Known, and read again |
| Known, as unreadable | The permissions of the photo's files change | Known, and read again |
| Any | The photo's files change out of view, or the photo goes | Unasked |
| Any | The folder is opened again | Unasked, but a value being written stays until its write ends |

- Every write to a photo is carried out in the order the user made it, also when the photo is forgotten or the window closes (`closing_the_window_finishes_every_write_of_a_group`). The window closes without a write that still waits for a linked drive after five seconds, and the log names it (`the_window_closes_while_a_linked_drive_doesnt_answer`). When a signal asks Cerno to quit, writes get up to 30 seconds (D-157).
- Setting or clearing a mark leaves the sidecar unwritten when it already holds the same mark. Once that write ends, the photo doesn't count as changed, and undo has nothing to take back for it. Two move folders still match when one has a trailing slash, or starts with `~/` in place of the home folder's full path (`marking_an_unread_group_for_the_same_folder_written_another_way_leaves_it_alone`). A folder typed in another letter case makes a different mark.
- A write that ends counts for its photo unless a newer write is on its way. This also goes for a photo that was forgotten and read again meanwhile (`a_mark_written_after_its_photo_was_forgotten_and_read_shows`, `only_the_last_of_two_writes_shows_after_its_photo_was_forgotten`).
- A read asked for before the photo was forgotten is dropped (`what_was_read_before_a_photo_left_is_dropped`).
- After a write fails, the photo shows what its sidecar holds, and a message says why.
- A photo that gets or loses its JPEG gets another key. A write made under its old key shows once the sidecar's change is seen.
- A turn is the exception to showing at once. The photo turns when the sidecar is written.
- A change to the permissions of the sidecar, of the photo's other files or of a folder above them reads an unreadable sidecar again. It leaves one that was read as it is (`a_sidecar_that_couldnt_be_read_is_read_once_it_can`).

### Undo

`Change` and `settle` in `crates/cerno-app/src/marks.rs` keep the marks that undo takes back. A change is one photo's mark. A step is one key press or one clearing, and it can hold many changes.

| From | Event | To |
|---|---|---|
| None | A mark is set | Made |
| Made | Its write fails, or changes nothing | None |
| Made | Undo | Undone |
| Undone | The undo's write works | None, together with the photo's later changes |
| Undone | The undo's write fails | Made, so it can be tried again |
| Undone | The write fails because the photo isn't there or became a duplicate | Put off |
| Put off | Undo, with nothing else left to take back | Undone |
| Put off | A later write of the photo doesn't fail that way | Made |
| Any | Another folder opens, or Cerno moves or trashes the photo | None |

- A batch of marks or borders says how many photos it changed after its last write. When some of them failed, one warning comes with it. A clearing or an undo gives only the warning (`a_group_that_partly_fails_says_so_once_and_undo_can_retry_one_photo`).
- Undo never goes back past the last time a folder was opened.

### Thumbnail

`Thumbs` in `crates/cerno-app/src/thumbs.rs` makes thumbnails on several workers.

| From | Event | To |
|---|---|---|
| None | The list shows the photo | Wanted |
| Wanted | The list stops showing it | None |
| Wanted | A worker takes it | Making |
| Making | The result arrives | Ready or failed |
| Ready or failed | More than 300 thumbnails are kept, this one wasn't on screen in the last frame, and it was shown longest ago | None |
| Making | The photo changes before the result arrives | None, and the result is dropped |
| Ready or failed | The photo changes | Outdated |
| Outdated | A new thumbnail arrives | Ready or failed |
| Failed | The permissions of the photo's file change | None |
| Making | They change, and then it fails | None |
| Any | The folder is opened again, or the cache is emptied | None |

- An outdated thumbnail shows until the new one comes.
- A photo is never made twice at the same time.
- A failed thumbnail is tried again only after the photo or its permissions change, its place goes to another thumbnail, or everything starts over.
- A change to the permissions of a folder above the photo counts too, because they can keep the photo from being read.
- A thumbnail that's ready stays when only the permissions change. A backup can change them for a whole folder, and what the file holds is still the same.
- A photo with a link to another drive than its folder's is made by workers of that drive, because that drive can stop answering. The other workers take the other photos, and they find out where a photo's links lead when they first come to it. So a drive that doesn't answer holds up only the photos that link to it (`a_linked_drive_that_doesnt_answer_holds_up_no_other_thumbnail`). Closing doesn't wait for its workers (`dropping_waits_for_no_worker_of_a_linked_drive_that_doesnt_answer`).
- A changed photo or sidecar has a worker find out again, because it may be a link now (`a_changed_sidecar_has_its_photos_links_looked_at_again`).

### Shot details

`Details` in `crates/cerno-app/src/details.rs` reads the details of the photos near the current one first, and then of the rest. One batch runs at a time.

| From | Event | To |
|---|---|---|
| Waiting | A batch takes the photo | Reading |
| Reading | The batch runs out of time first | Waiting |
| Reading | The result arrives | Loaded or failed |
| Loaded or failed | The photo changes | Outdated |
| Failed | The photo comes near the current one again | Waiting |
| Failed | The permissions of the photo's file change | Waiting |
| Reading | They change, and then the read fails | Waiting |
| Outdated | A result of the current generation arrives | Loaded or failed |
| Any | The folder is opened again, or the cache is emptied | Waiting |

- Outdated details still show. The bursts are worked out again once no photo is waiting, being read or outdated.
- A photo with a link to another drive is read on a thread of that drive. The batch waits for it five seconds at most, and not at all once that thread has been on one photo that long (`a_linked_drive_that_doesnt_answer_holds_up_no_other_details_nor_closing`). The photo counts as failed until the read ends, so the bursts are worked out without it. Its details show once the drive gives them (`details_from_a_slow_linked_drive_come_in_once_it_answers`).

### Picture

`Picture` in `crates/cerno-app/src/picture.rs` loads the large pictures. Some workers load JPEGs and previews, and one develops raws.

| From | Event | To |
|---|---|---|
| None | The photo is current or near | Loading |
| Loading | A picture arrives | Ready |
| Loading | It fails, with nothing to show | Failed |
| Ready | Another size is needed | Ready, with the other size loading |
| Ready | That other size fails | Settled, so this picture serves any size |
| Ready | The raw can't be developed | Ready, with only the preview |
| Failed | The permissions of the photo's file change | None |
| Loading | They change, and then it fails | None |
| Ready | They change | Ready, and what failed for it is tried again |
| Ready, with one file of a pair standing in | They change | Outdated |
| Loading | They change, and then one file of a pair stands in | Outdated, showing that picture |
| Ready | The photo turns or changes | Outdated |
| Ready, with a developed raw | Sharpening is switched | Outdated |
| Outdated | A new picture arrives | Ready |
| Any | The photo is no longer the current one, on the other side or near | None |

- Cerno never asks for a picture that it would then drop for the one it has, because it would load without end.
- A linked drive gets workers of its own here too, as it does for [thumbnails](#thumbnail). So a drive that doesn't answer holds up no other picture and no other raw (`a_linked_drive_that_doesnt_answer_holds_up_no_other_picture`, `a_raw_on_a_linked_drive_that_doesnt_answer_holds_up_no_other_raw`). Side by side, a linked photo that waits doesn't hold back the raw of the photo beside it (`a_linked_photo_holds_up_no_raw_beside_it`).
- A raw developed with the old sharpening setting is dropped.
- One file of a RAF and JPEG pair stands in for the other when Cerno may not read that other one (`a_pair_shows_in_full_once_its_other_file_can_be_read`).

### SVG helper

`crates/cerno-core/src/svg.rs` draws each SVG in a process of its own, because a drawing can't be stopped partway.

| From | Event | To |
|---|---|---|
| None | An SVG is to be drawn | Drawing |
| Drawing | The helper answers | Ended, with the picture or an error |
| Drawing | The helper reaches its limit of time or memory | Ended, with an error |
| Drawing | 20 seconds pass, or Cerno closes | Killed, with an error |

- Cerno waits for every helper to end, also for one it killed.
- Once Cerno closes, a helper that still starts is killed within a moment.

## The view

### Open folder

The scan, the top folder and the selected folder in `App` (`crates/cerno-app/src/app.rs`) change together. This is implicit. The code that changes them is in `app/folders.rs` beside it.

| From | Event | To |
|---|---|---|
| None open | A folder is picked, dropped or given at the start | Open |
| None open | Cerno starts with the last folder | Open as the last one |
| Open as the last one | The first read fails | None open, with no error (D-77) |
| Open | The first read fails | Open, showing the error |
| Open or open as the last one | Another folder is opened | Open |

- Either a scan and a top folder are both there, or neither is.
- A last folder that opened and disappears later stays open, since the scan only fails at its first read.

### Current photo

`Current` in `crates/cerno-app/src/browse.rs` says which photo is current. This is implicit in `picked` and `last`.

| From | Event | To |
|---|---|---|
| Empty | The first photos arrive | First, on the first photo in the list |
| First | Photos arrive | First, which may be another photo |
| First | The scan is done and every photo that shows is known | Picked, on the same photo |
| First, with a photo last viewed here | That photo arrives | Picked, on that photo |
| Any | The user goes to a photo | Picked |
| Picked | Its photo leaves the list | Picked, on the next photo, or else the one before |
| Any | The list becomes empty | Empty, remembering the photo to come back to |

- The current photo is always in the list while the list has photos.
- A photo that gets or loses its JPEG stays the current one, and stays selected (`a_photo_that_gets_or_loses_its_jpeg_stays_selected`).

### Selection

`Selection` in `crates/cerno-app/src/selection.rs` holds the photos to act on together.

| From | Event | To |
|---|---|---|
| Not selected | Ctrl or Cmd and a click | Selected |
| Selected | Ctrl or Cmd and a click | Not selected |
| Selected | The photo leaves the list | Not selected |
| Selected | A click without Ctrl or Cmd, or Esc | Not selected, as every other photo |
| Selected | Another filter is picked, or another folder is shown | Not selected, as every other photo |

- Only photos in the list are selected.

### Filter

`Show` in `crates/cerno-app/src/show.rs` decides for each photo whether it shows.

| From | Event | To |
|---|---|---|
| Undecided | Its mark is known | Shows or hidden |
| Undecided or hidden | The photo was asked for by name | Shows |
| Hidden | A mark changes while no photo shows | Undecided |
| Shows or hidden | Another filter is picked, or another folder is opened | Undecided |

- A photo that shows stays when its mark changes, so it doesn't leave from under the user.
- With the filter All, every photo shows, and none is undecided.

### View and modes

The layout, full view, side by side, crop mode and border mode are separate fields of `App`. This is implicit. The [UI page](ui.md) gives the keys.

| From | Event | To |
|---|---|---|
| Strip or grid | Enter | Full view |
| Full view | Enter or Esc | The layout from before |
| Strip, grid or full view | S, with exactly two photos selected, or else with a next photo | Side by side |
| Side by side | S or Esc, or either of its photos leaves the list | The view from before |
| Side by side in the browser view | G | Grid |
| Any of these | C, on a photo that can be cropped | Crop mode |
| Any of these | B, on a photo that can have a border | Border mode |
| Crop or border mode | Save, once the photo's picture shows | The view from before |
| Crop or border mode | Cancel or Remove | The view from before |
| Crop or border mode | Another photo becomes current, or the photo has no picture | The view from before, with the changes dropped |
| Crop mode | Another app tilts the crop | The view from before, with a warning |

- Esc does one thing at a time. It ends the zoom first, then side by side, then the selection, and then full view. In crop mode and border mode it ends the zoom first, and then cancels.
- Crop mode and border mode are never on together.
- In side by side, the two sides have different photos.
- In both modes, a value that the user hasn't changed follows a change by another app (`a_border_follows_another_apps_change_until_the_user_changes_it`).

### Dragging a crop

`CropMode` in `crates/cerno-app/src/crop_mode.rs` holds the box and the drag that changes it.

| From | Event | To |
|---|---|---|
| Not dragged | A drag starts inside the box, or anywhere when the box has a fixed ratio | Moving the box |
| Not dragged | A drag starts on an edge or a corner of a free box | Resizing the box |
| Not dragged | A drag starts outside a free box, or there is no box | Drawing a new box |
| Moving, resizing or drawing | The button is let go | Not dragged |

- The box stays inside the photo.
- While a new box is too small, the box from before the drag stays (`a_box_is_drawn_from_any_corner_once_its_big_enough`).

### Border preview

`Preview` in `crates/cerno-app/src/border_preview.rs` makes the border that border mode shows. This is implicit in `made` and `making`.

| From | Event | To |
|---|---|---|
| Idle | Another border is wanted than the one that shows | Making it |
| Making | Yet another border is wanted | Making the same one |
| Making | It's done | Idle and showing it, or making the border wanted by then |
| Making | It's done, and the border that shows is wanted again | Idle, with the result dropped |

- Only one border is made at a time, so a slider that is dragged leaves some out.
- The border from before shows until the next one is there.

## Dialogs and long jobs

### Dialogs

Each dialog keeps its own state. An open dialog takes the keys and the clicks, so the user can't open a second one over it.

- The update dialog stays open over a folder that opens while an update runs (D-142). Every other dialog closes, or keeps the folder waiting.
- Settings, Apply marks and Export ask before a click outside drops unsaved changes (D-39).

### Focus in a dialog about marks

`OnBack` in `crates/cerno-app/src/dialog.rs` says why the button that leaves the dialog has the keyboard focus.

| From | Event | To |
|---|---|---|
| Not on it | The dialog can't be finished, and nothing else has the focus | On it in place of the finishing button |
| Not on it | The user moves the focus there | On it by the user |
| In place of the finishing button | The dialog can be finished | Not on it, and the finishing button has the focus |
| In place of the finishing button | The dialog waits for marks | Not on it, and no button has the focus |
| On it by the user | A click elsewhere takes the focus away | On it by the user |
| Any | The user moves the focus to something else | Not on it |

- While marks are read, Enter does nothing, unless the user moved the focus to that button.

### Clear marks

`ClearDialog` in `crates/cerno-app/src/clear_dialog.rs` takes the marks off the photos that show.

| From | Event | To |
|---|---|---|
| Closed | The dialog is opened | Reading |
| Reading | Every photo is found and every mark is read | Ready |
| Ready | A photo or a mark changes | Reading or ready, with a new count |
| Reading or ready | Cancel, Esc or a click outside | Closed |
| Ready, with marks to clear | Clear | Closed, with one batch of writes under way |

- A click outside never asks, because nothing in the dialog changes a mark (D-39).

### Apply marks

`ApplyDialog` in `crates/cerno-app/src/apply_dialog.rs` shows the plan, and `Run` in `run.rs` carries it out.

| From | Event | To |
|---|---|---|
| Closed | The dialog is opened | Reading |
| Reading | Every photo is found and every mark is read | Ready |
| Ready | A photo or a mark changes | Reading or ready, with a new plan |
| Ready | A click outside, with changes | Asking |
| Asking | The changes are taken back | Ready |
| Reading, ready or asking | Back or Esc | Closed |
| Ready or asking | Apply | Waiting for writes |
| Waiting for writes | Every sidecar write made so far has ended | Running |
| Waiting for writes or running | Stop, or the window closes | Stopping |
| Running | The last photo is done | Closed, with a message |
| Stopping | The photo it's at is done, or its linked drive says nothing | Closed, with a message |

- The plan doesn't change once Apply is pressed.
- Stopping doesn't wait for a write that hasn't ended, as on a drive that doesn't answer. Nothing has moved by then (`closing_doesnt_wait_for_a_write_that_never_ends_and_moves_nothing`).
- A photo with a link to another drive is moved or trashed on a thread of its own, and the run waits for it. Once it's stopping and that drive says nothing for five seconds, the run leaves the thread behind and names the photo. A photo whose drive was already silent stays where it is, also when the drive answers later (`stop_gives_up_on_a_photo_whose_linked_drive_doesnt_answer`). A drive that stops partway can still finish the move or the trash when it answers. Cerno asks in the folder that the link leads into, so a drive that is mounted inside another drive counts (`stop_gives_up_on_a_drive_that_sits_inside_another`). The trash reads a linked sidecar again after the photo files have gone. It gives that read two seconds, so the files come back when the drive has stopped (`a_linked_sidecars_drive_that_stops_partway_brings_the_files_back`).
- The dialog can't be closed while it runs.
- One photo that fails, or panics, doesn't stop the others.
- Each photo's mark is read once more just before its files move. A photo with another mark by then stays.

### Moving or trashing one photo

`crates/cerno-core/src/apply.rs` moves one photo with its sidecar, holding Cerno's sidecar lock.

| From | Event | To |
|---|---|---|
| Checked | The new folder is on the same disk | Renaming |
| Checked | The new folder is on another disk | Copying |
| Checked | The mark says delete | Trashing |
| Renaming | Every file has moved | Moved |
| Copying | Every copy is whole, named and saved | Deleting the originals |
| Deleting the originals | Every original is deleted, or one can't be | Moved, naming what was left behind |
| Renaming, copying or trashing | A step fails | Put back |
| Deleting the originals | The first delete fails and every original is there | Put back |
| Trashing | Every file is in the trash | Trashed |

- At every moment, each file exists whole in at least one place.
- When an original is gone, its copy is never deleted, because it may be the last one.
- The sidecar reaches the new folder first and the trash last. A crash partway then leaves the mark or the crop with the photo.
- When a file can't be put back, the error says where it is.

The [kill tests](test-plan.md#kill-tests) stop Cerno partway through these steps.

### Export

`ExportDialog` in `crates/cerno-app/src/export_dialog.rs` makes the order, and `ExportRun` in `export_run.rs` carries it out. The dialog and the export have separate states, so the dialog can close while the export runs.

| From | Event | To |
|---|---|---|
| Idle | Export is pressed | Waiting for writes |
| Waiting for writes | Every sidecar write made so far has ended | Running |
| Waiting for writes or running | Stop, or the window closes | Stopping |
| Running or stopping | The last photo, or the one it's at, is done | Idle, with a message |
| Stopping | The linked drive of the photo it's at says nothing | Idle, with a message |

- Only one export runs at a time.
- Stopping doesn't wait for a write that hasn't ended, as on a drive that doesn't answer. Nothing has been exported by then (`closing_doesnt_wait_for_a_write_that_never_ends_and_exports_nothing`).
- A photo with a link to another drive is saved on a thread of its own, and Stop waits for it as [Apply](#apply-marks) does (`stop_gives_up_on_a_photo_whose_linked_drive_doesnt_answer`).
- An export never replaces a photo that was in the open folder when Export was pressed, and never a file it saved itself (D-45).
- Replace only takes the place of files that were there when Export was pressed and haven't changed since. So a photo that arrives later is safe, under a new name or an old one (`a_photo_that_arrives_during_an_export_is_never_replaced`).
- In a folder that the view shows, Replace leaves a file that the scan doesn't have yet (`a_photo_that_isnt_in_the_view_yet_is_never_replaced`).
- An output folder that failed fails the rest of its photos at once.

### Settings

`SettingsDialog` in `crates/cerno-app/src/settings_dialog.rs` works on a draft of the settings.

| From | Event | To |
|---|---|---|
| Closed | The dialog is opened | Open, with the file read again |
| Open | Something is changed | Changed |
| Changed | A click outside | Asking |
| Changed or asking | The changes are taken back | Open |
| Changed or asking | Cancel | Closed |
| Open, changed or asking | Save | Saving |
| Saving | The save works | Closed, and the settings are in use |
| Saving | The settings are saved, but something else fails | Open, with the problem |
| Saving | The save fails | Changed, with the problem |

- A save that has started always runs to its end, and the dialog can't close before that.
- A value that changed in the file meanwhile stays, unless the dialog changed it too.

### Cache

`Held` in `crates/cerno-app/src/settings_dialog/cache.rs` counts and empties the cache for Settings.

| From | Event | To |
|---|---|---|
| Idle | A count is needed | Counting |
| Idle | Empty the cache | Emptying |
| Counting or emptying | A count is needed | The same, with another count to follow |
| Counting or emptying | It ends | Idle, or counting when one was to follow |

`Cache` in `crates/cerno-core/src/cache.rs` has the database itself.

| From | Event | To |
|---|---|---|
| Not opened | It's first used | Open, or failed |
| Failed | It's used soon after | Failed, without a try |
| Failed | It's used later, or from Settings | Open, or failed |
| Open | The database turns out to be damaged | Open, made again and empty, or not opened |

- A cache that can't be used never keeps a photo from showing.
- Two Cernos that share a cache take turns to open, remove or replace its files.
- `LastPhotos` in `crates/cerno-app/src/last_photos.rs` clears its photos again after the cache is emptied, because one viewed meanwhile may have been written in between.

### Copy image

`CopyImage` in `crates/cerno-app/src/copy_image.rs` copies one picture at a time.

| From | Event | To |
|---|---|---|
| Idle | Copy image | Copying |
| Copying | Copy image | Copying, with this one next in place of any other |
| Copying | It ends | Idle, or copying the next one |

- The clipboard ends up with the last picture asked for.

## Updates

### Check

`Updates` in `crates/cerno-app/src/update.rs` asks GitHub for a newer version (D-134).

| From | Event | To |
|---|---|---|
| Before the check | The window has been open for 3 seconds, and the switch in Settings is on | Checking quietly |
| Before the check | The window has been open for 3 seconds, and the switch is off | Idle |
| Before the check or idle | Check now | Checking openly |
| Checking quietly | Check now | Checking openly, with the same check |
| Checking quietly or openly | It ends | Idle |

- Only one check runs at a time.
- A quiet check that fails says nothing.

### Install

`Installing` in `crates/cerno-app/src/installing.rs` downloads and installs a new version (D-135).

| From | Event | To |
|---|---|---|
| Idle or failed | Install | Downloading |
| Downloading | Stop, or the window closes | Stopping |
| Downloading | The download is checked | Replacing |
| Downloading | It fails | Failed |
| Stopping | The download hears of it, or is checked | Idle, with the download deleted |
| Stopping | The download fails for another reason | Failed |
| Replacing | The new version is in place | Done |
| Replacing | It fails | Failed, with the running copy as it was |

- Stopping and replacing exclude each other. One lock decides which comes first, so a stopped update is never installed (`stop_and_closing_just_before_the_file_goes_in_place_keep_it_out`).
- Stop does nothing while the file is replaced, and closing the window waits for it. Closing doesn't wait for a download (`closing_waits_for_a_file_going_in_place_but_not_for_a_download`).
- A stalled download could delete its file only after Cerno has ended, so closing the window deletes the file itself (`closing_deletes_the_file_of_a_stalled_download`). The download also checks for Stop just before it makes the file (`stop_while_the_signature_is_on_its_way_makes_no_file`).
- Done is the end. Cerno never installs again before it restarts.

### What's new

`Updated` in `crates/cerno-app/src/updated.rs` tells of an update at the first start after it (D-174).

| From | Event | To |
|---|---|---|
| Nothing | This is the first start after an update | Message |
| Message | What's new | Nothing, with the release page open in the browser |
| Message | Close | Nothing |

- A file with a lock holds the newest version that has run. Of two windows that start together, one shows the message at most.

## Starting and closing

### One Cerno for each user

`crates/cerno-core/src/instance.rs` and `instance/socket.rs` hand a later start to the Cerno that runs (D-140).

| From | Event | To |
|---|---|---|
| Starting | No other Cerno holds the lock | First, listening on the socket |
| Starting | The other Cerno takes or refuses the request | Quits |
| Starting | The other Cerno is just starting or quitting | Starting, tried again for up to 5 seconds |
| Starting | It can't reach the other one in time | Opens a window of its own |
| First | The window closes | Closed, and it refuses requests |
| Closed | The process ends | The lock is free |

- The mailbox holds one request. A newer folder takes the place of an older one, and a request to come to the front never takes a folder's place.
- A window that closes with a folder not yet opened starts Cerno again on it (`closing_the_window_keeps_a_folder_that_waits_to_open`, `closing_the_window_keeps_a_folder_it_hasnt_taken`, `a_folder_that_arrives_as_the_window_closes_is_kept`). When another Cerno has opened by then, the folder opens in that one.
- The second start is answered when its folder reaches the mailbox. The folder doesn't open if the first window never opens or stops responding.
- A closed mailbox takes nothing, so a start after that never hands its folder to a Cerno that won't open it.

### A folder from outside

`Waiting` in `crates/cerno-app/src/app.rs` holds a folder from a later start, a drop or the Dock (D-142, D-161). The code that changes it is in `app/requests.rs` beside it.

| From | Event | To |
|---|---|---|
| None | A folder arrives | Waiting |
| Waiting | Marks are applied, photos are exported, or a dialog has unsaved changes or a problem | Waiting, with a message |
| Waiting | Another folder arrives | Waiting, with the newer folder |
| Waiting | Nothing keeps it waiting | None, and the folder opens |
| Waiting | The user picks a folder | None, and the picked folder opens |

### A file given to another app

`OtherApps` in `crates/cerno-app/src/other_apps.rs` remembers what Cerno gave to the system to open. The system sends it back when Cerno is the default app (D-176).

| From | Event | To |
|---|---|---|
| Unknown | Cerno gives the file to the system | Given |
| Given | The system sends it back | Unknown, with a message, and the view stays |
| Given | Cerno gives it to the system again | Given, with the 10 seconds starting over |
| Given | It can't be opened | Unknown |
| Given | 10 seconds pass | Unknown |

- Each file has a state of its own, so files given moments apart are all recognized (`each_file_given_a_moment_ago_is_known_when_it_comes_back`).

### Crash marker

`Marker` in `crates/cerno-core/src/crash/marker.rs` tells the next start how this one ended (D-156).

| From | Event | To |
|---|---|---|
| None | Cerno starts | Starting, not locked yet |
| Starting | It's locked and gets its name | Running |
| Running | A panic writes a report | Running, naming the report |
| Running | The window closes normally, or a signal asks Cerno to quit | Closed |
| Running or closed | The process ends | Free to read |
| Free to read | Another Cerno starts | None, with a warning unless it closed normally without a report |

- A marker that a running Cerno holds is never read or deleted.
- A marker that never got its lock is deleted after a minute, without a warning.

### Closing the window

Closing works in this order, so that nothing is left half done on a drive that answers:

1. The mailbox closes, so later starts wait for this Cerno to end.
2. Applying marks stops after the photo it's at, or once the linked drive of that photo says nothing.
3. A download stops and its file is deleted. An update being put in place is finished.
4. An export is told to stop, and it finishes the photo it's at, unless the linked drive of that photo says nothing.
5. Emptying the cache is finished.
6. Every sidecar write is finished, and then a save in Settings.

A photo that steps 2 or 4 give up on can be left partway, since Cerno ends while its drive still doesn't answer.

A signal that asks Cerno to quit closes the window (`a_signal_to_quit_closes_the_window`), in the same order. No folder opens in a new Cerno then. When that takes longer than 30 seconds, Cerno ends where it is (D-157).

## Known gaps

These are transitions that Cerno gets wrong or lacks today:

- After an undo on photos that weren't read yet, a mark key goes by marks that aren't known (#474).
