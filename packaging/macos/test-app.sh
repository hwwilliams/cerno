#!/usr/bin/env bash
# Tests that macOS offers Cerno for the files it opens, and that a photo opened from the Finder comes
# up in it (D-176). It registers Cerno.app and starts it, which leaves a log and settings behind. So it
# runs only on a CI machine, which is thrown away after the job. It never changes a default app, and it
# takes Cerno out of the system's list again when it ends.
#
# Usage: packaging/macos/test-app.sh <Cerno.app>
set -euo pipefail

# shellcheck source=packaging/test/open-photos.sh
source "$(dirname "$0")/../test/open-photos.sh"

if [[ ${CI:-} != true ]]; then
    echo "This registers Cerno with the system, so it only runs in CI." >&2
    exit 1
fi

app=$(cd "$1" && pwd -P)
lsregister=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
logs=$HOME/Library/Logs/Cerno
# The path with links resolved, since Cerno resolves them too.
work=$(cd "$(mktemp -d)" && pwd -P)

# shellcheck disable=SC2329 # The trap calls it.
clean_up() {
    pkill -x cerno || true
    "$lsregister" -u "$app" || true
    rm -rf "$work"
}
trap clean_up EXIT

shoot=$work/shoot
make_shoot "$shoot"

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

# `open` sends the same event as a double-click in the Finder.
open_with_cerno() {
    open -a "$app" "$@"
}
running() {
    pgrep -x cerno || true
}
open_photos "$shoot"
echo "Passed: $app"
