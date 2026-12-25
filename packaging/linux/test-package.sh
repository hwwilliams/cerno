#!/usr/bin/env bash
# Tests one of Cerno's packages on a fresh system (D-175). It installs an older package, upgrades
# to the new one, opens photos in Cerno on a virtual screen as a file manager does, and uninstalls it. It changes the system it
# runs on, so it runs only as root in a throwaway container, such as:
#
#   docker run --rm --volume "$PWD:/cerno:ro" ubuntu:22.04 /cerno/packaging/linux/test-package.sh \
#       /cerno/target/older/Cerno-0.0.0-x86_64.deb /cerno/target/dist/Cerno-0.1.0-x86_64.deb
#
# Usage: packaging/linux/test-package.sh <older package> <package>
set -euo pipefail

older=$(realpath "$1")
package=$(realpath "$2")

# Docker makes the first file and Podman the second.
if [[ ! -e /.dockerenv && ! -e /run/.containerenv ]]; then
    echo "This installs and removes packages, so it only runs in a container." >&2
    exit 1
fi

fail() {
    echo "FAILED: $*" >&2
    exit 1
}
step() {
    echo "== $*"
}

# install_package has the command from packaging/release-notes.md, with the answer yes. The older
# package comes in without the packages that it only recommends, because those bring libraries of
# their own and would hide one that the package forgot to name. The tools are for the test alone.
case $package in
    *.deb)
        export DEBIAN_FRONTEND=noninteractive
        apt-get -qq update
        install_alone() { apt install -y --no-install-recommends "$1"; }
        install_package() { apt install -y "$1"; }
        remove_package() { apt remove -y cerno; }
        list_files() { dpkg -L cerno; }
        installed_version() { dpkg-query -W -f '${Version}' cerno; }
        install_tools() {
            apt-get install -y --no-install-recommends desktop-file-utils libglib2.0-bin \
                shared-mime-info xvfb
        }
        ;;
    *.rpm)
        list_files() { rpm -ql cerno; }
        installed_version() { rpm -q --qf '%{VERSION}' cerno; }
        if command -v dnf >/dev/null; then
            install_alone() { dnf install -y --setopt=install_weak_deps=False "$1"; }
            install_package() { dnf install -y "$1"; }
            remove_package() { dnf remove -y cerno; }
            install_tools() {
                dnf install -y desktop-file-utils findutils glib2 shared-mime-info \
                    xorg-x11-server-Xvfb
            }
        else
            install_alone() {
                zypper --non-interactive install --no-recommends --allow-unsigned-rpm "$1"
            }
            install_package() { zypper --non-interactive install --allow-unsigned-rpm "$1"; }
            remove_package() { zypper --non-interactive remove cerno; }
            install_tools() {
                zypper --non-interactive install desktop-file-utils findutils glib2-tools \
                    shared-mime-info xorg-x11-server-Xvfb
            }
        fi
        ;;
    *.pkg.tar.zst)
        # Arch has no older versions of its packages, so the whole system is brought up to date. The
        # keys that sign the packages come first, since an older image lacks the newest ones.
        pacman -Sy --noconfirm archlinux-keyring
        pacman -Su --noconfirm
        install_package() { pacman -U --noconfirm "$1"; }
        # pacman only names the optional packages.
        install_alone() { install_package "$1"; }
        remove_package() { pacman -R --noconfirm cerno; }
        list_files() { pacman -Qlq cerno; }
        installed_version() { pacman -Q cerno | cut -d' ' -f2; }
        install_tools() {
            pacman -S --noconfirm --needed desktop-file-utils glib2 shared-mime-info xorg-server-xvfb
        }
        ;;
    *) fail "not a package this can test: $package" ;;
esac

step "Install the older version"
install_alone "$older"
was=$(installed_version)

# Before anything else comes in, since that brings libraries too. The program names every library
# it can open while it runs, and ldd lists the rest.
step "Find the libraries"
libraries=$(grep -aoE 'lib[A-Za-z0-9_+-]+\.so\.[0-9]+' /usr/bin/cerno | sort -u)
[[ $libraries == *libvulkan.so.1* ]] || fail "the program names no libvulkan.so.1"
known=$(ldconfig -p)
for library in $libraries; do
    [[ $known == *"$library "* ]] || fail "no package brings $library, which Cerno opens"
    echo "$library"
done
if ldd /usr/bin/cerno | grep "not found"; then fail "a linked library is missing"; fi

# The system's list of which app opens which files. Desktops come with the tools that keep it, and
# those refresh it when a package is installed or removed.
apps=/usr/share/applications/mimeinfo.cache
types=(image/jpeg image/x-fuji-raf inode/directory)
install_tools

step "Upgrade"
rm -f "$apps"
install_package "$package"
now=$(installed_version)
[[ $now != "$was" ]] || fail "still $was after the upgrade"
echo "From $was to $now"

for type in "${types[@]}"; do
    grep -qE "^$type=(.*;)?cerno\.desktop;" "$apps" || fail "Cerno isn't in the system's list for $type"
