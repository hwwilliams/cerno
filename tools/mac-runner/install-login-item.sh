#!/usr/bin/env bash
# Installs run.sh as a login item on this Mac (D-166), through a launchd agent. It then starts when
# the user logs in, starts again a minute after it fails, and writes to
# ~/Library/Logs/cerno-mac-runner.log. A stop gives run.sh 3 minutes to delete its VM and runner.
# It runs the run.sh next to this script, so run this again after moving the folder.
#
# --uninstall stops it and removes the login item.
# Works with the bash 3.2 that macOS has.
set -euo pipefail

here=$(cd "$(dirname "$0")" && pwd)
# shellcheck source-path=SCRIPTDIR source=common.sh
. "$here/common.sh"
name=local.$service
plist=$HOME/Library/LaunchAgents/$name.plist
log=$HOME/Library/Logs/$service.log
domain=gui/$(id -u)
# launchd starts programs with a short PATH, which leaves out Homebrew's tools, so the login item
# gets this one.
path=/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin

# Stopping the agent sends run.sh a SIGTERM, which deletes its VM and its runner. bootout can
# return before run.sh has ended, and bootstrap fails until it has.
launchctl bootout "$domain/$name" 2>/dev/null || true
tries=0
while launchctl print "$domain/$name" >/dev/null 2>&1; do
    tries=$((tries + 1))
    if ((tries > 200)); then
        echo "The login item didn't stop within 200 seconds." >&2
        exit 1
    fi
    sleep 1
done

if [[ ${1:-} == --uninstall ]]; then
    rm -f "$plist"
    echo "Removed the login item. The log is still in $log."
    exit 0
fi

PATH=$path require_tools tart jq curl
mkdir -p "$(dirname "$plist")" "$(dirname "$log")"
cat >"$plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>$name</string>
    <key>ProgramArguments</key>
    <array>
        <string>/bin/bash</string>
        <string>$here/run.sh</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>$path</string>
    </dict>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <dict>
        <key>SuccessfulExit</key>
        <false/>
    </dict>
    <key>ThrottleInterval</key>
    <integer>60</integer>
    <key>ExitTimeOut</key>
    <integer>180</integer>
    <key>StandardOutPath</key>
    <string>$log</string>
    <key>StandardErrorPath</key>
    <string>$log</string>
</dict>
</plist>
EOF
plutil -lint "$plist" >/dev/null
launchctl bootstrap "$domain" "$plist"
echo "Installed the login item, which starts run.sh now. Its log, $log, says how that went."
