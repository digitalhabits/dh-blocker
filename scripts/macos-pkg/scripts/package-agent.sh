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

/bin/ps -axo uid= | /usr/bin/sort -un | while read -r uid; do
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
            if /bin/launchctl print "$domain" >/dev/null 2>&1; then
                /bin/launchctl print "$domain/$label" >/dev/null || exit 1
            fi
        }
    fi
done
