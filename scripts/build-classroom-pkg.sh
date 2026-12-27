#!/usr/bin/env bash
# Wraps a built "Digital Habits Classroom.app" in a click-through installer, so nobody
# can run it from a disk image without installing it.
#
#   scripts/build-classroom-pkg.sh "<path>/Digital Habits Classroom.app" <output folder>
#
# Signs when APPLE_DEVELOPER_INSTALLER_IDENTITY is set, and notarises when the
# APPLE_NOTARIZE_* and APPLE_TEAM_ID variables are set too.
# Separate from build-mac-pkg.sh, whose scripts clean up after old versions of
# the ordinary Blocker.
set -euo pipefail
APP="$1"
OUT="$2"
cd "$(dirname "$0")/macos-classroom-pkg"
ID=com.reddblock.classroom
[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$APP/Contents/Info.plist")" = "$ID" ] \
    || { echo "Not a Classroom build: $APP"; exit 1; }
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
PKG="$OUT/Digital-Habits-Classroom-$VERSION.pkg"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT" "$WORK/root"
ditto "$APP" "$WORK/root/Digital Habits Classroom.app"
# The block page is opened by the browser, so everyone must be able to read it.
chmod -R a+rX "$WORK/root"
# Not relocatable: otherwise macOS updates any other copy it finds (a build
# folder, Downloads) instead of installing into Applications.
pkgbuild --analyze --root "$WORK/root" "$WORK/component.plist" > /dev/null
/usr/libexec/PlistBuddy -c 'Set :0:BundleIsRelocatable false' "$WORK/component.plist"
pkgbuild --root "$WORK/root" --component-plist "$WORK/component.plist" --identifier "$ID.app" \
    --version "$VERSION" --install-location /Applications --scripts scripts "$WORK/component.pkg"
cat > "$WORK/distribution.xml" <<XML
<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>Digital Habits: Classroom</title>
    <welcome file="welcome.html" mime-type="text/html" />
    <domains enable_localSystem="true" />
    <options customize="never" require-scripts="false" rootVolumeOnly="true" hostArchitectures="arm64,x86_64" />
    <volume-check><allowed-os-versions><os-version min="11.0" /></allowed-os-versions></volume-check>
    <choices-outline><line choice="app" /></choices-outline>
    <choice id="app" visible="false"><pkg-ref id="$ID.app" /></choice>
    <pkg-ref id="$ID.app" version="$VERSION" onConclusion="none">component.pkg</pkg-ref>
</installer-gui-script>
XML
SIGN=()
[ -n "${APPLE_DEVELOPER_INSTALLER_IDENTITY:-}" ] && SIGN=(--sign "$APPLE_DEVELOPER_INSTALLER_IDENTITY")
productbuild --distribution "$WORK/distribution.xml" --resources resources --package-path "$WORK" \
    ${SIGN[@]+"${SIGN[@]}"} "$PKG"
if [ -n "${APPLE_NOTARIZE_USER:-}" ] && [ -n "${APPLE_NOTARIZE_PASS:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
    xcrun notarytool submit "$PKG" --apple-id "$APPLE_NOTARIZE_USER" --password "$APPLE_NOTARIZE_PASS" --team-id "$APPLE_TEAM_ID" --wait
    xcrun stapler staple "$PKG"
fi
echo "Built: $PKG"
