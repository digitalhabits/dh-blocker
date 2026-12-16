#!/bin/bash
# Run in a logged-in macOS GUI session. Only the uniquely named test job and
# disposable app are touched; no administrator privileges are required.
set -euo pipefail
cd "$(dirname "$0")/../.."
root=$(mktemp -d /private/tmp/dh-agent-test.XXXXXXXX)
label="org.digitalhabits.test.${root##*.}"
app="$root/Test.app"
exe="$app/Contents/MacOS/probe"
plist="$root/$label.plist"
domain="gui/$(id -u)"
log="$root/starts"
elapsed() { /usr/bin/perl -MTime::HiRes=time -e 'printf "%.3f\n", time'; }
cleanup() {
    /bin/launchctl bootout "$domain/$label" >/dev/null 2>&1 || true
    if [ -f "$log" ]; then
        while read -r pid; do
            if [ "$(/bin/ps -ww -p "$pid" -o comm=)" = "$exe" ]; then kill "$pid" || true; fi
        done < "$log"
    fi
    rm -rf "$root"
}
trap cleanup EXIT
/bin/launchctl print "$domain" >/dev/null
mkdir -p "$app/Contents/MacOS"
cat > "$app/Contents/Info.plist" <<PLIST
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$label</string>
<key>CFBundleExecutable</key><string>probe</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>LSUIElement</key><true/>
</dict></plist>
PLIST
cat > "$root/probe.m" <<OBJC
#import <Cocoa/Cocoa.h>
#include <unistd.h>
int main(void) {
    [NSApplication sharedApplication];
    FILE *log = fopen("$log", "a");
    if (!log) return 1;
    fprintf(log, "%d\n", getpid());
    fclose(log);
    [NSApp run];
    return 0;
}
OBJC
/usr/bin/clang -framework Cocoa "$root/probe.m" -o "$exe"
/usr/bin/codesign -s - "$app"
/usr/bin/sed -e "s|org.digitalhabits.blocker|$label|g" -e "s|com.reddblock|$label|g" \
    -e "s|/Applications/Digital Habits Blocker.app/Contents/MacOS/redd-block|$exe|g" \
    -e "s|/Applications/Digital Habits Blocker.app|$app|g" \
    scripts/macos-pkg/scripts/org.digitalhabits.blocker.plist > "$plist"
/usr/bin/plutil -lint "$plist"
wait_for_start() {
    local expected="$1"
    for ((i=0;i<200;i++)); do
        if [ -f "$log" ] && [ "$(wc -l < "$log")" -ge "$expected" ]; then
            [ "$(wc -l < "$log")" -eq "$expected" ]
            return
        fi
        sleep 0.1
    done
    echo "Timed out waiting for start $expected" >&2
    return 1
}
stop_probe() {
    local pid
    pid=$(tail -1 "$log")
    [ "$(/bin/ps -ww -p "$pid" -o comm=)" = "$exe" ]
    kill -TERM "$pid"
}
# Finder can start the app before launchd takes over. open -W must wait for
# that instance without creating a second one.
/usr/bin/open -g "$app"
wait_for_start 1
/bin/launchctl bootstrap "$domain" "$plist"
sleep 12
[ "$(wc -l < "$log")" -eq 1 ]
for expected in 2 3; do
    start=$(elapsed)
    stop_probe
    wait_for_start "$expected"
    /usr/bin/awk -v n="$expected" -v a="$start" -v b="$(elapsed)" 'BEGIN {printf "Start %d after SIGTERM: %.2f seconds\n", n, b-a}'
done
# Simulate the package swap. The app must stay closed throughout the gap.
/bin/launchctl bootout "$domain/$label"
stop_probe
sleep 12
[ "$(wc -l < "$log")" -eq 3 ]
/bin/launchctl bootstrap "$domain" "$plist"
wait_for_start 4
# Once the bundle has moved to Trash its canonical executable is gone.
pid=$(tail -1 "$log")
[ "$(/bin/ps -ww -p "$pid" -o comm=)" = "$exe" ]
mv "$app" "$root/Trashed.app"
kill -TERM "$pid"
sleep 12
[ "$(wc -l < "$log")" -eq 4 ]
echo "Finder launch, restart, package swap and Trash checks passed"