done

step "Check the files"
desktop=/usr/share/applications/cerno.desktop
desktop-file-validate "$desktop"
icon=$(sed -n 's/^Icon=//p' "$desktop")
for size in 16x16 32x32 48x48 64x64 128x128 256x256 512x512; do
    [[ -s /usr/share/icons/hicolor/$size/apps/$icon.png ]] || fail "no $size icon"
done
[[ -s /usr/share/icons/hicolor/scalable/apps/$icon.svg ]] || fail "no scalable icon"
# Docker's Ubuntu image leaves out what's in /usr/share/doc, so the package itself is asked.
files=$(list_files)
for doc in LICENSE notices.txt; do
    grep -qx "/usr/share/doc/cerno/$doc" <<<"$files" || fail "the package has no $doc"
done
if grep -vE '^/(usr(/.*)?|\.)?$' <<<"$files"; then fail "files outside /usr"; fi

step "Open photos as a file manager does"
# %F gives one start all the photos that were opened together. With %f, each would get its own.
grep -qx "Exec=cerno %F" "$desktop" || fail "the desktop entry has another command"
useradd --create-home tester
state=/home/tester/.local/state/cerno
install -d -o tester -m 700 /home/tester/run
shoot=/tmp/shoot
mkdir "$shoot"
# gio goes by the first bytes too. Cerno can't show these photos, but it opens their folder at them.
for name in "Été #1 100%.jpg" "Été #2.jpg"; do
    printf '\xff\xd8\xff\xe0\x00\x10JFIF\x00' >"$shoot/$name"
done
printf 'FUJIFILMCCD-RAW ' >"$shoot/Été #3.RAF"
Xvfb :99 -screen 0 1280x800x24 &
for _ in {1..20}; do
    if [[ -S /tmp/.X11-unix/X99 ]]; then break; fi
    sleep 0.5
done
[[ -S /tmp/.X11-unix/X99 ]] || fail "the virtual screen didn't start"
as_tester() {
    runuser -u tester -- env HOME=/home/tester DISPLAY=:99 LANG=C.UTF-8 XDG_RUNTIME_DIR=/home/tester/run "$@"
}
# The process IDs of every Cerno that runs.
running() {
    grep -lx cerno /proc/[0-9]*/comm 2>/dev/null | cut -d/ -f3 || true
}
# Cerno writes the file as its window opens, and logs what the window draws with.
window_opened() {
    [[ -s $state/newest-version ]] && grep -qE '^[0-9].* Graphics: .+, (Vulkan|Gl)$' "$state"/logs/*
}
# Whether Cerno's window is open, and the last thing it opened is $1.
opened() {
    window_opened && [[ $(sed -n 's/^[0-9].* Opening //p' "$state"/logs/* | tail -n 1) == "$1" ]]
}
# Waits until Cerno has opened $1. A start that hands its photo over ends soon after, and one Cerno
# is left.
wait_until_opened() {
    for _ in {1..60}; do
        if opened "$1" && [[ $(running | wc -l) == 1 ]]; then break; fi
        sleep 0.5
    done
    # It has to stay so.
    sleep 1
    if ! opened "$1" || [[ $(running | wc -l) != 1 ]]; then
        cat "$state"/logs/* || true
        fail "not one Cerno that opened $1, but: $(running | xargs)"
    fi
}
for type in "${types[@]}"; do
    # Picks Cerno as the user's default.
    as_tester gio mime "$type" cerno.desktop
done
as_tester gio open "$shoot/Été #1 100%.jpg"
wait_until_opened "$shoot at $shoot/Été #1 100%.jpg"
echo "Opened a JPEG with Cerno closed"
cerno=$(running)
as_tester gio open "$shoot/Été #3.RAF"
wait_until_opened "$shoot at $shoot/Été #3.RAF"
as_tester gio launch "$desktop" "$shoot/Été #2.jpg" "$shoot/Été #1 100%.jpg"
wait_until_opened "$shoot at $shoot/Été #2.jpg"
as_tester gio open "$shoot"
wait_until_opened "$shoot"
[[ $(running) == "$cerno" ]] || fail "the open window didn't take the photos"
echo "Opened a RAF, the first of two JPEGs, and a folder in the open window"
kill "$cerno"
log=$(cat "$state"/logs/*)
echo "$log"
grep -qx ' *Installed: package' <<<"$log" || fail "the log doesn't say that a package installed Cerno"

step "Uninstall"
remove_package
[[ -s $state/newest-version ]] || fail "uninstalling took $state/newest-version, which is the user's"
if grep -s cerno "$apps"; then fail "Cerno is still in the system's list of apps"; fi
left=$(find / -xdev \( -path /proc -o -path /sys -o -path /cerno -o -path /home/tester -o -path /var/log \
    -o -path /var/cache -o -path /tmp \) -prune -o -iname '*cerno*' -print)
[[ -z $left ]] || fail "left behind: $left"

step "Passed: $(basename "$package")"
