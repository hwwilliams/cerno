#!/usr/bin/env bash
# Installs or upgrades Softnet, and gives it the root rights it needs to set up a VM's network
# (D-166). It drops them once the network is up. Softnet stays pinned in Homebrew, because
# brew upgrade would install a new one without those rights, and then no VM could start. sudo asks
# for your password once.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
formula=openai/tools/softnet

require_tools brew
# Pinned again even when the upgrade fails.
trap 'brew list --versions softnet >/dev/null 2>&1 && brew pin softnet' EXIT
if brew list --versions softnet >/dev/null; then
    brew unpin softnet 2>/dev/null || true
    brew upgrade "$formula"
else
    brew install "$formula"
fi

softnet=$(softnet_path)
sudo chown root "$softnet"
sudo chmod u+s "$softnet"
if ! softnet_ready; then
    echo "Softnet still lacks its root rights." >&2
    exit 1
fi
brew pin softnet
echo "$(brew list --versions softnet) has its root rights, and is pinned."
