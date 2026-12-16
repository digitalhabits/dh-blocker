#!/bin/bash
# launchd loads /Library/LaunchAgents at future logins. For sessions already
# open, address the GUI domain directly. Never open an app as the installer.
set -eu
set -o pipefail

label=org.digitalhabits.blocker
plist="/Library/LaunchAgents/$label.plist"
case "$1" in
    unload)
        # A new login during the payload swap must also stay stopped.
        /bin/rm -f "$plist"
        ;;
    load)
        /usr/bin/install -o root -g wheel -m 644 "$(dirname "$0")/$label.plist" "$plist"
        ;;
    *) exit 2 ;;
esac

# A logged-in Aqua session owns a loginwindow process. At the login screen
# loginwindow is owned by root; a printable bootstrap domain alone is insufficient.
/bin/ps -axww -o uid=,comm= |
    /usr/bin/awk '$1 != 0 && $2 == "/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow" {print $1}' |
    /usr/bin/sort -un | while read -r uid; do
    domain="gui/$uid"
    /bin/launchctl print "$domain" >/dev/null 2>&1 || continue
    if [ "$1" = unload ] && /bin/launchctl print "$domain/$label" >/dev/null 2>&1; then
        /bin/launchctl bootout "$domain/$label" || {
            if /bin/launchctl print "$domain/$label" >/dev/null 2>&1; then exit 1; fi
        }
    fi
    if [ "$1" = load ]; then
        /bin/launchctl bootstrap "$domain" "$plist" || {
            # The session may have logged out or launchd may already have
            # loaded the new job at login.
            if /bin/launchctl print "$domain" >/dev/null 2>&1 &&
                ! /bin/launchctl print "$domain/$label" >/dev/null 2>&1; then
                echo "Warning: could not load $label in $domain; launchd can load it at the next login" >&2
            fi
        }
    fi
done
