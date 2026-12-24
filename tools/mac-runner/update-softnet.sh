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
if brew list --versions softnet >/dev/null; then
    brew unpin softnet 2>/dev/null || true
    # Pinned again even when the upgrade fails.
    trap 'brew pin softnet' EXIT
    brew upgrade "$formula"
else
    trap 'brew pin softnet' EXIT
    brew install "$formula"
fi

softnet=$(realpath "$(command -v softnet)")
sudo chown root "$softnet"
sudo chmod u+s "$softnet"
if ! softnet_ready; then
    echo "Softnet still lacks its root rights." >&2
    exit 1
fi
echo "$(brew list --versions softnet) has its root rights, and stays pinned."
