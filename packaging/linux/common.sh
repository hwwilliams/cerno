# Shared by build-appimage.sh and build-packages.sh, which source it. It goes to the top of the
# repository and sets `version`. `stage` builds Cerno and lays out its files.
#
# CERNO_VERSION, when set, names the version in place of the one in Cargo.toml.
# shellcheck shell=bash

cd "$(dirname "${BASH_SOURCE[0]}")/../.." || exit
# The modes of the folders and files in the packages.
umask 022

if [[ $(uname -m) != x86_64 ]]; then
    echo "This script builds for x86_64 Linux, so it runs on an x86_64 machine." >&2
    exit 1
fi

metadata=$(cargo metadata --no-deps --format-version 1)
version=${CERNO_VERSION:-$(jq -r '.packages[] | select(.name == "cerno-app") | .version' <<<"$metadata")}
# The version goes into file names, so only a plain version with an optional suffix will do. The
# suffix starts with a letter, since Arch puts it right after the version.
if [[ ! $version =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[A-Za-z][0-9A-Za-z.-]*)?$ ]]; then
    echo "Not a version Cerno can use in a file name: '$version'" >&2
    exit 1
fi

# The time of the commit, so two builds of it have the same times. libjpeg-turbo also puts this date
# in the program. Both scripts need the same time, because Cargo compiles Cerno again when it changes.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH

# Builds Cerno, and puts its files in the folder $1 as they go on a system. The AppImage and the
# packages hold the same files. CERNO_NOTICES, when set, names licence notices that are made already.
stage() {
    local files=$1 share=$1/usr/share notices size
    notices=${CERNO_NOTICES:-$(packaging/notices/build-notices.sh)}
    cargo build --release --locked -p cerno-app
    rm -rf "$files"
    install -D -m 755 "$(jq -r .target_directory <<<"$metadata")/release/cerno" "$files/usr/bin/cerno"
    install -D -m 644 packaging/linux/cerno.desktop "$share/applications/cerno.desktop"
    # The icon at each standard size, and as SVG for any other (D-96).
    for size in 16 32 48 64 128 256 512; do
        install -D -m 644 "assets/logo/png/cerno-icon-$size.png" \
            "$share/icons/hicolor/${size}x${size}/apps/cerno.png"
    done
    install -D -m 644 assets/logo/svg/cerno-icon.svg "$share/icons/hicolor/scalable/apps/cerno.svg"
    install -D -m 644 "$notices" "$share/doc/cerno/notices.txt"
    install -m 644 LICENSE "$share/doc/cerno/LICENSE"
}
