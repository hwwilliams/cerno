#!/usr/bin/env bash
# Brings the scripts in this folder up to date with tools/mac-runner on Cerno's main branch (D-166),
# then restarts the login item when it's installed. It waits for a running job or image build to
# end first, since the restart would stop it. Run it yourself after a change to the scripts is
# merged. run.sh never updates itself, because whatever is merged to main would then run on this
# Mac outside the VM.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
repo=hwwilliams/cerno
fetch=(curl "${curl_safe[@]}" --max-time 120 -fsSL)

require_tools curl jq tar

sha=$("${fetch[@]}" "https://api.github.com/repos/$repo/commits/main" | jq -r .sha)
if [[ ! $sha =~ ^[0-9a-f]{40}$ ]]; then
    echo "GitHub didn't say which commit main is at." >&2
    exit 1
fi
# Unpacked next to the scripts, so each one moves into place in one step. A running script keeps
# reading the old file.
tmp=$(mktemp -d "$here/.update.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
"${fetch[@]}" "https://codeload.github.com/$repo/tar.gz/$sha" |
    tar -xzf - -C "$tmp" --strip-components=3 "cerno-$sha/tools/mac-runner"

# A restart that didn't happen last time, because the wait was stopped or the install failed.
pending=$state_dir/restart-pending
changed=no
if [[ -f $pending ]]; then
    changed=yes
fi
for file in "$tmp"/*; do
    if ! cmp -s "$file" "$here/$(basename "$file")"; then
        changed=yes
    fi
done
# Scripts that main no longer has.
gone=()
for file in "$here"/*.sh "$here"/*.md; do
    if [[ -f $file && ! -e $tmp/$(basename "$file") ]]; then
        gone+=("$file")
        changed=yes
    fi
done
if [[ $changed == no ]]; then
    echo "The scripts match main at ${sha:0:7} already."
    exit 0
fi

# The files move only once nothing would be stopped, so a running run.sh never starts a newer
# build-image.sh than itself.
installed=no
if [[ -f $plist ]]; then
    installed=yes
    waited=no
    while runner_busy; do
        if [[ $waited == no ]]; then
            echo "Waiting for the running job or image build to end."
            waited=yes
        fi
        sleep 30
    done
    mkdir -p "$state_dir"
    touch "$pending"
fi
for file in "$tmp"/*; do
    name=$(basename "$file")
    if ! cmp -s "$file" "$here/$name"; then
        echo "Updated $name."
        mv -f "$file" "$here/$name"
    fi
done
for file in ${gone[@]+"${gone[@]}"}; do
    echo "Removed $(basename "$file"), which main no longer has."
    rm -f "$file"
done
echo "The scripts match main at ${sha:0:7}."

if [[ $installed == yes ]]; then
    "$here/install-login-item.sh"
    rm -f "$pending"
elif running_runner >/dev/null; then
    echo "Restart run.sh, so it runs the new scripts."
fi
