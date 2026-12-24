#!/usr/bin/env bash
# Runs Mac jobs on this Mac, each in a new VM made from the cerno-runner image (D-166). Every 30
# seconds it asks GitHub whether a job is waiting for the cerno-mac label in one of the repos it
# serves. When one is, it starts a VM and registers a runner in that repo for that one job. The VM
# is deleted when the job ends. One VM runs at a time. Stop it with Ctrl+C, which deletes the VM too.
#
# It serves the repos listed in ~/.config/mac-runner/repos, one owner/name a line. The first start
# makes the file with hwwilliams/cerno in it. It reads the file again before each look, so a change
# needs no restart. A repo gets a runner only while it requires approval for workflow runs
# from all external contributors, because a fork's pull request could otherwise run its code here.
#
# The GitHub token comes from the login keychain, under the service name cerno-mac-runner. It needs
# Administration (read and write) and Actions (read) on each repo. It never enters the VM. Only the
# runner's one-job registration does.
#
# CERNO_RUNNER_SOFTNET=0 starts the VM on Tart's usual network, for a Mac without Softnet.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
api=https://api.github.com
repos_file=$HOME/.config/mac-runner/repos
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

require_tools tart jq curl
if ! tart get "$image" >/dev/null 2>&1; then
    echo "There's no $image image yet. Run tools/mac-runner/build-image.sh first." >&2
    exit 1
fi
if ! token=$(security find-generic-password -s "$service" -w); then
    echo "No token in the keychain. tools/mac-runner/README.md says how to add it." >&2
    exit 1
fi

mkdir -p "$(dirname "$repos_file")"
# One copy at a time, since each one deletes the VMs it finds at its start, the other's included.
# It exits with 0 here, so the login item doesn't start it again every minute.
lock=$(dirname "$repos_file")/run.pid
if [[ -f $lock && $(ps -p "$(cat "$lock")" -o command= 2>/dev/null) == *run.sh* ]]; then
    echo "run.sh is running already, as process $(cat "$lock")." >&2
    exit 0
fi
echo $$ >"$lock"

if [[ ! -f $repos_file ]]; then
    echo hwwilliams/cerno >"$repos_file"
    log "Made $repos_file, which lists the repos to serve."
fi

# VMs left by a run of this script that was killed, or by a Mac that lost power.
tart list --format json | jq -r '.[] | select(.Source == "local") | .Name' |
    while read -r old; do
        if [[ $old == "$label"-* ]]; then
            log "Deleting $old, which an earlier run left."
            tart stop "$old" >/dev/null 2>&1 || true
            tart delete "$old" || true
        fi
    done

# The token goes to curl through a file descriptor, so it never shows in the process list.
github() {
    local method=$1 path=$2 body=${3:-}
    local args=(--proto '=https' --tlsv1.2 --connect-timeout 10 --max-time 60 -fsS -X "$method"
        -H "Accept: application/vnd.github+json" -H "X-GitHub-Api-Version: 2022-11-28")
    if [[ -n $body ]]; then
        args+=(--data "$body")
    fi
    curl "${args[@]}" -K <(printf 'header = "Authorization: Bearer %s"\n' "$token") "$api$path"
}

# The repos to serve, the repos skipped for their approval setting, and the lines of the repos file
# left out, each between spaces. A skipped repo and a line left out are logged once.
repos=" "
skipped=" "
ignored=" "

