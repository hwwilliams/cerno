#!/usr/bin/env bash
# Tests that macOS offers Cerno for the files it opens, and that a photo opened from the Finder comes
# up in it (D-176). It registers Cerno.app and starts it, which leaves a log and settings behind. So it
# runs only on a CI machine, which is thrown away after the job. It never changes a default app, and it
# takes Cerno out of the system's list again when it ends.
#
# Usage: packaging/macos/test-app.sh <Cerno.app>
set -euo pipefail

if [[ ${CI:-} != true ]]; then
    echo "This registers Cerno with the system, so it only runs in CI." >&2
    exit 1
fi

app=$(cd "$1" && pwd -P)
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
logs=$HOME/Library/Logs/Cerno
# The path with links resolved, since Cerno resolves them too.
work=$(cd "$(mktemp -d)" && pwd -P)

fail() {
    echo "FAILED: $*" >&2
    exit 1
}
# shellcheck disable=SC2329 # The trap calls it.
clean_up() {
    pkill -x cerno || true
    "$lsregister" -u "$app" || true
    rm -rf "$work"
}
trap clean_up EXIT

# The first bytes and the name are enough for the system. Cerno can't show these photos, but it opens
# their folder at them.
shoot=$work/shoot
mkdir "$shoot"
for name in "Été #1 100%.jpg" "Été #2.jpg"; do
    printf '\xff\xd8\xff\xe0\x00\x10JFIF\x00' >"$shoot/$name"
done
printf 'FUJIFILMCCD-RAW ' >"$shoot/Été #3.RAF"

# Prints the default app for the file $1, and then every app that the Finder offers for it.
apps_for() {
    osascript -l JavaScript - "$1" <<'END'
ObjC.import('AppKit');
function run(argv) {
    const workspace = $.NSWorkspace.sharedWorkspace;
    const file = $.NSURL.fileURLWithPath(argv[0]);
    const usual = workspace.URLForApplicationToOpenURL(file);
    const all = workspace.URLsForApplicationsToOpenURL(file);
    const lines = [usual.isNil() ? 'none' : usual.path.js];
    for (let i = 0; i < all.count; i++) lines.push(all.objectAtIndex(i).path.js);
    return lines.join('\n');
}
END
}

files=("$shoot/Été #1 100%.jpg" "$shoot/Été #3.RAF" "$shoot")
before=()
for file in "${files[@]}"; do
    before+=("$(apps_for "$file" | head -n 1)")
done
"$lsregister" -f "$app"
for i in "${!files[@]}"; do
    file=${files[i]}
    # The list takes a moment to follow.
    for _ in {1..20}; do
        offered=$(apps_for "$file")
        if tail -n +2 <<<"$offered" | grep -qxF "$app"; then break; fi
        sleep 0.5
    done
    echo "The default app and the apps offered for ${file##*/}:"
    echo "$offered"
    tail -n +2 <<<"$offered" | grep -qxF "$app" || fail "Cerno isn't offered for $file"
    now=$(head -n 1 <<<"$offered")
    [[ $now == "${before[i]}" ]] || fail "the default app for $file went from ${before[i]} to $now"
done

# Whether the last thing that Cerno opened is $1.
opened() {
    [[ $(sed -n 's/^[0-9].* info  Opening //p' "$logs"/*.log 2>/dev/null | tail -n 1) == "$1" ]]
}
wait_until_opened() {
    for _ in {1..60}; do
        if opened "$1"; then break; fi
        sleep 0.5
    done
    if ! opened "$1" || [[ $(pgrep -x cerno | wc -l) -ne 1 ]]; then
        cat "$logs"/*.log || true
        fail "not one Cerno that opened $1"
    fi
}
# `open` sends the same event as a double-click in the Finder.
open -a "$app" "$shoot/Été #1 100%.jpg"
wait_until_opened "$shoot at $shoot/Été #1 100%.jpg"
echo "Opened a JPEG with Cerno closed"
cerno=$(pgrep -x cerno)
open -a "$app" "$shoot/Été #3.RAF"
wait_until_opened "$shoot at $shoot/Été #3.RAF"
open -a "$app" "$shoot/Été #2.jpg" "$shoot/Été #1 100%.jpg"
wait_until_opened "$shoot at $shoot/Été #2.jpg"
[[ $(pgrep -x cerno) == "$cerno" ]] || fail "the open window didn't take the photos"
echo "Opened a RAF, and the first of two JPEGs, in the open window"
echo "Passed: $app"
