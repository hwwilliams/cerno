# shellcheck shell=bash
# What build-image.sh and run.sh share (D-166). Works with the bash 3.2 that macOS has.

# The scripts that source this file use it.
# shellcheck disable=SC2034
image=cerno-runner

log() {
    echo "$(date '+%H:%M:%S') $*" >&2
}

require_tools() {
    local tool
    for tool in "$@"; do
        if ! command -v "$tool" >/dev/null; then
            echo "$tool isn't installed. tools/mac-runner/README.md lists what the runner needs." >&2
            exit 1
        fi
    done
}

# Waits up to 2 minutes for the VM to answer. tart exec reaches it through the Tart Guest Agent,
# which the base image starts at login.
wait_for_vm() {
    local tries=0
    until tart exec "$1" true 2>/dev/null; do
        tries=$((tries + 1))
        if ((tries > 60)); then
            log "$1 didn't start within 2 minutes."
            return 1
        fi
        sleep 2
    done
}

# Stops the VM, waits for the tart run process given as the second argument, and deletes the VM.
remove_vm() {
    tart stop "$1" >/dev/null 2>&1 || true
    if [[ -n ${2:-} ]]; then
        wait "$2" 2>/dev/null || true
    fi
    tart delete "$1" 2>/dev/null || true
}
