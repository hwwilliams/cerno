#!/usr/bin/env bash
# Prints the notes for a version's release (D-172): the changes that CHANGELOG.md lists for it,
# then the install steps. The update dialog shows the notes up to the first `## ` heading, which
# is the one that release-notes.md starts with. The script fails when the changelog has no
# heading for the version, more than one, or no change under it. A test build such as 0.2.0-rc.1 has the changes of 0.2.0.
#
# Usage: packaging/release/notes.sh <version> [changelog]
set -euo pipefail

version=${1:?the version is missing}
version=${version%%-*}
packaging=$(dirname "$0")/..
changelog=${2:-$packaging/../CHANGELOG.md}

if [[ ! -r $changelog ]]; then
  echo "::error::Can't read $changelog" >&2
  exit 1
fi
headings=$(awk -v version="$version" '/^## / && $2 == version { n++ } END { print n + 0 }' "$changelog")
if [[ $headings == 0 ]]; then
  echo "::error::CHANGELOG.md has no heading for $version. Move the lines under Unreleased to one." >&2
  exit 1
fi
if [[ $headings != 1 ]]; then
  echo "::error::CHANGELOG.md has more than one heading for $version. Put its changes under one." >&2
  exit 1
fi
# From below the version's heading to the next one, without the blank lines at the start. The
# shell drops those at the end.
changes=$(awk -v version="$version" '
  /^## / { found = $2 == version; next }
  found && (any || NF) { print; any = 1 }
' "$changelog")
if ! grep -q '^- ' <<<"$changes"; then
  echo "::error::CHANGELOG.md lists no change under $version." >&2
  exit 1
fi
printf '%s\n\n' "$changes"
cat "$packaging/release-notes.md"
