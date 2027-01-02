#!/bin/bash
# The package closes installed GUI and native-host processes before upgrading.
# After Trash the uninstaller closes only the canonical app in other accounts.
set -eu
set -o pipefail
stop_apps() {
    local signal="$1" exclude_uid="$2" pid uid exe bundle binary identity owner executable
    /bin/ps -axww -o pid=,uid=,comm= | while read -r pid uid exe; do
        bundle="${exe%/Contents/MacOS/*}"
        case "$bundle" in
            '/Applications/Digital Habits Blocker.app') ;;
            '/Applications/ReDD Blocker.app'|'/Applications/ReDD Block.app'|'/Applications/Fristed.app')
                [ -z "$exclude_uid" ] || continue ;;
            *.app)
                # An older copy in Downloads or App Translocation can hold
                # the single-instance slot. Match its bundle identity as well
                # as its executable, and leave other copies alone on uninstall.
                [ -z "$exclude_uid" ] && [ "$exe" = "$bundle/Contents/MacOS/redd-block" ] || continue
                [ -f "$bundle/Contents/Info.plist" ] || continue
                [ "$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$bundle/Contents/Info.plist" 2>/dev/null)" = com.reddblock ] || continue ;;
            *) continue ;;
        esac
        [ "$uid" != "$exclude_uid" ] || continue
        binary="${bundle##*/}"
        case "$exe" in
            "$bundle/Contents/MacOS/redd-block"|"$bundle/Contents/MacOS/${binary%.app}") ;;
            *) continue ;;
        esac
        # Recheck after enumeration in case the process exited and its PID
        # was recycled. macOS retains the launch path across a Trash move.
        identity=$(/bin/ps -ww -p "$pid" -o uid=,comm=) || continue
        read -r owner executable <<< "$identity"
        [ "$owner" = "$uid" ] && [ "$executable" = "$exe" ] || continue
        kill "-$signal" "$pid" 2>/dev/null || true
    done
}
stop_apps TERM "${1:-}"
sleep 2
stop_apps KILL "${1:-}"
