#!/usr/bin/env bash
# Brings the scripts in this folder up to date with tools/mac-runner on Cerno's main branch (D-166),
# then restarts the login item when it's installed. It waits for a running job to end first, since
# the restart would stop it. Run it yourself after a change to the scripts is merged. run.sh never
# updates itself, because whatever is merged to main would then run on this Mac outside the VM.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
repo=hwwilliams/cerno
plist=$HOME/Library/LaunchAgents/local.$service.plist
fetch=(curl --proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 120 -fsSL)

require_tools curl jq tar tart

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

changed=no
for file in "$tmp"/*; do
    [[ -f $file ]] || continue
    name=$(basename "$file")
    if ! cmp -s "$file" "$here/$name"; then
        echo "Updated $name."
        mv -f "$file" "$here/$name"
        changed=yes
    fi
done
echo "The scripts match main at ${sha:0:7}."
if [[ $changed == no ]]; then
    exit 0
fi

if [[ ! -f $plist ]]; then
    if pgrep -f 'mac-runner/run.sh' >/dev/null; then
        echo "Restart run.sh, so it runs the new scripts."
    fi
    exit 0
fi
waited=no
while tart list --format json | jq -e 'any(.[]; .Source == "local" and (.State == "running" or .Running == true) and (.Name | startswith("cerno-mac-")))' >/dev/null; do
    if [[ $waited == no ]]; then
        echo "Waiting for the running job to end."
        waited=yes
    fi
    sleep 30
done
"$here/install-login-item.sh"
