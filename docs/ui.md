# Cerno: UI

Draft. The key map and layouts get tested in a clickable mockup before any code is written. The mockup is [docs/mockup/index.html](mockup/index.html). A private copy is at https://claude.ai/artifact/SFP1tXKSx1o7UFSAZnK2sr.

## Views

### Folder tree

Clicking a folder shows every photo in it and in all of its subfolders, sorted together (D-31). Clicking a subfolder narrows the view to that subfolder and the folders under it.

- A folder's count in the tree includes its subfolders.
- The title bar gives the folder's path, the number of photos, and how many subfolders the view includes.
- The status bar names the subfolder of a photo that isn't directly in the selected folder.
- Marking, applying and clearing all work on the photos in view.

### Show (filter)

The Show section sits under the folder tree. It filters the strip or grid by mark (D-37). The choices are All, Unmarked, Delete, and one entry for each move target set in Settings. Each choice shows its count.

- The title bar and the status bar name the filter while it's on.
- Navigation, side by side and full view step only through the photos shown.
- A photo whose mark you change stays in view until you change the filter or the folder. That way a photo doesn't vanish while you're looking at it.
- Apply marks and Clear marks act only on the photos shown (D-38).

### Dragging in the picture

What a drag does depends on the mode.

| Where you are | A drag with the left button |
|---|---|
| Fit to the window, not cropping | Nothing. In full view, a click on the left or right quarter steps to the previous or next photo. |
| Zoomed in, not cropping | Pans the photo. Panning stops at the photo's edges (D-35). |
| Free crop | Draws a box, resizes it from an edge or corner, or moves it from inside. When zoomed in, holding the pointer near the edge of the view scrolls the photo (D-36). |
| Ratio crop | Slides the photo under the fixed frame (D-34). |

A drag with the middle button pans whenever the photo is zoomed in, in every mode.

### Browser view, strip layout

```
┌─────────────┬─────────────────────────────────────────┐
│ ▸ 2026      │                                         │
│  ▾ 12-14    │            picture (fit)                │
│    shoot-a  │                                         │
│    shoot-b  ├─────────────────────────────────────────┤
│             │ [ ][ ][■][ ][✕][ ][2][ ]  thumbnails    │
├─────────────┴─────────────────────────────────────────┤
│ DSCF1234  RAF+JPG · 1/250 f/2.8 ISO 400 │ 3 ✕ · 5 →    │
└───────────────────────────────────────────────────────┘
```

### Browser view, grid layout (FastStone style)

```
┌─────────────┬─────────────────────────────────────────┐
│ ▸ 2026      │ [ ] [ ] [ ] [■] [ ] [ ]                 │
│  ▾ 12-14    │ [✕] [ ] [ ] [ ] [2] [ ]                 │
│    shoot-a  │ [ ] [ ] [✕] [ ] [ ] [ ]                 │
├─────────────┤ [ ] [ ] [ ] [ ] [ ] [ ]                 │
│   preview   │ [ ] [1] [ ] [ ] [ ] [ ]                 │
│  (selected) │                                         │
├─────────────┴─────────────────────────────────────────┤
│ DSCF1234  RAF+JPG · 1/250 f/2.8 ISO 400 │ 3 ✕ · 5 →    │
└───────────────────────────────────────────────────────┘
```

On each thumbnail, ✕ means marked for delete and a digit means marked for that move target.

### Full view

```
┌───────────────────────────────────────────────────────┐
│                                                       │
│              picture fills the window                 │
│                                                       │
│ DSCF1234 · 1/250 f/2.8 ISO 400            ✕ delete    │ ← overlay, can be hidden
└───────────────────────────────────────────────────────┘
```

### Side by side

S shows two photos next to each other (D-26, D-29). If exactly two photos are selected with Ctrl/Cmd+click in the strip or grid, those two are shown. Otherwise it shows the current photo and the next one.

- One side is active, with a colored outline. Tab or a click switches sides.
- The arrow keys, A and D step the active side through the shoot. The other side stays put.
- Marks go to the active side's photo. After a mark, the active side steps to the next photo.
- Zoom and pan stay in step on both sides.
- In the strip or grid, the active photo has a solid outline and the other photo a dashed one.

