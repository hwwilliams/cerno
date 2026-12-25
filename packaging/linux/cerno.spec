# The .rpm for Fedora and openSUSE (D-175). build-packages.sh gives the version, the packager and the
# folder with the files, which are built already.

# The same program as in the other downloads, so nothing is stripped and there's no debug package.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none

Name: cerno
Version: %{cerno_version}
Release: 1
Summary: Sort through JPEG and Fujifilm RAF shoots
License: GPL-3.0-or-later
URL: https://github.com/hwwilliams/cerno

# rpmbuild finds glibc and libgcc by itself. Cerno opens these while it runs. The two systems have
# other names for the packages, but the same names for the files in them.
Requires: libEGL.so.1()(64bit)
Requires: libX11-xcb.so.1()(64bit)
Requires: libX11.so.6()(64bit)
Requires: libXcursor.so.1()(64bit)
Requires: libXi.so.6()(64bit)
Requires: libdbus-1.so.3()(64bit)
Requires: libfontconfig.so.1()(64bit)
Requires: libvulkan.so.1()(64bit)
Requires: libwayland-client.so.0()(64bit)
Requires: libwayland-egl.so.1()(64bit)
Requires: libxcb.so.1()(64bit)
Requires: libxkbcommon-x11.so.0()(64bit)
Requires: libxkbcommon.so.0()(64bit)
Requires: hicolor-icon-theme
# The folder dialog, opening a photo in another app, the update check, and the system's list of apps
# that open photos (D-176).
Recommends: xdg-desktop-portal
Recommends: xdg-utils
Recommends: ca-certificates
Recommends: desktop-file-utils

%description
Cerno is a photo browser for large shoots of JPEG and Fujifilm RAF files. It
marks photos to delete or to move to a folder, and then applies all the marks.

%install
mkdir -p "%{buildroot}"
cp -a "%{cerno_files}/." "%{buildroot}"

%files
/usr/bin/cerno
/usr/share/applications/cerno.desktop
/usr/share/icons/hicolor/*/apps/cerno.*
%dir /usr/share/doc/cerno
%license /usr/share/doc/cerno/LICENSE
%license /usr/share/doc/cerno/notices.txt
