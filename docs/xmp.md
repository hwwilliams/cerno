# Cerno: XMP sidecars

Cerno keeps every mark and crop in an XMP sidecar next to the photo (D-05, D-16). An XMP sidecar is a small XML text file. It describes the photo without changing the photo. Cerno never writes into the photo's own files.

## One sidecar per photo

A RAF and a JPEG with the same base name count as one photo (D-01), and they share one sidecar. The sidecar takes the base name with an `.xmp` extension, which is Adobe's naming:

```
2026-12-20_0001.raf
2026-12-20_0001.jpg
2026-12-20_0001.xmp
```

A photo with only a RAF or only a JPEG gets a sidecar with the same naming. When two sidecars differ only in the letter case of `.xmp`, such as `a.XMP` and `a.xmp`, the first in byte order is the photo's sidecar, as with two JPEGs (D-72). Cerno reads and writes only that one. It passes over a link to a missing file when the other one is a real file. A duplicate (D-72) has no sidecar of its own, so it can't be marked, turned or cropped, or have a border (D-86). A view-only file, such as a GIF, has none either (D-180).

When TIFF, PNG and WebP files can be marked, the sidecar of each has its whole file name, such as `2026-12-20_0001.tif.xmp` (D-193).

When Cerno shows other cameras' raw files, their sidecars are named as a RAF's is (D-200). A DNG's sidecar has the whole file name, such as `IMG_1.dng.xmp`, also when a JPEG is paired with the DNG. When `IMG_1.xmp` is already there, Cerno uses that file instead (D-201).

## What it holds

A photo has at most one mark: delete, or one move target. It can also have a crop, a border and a turn. If another app adds `xmp:Rating -1` to a sidecar that holds a move mark, Cerno shows the move mark (D-87).

