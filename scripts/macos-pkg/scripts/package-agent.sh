#!/bin/bash
# launchd loads /Library/LaunchAgents at future logins. For sessions already
# open, address the GUI domain directly.
#
#   unload            remove the shared job and stop it in every session
#   load              install the packaged job and start it in every session
#   restore [plist]   undo an unload after an aborted upgrade. Without a saved
#                     plist there was no shared job, so only reopen the app.
set -eu
set -o pipefail

label=org.digitalhabits.blocker
plist="/Library/LaunchAgents/$label.plist"
app='/Applications/Digital Habits Blocker.app'
action=$1
source_plist="$(dirname "$0")/$label.plist"
case "$action" in
    unload)
        # A new login during the payload swap must also stay stopped.
        /bin/rm -f "$plist"
        ;;
    load) ;;
    restore)
        source_plist="${2:-}"
        [ -x "$app/Contents/MacOS/redd-block" ] || exit 0
        ;;
    *) exit 2 ;;
esac
if [ "$action" != unload ] && [ -n "$source_plist" ]; then
    # Before any launch: the app checks for this file at startup to decide
    # whether it must register its own per-user login item.
    /usr/bin/install -o root -g wheel -m 644 "$source_plist" "$plist"
fi

job_loaded() {
    /bin/launchctl print "$domain/$label" >/dev/null 2>&1
}

# Open the app as the session's user. The installer's TMPDIR is deleted when
# the install finishes, so do not pass it on.
open_app() {
    /bin/launchctl asuser "$uid" /usr/bin/sudo -u "#$uid" \
        /usr/bin/env -u TMPDIR /usr/bin/open "$@" </dev/null ||
        echo "Warning: could not open the app in $domain" >&2
}

stop_job() {
    local attempt
    # launchd can refuse a bootout while the job is still shutting down.
    for attempt in 1 2 3 4 5; do
        job_loaded || return 0
        /bin/launchctl bootout "$domain/$label" || echo "bootout attempt $attempt failed in $domain" >&2
        job_loaded || return 0
        /bin/sleep 1
    done
    return 1
}

start_job() {
    # Show the window to whoever ran the installer. Opening it before the job
    # is loaded also keeps the blocker running if launchd refuses the job;
    # open -W in the job then waits for this instance.
    if [ "$uid" = "$console_uid" ]; then
        open_app -a "$app"
    fi
    [ -n "$source_plist" ] || return 0
    /bin/launchctl bootstrap "$domain" "$plist" || true
    # The session may have logged out, or launchd may already have loaded the
    # new job at login.
    /bin/launchctl print "$domain" >/dev/null 2>&1 || return 0
    if ! job_loaded; then
        echo "Warning: could not load $label in $domain; launchd can load it at the next login" >&2
        if [ "$uid" != "$console_uid" ]; then
            open_app -g -a "$app" --args --autostart
        fi
    fi
}

console_uid=$(/usr/bin/stat -f %u /dev/console)
# A logged-in Aqua session owns a loginwindow process. At the login screen
# loginwindow is owned by root; a printable bootstrap domain alone is insufficient.
/bin/ps -axww -o uid=,comm= |
    /usr/bin/awk '$1 != 0 && $2 == "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow" {print $1}' |
    /usr/bin/sort -un | while read -r uid; do
    domain="gui/$uid"
    /bin/launchctl print "$domain" >/dev/null 2>&1 || continue
    if [ "$action" = unload ]; then
        stop_job || exit 1
    else
        start_job
    fi
done
