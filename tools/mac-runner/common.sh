# shellcheck shell=bash
# What the runner's scripts share (D-166). Works with the bash 3.2 that macOS has.

# The scripts that source this file use them. The service name is the token's in the keychain, and
# names the login item and its log too.
# shellcheck disable=SC2034
image=cerno-runner
# shellcheck disable=SC2034
service=cerno-mac-runner
# Where the runner keeps its settings and state: the repos file, the lock, and the runner version in
# the image.
state_dir=$HOME/.config/mac-runner
# shellcheck disable=SC2034
image_runner_file=$state_dir/image-runner

log() {
    echo "$(date '+%H:%M:%S') $*" >&2
}

# Logs the message and shows it as a macOS notification, for what needs the maintainer.
notify() {
    log "$*"
    osascript -e 'on run argv' -e 'display notification (item 1 of argv) with title "Mac runner"' \
        -e 'end run' "$*" >/dev/null 2>&1 || true
}

# Whether Softnet has the root rights it needs to start a VM's network. brew upgrade drops them.
softnet_ready() {
    local path
    path=$(realpath "$(command -v softnet)" 2>/dev/null) || return 1
    [[ -u $path && $(stat -f %Su "$path") == root ]]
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
# which the base image starts at login. Takes the VM's name and the PID of its tart run process,
# and gives up at once when that process has ended.
wait_for_vm() {
    local tries=0
    until tart exec "$1" true 2>/dev/null; do
        if ! kill -0 "$2" 2>/dev/null; then
            log "tart run ended before $1 started. After a Softnet upgrade, run update-softnet.sh."
            return 1
        fi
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
