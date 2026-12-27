#!/usr/bin/env bash
# Runs cargo test without stopping at the first test program that fails, and ends with a short
# summary: how many tests ran, which ones failed and why. It takes cargo test's own options:
#
#   tools/test.sh -p cerno-app
#   tools/test.sh -p cerno-core crash::hook
#
# The full output goes to a log, which the summary names. The exit code is the one cargo gave. It's 1
# when cargo passed but no test ran, because a name that matches nothing looks like a pass otherwise.
# Run it without a pipe, or the exit code is the pipe's.
# Works with the bash 3.2 that macOS has.
set -uo pipefail

cd "$(dirname "$0")/.." || exit 2
logs=${CARGO_TARGET_DIR:-target}/test-logs
mkdir -p "$logs" || exit 2
log=$logs/$(date +%Y%m%d-%H%M%S)-$$.log
echo "Running cargo test. The full output is in $log"

CARGO_TERM_COLOR=never cargo test --no-fail-fast "$@" >"$log" 2>&1
status=$?

count() { # count <word>: adds up the numbers before that word in the lines with each result
    awk -v word="$1" '/^test result: / {
        for (i = 2; i <= NF; i++) if ($i == word ";") sum += $(i - 1)
    } END { print sum + 0 }' "$log"
}
passed=$(count passed)
failed=$(count failed)
ignored=$(count ignored)

if [ "$status" -ne 0 ]; then
    # What each failed test printed, and then cargo's own errors, such as code that doesn't compile or
    # a test program that crashed.
    awk '/^---- .* ----$/ { shown = 1 } /^failures:$/ { shown = 0 } shown' "$log" | head -n 80
    grep -A 8 '^error' "$log" | head -n 80
    # The names come after the second "failures:" of a test program, each on a line of its own.
    names=$(awk '/^failures:$/ { listed = 1; next } /^test result: / { listed = 0 }
        listed && /^    [^ ]+( - .*)?$/' "$log" | sort -u)
    if [ -n "$names" ]; then printf '\nFailed tests:\n%s\n' "$names"; fi
fi
echo "$passed passed, $failed failed, $ignored ignored. cargo test ended with exit code $status."
if [ "$status" -eq 0 ] && [ $((passed + failed)) -eq 0 ]; then
    echo "No test ran. Check the name and the options."
    exit 1
fi
exit "$status"
