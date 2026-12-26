#!/bin/bash
# Both PKGs use fixed, non-relocatable paths in /Applications.
case "$1" in
    regular)
        own_name="Digital Habits Blocker"
        opposite_names=("Blocker Classroom")
        ;;
    classroom)
        own_name="Blocker Classroom"
        opposite_names=("Digital Habits Blocker" "ReDD Blocker" "ReDD Block" "Fristed")
        ;;
    *)
        echo "Invalid Blocker package edition." >&2
        exit 1
        ;;
esac

for name in "${opposite_names[@]}"; do
    bundle="$2/$name.app"
    if [[ -e "$bundle" || -L "$bundle" ]]; then
        echo "Uninstall $name before installing $own_name." >&2
        exit 1
    fi
done
