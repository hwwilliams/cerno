# Cerno: XMP sidecars

Cerno keeps every mark and crop in an XMP sidecar next to the photo (D-05, D-16). An XMP sidecar is a small XML text file. It describes the photo without changing the photo. Cerno never writes into a JPEG or RAF file.

## One sidecar per photo

A RAF and a JPEG with the same base name count as one photo (D-01), and they share one sidecar. The sidecar takes the base name with an `.xmp` extension, which is Adobe's naming:

```
2026-12-20_0001.raf
2026-12-20_0001.jpg
2026-12-20_0001.xmp
```

A photo with only a RAF or only a JPEG gets a sidecar with the same naming.

## What it holds

A photo has at most one mark: delete, or one move target. It can also have a crop and a border.

| What | Field | Value |
|---|---|---|
| Delete mark | `xmp:Rating` | `-1`, the standard "rejected" rating |
| Move mark | `cerno:MoveTarget` | The target's folder as written in Settings, such as `./picks` (D-41) |
| Crop | `crs:HasCrop`, `crs:CropLeft`, `crs:CropTop`, `crs:CropRight`, `crs:CropBottom`, `crs:CropAngle` | Edges as fractions of the photo's width and height. These are Adobe Camera Raw's crop fields. |
| Border | `cerno:BorderColour`, `cerno:BorderWidth`, `cerno:BorderShape`, `cerno:BorderText` | The border's colour, its width as a fraction of the long side, its shape, and which shot details it shows (D-56). Other apps ignore these fields. |

A move mark stores the folder, not the key number. Changing which folder a key points to in Settings then leaves older marks pointing where they were made.

The `cerno:` namespace URI is still to be chosen.

A photo marked for target 1 with a crop:

```xml
<x:xmpmeta xmlns:x="adobe:ns:meta/">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:cerno="(to be chosen)"
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
    cerno:MoveTarget="./picks"
    crs:HasCrop="True" crs:CropLeft="0.10" crs:CropTop="0.05"
    crs:CropRight="0.80" crs:CropBottom="0.95" crs:CropAngle="0"/>
 </rdf:RDF>
</x:xmpmeta>
```

## When Cerno writes it

- **On every change.** Cerno writes the sidecar as soon as a mark, crop or border changes, so closing the app or a crash loses nothing.
- **Only when needed.** A photo that never gets a mark, crop or border never gets a sidecar.
- **Alongside other apps.** If another app already wrote the sidecar, Cerno keeps every field it doesn't own and changes only its own.
- **When the last mark, crop or border is cleared.** Cerno removes its own fields. If Cerno created the file and nothing else is left in it, Cerno deletes the file. Cerno never deletes a sidecar that another app wrote (D-42).

## What happens to it

- **Applying a delete** sends the RAF, the JPEG and the sidecar to the system trash together (D-03).
- **Applying a move** moves all three to the target folder and removes the move mark from the sidecar. The crop and border stay.
- **Export** reads the crop and border from the sidecar. It applies the crop first, then adds the border around it (D-04, D-56).
- **The cache.** Any database Cerno keeps only makes folders open faster. The sidecars hold the real data, so deleting the cache loses nothing (D-05).

## Other apps

Which apps can read Cerno's sidecars is expected behavior, still to be confirmed by testing:

- **Adobe Bridge** shows `xmp:Rating -1` as Rejected.
- **Lightroom** keeps its pick and reject flags in its own catalog, not in XMP. It's not expected to show Cerno's delete marks.
- **digiKam** reads ratings from XMP sidecars, and has a setting for sidecars named like Adobe's.
- **darktable** treats a rating of -1 as rejected. It reads only its own sidecars, named `2026-12-20_0001.raf.xmp`, so it doesn't see Cerno's file without a manual import (D-16).
- **Crops** are read only by Adobe apps, through the `crs:` fields.
- **Move marks** are Cerno's own, and no other app reads them.