# Reads the repos to serve into $repos, leaving out blank lines and comments. A line that isn't
# owner/name is left out too.
read_repos() {
    local line
    repos=" "
    while read -r line || [[ -n $line ]]; do
        line=${line%%#*}
        line=${line//[[:space:]]/}
        if [[ $line =~ ^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$ ]]; then
            repos="$repos$line "
        elif [[ -n $line && $ignored != *" $line "* ]]; then
            log "Ignoring '$line' in $repos_file, which isn't owner/name."
            ignored="$ignored$line "
        fi
    done <"$repos_file"
}

# Prints how the repo treats a pull request from an outside contributor. Only
# all_external_contributors makes every one wait for the maintainer's approval before its
# workflows run. Prints nothing when GitHub doesn't answer.
approval_policy() {
    github GET "/repos/$1/actions/permissions/fork-pr-contributor-approval" 2>/dev/null |
        jq -r .approval_policy || true
}

# Prints "yes" when a job in the repo is waiting for a runner with the label. A job waits in a run
# that's queued, or in one that's in progress when an earlier job of the run has started.
job_waiting() {
    local status id
    for status in queued in_progress; do
        github GET "/repos/$1/actions/runs?status=$status&per_page=50" | jq -r '.workflow_runs[].id'
    done | sort -u | while read -r id; do
        if github GET "/repos/$1/actions/runs/$id/jobs?filter=latest&per_page=100" |
            jq -e --arg label "$label" 'any(.jobs[]; .status == "queued" and (.labels | index($label)))' >/dev/null; then
            echo yes
            break
        fi
    done
}

vm=""
vm_pid=""
# The API path of the runner registered for the job, such as /repos/<owner>/<name>/actions/runners/7.
runner=""
runner_pid=""
# Whether the last runner started a job. When it didn't, the main loop waits before trying again.
got_job=no

cleanup() {
    if [[ -n $runner_pid ]]; then
        kill "$runner_pid" 2>/dev/null || true
        wait "$runner_pid" 2>/dev/null || true
    fi
    # A runner that finished its job has removed itself already. This removes one that never got a
    # job, or whose job was stopped. It comes before the VM, which can take a while to stop.
    if [[ -n $runner ]]; then
        github DELETE "$runner" >/dev/null 2>&1 || true
    fi
    if [[ -n $vm ]]; then
        remove_vm "$vm" "$vm_pid"
    fi
    vm="" vm_pid="" runner="" runner_pid=""
}
trap 'cleanup; rm -f "$lock"' EXIT
trap 'exit 130' INT TERM

# Runs one job of the repo given.
run_one_job() {
    local name registration started now last_check busy
    name=$label-$(date +%Y%m%d-%H%M%S)

    # A just-in-time registration lets the runner take one job, after which GitHub removes it.
    if ! registration=$(github POST "/repos/$1/actions/runners/generate-jitconfig" "$(jq -nc --arg name "$name" \
        --arg label "$label" '{name: $name, runner_group_id: 1, labels: ["self-hosted", "macOS", "ARM64", $label]}')"); then
        log "GitHub refused to register a runner in $1. Check that the token covers it."
        return
    fi
    runner=/repos/$1/actions/runners/$(jq -r .runner.id <<<"$registration")

    if ! tart clone "$image" "$name"; then
        log "Couldn't make $name from the $image image."
        cleanup
        return
    fi
    vm=$name
    tart run --no-graphics ${net[@]+"${net[@]}"} "$vm" &
    vm_pid=$!
    if ! wait_for_vm "$vm" "$vm_pid"; then
        cleanup
        return
    fi

    # The registration goes in through stdin, so it never shows in a process list on this Mac.
    # The single quotes are meant: $config expands in the VM.
    # shellcheck disable=SC2016
    jq -r .encoded_jit_config <<<"$registration" |
        tart exec -i "$vm" /bin/bash -lc 'read -r config; cd ~/actions-runner && exec ./run.sh --jitconfig "$config"' &
    runner_pid=$!
    log "Started $vm for $1."

    # Looks every 2 seconds for the end of the job, and asks GitHub every 30 seconds whether the
    # runner has started it, until it has.
    started=$(date +%s)
    last_check=$started
    while kill -0 "$runner_pid" 2>/dev/null; do
        sleep 2
        now=$(date +%s)
        if ((now - started > job_limit)); then
            log "$vm ran for over $((job_limit / 3600)) hours."
            break
        fi
        if [[ $got_job == yes ]] || ((now - last_check < poll_seconds)); then
            continue
        fi
        last_check=$now
        # A failed request gives neither answer, and counts as neither.
        busy=$(github GET "$runner" 2>/dev/null | jq -r .busy) || true
        if [[ $busy == true ]]; then
            got_job=yes
        elif [[ $busy == false ]] && ((now - started > idle_limit)); then
            log "$vm got no job in $((idle_limit / 60)) minutes."
            break
        fi
    done
    # A job shorter than one check still counts. The runner removes itself only after a job.
    if [[ $got_job == no ]] && ! github GET "$runner" >/dev/null 2>&1; then
        got_job=yes
    fi
    log "Deleting $vm."
    cleanup
}

# Keeps the Mac awake while this script runs. A closed lid on battery still puts it to sleep.
caffeinate -i -w $$ &

log "Waiting for jobs for $label. Ctrl+C stops."
while true; do
    got_job=no
    read_repos
    for next in $repos; do
        # A skipped repo costs one call until its setting is right. Its jobs aren't looked at.
        if [[ $skipped == *" $next "* && $(approval_policy "$next") != all_external_contributors ]]; then
            continue
        fi
        if [[ $(job_waiting "$next") != yes ]]; then
            continue
        fi
        # Checked before each runner, so a repo whose setting changed stops getting runners at once.
        policy=$(approval_policy "$next")
        if [[ $policy != all_external_contributors ]]; then
            if [[ $skipped != *" $next "* && -z $policy ]]; then
                log "Skipping $next, because GitHub didn't give its approval setting. Check that the token covers it."
            elif [[ $skipped != *" $next "* ]]; then
                log "Skipping $next, which doesn't require approval for all external contributors."
            fi
            skipped="${skipped/ $next / }$next "
            continue
        fi
        skipped=${skipped/ $next / }
        run_one_job "$next"
        # A runner that got no job goes on to the next repo, so one repo can't hold up the rest.
        if [[ $got_job == yes ]]; then
            break
        fi
    done
    # After a job, the next look comes at once, because another job may be waiting. The sleep runs
    # in the background, so a stop from Ctrl+C or launchd ends it at once.
    if [[ $got_job == no ]]; then
        sleep "$poll_seconds" &
        wait $! || true
    fi
done
