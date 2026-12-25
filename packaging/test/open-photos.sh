# Opens photos in Cerno as a file manager does, and checks that they come up (D-176). The test of the
# Linux packages and the test of the Mac app source it. Before `open_photos`, each one sets `logs`, the
# folder with Cerno's log, and defines two functions:
#
#   open_with_cerno <path>...   opens the paths together with the system's own command
#   running                     prints the process ID of every Cerno that runs
# shellcheck shell=bash disable=SC2154

fail() {
    echo "FAILED: $*" >&2
    exit 1
}

# Makes a shoot in the new folder $1. The first bytes and the name are enough for the system to know
# each file's type. Cerno can't show these photos, but it opens their folder at them.
make_shoot() {
    local name
    mkdir "$1"
    for name in "Été #1 100%.jpg" "Été #2.jpg"; do
        printf '\xff\xd8\xff\xe0\x00\x10JFIF\x00' >"$1/$name"
    done
    printf 'FUJIFILMCCD-RAW ' >"$1/Été #3.RAF"
}

# Whether the last thing that Cerno opened is $1, and one Cerno runs. A start that hands its photo to
# the open window ends soon after.
opened() {
    [[ $(sed -n 's/^[0-9].* info  Opening //p' "$logs"/*.log 2>/dev/null | tail -n 1) == "$1" ]] &&
        [[ $(running | wc -l) -eq 1 ]]
}

wait_until_opened() {
    for _ in {1..60}; do
        if opened "$1"; then break; fi
        sleep 0.5
    done
    # It has to stay so.
    sleep 1
    if ! opened "$1"; then
        cat "$logs"/*.log || true
        fail "not one Cerno that opened $1, but: $(running | xargs)"
    fi
}

# Opens the photos of the shoot in $1, with Cerno closed and then with it open. Leaves it open.
open_photos() {
    local shoot=$1 first
    open_with_cerno "$shoot/Été #1 100%.jpg"
    wait_until_opened "$shoot at $shoot/Été #1 100%.jpg"
    echo "Opened a JPEG with Cerno closed"
    first=$(running)
    open_with_cerno "$shoot/Été #3.RAF"
    wait_until_opened "$shoot at $shoot/Été #3.RAF"
    open_with_cerno "$shoot/Été #2.jpg" "$shoot/Été #1 100%.jpg"
    wait_until_opened "$shoot at $shoot/Été #2.jpg"
    open_with_cerno "$shoot"
    wait_until_opened "$shoot"
    [[ $(running) == "$first" ]] || fail "the open window didn't take the photos"
    echo "Opened a RAF, the first of two JPEGs, and a folder in the open window"
}
