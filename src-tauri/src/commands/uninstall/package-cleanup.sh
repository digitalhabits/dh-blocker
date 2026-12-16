#!/bin/bash
# Embedded in the uninstall command. Run as root with a phase and numeric UID.
# Use only the shared definition and exact executable managed by the package.
set -eu

phase=$1
invoking_uid=$2
case "$invoking_uid" in
    ''|*[!0-9]*) exit 1 ;;
esac
bundle='/Applications/Digital Habits Blocker.app'
agent='/Library/LaunchAgents/org.digitalhabits.blocker.plist'
label='org.digitalhabits.blocker'

case "$phase" in
    preflight)
        # Authorisation preflight leaves the installation intact.
        if [ ! -d "$bundle" ] || [ ! -f "$agent" ] || [ -L "$agent" ] || [ ! -w "${agent%/*}" ]; then
            printf 'The package installation changed before uninstall.\n' >&2
            exit 1
        fi
        exit 0
        ;;
    commit)
        if [ -e "$bundle" ] || [ -L "$bundle" ]; then
            printf 'The application bundle is still at its original path.\n' >&2
            exit 1
        fi
        ;;
    *) exit 1 ;;
esac

# Enumerate active UIDs before removing the definition. If this or unlinking
# fails, the caller can restore the bundle with its login item still in place.
uids=$(/bin/ps -axo uid=)
uids=$(printf '%s\n' "$uids" | /usr/bin/sort -un)
if [ -L "$agent" ]; then
    exit 1
fi
/bin/rm -f "$agent"

for uid in $uids; do
    domain="gui/$uid"
    /bin/launchctl bootout "$domain/$label" >/dev/null 2>&1 || :
done

# Embedded by Rust so no code from a writable bundle is executed as root.
if ! (
    set -- "$invoking_uid"
__STOP_INSTALLED_APPS__
); then
    echo "Could not stop all remaining package processes"
fi
