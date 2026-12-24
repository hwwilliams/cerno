#!/usr/bin/env bash
# Makes the VM image that each of Cerno's Mac jobs starts from on the maintainer's MacBook (D-166).
# It's Tart's macOS base image with Rust, cmake, nasm, jq and GitHub's Actions runner added, and
# it's named cerno-runner. Runs on the MacBook. Run it again when the runner has a new release.
#
# CERNO_RUNNER_CPUS and CERNO_RUNNER_MEMORY_MB size the VM. They default to 4 and 8192.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
base=ghcr.io/cirruslabs/macos-tahoe-base:latest
new=$image-new
cpus=${CERNO_RUNNER_CPUS:-4}
memory=${CERNO_RUNNER_MEMORY_MB:-8192}

require_tools tart jq curl

# The newest runner for Apple Silicon, with the checksum GitHub keeps for the download.
release=$(curl --proto '=https' --tlsv1.2 -fsSL https://api.github.com/repos/actions/runner/releases/latest)
asset=$(jq -c '.assets[] | select(.name | test("^actions-runner-osx-arm64-[0-9.]+\\.tar\\.gz$"))' <<<"$release")
url=$(jq -r .browser_download_url <<<"$asset")
sha=$(jq -r '.digest // "" | sub("^sha256:"; "")' <<<"$asset")
if [[ ! $sha =~ ^[0-9a-f]{64}$ ]]; then
    echo "GitHub gave no SHA-256 checksum for the runner download." >&2
    exit 1
fi
echo "Runner $(jq -r .tag_name <<<"$release")"

# A copy left by a run that failed part way.
tart delete "$new" 2>/dev/null || true
tart clone "$base" "$new"
tart set "$new" --cpu "$cpus" --memory "$memory"

tart run --no-graphics "$new" &
vm_pid=$!
trap 'remove_vm "$new" "$vm_pid"' EXIT

wait_for_vm "$new"
tart exec -i "$new" /bin/bash -s -- "$url" "$sha" <"$here/provision.sh"

tart stop "$new"
wait "$vm_pid"
trap - EXIT
tart delete "$image" 2>/dev/null || true
tart rename "$new" "$image"
echo "Made the $image image."
