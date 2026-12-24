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
printf '0 %s\n501 %s\n88 /daemon\n502 %s\n503 %s\n' "$login" "$login" "$login" "$login"
PS
# 501 refuses the job. A session has it only once bootstrapped, so removing
# "$jobs/<uid>" also models a bootout. $bootout_failures makes bootout fail.
export jobs="$tmp/jobs"
mkdir "$jobs"
cat > "$tmp/launchctl" <<'CTL'
#!/bin/bash
uid=${2#gui/}; uid=${uid%%/*}
case "$1" in
    bootstrap) echo "bootstrap $uid" >> "$calls"; [ "$uid" != 501 ] && touch "$jobs/$uid" ;;
    bootout)
        left=$(cat "$tmp_failures" 2>/dev/null || echo 0)
        if [ "$left" -gt 0 ]; then echo $((left - 1)) > "$tmp_failures"; exit 1; fi
        rm -f "$jobs/$uid" ;;
    print) case "$2" in */org.digitalhabits.blocker) [ -e "$jobs/$uid" ] ;; esac ;;
    asuser) shift; uid=$1; shift; echo "open $uid $*" >> "$calls" ;;
esac
CTL
export tmp_failures="$tmp/bootout-failures"
printf '#!/bin/bash\necho 502\n' > "$tmp/stat"
chmod +x "$tmp/ps" "$tmp/launchctl" "$tmp/stat"
app="$tmp/Digital Habits Blocker.app"
mkdir -p "$app/Contents/MacOS"
touch "$app/Contents/MacOS/redd-block"
chmod +x "$app/Contents/MacOS/redd-block"
hooks="$tmp/hooks"
mkdir "$hooks"
sed -e "s|/Library/LaunchAgents|$tmp/agents|" -e "s|-o root -g wheel ||" \
    -e "s|/Applications/Digital Habits Blocker.app|$app|" \
    -e "s|/bin/ps |$tmp/ps |" -e "s|/usr/bin/stat |$tmp/stat |" \
    -e "s|/bin/launchctl |$tmp/launchctl |g" -e "s|/bin/sleep |: |" \
    "$scripts/package-agent.sh" > "$hooks/package-agent.sh"
cp "$scripts/org.digitalhabits.blocker.plist" "$hooks/"
plist="$tmp/agents/org.digitalhabits.blocker.plist"

# The installing user gets a visible window. A session that refuses the job
# still gets a running, hidden app; an accepted job needs no extra launch.
bash "$hooks/package-agent.sh" load 2>"$tmp/warnings"
grep -q 'gui/501' "$tmp/warnings"
[ "$(grep -c '^bootstrap' "$calls")" = 3 ]
grep '^open 501' "$calls" | grep -q -- '--autostart'
grep -q '^open 502' "$calls"
if grep '^open 502' "$calls" | grep -q -- '--autostart'; then exit 1; fi
if grep -q '^open 503' "$calls"; then exit 1; fi
[ "$(grep -n '^open 502' "$calls" | cut -d: -f1)" -lt "$(grep -n '^bootstrap 502' "$calls" | cut -d: -f1)" ]

# launchd can still be shutting the job down on the first attempts.
echo 2 > "$tmp_failures"
bash "$hooks/package-agent.sh" unload
[ ! -e "$plist" ] && [ -z "$(ls "$jobs")" ]
echo "Installing user, refused session and slow bootout checks passed"

# Run the real preinstall up to its first abort points. Nothing after them is
# included, because the rest of the hook works on the real system.
sed -n '1,/stop-apps.sh/p' "$scripts/preinstall" |
    sed -e "s|/var/log/redd-block-pkg-preinstall.log|$tmp/preinstall.log|" \
        -e "s|/Library/LaunchAgents|$tmp/agents|" > "$hooks/preinstall"
printf '#!/bin/bash\nexit 1\n' > "$hooks/stop-apps.sh"
for abort in stop-apps bootout; do
    bash "$hooks/package-agent.sh" load 2>/dev/null
    echo "<!-- previous version -->" >> "$plist"
    : > "$calls"
    if [ "$abort" = bootout ]; then echo 99 > "$tmp_failures"; fi
    if bash "$hooks/preinstall" >/dev/null 2>&1; then exit 1; fi
    rm -f "$tmp_failures"
    grep -q 'previous version' "$plist"
    [ -e "$jobs/502" ] && [ -e "$jobs/503" ]
    grep -q '^open 502' "$calls"
done
# Without an earlier shared job, an aborted upgrade must not add one.
rm -f "$plist" "$jobs"/*
: > "$calls"
if bash "$hooks/preinstall" >/dev/null 2>&1; then exit 1; fi
[ ! -e "$plist" ]
if grep -q '^bootstrap' "$calls"; then exit 1; fi
grep -q '^open 502' "$calls"
echo "Aborted upgrade checks passed"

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
