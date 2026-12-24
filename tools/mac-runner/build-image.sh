#!/usr/bin/env bash
# Makes the VM image that each of Cerno's Mac jobs starts from on the maintainer's MacBook (D-165).
# It's Tart's macOS base image with Rust, cmake, nasm, jq and GitHub's Actions runner added, and
# it's named cerno-runner. Runs on the MacBook. Run it again when the runner has a new release.
#
# CERNO_RUNNER_CPUS and CERNO_RUNNER_MEMORY_MB size the VM. They default to 4 and 8192.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
base=ghcr.io/cirruslabs/macos-tahoe-base:latest
image=cerno-runner
new=$image-new
cpus=${CERNO_RUNNER_CPUS:-4}
memory=${CERNO_RUNNER_MEMORY_MB:-8192}

for tool in tart jq curl; do
    if ! command -v "$tool" >/dev/null; then
        echo "$tool isn't installed. tools/mac-runner/README.md lists what the runner needs." >&2
        exit 1
    fi
done

# The newest runner for Apple Silicon, with the checksum GitHub keeps for the download.
release=$(curl -fsSL https://api.github.com/repos/actions/runner/releases/latest)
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
stop_vm() {
    tart stop "$new" >/dev/null 2>&1 || true
    wait "$vm_pid" 2>/dev/null || true
}
trap 'stop_vm; tart delete "$new" 2>/dev/null || true' EXIT

# tart exec reaches the VM through the Tart Guest Agent, which the base image starts at login.
tries=0
until tart exec "$new" true 2>/dev/null; do
    tries=$((tries + 1))
    if ((tries > 60)); then
        echo "The VM didn't start within 2 minutes." >&2
        exit 1
    fi
    sleep 2
done

tart exec -i "$new" /bin/bash -s -- "$url" "$sha" <"$here/provision.sh"

stop_vm
trap - EXIT
tart delete "$image" 2>/dev/null || true
tart rename "$new" "$image"
echo "Made the $image image."
