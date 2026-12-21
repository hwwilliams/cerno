# Cerno: UI

Draft. The key map and layouts get tested in a clickable mockup before any code is written. The mockup is [docs/mockup/index.html](mockup/index.html). A private copy is at https://claude.ai/artifact/SFP1tXKSx1o7UFSAZnK2sr.

## Views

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

S shows two photos next to each other (D-26). If exactly two photos are selected with Ctrl/Cmd+click in the strip or grid, those two are shown. Otherwise it shows the current photo and the next one.

- One side is active, with a colored outline. Tab or a click switches sides.
- The arrow keys, A and D step the active side through the shoot. The other side stays put.
- Marks go to the active side's photo. After a mark, the active side steps to the next photo.
- Zoom and pan stay in step on both sides.
- In the strip or grid, the active photo has a solid outline and the other photo a dashed one.

### Crop

C starts crop mode (D-25). Dragging across the picture draws a new crop box in one motion. There are no edges to grab.

- Space + drag moves the box.
- R steps through the aspect ratios: Free, 3:2, 1:1, 4:5 and 16:9. The ratio follows the photo's orientation, so 3:2 on a portrait photo is 2:3.
- A new crop starts with the last aspect ratio used.
- Enter saves the crop to the sidecar, Backspace removes it, and Esc cancels.
- A saved crop shows as a dashed outline when shot details are on.

### Apply marks (dialog)

Ctrl/Cmd+Enter opens a plan of what will change, before anything changes. The plan groups photos by action: "Move to the trash", then one group per move target. Each group shows its photo and file counts and a thumbnail of every photo in it.

- The plan covers the current folder. A checkbox adds the marks in other folders, and the groups then name their folder (D-21).
- Unticking a group leaves the whole group out. Clicking a thumbnail leaves that one photo out (D-27).
- The Apply button shows how many photos it will act on.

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
| Scroll / drag | Zoom / pan |
| I | Show or hide the shot details overlay |
| X | Mark for delete (press again to clear) |
| 1–9 | Mark for move target 1–9 (press again to clear) |
| 0 | Clear the mark |
| Ctrl/Cmd+Z | Undo the last mark |
| Ctrl/Cmd+Enter | Review and apply marks |
| C | Crop (see [Crop](#crop) for the keys inside crop mode) |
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
