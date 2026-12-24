#!/usr/bin/env bash
# Builds Cerno's AppImage for x86_64 Linux (D-79) as target/dist/Cerno-<version>-x86_64.AppImage.
# The licence notices go beside it as Cerno-<version>-notices.txt, for the release (#24).
#
# The binary links only to glibc and libgcc. eframe opens the display and OpenGL libraries while
# it runs, and those come from the user's system, so the AppImage holds just the binary, its
# desktop entry, its icon, the licence and the notices. Build on the oldest glibc the AppImage
# should run on.
#
# CERNO_VERSION, when set, names the version in place of the one in Cargo.toml.
set -euo pipefail

# shellcheck source=packaging/linux/common.sh
source "$(dirname "$0")/common.sh"

# appimagetool and the AppImage runtime it embeds, pinned and checked. The runtime's licences are in
# packaging/notices/extra/appimage-runtime.txt.
tool_url=https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage
tool_sha=ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sha=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

out=target/dist/Cerno-$version-x86_64.AppImage
tools=target/appimage-tools
appdir=target/appimage/Cerno.AppDir

fetch() {
    local url=$1 sha=$2 file=$3
    if [[ ! -f $file ]] || ! echo "$sha  $file" | sha256sum --check --status; then
        curl --proto =https --tlsv1.2 --fail --silent --show-error --location --output "$file" "$url"
        echo "$sha  $file" | sha256sum --check --quiet
    fi
}
mkdir -p "$tools"
fetch "$tool_url" "$tool_sha" "$tools/appimagetool"
fetch "$runtime_url" "$runtime_sha" "$tools/runtime-x86_64"
chmod +x "$tools/appimagetool"

stage "$appdir"
# appimagetool wants the desktop entry and icon at the top, and AppRun as the entry point.
ln -s usr/share/applications/cerno.desktop "$appdir/cerno.desktop"
ln -s usr/share/icons/hicolor/512x512/apps/cerno.png "$appdir/cerno.png"
ln -s usr/bin/cerno "$appdir/AppRun"

mkdir -p target/dist
# Unpacking appimagetool instead of mounting it means the build needs no FUSE.
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$tools/appimagetool" --no-appstream \
    --runtime-file "$tools/runtime-x86_64" "$appdir" "$out"
cp "$appdir/usr/share/doc/cerno/notices.txt" "target/dist/Cerno-$version-notices.txt"
echo "$out"
