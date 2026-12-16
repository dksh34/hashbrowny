#!/usr/bin/env bash
# Direct one-line macOS installer for Hashbrowny (`hsb`)
# Installs /Applications/Hashbrowny.app, /usr/local/bin/hsb, and registers /etc/shells
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

"${SCRIPT_DIR}/build-macos-bundle.sh" "$@"

BUNDLE_SRC="${REPO_ROOT}/target/macos-bundle/Hashbrowny.app"
APP_DEST="/Applications/Hashbrowny.app"
BIN_DEST="/usr/local/bin/hsb"

SUDO=""
if [[ "${EUID}" -ne 0 ]]; then
    SUDO="sudo"
fi

echo "==> Installing Hashbrowny.app to ${APP_DEST}"
${SUDO} rm -rf "${APP_DEST}"
${SUDO} cp -R "${BUNDLE_SRC}" "${APP_DEST}"

echo "==> Linking ${BIN_DEST} -> ${APP_DEST}/Contents/MacOS/hsb"
${SUDO} mkdir -p /usr/local/bin
${SUDO} ln -sf "${APP_DEST}/Contents/MacOS/hsb" "${BIN_DEST}"

if [[ -f /etc/shells ]] && ! grep -qx "${BIN_DEST}" /etc/shells; then
    echo "==> Registering ${BIN_DEST} in /etc/shells"
    echo "${BIN_DEST}" | ${SUDO} tee -a /etc/shells >/dev/null || true
fi

echo "==> Hashbrowny (hsb) installed on macOS! Run 'hsb' or open Hashbrowny from Spotlight / /Applications."
