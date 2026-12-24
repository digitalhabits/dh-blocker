#!/bin/bash
# Embedded in the uninstall command. Run as root with the caller's numeric UID.
# Use only the shared definition and exact executable managed by the package.
#
# The bundle is root-owned, so only root can move it, or put it back. Do both
# here: every step that can fail runs before the point of no return, and a
# failure restores the bundle without asking for approval again. The first line
# of output is the directory holding the bundle, for the caller to Trash.
set -eu

invoking_uid=$1
case "$invoking_uid" in
    ''|*[!0-9]*) exit 1 ;;
esac
bundle='/Applications/Digital Habits Blocker.app'
agent='/Library/LaunchAgents/org.digitalhabits.blocker.plist'
label='org.digitalhabits.blocker'

if [ ! -d "$bundle" ] || [ -L "$bundle" ] || [ ! -f "$agent" ] || [ -L "$agent" ]; then
    printf 'The package installation changed before uninstall.\n' >&2
    exit 1
fi
# Enumerate active UIDs before changing anything.
uids=$(/bin/ps -axo uid=)
uids=$(printf '%s\n' "$uids" | /usr/bin/sort -un)

# Same volume and parent as the bundle, so each move is a single rename.
stage=$(/usr/bin/mktemp -d "${bundle%/*}/.dh-blocker-uninstall.XXXXXX")
staged="$stage/${bundle##*/}"
restore() {
    trap - EXIT
    [ -d "$staged" ] || { /bin/rmdir "$stage" 2>/dev/null || :; return; }
    # Another installer may have replaced the app. Never overwrite or nest.
    if [ -e "$bundle" ] || [ -L "$bundle" ] || ! /bin/mv "$staged" "$bundle"; then
        printf 'Could not restore the app. It is now at %s\n' "$staged" >&2
        return
    fi
    /bin/rmdir "$stage" 2>/dev/null || :
}
trap restore EXIT
/bin/mv "$bundle" "$staged"
/bin/rm -f "$agent"
trap - EXIT

# The caller can now Trash the bundle without another password prompt.
printf '%s\n' "$stage"
/usr/sbin/chown -RP "$invoking_uid" "$stage" || echo "Could not change the owner of $stage"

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
