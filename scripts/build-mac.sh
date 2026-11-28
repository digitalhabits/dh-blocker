#!/bin/bash
# Build the macOS desktop app bundle (.app). Output is
# `for-distribution/Digital Habits Blocker.app`. For a shippable installer, run
# `scripts/build-mac-pkg.sh --release` next (or `pnpm build:mac-all`
# for both in one go).

set -euo pipefail

# Source environment variables for signing/notarization if present.
if [ -f .env ]; then
  set -a
  # shellcheck disable=SC1091
  source .env
  set +a
fi

# Support the older APPLE_PASSWORD name by mapping it to the variable
# the notarize hook actually reads.
if [ -n "${APPLE_PASSWORD:-}" ] && [ -z "${APPLE_APP_SPECIFIC_PASSWORD:-}" ]; then
  export APPLE_APP_SPECIFIC_PASSWORD="${APPLE_PASSWORD}"
fi

# Tauri v2 expects CI to be "true"/"false", not "1"/"0".
TAURI_CI="${CI:-}"
if [ "$TAURI_CI" = "1" ]; then
  TAURI_CI="true"
elif [ "$TAURI_CI" = "0" ]; then
  TAURI_CI="false"
fi

BUILD_TARGET="${BUILD_MAC_TARGET:-universal-apple-darwin}"
APP_NAME="Digital Habits Blocker"
DIST_DIR="for-distribution"

CONFIG_ARGS=()
if [[ "${1:-}" == "--classroom" ]]; then
  APP_NAME="Blocker Classroom"
  DIST_DIR="$DIST_DIR/classroom"
  # Package tests use ad-hoc signing. Classroom publication is held while
  # old regular installers and the Store can still install beside it.
  unset APPLE_CERTIFICATE APPLE_CERTIFICATE_PASSWORD APPLE_ID APPLE_PASSWORD
  unset APPLE_APP_SPECIFIC_PASSWORD APPLE_TEAM_ID APPLE_API_KEY APPLE_API_KEY_PATH APPLE_API_ISSUER
  CONFIG_ARGS=(
    --config src-tauri/tauri.classroom.conf.json
    --config '{"bundle":{"active":true,"macOS":{"signingIdentity":"-"}}}'
  )
elif [ -n "${APPLE_SIGNING_IDENTITY_OVERRIDE:-}" ]; then
  echo "Using signing identity override: ${APPLE_SIGNING_IDENTITY_OVERRIDE}"
  CONFIG_ARGS=(
    --config
    "{\"bundle\":{\"macOS\":{\"signingIdentity\":\"${APPLE_SIGNING_IDENTITY_OVERRIDE}\"}}}"
  )
fi

CARGO_TARGET_DIR="$(node -e 'process.stdout.write(require("./scripts/build-env").getCargoTargetDir(process.env))')"
if [[ "${1:-}" == "--classroom" ]]; then
  CARGO_TARGET_DIR="$CARGO_TARGET_DIR/classroom"
fi
export CARGO_TARGET_DIR
TARGET_DIR="${CARGO_TARGET_DIR}/${BUILD_TARGET}/release/bundle"

echo "Building $APP_NAME for macOS (${BUILD_TARGET})..."
# `--bundles app` tells Tauri to produce only the .app, skipping its
# own .dmg target. We distribute via scripts/build-mac-pkg.sh, which
# wraps the .app in a signed .pkg with migration pre/post-install scripts.
CI="${TAURI_CI:-false}" \
pnpm exec tauri build --bundles app --target "${BUILD_TARGET}" ${CONFIG_ARGS[@]+"${CONFIG_ARGS[@]}"}

APP_SOURCE="${TARGET_DIR}/macos/$APP_NAME.app"

mkdir -p "$DIST_DIR"

if [[ ! -d "$APP_SOURCE" ]]; then
  echo "Missing app bundle: $APP_SOURCE" >&2
  exit 1
fi
rm -rf "$DIST_DIR/$APP_NAME.app"
cp -R "$APP_SOURCE" "$DIST_DIR/$APP_NAME.app"

echo ""
echo "Build complete."
echo "  App: $DIST_DIR/$APP_NAME.app"
