#!/usr/bin/env bash
# Makes the VM image that each of Cerno's Mac jobs starts from on the maintainer's MacBook (D-166).
# It's Tart's macOS base image with Rust, cmake, nasm, jq and GitHub's Actions runner added, and
# it's named cerno-runner. Runs on the MacBook. run.sh runs it again when the runner has a new
# release, or when the image is 30 days old.
#
# CERNO_RUNNER_CPUS and CERNO_RUNNER_MEMORY_MB size the VM. They default to 4 and 6144.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
base=ghcr.io/cirruslabs/macos-tahoe-base:latest
new=$image-new
cpus=${CERNO_RUNNER_CPUS:-4}
memory=${CERNO_RUNNER_MEMORY_MB:-6144}

require_tools tart jq curl

# The newest runner for Apple Silicon, with the checksum GitHub keeps for the download.
release=$(curl --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 60 -fsSL \
    https://api.github.com/repos/actions/runner/releases/latest)
asset=$(jq -c '.assets[] | select(.name | test("^actions-runner-osx-arm64-[0-9.]+\\.tar\\.gz$"))' <<<"$release")
url=$(jq -r .browser_download_url <<<"$asset")
sha=$(jq -r '.digest // "" | sub("^sha256:"; "")' <<<"$asset")
if [[ ! $sha =~ ^[0-9a-f]{64}$ ]]; then
    echo "GitHub gave no SHA-256 checksum for the runner download." >&2
    exit 1
fi
version=$(jq -r .tag_name <<<"$release")
echo "Runner $version"

# A copy left by a run that failed part way.
tart delete "$new" 2>/dev/null || true
# tart clone uses a cached copy of the base image when it has one, so this fetches its updates.
tart pull "$base"
tart clone "$base" "$new"
tart set "$new" --cpu "$cpus" --memory "$memory"

tart run --no-graphics "$new" &
vm_pid=$!
trap 'remove_vm "$new" "$vm_pid"' EXIT

wait_for_vm "$new" "$vm_pid"
# provision.sh runs from a file in the VM, so no command in it can read the rest of it from stdin.
tart exec -i "$new" /bin/bash -c 'cat >/tmp/provision.sh' <"$here/provision.sh"
tart exec "$new" /bin/bash /tmp/provision.sh "$url" "$sha"

# tart stop turns the VM off without a shutdown, which could lose files not yet written to disk.
# sync writes them first. A shutdown in the guest does that too, and turns the VM off itself.
tart exec "$new" sync
shut_down() {
    local tries=0
    # The connection to the VM ends as it shuts down, so tart exec can fail when the shutdown works.
    # Whether the VM turns off is what counts.
    tart exec "$new" sudo -n /sbin/shutdown -h now || true
    while kill -0 "$vm_pid" 2>/dev/null; do
        tries=$((tries + 1))
        if ((tries > 120)); then
            return 1
        fi
        sleep 1
    done
}
if ! shut_down; then
    echo "The VM didn't shut down, so it's turned off instead." >&2
    tart stop "$new"
fi
wait "$vm_pid" || true
trap - EXIT
tart delete "$image" 2>/dev/null || true
tart rename "$new" "$image"
# run.sh compares this with the newest release, and its date with today.
mkdir -p "$state_dir"
echo "$version" >"$image_runner_file"
echo "Made the $image image."