| What | Field | Value |
|---|---|---|
| Delete mark | `xmp:Rating` | `-1`, the standard "rejected" rating |
| Move mark | `cerno:MoveTarget` | The target's folder as written in Settings, such as `./picks` (D-41) |
| Rating before a delete mark | `cerno:RatingBefore` | The rating another app gave the photo, put back when the delete mark is cleared (D-84) |
| Made by Cerno | `cerno:Created` | `True` in a sidecar Cerno created, so Cerno may delete it once it's empty (D-88). It stays while the photo has a mark, a turn, a crop or a border, also a turn or a crop another app wrote. It also stays while there is a turn, a crop or a border that can't be read. A crop that another app has switched off doesn't count |
| Declared by Cerno | `cerno:AddedXmp` | `True` when Cerno declared the `xmp:` namespace for its delete mark, so it removes the declaration once the sidecar has no rating (D-90) |
| Declared by Cerno for a turn | `cerno:AddedTiff` | `True` when Cerno declared the `tiff:` namespace for its turn, so it removes the declaration when the photo is turned back (D-90) |
| Declared by Cerno for a crop | `cerno:AddedCrs` | `True` when Cerno declared the `crs:` namespace for its crop, so it removes the declaration when the crop is cleared (D-90) |
| Crop | `crs:HasCrop`, `crs:CropLeft`, `crs:CropTop`, `crs:CropRight`, `crs:CropBottom`, `crs:CropAngle` | Whether there is a crop, its edges and its angle. [The crop](#the-crop) says how they are measured. These are Adobe Camera Raw's crop fields. |
| Border | `cerno:BorderColour`, `cerno:BorderWidth`, `cerno:BorderShape`, `cerno:BorderLayout`, `cerno:BorderText` | The border's colour, width and shape, how its text is laid out, and which shot details it shows (D-56). [The border](#the-border) says how they are written. Other apps ignore these fields. |
| Turn | `tiff:Orientation` | The EXIF orientation value after the turn, from 1 to 8 (D-105). Cerno writes it only when the turn differs from the camera's orientation. Whichever app wrote it, Cerno shows the photo turned by it. |

A move mark stores the folder, not the key number. Changing which folder a key points to in Settings then leaves older marks pointing where they were made.

The `cerno:` namespace URI is `https://github.com/hwwilliams/cerno/xmp/1.0/` (D-83).

A photo marked for target 1 with a crop:

```xml
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:cerno="https://github.com/hwwilliams/cerno/xmp/1.0/"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    cerno:Created="True"
    cerno:MoveTarget="./picks" cerno:AddedCrs="True"
    crs:HasCrop="True" crs:CropLeft="0.1" crs:CropTop="0.05"
    crs:CropRight="0.8" crs:CropBottom="0.95" crs:CropAngle="0"/>
 </rdf:RDF>
</x:xmpmeta>
```

## The crop

The edges are fractions of the photo's width and height, with up to six decimals. The left and top edges of the photo are 0, and the right and bottom edges are 1.

- **Measured before any turn.** The edges count on the picture as the photo's files store it, before the EXIF orientation turns it. Adobe's apps measure them the same way, and so does darktable's import of Lightroom sidecars. This was checked on 2026-12-25 with six photos that Lightroom or Camera Raw had cropped without a tilt. Five were stored on their side and one was mirrored. In all six, the part that the sidecar's edges keep before the turn was the part in Adobe's own export. Cerno's export of one of them had the same size and showed the same part. A portrait photo is often stored on its side, so its `crs:CropLeft` can be an edge that shows at the top or the bottom. Because of this, a saved crop turns with the photo (D-105), and a turn leaves the crop's fields as they are.
- **A JPEG that an editor turned upright.** The crop's edges and `tiff:Orientation` still count on the picture as the camera stored it (D-97). The pair's RAF keeps that layout. Without the RAF, the thumbnail inside a Fujifilm JPEG may still give it.
- **Only when it's on.** The photo has a crop when `crs:HasCrop` is `True`. When it's `False`, another app has switched the crop off, and it counts as no crop.
- **Only when it can be read.** A crop with a missing edge can't be read. Neither can a straight one with no picture left between two edges, or one without `crs:HasCrop`. Cerno doesn't apply such a crop, and leaves its fields as they are until the user saves a crop or removes it ([crop mode](ui.md#crop)).
- **Never tilted.** Cerno writes `crs:CropAngle="0"`, because its crops are straight. Lightroom can also tilt a crop. Cerno leaves a tilted crop in the sidecar as it is, and doesn't apply it, so the photo is exported whole (D-184).

## The border

A photo has a border when all five fields are there and can be read:

- **`cerno:BorderColour`** is `#` and six hexadecimal digits, two each for red, green and blue. White is `#ffffff`.
- **`cerno:BorderWidth`** is a fraction of the photo's long side, with up to six decimals. It goes from 0 to 0.12 (D-57), so 4% is `0.04`. A number outside that range counts as the nearest one inside it.
- **`cerno:BorderShape`** is `even`, `1:1`, `4:5` or `3:4`.
- **`cerno:BorderLayout`** is `tiers`, `columns`, `card` or `bar`. They stand for Tiers, Two columns, Recipe card and Bottom bar (D-59, D-63).
- **`cerno:BorderText`** lists the shot details that the border shows, with a space between them: `camera`, `exposure`, `recipe`, `film`, `settings`, `date` and `file`. The recipe's name is `recipe`, and its settings are `settings`. A border without text has an empty list.

When one of the fields is missing or can't be read, the photo counts as having no border. The mark, the turn and the crop are read all the same. The border's fields then stay as they are until a border is saved or removed.

## When Cerno writes it

- **On every change.** Cerno writes the sidecar as soon as a mark, crop, border or turn changes. The write runs in the background, and closing the window waits for it.
- **Whole or not at all.** Cerno writes the new sidecar to a hidden file in the same folder. That file then takes the old one's place in one step. A crash leaves either the old sidecar or the new one. The exceptions are the disks in the next point.
- **Never over a save from another app.** Another app can save the sidecar after Cerno has read it. Cerno looks again just before it writes, and once more at the old file after the new one has its name. When the other app has saved, its file stays, and Cerno makes its change to that one. A sidecar that appears where there was none is kept the same way.
  - Some disks can't swap two files in one step, such as many network drives. There Cerno moves the old sidecar into a hidden folder, looks at it there, and gives the new one the name only while no other file has it. Cerno's own reads wait for the name to come back. Another app that looks in that moment finds no sidecar.
  - On such a disk, another app that has the old sidecar open can still save into it while the new one takes the name. Cerno then removes its new file, gives the old one its name back, and makes its change again on top of it.
  - A Cerno that is killed while the old sidecar is aside leaves it in the hidden folder. It gets its name back when Cerno next opens the folder that holds the file, which for a link is the folder of the file it leads to.
  - The kind of disk that D-210 describes, such as an exFAT card on a Mac, can't refuse to replace a file. An empty file takes the name first, and the sidecar is then renamed over it, so a file that another app saves between the last look and that rename is replaced. A kill at that point leaves the empty file, which Cerno can't read as a sidecar. The old sidecar is still in the hidden folder, and it comes back once you delete the empty file and open the folder again.
- **Only when needed.** A photo that never gets a mark, crop, border or turn never gets a sidecar.
- **Alongside other apps.** If another app already wrote the sidecar, Cerno keeps every field it doesn't own and changes only its own. Every other byte of the file stays as it was (D-85).
- **Over another app's crop.** A new crop replaces a straight crop that another app wrote, and clearing the crop removes its fields. Other `crs:` fields stay.
- **Over another app's rating.** A delete mark replaces the photo's rating with -1, and keeps the old rating in `cerno:RatingBefore`. Clearing the mark puts the old rating back (D-84). A kept rating of -1 is dropped instead, since putting it back would leave the photo marked for delete.
- **Back at the camera's orientation.** Cerno removes `tiff:Orientation`, also when another app wrote it.
- **When the last mark, crop, border or turn is cleared.** Cerno removes its own fields. If Cerno created the file (`cerno:Created`, D-88) and nothing else is left in it, Cerno deletes the file. Anything another app added keeps the file, even a comment or an attribute outside the properties. White space alone doesn't. Cerno never deletes a sidecar that another app wrote (D-42).
- **When the photo goes away during the write.** Another app can move or delete the photo's files while Cerno writes the sidecar. The window then says that the photo isn't there any more.
  - Cerno puts the old sidecar back, so nothing that other apps saved in it is lost. That can leave a sidecar without its photo.
  - A sidecar that this write created is deleted. It stays when the photo is a link to a file that can't be found, since that file's disk may only be disconnected.
  - A sidecar that went away with its photo doesn't come back.
  - A sidecar that Cerno created is still deleted when the write clears the last thing in it.
  - A sidecar that another app has changed since the write stays as it is.
- **Through a link.** A sidecar that is a link to a file is written through the link. Cerno never deletes a sidecar through a link, and empties one it created instead (D-91).
- **Never over another photo's sidecar.** On a disk that ignores letter case, `dscf0001.xmp` is the same file as `DSCF0001.xmp`. Cerno won't mark, turn or crop `dscf0001.jpg` there while `DSCF0001.RAF` has the sidecar (D-93).
- **Never into a file it can't read back.** Taking a field out joins the text on either side of it, which could leave text that isn't well-formed XML. Cerno then leaves the sidecar as it is, and the window says that the mark can't be saved.
- **Never when read-only.** Cerno leaves a read-only sidecar as it is, and its photo can't be marked, turned or cropped, or get a border (D-92).

## When Cerno reads it

- **Only when it is well-formed XML with namespaces.** Cerno can't read a sidecar that breaks one of XML's rules, such as two attributes with no space between them. It can't read one with a DTD either, because the entities a DTD declares could make other apps see fields that Cerno doesn't. The same goes for a sidecar with a second byte order mark, a prefix that nothing declares, or a name with two colons. It also goes for one that declares the prefix `xmlns`, or that binds `xml` to another namespace. Writing to it could leave a file that no app reads, so Cerno leaves it as it is. Its photo then shows that the mark can't be read, and can't be marked, turned or cropped, or get a border.
- **Never as missing when it's a link to a missing file.** The photo's mark, crop, border and turn aren't known then, so its sidecar counts as one that can't be read. Export then does [what it does for any sidecar that can't be read](ui.md#export-dialog), and Cerno writes no new one. A photo with no sidecar at all is exported.
- **When its photo comes into view.** Cerno reads the mark, the turn, the crop and the border in the background.
- **When another app changes it.** Cerno reads it again while the folder is open (D-103). A mark made in Cerno that is still waiting to be written stays, and is then written over the other app's change. When the sidecar is a link, a change to the file it leads to shows [a few seconds later](ui.md#folder-tree).

## What happens to it

- **Applying a delete** sends the RAF, the JPEG and the sidecar to the system trash together (D-03, D-130). The sidecar keeps the delete mark, so a restored photo is still marked.
- **Applying a move** moves all three to the target folder and removes the move mark from the sidecar. The crop, border and turn stay, and so does a rating from another app. When one of the three can't be moved, all of them stay where they were (D-128).
- **Export** reads the crop and border from the sidecar. It applies the crop first, then adds the border around it (D-04, D-56).
- **The cache.** Any database Cerno keeps can be thrown away. The sidecars hold the real data, so deleting the cache loses no marks (D-05).

## Other apps

Which apps can read Cerno's sidecars is expected behavior, still to be confirmed by testing:

- **Adobe Bridge** shows `xmp:Rating -1` as Rejected.
- **Lightroom** keeps its pick and reject flags in its own catalog, not in XMP. It's not expected to show Cerno's delete marks. It's also expected to ignore a sidecar with a DNG's whole file name (D-201). Only reports from users say so.
- **digiKam** reads ratings from XMP sidecars, and has a setting for sidecars named like Adobe's.
- **darktable** treats a rating of -1 as rejected. It reads only its own sidecars, named `2026-12-20_0001.raf.xmp`, so it doesn't see Cerno's file without a manual import (D-16). A sidecar with the photo's whole file name is the exception, such as that of a DNG or a TIFF (D-193, D-201). It has the name that darktable uses, so the two apps will share that file.
- **Crops** are read only by Adobe apps, through the `crs:` fields. Cerno reads the crops that Adobe apps write, which was checked ([The crop](#the-crop)). Whether Lightroom shows a crop that Cerno wrote is still untested.
- **Turns** use the standard `tiff:Orientation` field, which Adobe apps are expected to read.
- **Move marks** are Cerno's own, and no other app reads them.
