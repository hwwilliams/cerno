#!/usr/bin/env bash
# Runs cargo test without stopping at the first test program that fails, and ends with a short
# summary: how many tests ran, which ones failed and why. It takes cargo test's own options:
#
#   tools/test.sh -p cerno-app
#   tools/test.sh -p cerno-core crash::hook
#
# The full output goes to a log, which the summary names. The exit code is the one cargo gave. It's 1
# when cargo passed but no test matched, because a name that matches nothing looks like a pass
# otherwise. Run it without a pipe, or the exit code is the pipe's.
# Works with the bash 3.2 that macOS has.
set -uo pipefail

cd "$(dirname "$0")/.." || exit 2
logs=${CARGO_TARGET_DIR:-target}/test-logs
mkdir -p "$logs" || exit 2
# The logs of earlier days.
find "$logs" -name '*.log' -mtime +0 -delete
log=$logs/$(date +%Y%m%d-%H%M%S)-$$.log
echo "Running cargo test. The full output is in $log"

CARGO_TERM_COLOR=never cargo test --no-fail-fast "$@" >"$log" 2>&1
status=$?

# One line for each test program: "test result: ok. 27 passed; 0 failed; 0 ignored; ..."
read -r programs passed failed ignored <<<"$(awk '
    /^test result: / { n++; p += $4; f += $6; i += $8 }
    END { print n + 0, p + 0, f + 0, i + 0 }' "$log")"

if [ "$status" -ne 0 ]; then
    # What each failed test printed, and then cargo's own errors, such as code that doesn't compile or
    # a test program that crashed.
    awk '/^---- .* ----$/ { shown = 1; lines = 0 }
        /^failures:$/ { shown = 0 }
        shown && ++lines <= 30
        shown && lines == 31 { print "(The rest is in the log.)" }' "$log"
    grep -A 8 '^error' "$log" | awk 'NR <= 80; NR == 81 { print "(More errors are in the log.)" }'
    # A test program that fails says "failures:" twice. What the tests printed comes after the first,
    # and their names, each on a line of its own, after the second.
    names=$(awk '/^failures:$/ { listed = 1; next }
        /^---- .* ----$/ || /^test result: / { listed = 0 }
        listed && /^    [^ ]+( - .*)?$/' "$log" | sort -u)
    if [ -n "$names" ]; then printf '\nFailed tests:\n%s\n' "$names"; fi
fi
echo "$passed passed, $failed failed, $ignored ignored. cargo test ended with exit code $status."
if [ "$status" -eq 0 ] && [ "$programs" -gt 0 ] && [ $((passed + failed)) -eq 0 ]; then
    echo "No test ran. Check the name and the options."
    exit 1
fi
exit "$status"
