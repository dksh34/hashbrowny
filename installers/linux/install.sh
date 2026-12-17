#!/usr/bin/env bash
# Native Linux Installer for Hashbrowny (`hsb`)
# Installs:
#   - /usr/local/bin/hsb
#   - /usr/share/applications/hashbrowny.desktop
#   - /usr/share/icons/hicolor/scalable/apps/hashbrowny.svg
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"

PREFIX="${PREFIX:-/usr/local}"
BIN_DIR="${DESTDIR:-}${PREFIX}/bin"
APP_DIR="${DESTDIR:-}/usr/share/applications"
ICON_DIR="${DESTDIR:-}/usr/share/icons/hicolor/scalable/apps"

BIN_SRC="${REPO_ROOT}/target/release/hsb"

if [[ ! -x "${BIN_SRC}" ]]; then
    echo "==> Building Hashbrowny (hsb) in release mode..."
    (cd "${REPO_ROOT}" && cargo build --release)
fi

SUDO=""
if [[ "${EUID}" -ne 0 && -z "${DESTDIR:-}" ]]; then
    if command -v sudo >/dev/null 2>&1; then
        SUDO="sudo"
    else
        echo "Error: root privileges (or DESTDIR) required to install to ${BIN_DIR} and ${APP_DIR}." >&2
        exit 1
    fi
fi

echo "==> Installing hsb binary to ${BIN_DIR}/hsb"
${SUDO} install -d "${BIN_DIR}"
${SUDO} install -m 0755 "${BIN_SRC}" "${BIN_DIR}/hsb"

echo "==> Installing desktop launcher to ${APP_DIR}/hashbrowny.desktop"
${SUDO} install -d "${APP_DIR}"
${SUDO} install -m 0644 "${SCRIPT_DIR}/hashbrowny.desktop" "${APP_DIR}/hashbrowny.desktop"

echo "==> Installing vector icon to ${ICON_DIR}/hashbrowny.svg"
${SUDO} install -d "${ICON_DIR}"
${SUDO} install -m 0644 "${SCRIPT_DIR}/hashbrowny.svg" "${ICON_DIR}/hashbrowny.svg"

if [[ -z "${DESTDIR:-}" ]]; then
    ${SUDO} touch /usr/share/icons/hicolor || true
    if command -v update-desktop-database >/dev/null 2>&1; then
        ${SUDO} update-desktop-database /usr/share/applications || true
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        ${SUDO} gtk-update-icon-cache -f -t /usr/share/icons/hicolor || true
    fi
    if command -v kbuildsycoca6 >/dev/null 2>&1; then
        kbuildsycoca6 --noincremental >/dev/null 2>&1 || true
    fi
    if [[ -f /etc/shells ]] && ! grep -qx "/usr/local/bin/hsb" /etc/shells; then
        echo "==> Registering /usr/local/bin/hsb in /etc/shells"
        echo "/usr/local/bin/hsb" | ${SUDO} tee -a /etc/shells >/dev/null || true
    fi
fi

echo "==> Hashbrowny (hsb) installed! Run 'hsb' or launch 'Hashbrowny' from your application launcher."
