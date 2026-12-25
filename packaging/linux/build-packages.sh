#!/usr/bin/env bash
# Builds Cerno's packages for x86_64 Linux (D-175), as Cerno-<version>-x86_64 with .deb for Debian
# and Ubuntu, .rpm for Fedora and openSUSE, and .pkg.tar.zst for Arch. They hold the same files as
# the AppImage, and go to target/dist or to the folder given.
#
# It needs dpkg-deb, rpmbuild, and Docker for the Arch package. CONTAINER names another program
# to use in place of Docker, such as podman. Build on the oldest glibc the packages should run on.
#
# Usage: packaging/linux/build-packages.sh [folder]
set -euo pipefail

# A folder that's given is one in the caller's folder, which common.sh leaves.
out=${1:+$(realpath -m "$1")}
# shellcheck source=packaging/linux/common.sh
source "$(dirname "$0")/common.sh"
out=${out:-$PWD/target/dist}

# Arch has no other way to run makepkg, and this image has it. A newer image is only needed when
# Arch changes its package format. test-package.sh installs the package on today's Arch.
arch_image=docker.io/library/archlinux:base-devel@sha256:754e5935939a70ad97ee24578ecab61bd0d04575d9d6ad0a4063bda57c825d36

# Each package names Cerno and its page as its maker, and holds no name of a person or a computer.
maker='Cerno <https://github.com/hwwilliams/cerno>'
name=Cerno-$version-x86_64
# Each version has its own, so two can be built at once.
work=$PWD/target/packages/$version
files=$work/files
# The time of the commit, so two builds of it have the same times.
SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
export SOURCE_DATE_EPOCH

# A test build such as 0.2.0-rc.1 sorts before 0.2.0. The .deb and the .rpm mark that with a `~`,
# and Arch with a letter right after the number. A second `-` would start the package's own number.
package_version=${version/-/\~}
package_version=${package_version//-/.}

rm -rf "$work"
mkdir -p "$out"
stage "$files"
# The newest glibc that the program asks for, such as 2.35. rpmbuild finds it by itself.
glibc=$(objdump -T "$files/usr/bin/cerno" | grep -oP 'GLIBC_\K[0-9.]+' | sort -V | tail -n 1)

deb=$work/deb
mkdir -p "$deb/DEBIAN"
cp -a "$files/." "$deb"
(cd "$deb" && find usr -type f -print0 | sort -z | xargs -0 md5sum) >"$deb/DEBIAN/md5sums"
# Cerno links to libc6 and libgcc-s1, and opens the libraries in the others while it runs.
# libegl1 can come without Mesa's OpenGL driver, so that one is recommended. desktop-file-utils
# refreshes the system's list of apps that open photos whenever a package changes it (D-176).
cat >"$deb/DEBIAN/control" <<END
Package: cerno
Version: $package_version
Architecture: amd64
Maintainer: $maker
Installed-Size: $(du -sk --apparent-size "$files" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libdbus-1-3, libegl1, libfontconfig1, libvulkan1, libwayland-client0, libwayland-egl1, libx11-6, libx11-xcb1, libxcb1, libxcursor1, libxi6, libxkbcommon-x11-0, libxkbcommon0, hicolor-icon-theme
Recommends: ca-certificates, desktop-file-utils, libgl1-mesa-dri, xdg-desktop-portal, xdg-utils
Section: graphics
Priority: optional
Homepage: https://github.com/hwwilliams/cerno
Description: Sort through JPEG and Fujifilm RAF shoots
 Cerno is a photo browser for large shoots of JPEG and Fujifilm RAF files. It
 marks photos to delete or to move to a folder, and then applies all the marks.
END
# Debian 12 and later can read zstd too, but xz opens everywhere.
dpkg-deb --root-owner-group -Zxz --build "$deb" "$out/$name.deb"

rpmbuild -bb --target x86_64 packaging/linux/cerno.spec \
    --define "_topdir $work/rpm" \
    --define "cerno_version $package_version" \
    --define "packager $maker" \
    --define "cerno_files $files" \
    --define "_buildhost cerno" \
    --define "use_source_date_epoch_as_buildtime 1" \
    --define "clamp_mtime_to_source_date_epoch 1" \
    --define "_binary_payload w19.zstdio"
mv "$work/rpm/RPMS/x86_64/"*.rpm "$out/$name.rpm"

# makepkg refuses to run as root, so it runs as nobody, in a folder of its own.
mkdir "$work/arch"
"${CONTAINER:-docker}" run --rm --network none \
    --volume "$work:/work" --volume "$PWD/packaging/linux/PKGBUILD:/PKGBUILD:ro" \
    --env SOURCE_DATE_EPOCH --env PACKAGER="$maker" \
    --env CERNO_ARCH_VERSION="${package_version/\~/}" --env CERNO_FILES=/work/files \
    "$arch_image" bash -euc '
        install -d -o nobody /build
        cp /PKGBUILD /build
        cd /build
        runuser -u nobody -- env HOME=/build makepkg --nodeps
        cp ./*.pkg.tar.zst /work/arch'
mv "$work/arch/"*.pkg.tar.zst "$out/$name.pkg.tar.zst"

rm -rf "$work"
printf '%s\n' "$out/$name".{deb,rpm,pkg.tar.zst}