### Crop

C starts crop mode (D-25). Crop mode has two kinds of crop.

**Free** is the default, and the only kind you draw by hand.
- A new free crop starts as a drag across the picture, which draws the box in one motion. Until the box is drawn, the picture is dimmed and a banner says to drag.
- Once the box is drawn, its edges and corners have handles that resize it.
- Dragging inside the box moves it. Dragging outside it draws a new box.

**Ratios** crop automatically. R steps from Free through 3:2, 1:1, 4:5 and 16:9, then back to Free.
- Each ratio crops to the largest centered box of that shape, and the view shows only the cropped photo as a preview.
- Dragging slides the photo under the frame (D-34). The outside of the photo shows dimmed while you drag.
- The ratio follows the photo's orientation, so 3:2 on a portrait photo is 2:3.
- Stepping back to Free keeps the last box, ready to adjust by hand.

In both kinds, scrolling and Z zoom (D-36). While drawing or resizing a free crop, holding the pointer near the edge of the view scrolls the zoomed photo. A middle-button drag pans. Enter saves the crop to the sidecar, Backspace removes it, and Esc cancels. Esc leaves zoom first, then crop mode. A saved crop shows as a dashed outline when shot details are on.

### Dialogs

A click outside a dialog closes it when nothing in it has changed (D-39). If you changed something, the dialog stays open and asks you to save or cancel. For the apply dialog, a change means leaving a group or a photo out of the plan. Esc always closes a dialog.

### Apply marks (dialog)

Ctrl/Cmd+Enter opens a plan of what will change, before anything changes. The plan groups photos by action: "Move to the trash", then one group per move target. Each group shows its photo and file counts and a thumbnail of every photo in it.

- The plan covers the photos in view, which includes subfolders. A checkbox adds the marks in other folders. When the plan spans more than one folder, each group names its folder (D-21).
- Unticking a group leaves the whole group out. Clicking a thumbnail leaves that one photo out (D-27).
- The Apply button shows how many photos it will act on.

### Clear marks (dialog)

The Clear marks button in the title bar removes every mark from the photos in view, after a confirmation (D-30). A checkbox adds the marks in other folders. Crops stay. Ctrl/Cmd+Z brings the cleared marks back.

## Key map (draft)

| Key | Action |
|---|---|
| ← / → or A / D | Previous / next photo |
| ↑ / ↓ | Previous / next row (grid) |
| Home / End | First / last photo |
| Enter | Switch between browser view and full view |
| Esc | Leave zoom, side by side, the selection or full view, in that order |
| Ctrl/Cmd+click | Select photos in the strip or grid |
| G | Switch between the strip and grid layouts |
| Z | Switch between fit and 100% zoom, centered on the mouse |
| Scroll / drag | Zoom / pan when zoomed in. Panning stops at the photo's edges (D-35) |
| Middle-button drag | Pan when zoomed in, in any mode, including crop mode |
| I | Show or hide the shot details overlay |
| X | Mark for delete (press again to clear) |
| 1–9 | Mark for move target 1–9 (press again to clear) |
| 0 | Clear the mark |
| Ctrl/Cmd+Z | Undo the last mark |
| Ctrl/Cmd+Enter | Review and apply marks |
| C | Crop (see [Crop](#crop) for the keys inside crop mode) |
| R | In crop mode, step through Free, 3:2, 1:1, 4:5 and 16:9 |
| S | Side by side |
| Tab | Switch the active side in side by side |
| E | Export |
| , | Settings |
| ? | Key map |

In full view, a click on the left or right quarter of the picture goes to the previous or next photo. A double-click in the middle leaves full view.

When ratings arrive (later tier), they use Alt+1–5, because 1–9 are taken by move targets.

## Settings

- Move targets 1–9 (name and folder)
- Auto-advance after marking
- Export presets: long edge in pixels, JPEG quality, output folder, file naming, and whether to apply the crop. GPS is always stripped.
- Which shot details the overlay shows
- Cache location and size limit
