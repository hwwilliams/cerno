#!/usr/bin/env bash
# Prints the changes that CHANGELOG.md lists for a version, for the top of the release's notes
# (D-172). It fails when the version has no heading, or has no change under it. A test build such
# as 0.2.0-rc.1 has the changes of 0.2.0.
#
# Usage: packaging/release/changelog-part.sh <version> [changelog]
set -euo pipefail

version=${1:?the version is missing}
version=${version%%-*}
changelog=${2:-$(dirname "$0")/../../CHANGELOG.md}

# From the version's heading to the next one, without the blank lines at the start and the end.
part=$(awk -v version="$version" '
  /^## / { if (found) exit; found = ($2 "" == version ""); next }
  !found { next }
  /^[ \t]*$/ { if (any) blank = blank "\n"; next }
  { printf "%s%s\n", blank, $0; blank = ""; any = 1 }
' "$changelog")

if ! grep -Eq "^## ${version//./\\.}( |\$)" "$changelog"; then
  echo "::error::CHANGELOG.md has no heading for $version. Move the lines under Unreleased to one." >&2
  exit 1
fi
if ! grep -Eq '^[^#]' <<<"$part"; then
  echo "::error::CHANGELOG.md lists no change under $version." >&2
  exit 1
fi
printf '%s\n' "$part"
