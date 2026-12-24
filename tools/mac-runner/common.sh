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
# Hold the process IDs of the run.sh that's running, of the run.sh while it runs a job, and of the
# build-image.sh that's running.
lock=$state_dir/run.pid
busy_file=$state_dir/busy
build_lock=$state_dir/build.pid
# The VM size a build uses when CERNO_RUNNER_CPUS and CERNO_RUNNER_MEMORY_MB aren't set: the size
# the last build was given.
# shellcheck disable=SC2034
vm_size_file=$state_dir/vm-size
# The runner's label, which also starts the name of each job's VM.
label=cerno-mac
# The login item's launchd label and file.
agent=local.$service
# shellcheck disable=SC2034
plist=$HOME/Library/LaunchAgents/$agent.plist
# The curl options for every download: HTTPS only, and a time limit on connecting.
# shellcheck disable=SC2034
curl_safe=(--proto '=https' --tlsv1.2 --connect-timeout 10)

# Prints the process ID in the file given, when that process is still running the script named.
live_pid() {
    local pid
    pid=$(cat "$1" 2>/dev/null) || return 1
    [[ $(ps -p "$pid" -o command= 2>/dev/null) == *"$2"* ]] && echo "$pid"
}

# Prints the process ID of the run.sh that's running, if one is.
running_runner() {
    live_pid "$lock" run.sh
}

# Whether run.sh is running a job or build-image.sh is building, which a restart would stop.
runner_busy() {
    live_pid "$busy_file" run.sh >/dev/null || live_pid "$build_lock" build-image.sh >/dev/null
}

# Stops the process given and the commands it started, and waits for it.
stop_process() {
    pkill -TERM -P "$1" 2>/dev/null || true
    kill "$1" 2>/dev/null || true
    wait "$1" 2>/dev/null || true
}

log() {
    echo "$(date '+%H:%M:%S') $*" >&2
}

# Logs the message and shows it as a macOS notification, for what needs the maintainer.
notify() {
    log "$*"
    osascript -e 'on run argv' -e 'display notification (item 1 of argv) with title "Mac runner"' \
        -e 'end run' "$*" >/dev/null 2>&1 || true
}

# Prints where Softnet's program is, following Homebrew's links.
softnet_path() {
    realpath "$(command -v softnet)" 2>/dev/null
}

# Whether Softnet has the root rights it needs to start a VM's network. brew upgrade drops them.
softnet_ready() {
    local path
    path=$(softnet_path) || return 1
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
            log "tart run ended before $1 started."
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
