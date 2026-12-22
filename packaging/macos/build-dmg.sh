#!/usr/bin/env bash
# Builds Cerno for Apple Silicon Macs (D-80) as target/dist/Cerno-<version>-arm64.dmg, holding
# Cerno.app and a link to Applications. Runs on macOS.
#
# The app gets an ad-hoc signature, since Apple Silicon runs no code without one. It has no
# Developer ID and isn't notarized, so macOS still blocks the first launch (D-80).
#
# CERNO_VERSION, when set, names the version in place of the one in Cargo.toml.
# CERNO_NOTICES, when set, is a notices file made earlier. Otherwise this script makes it.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

metadata=$(cargo metadata --no-deps --format-version 1)
version=${CERNO_VERSION:-$(jq -r '.packages[] | select(.name == "cerno-app") | .version' <<<"$metadata")}
# The version goes into file names, so only a plain version with an optional suffix will do.
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$ ]]; then
    echo "Not a version Cerno can use in a file name: '$version'" >&2
    exit 1
fi
binary=$(jq -r .target_directory <<<"$metadata")/release/cerno
out=target/dist/Cerno-$version-arm64.dmg
work=target/macos
app=$work/Cerno.app

notices=${CERNO_NOTICES:-$(packaging/notices/build-notices.sh)}
cargo build --release --locked -p cerno-app
if [[ $(lipo -archs "$binary") != arm64 ]]; then
    echo "$binary isn't an arm64 binary" >&2
    exit 1
fi

rm -rf "$work"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 "$binary" "$app/Contents/MacOS/cerno"
# CFBundleVersion takes numbers only, so a test build's suffix goes in the short version alone.
plist=$app/Contents/Info.plist
cp packaging/macos/Info.plist "$plist"
plutil -replace CFBundleShortVersionString -string "$version" "$plist"
plutil -replace CFBundleVersion -string "${version%%-*}" "$plist"
plutil -lint "$plist"

# The logo's icon file holds every size macOS uses, up to 1024 px (D-96).
cp assets/logo/cerno.icns "$app/Contents/Resources/cerno.icns"
# The licence notices of everything built into Cerno (#24).
install -m 644 "$notices" "$app/Contents/Resources/notices.txt"

codesign --force --sign - "$app"
codesign --verify --strict "$app"

stage=$work/dmg
mkdir -p "$stage" target/dist
mv "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$out"
hdiutil create -volname "Cerno $version" -srcfolder "$stage" -format UDZO "$out"
echo "$out"
