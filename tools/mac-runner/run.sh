#!/usr/bin/env bash
# Runs Cerno's Mac jobs on this Mac, each in a new VM made from the cerno-runner image (D-165).
# Every 30 seconds it asks GitHub whether a job is waiting for the cerno-mac label. When one is,
# it starts a VM and registers a runner in it for that one job. The VM is deleted when the job
# ends. One VM runs at a time. Stop it with Ctrl+C, which deletes the VM too.
#
# The GitHub token comes from the login keychain, under the service name cerno-mac-runner. It never
# enters the VM. Only the runner's one-job registration does.
#
# CERNO_RUNNER_SOFTNET=0 starts the VM on Tart's usual network, for a Mac without Softnet.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

repo=hwwilliams/cerno
api=https://api.github.com/repos/$repo
image=cerno-runner
label=cerno-mac
poll_seconds=30
# A runner that hasn't started a job by then is stopped, as when the job was cancelled first.
idle_limit=600
# GitHub's own limit for a job is 6 hours. Cerno's Mac jobs take minutes.
job_limit=$((3 * 3600))

net=(--net-softnet)
if [[ ${CERNO_RUNNER_SOFTNET:-1} == 0 ]]; then
    net=()
fi

for tool in tart jq curl; do
    if ! command -v "$tool" >/dev/null; then
        echo "$tool isn't installed. tools/mac-runner/README.md lists what the runner needs." >&2
        exit 1
    fi
done
if ! tart get "$image" >/dev/null 2>&1; then
    echo "There's no $image image yet. Run tools/mac-runner/build-image.sh first." >&2
    exit 1
fi
if ! token=$(security find-generic-password -s cerno-mac-runner -w); then
    echo "No token in the keychain. tools/mac-runner/README.md says how to add it." >&2
    exit 1
fi

# The token goes to curl through a file descriptor, so it never shows in the process list.
github() {
    local method=$1 path=$2 body=${3:-}
    local args=(-fsS -X "$method" -H "Accept: application/vnd.github+json"
        -H "X-GitHub-Api-Version: 2022-11-28")
    if [[ -n $body ]]; then
        args+=(--data "$body")
    fi
    curl "${args[@]}" -K <(printf 'header = "Authorization: Bearer %s"\n' "$token") "$api$path"
}

# The number of jobs waiting for a runner with the label. A job waits in a run that's queued, or
# in one that's in progress when an earlier job of the run has started.
waiting_jobs() {
    local status id
    for status in queued in_progress; do
        github GET "/actions/runs?status=$status&per_page=50" | jq -r '.workflow_runs[].id'
    done | sort -u | while read -r id; do
        github GET "/actions/runs/$id/jobs?filter=latest&per_page=100" |
            jq --arg label "$label" '[.jobs[] | select(.status == "queued" and (.labels | index($label)))] | length'
    done | awk '{ n += $1 } END { print n + 0 }'
}

vm=""
vm_pid=""
runner_id=""
runner_pid=""

cleanup() {
    if [[ -n $runner_pid ]]; then
        kill "$runner_pid" 2>/dev/null || true
        wait "$runner_pid" 2>/dev/null || true
    fi
    if [[ -n $vm ]]; then
        tart stop "$vm" >/dev/null 2>&1 || true
        if [[ -n $vm_pid ]]; then
            wait "$vm_pid" 2>/dev/null || true
        fi
        tart delete "$vm" 2>/dev/null || true
    fi
    # A runner that took its job removes itself. This removes one that never got a job.
    if [[ -n $runner_id ]]; then
        github DELETE "/actions/runners/$runner_id" >/dev/null 2>&1 || true
    fi
    vm="" vm_pid="" runner_id="" runner_pid=""
}
trap cleanup EXIT
trap 'exit 130' INT TERM

run_one_job() {
    local name registration started last_busy now
    name=$label-$(date +%Y%m%d-%H%M%S)

    # A just-in-time registration lets the runner take one job, after which GitHub removes it.
    if ! registration=$(github POST /actions/runners/generate-jitconfig "$(jq -nc --arg name "$name" \
        --arg label "$label" '{name: $name, runner_group_id: 1, labels: ["self-hosted", "macOS", "ARM64", $label]}')"); then
        echo "$(date '+%H:%M:%S') GitHub refused to register a runner. Check the token." >&2
        sleep "$poll_seconds"
        return
    fi
    runner_id=$(jq -r .runner.id <<<"$registration")

    vm=$name
    tart clone "$image" "$vm"
    tart run --no-graphics ${net[@]+"${net[@]}"} "$vm" &
    vm_pid=$!

    local tries=0
    until tart exec "$vm" true 2>/dev/null; do
        tries=$((tries + 1))
        if ((tries > 60)); then
            echo "$(date '+%H:%M:%S') The VM didn't start within 2 minutes." >&2
            cleanup
            return
        fi
        sleep 2
    done

    # The registration goes in through stdin, so it never shows in a process list on this Mac.
    # A login shell reads the PATH that provision.sh saved.
    jq -r .encoded_jit_config <<<"$registration" |
        tart exec -i "$vm" /bin/bash -lc 'read -r config; cd ~/actions-runner && exec ./run.sh --jitconfig "$config"' &
    runner_pid=$!
    echo "$(date '+%H:%M:%S') Started $vm."

    started=$(date +%s)
    last_busy=$started
    while kill -0 "$runner_pid" 2>/dev/null; do
        sleep "$poll_seconds"
        now=$(date +%s)
        if [[ $(github GET "/actions/runners/$runner_id" 2>/dev/null | jq -r .busy) == true ]]; then
            last_busy=$now
        fi
        if ((now - last_busy > idle_limit)); then
            echo "$(date '+%H:%M:%S') $vm got no job in $((idle_limit / 60)) minutes." >&2
            break
        fi
        if ((now - started > job_limit)); then
            echo "$(date '+%H:%M:%S') $vm ran for over $((job_limit / 3600)) hours." >&2
            break
        fi
    done
    echo "$(date '+%H:%M:%S') Deleting $vm."
    cleanup
}

# Keeps the Mac awake while this script runs. A closed lid on battery still puts it to sleep.
caffeinate -i -w $$ &

echo "Waiting for jobs for $label. Ctrl+C stops."
while true; do
    if ! jobs_waiting=$(waiting_jobs); then
        echo "$(date '+%H:%M:%S') Couldn't reach GitHub. Trying again." >&2
        jobs_waiting=0
    fi
    if ((jobs_waiting > 0)); then
        run_one_job
    else
        sleep "$poll_seconds"
    fi
done
