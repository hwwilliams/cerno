#!/usr/bin/env bash
# Installs the named packages on GitHub's Ubuntu runners, for the workflows:
#
#   tools/install-packages.sh nasm valgrind
set -euo pipefail

# The package servers are slow at times, so a stuck download is dropped and tried again.
options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=15)
sudo apt-get "${options[@]}" update
sudo apt-get "${options[@]}" install -y "$@"
