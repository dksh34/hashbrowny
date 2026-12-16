#!/usr/bin/env bash
# macOS .app Bundle Entrypoint: launches `hsb` inside iTerm2 (if installed) or Terminal.app
set -euo pipefail

BUNDLE_MACOS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HSB_BIN="${BUNDLE_MACOS_DIR}/hsb"

if [[ ! -x "${HSB_BIN}" ]]; then
    HSB_BIN="/usr/local/bin/hsb"
fi

TARGET_ARG="${1:-}"
if [[ -n "${TARGET_ARG}" ]]; then
    RUN_CMD="\"${HSB_BIN}\" \"${TARGET_ARG}\""
else
    RUN_CMD="\"${HSB_BIN}\""
fi

if [[ -d "/Applications/iTerm.app" ]]; then
    osascript <<EOF
tell application "iTerm"
    activate
    create window with default profile command "${RUN_CMD}"
end tell
EOF
else
    osascript <<EOF
tell application "Terminal"
    activate
    do script "${RUN_CMD}"
end tell
EOF
fi
