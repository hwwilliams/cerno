#!/usr/bin/env bash
# Builds Cerno for Apple Silicon Macs (D-80) as target/dist/Cerno-<version>-arm64.dmg, holding
# Cerno.app and a link to Applications. Runs on macOS.
#
# The app gets an ad-hoc signature, since Apple Silicon runs no code without one. It has no
# Developer ID and isn't notarized, so macOS still blocks the first launch (D-80).
#
# CERNO_VERSION, when set, names the version in place of the one in Cargo.toml.
set -euo pipefail

root=$(cd "$(dirname "$0")/../.." && pwd)
cd "$root"

version=${CERNO_VERSION:-$(cargo metadata --no-deps --format-version 1 |
    jq -r '.packages[] | select(.name == "cerno-app") | .version')}
out=target/dist/Cerno-$version-arm64.dmg
work=target/macos
app=$work/Cerno.app

cargo build --release --locked -p cerno-app
if [[ $(lipo -archs target/release/cerno) != arm64 ]]; then
    echo "target/release/cerno isn't an arm64 binary" >&2
    exit 1
fi

rm -rf "$work"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
install -m 755 target/release/cerno "$app/Contents/MacOS/cerno"
sed "s/@VERSION@/$version/g" packaging/macos/Info.plist >"$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

# The icon set, scaled down from the 512 px icon. Each size has a double-size @2x copy, except
# 512, which would need a 1024 px source.
iconset=$work/cerno.iconset
mkdir -p "$iconset"
icon() {
    sips -z "$1" "$1" packaging/cerno.png --out "$iconset/$2" >/dev/null
}
for size in 16 32 128 256 512; do
    icon "$size" "icon_${size}x${size}.png"
    if ((size < 512)); then
        icon $((size * 2)) "icon_${size}x${size}@2x.png"
    fi
done
iconutil --convert icns --output "$app/Contents/Resources/cerno.icns" "$iconset"

codesign --force --sign - "$app"
codesign --verify --strict "$app"

stage=$work/dmg
mkdir -p "$stage" target/dist
cp -R "$app" "$stage/"
ln -s /Applications "$stage/Applications"
rm -f "$out"
hdiutil create -volname "Cerno $version" -srcfolder "$stage" -format UDZO "$out"
echo "$out"
