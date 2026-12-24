## Install

**Linux (x86_64):** download the file for your system. Each one needs glibc 2.35 or later, as on Ubuntu 22.04. Install a package from the folder it's in, with `<version>` replaced by the version in its name:

| System | File | Command |
| --- | --- | --- |
| Debian, Ubuntu | `.deb` | `sudo apt install ./Cerno-<version>-x86_64.deb` |
| Fedora | `.rpm` | `sudo dnf install ./Cerno-<version>-x86_64.rpm` |
| openSUSE | `.rpm` | `sudo zypper install --allow-unsigned-rpm ./Cerno-<version>-x86_64.rpm` |
| Arch | `.pkg.tar.zst` | `sudo pacman -U ./Cerno-<version>-x86_64.pkg.tar.zst` |
| Any other | `.AppImage` | `chmod +x Cerno-<version>-x86_64.AppImage`, then run the file |

The AppImage updates itself. Cerno from a package tells you about a new version, and you then download and install the new package the same way. If the AppImage won't start on a system without FUSE, run it with `--appimage-extract-and-run`.

**macOS (Apple Silicon):** open the `.dmg` and drag Cerno to Applications. Cerno isn't signed by Apple, so macOS blocks it the first time:

1. Open Cerno, and close the warning that appears.
2. Open System Settings › Privacy & Security, and scroll down to Security.
3. Click Open Anyway beside Cerno, and confirm.

After that, Cerno opens like any other app.

## Signatures

Each file to install has a `.minisig` file beside it, which holds its signature. Cerno checks it before it updates itself to a new version. The packages aren't signed in any other way, which is why openSUSE needs `--allow-unsigned-rpm`. To check a file yourself, install minisign 2 and run:

```
minisign -V -P U0wEMSufJYpb91LOthvV/7Ii0Hwo6KNkXLVc85gbUIgnELLuSZa9LPER -m <file> -x <file>.minisig
```

## Licences

Cerno is free software under the GPL, version 3 or any later version. The notices file names the software it's built with and gives the licence of each part. Each download has a copy of it inside.
