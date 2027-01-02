#!/usr/bin/env bash
# Installs the named packages on GitHub's Ubuntu runners, for the workflows:
#
#   tools/install-packages.sh nasm valgrind
set -euo pipefail

# The package servers are slow at times, so a stuck download is dropped and tried again.
# apt uses the http limit for https too.
options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=15)

# A download can still get stuck past that limit (#630), so each step that downloads has a limit of
# its own and one more try. Installing has none, since dpkg needs repair when stopped halfway.
fetch() {
  local limited=(sudo timeout --kill-after=10s 5m apt-get "${options[@]}" "$@")
  "${limited[@]}" || {
    echo "apt-get failed or took over 5 minutes, so it runs once more." >&2
    "${limited[@]}"
  }
}

fetch update
fetch install -y --download-only "$@"
sudo apt-get install -y --no-download "$@"
