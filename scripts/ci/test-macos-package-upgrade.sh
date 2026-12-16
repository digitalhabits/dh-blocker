#!/bin/bash
# Exercise package upgrade handling using private app bundles and launchctl fixtures.
set -euo pipefail
cd "$(dirname "$0")/../.."
scripts=scripts/macos-pkg/scripts
tmp=$(mktemp -d)
pids=()
cleanup() {
    for pid in "${pids[@]:-}"; do
        [ -n "$pid" ] && kill "$pid" 2>/dev/null || true
    done
    rm -rf "$tmp"
}
trap cleanup EXIT
mkdir "$tmp/agents"
export calls="$tmp/calls"
cat > "$tmp/ps" <<'PS'
#!/bin/bash
login=/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow
printf '0 %s\n501 %s\n88 /daemon\n502 %s\n' "$login" "$login" "$login"
PS
cat > "$tmp/launchctl" <<'CTL'
#!/bin/bash
if [ "$1" = bootstrap ]; then
    echo "$2" >> "$calls"
    [ "$2" = gui/502 ]
else
    [[ "$2" != */org.digitalhabits.blocker ]]
fi
CTL
chmod +x "$tmp/ps" "$tmp/launchctl"
sed -e "s|/Library/LaunchAgents|$tmp/agents|" -e "s|-o root -g wheel ||" \
    -e "s|/bin/ps |$tmp/ps |" -e "s|/bin/launchctl |$tmp/launchctl |g" \
    "$scripts/package-agent.sh" > "$tmp/package-agent.sh"
cp "$scripts/org.digitalhabits.blocker.plist" "$tmp/"
bash "$tmp/package-agent.sh" load 2>"$tmp/warnings"
[ "$(cat "$calls")" = "$(printf 'gui/501\ngui/502')" ]
grep -q 'gui/501' "$tmp/warnings"

# Use real processes, real ps and real bundle metadata. Only fixture PIDs can
# receive a signal, even if a developer has a production blocker running.
printf "%s\n" "#include <unistd.h>" "int main(void) { sleep(90); return 0; }" | /usr/bin/clang -x c - -o "$tmp/probe"
for id in com.reddblock org.example.unrelated; do
    app="$tmp/Downloads/$id.app"
    mkdir -p "$app/Contents/MacOS"
    cp "$tmp/probe" "$app/Contents/MacOS/redd-block"
    /usr/bin/plutil -create xml1 "$app/Contents/Info.plist"
    /usr/bin/plutil -insert CFBundleIdentifier -string "$id" "$app/Contents/Info.plist"
    "$app/Contents/MacOS/redd-block" 90 &
    pids+=("$!")
done
export fixture_pids=" ${pids[*]} "
cat > "$tmp/bash-env" <<'GUARD'
kill() { if [[ "$fixture_pids" == *" $2 "* ]]; then builtin kill "$@"; fi; }
GUARD
BASH_ENV="$tmp/bash-env" bash "$scripts/stop-apps.sh" 9999
kill -0 "${pids[0]}"
kill -0 "${pids[1]}"
BASH_ENV="$tmp/bash-env" bash "$scripts/stop-apps.sh"
if kill -0 "${pids[0]}" 2>/dev/null; then exit 1; fi
kill -0 "${pids[1]}"
echo "Aqua-session refusal, relocated app and unrelated process checks passed"
