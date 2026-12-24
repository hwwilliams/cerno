## Install

**Linux (x86_64):** download the `.AppImage`, make it executable with `chmod +x`, and run it. It needs glibc 2.35 or later, as on Ubuntu 22.04. If it won't start on a system without FUSE, run it with `--appimage-extract-and-run`.

**macOS (Apple Silicon):** open the `.dmg` and drag Cerno to Applications. Cerno isn't signed by Apple, so macOS blocks it the first time:

1. Open Cerno, and close the warning that appears.
2. Open System Settings › Privacy & Security, and scroll down to Security.
3. Click Open Anyway beside Cerno, and confirm.

After that, Cerno opens like any other app.

## Signatures

The AppImage and the `.dmg` each have a `.minisig` file beside them, which holds the file's signature. Cerno checks it before it updates itself to a new version. To check a file yourself, install minisign 2 and run:

```
minisign -V -P U0wEMSufJYpb91LOthvV/7Ii0Hwo6KNkXLVc85gbUIgnELLuSZa9LPER -m <file> -x <file>.minisig
```

## Licences

Cerno is free software under the GPL, version 3 or any later version. The notices file names the software it's built with and gives the licence of each part. Each download has a copy of it inside.
