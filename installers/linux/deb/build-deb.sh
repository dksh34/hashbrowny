#!/usr/bin/env bash
# Builds a native Debian (.deb) package for Hashbrowny (`hsb`)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LINUX_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${LINUX_DIR}/.." && pwd)"

VERSION="0.1.0"
ARCH="$(dpkg --print-architecture 2>/dev/null || uname -m)"
if [[ "${ARCH}" == "x86_64" ]]; then ARCH="amd64"; fi
if [[ "${ARCH}" == "aarch64" ]]; then ARCH="arm64"; fi

echo "==> Building release binary..."
(cd "${REPO_ROOT}" && cargo build --release)

STAGE_DIR="${REPO_ROOT}/target/deb-pkg/hashbrowny_${VERSION}_${ARCH}"
rm -rf "${STAGE_DIR}"
mkdir -p "${STAGE_DIR}/DEBIAN"
mkdir -p "${STAGE_DIR}/usr/local/bin"
mkdir -p "${STAGE_DIR}/usr/share/applications"
mkdir -p "${STAGE_DIR}/usr/share/icons/hicolor/scalable/apps"

sed "s/^Architecture:.*/Architecture: ${ARCH}/" "${SCRIPT_DIR}/control" > "${STAGE_DIR}/DEBIAN/control"
install -m 0755 "${SCRIPT_DIR}/postinst" "${STAGE_DIR}/DEBIAN/postinst"
install -m 0755 "${REPO_ROOT}/target/release/hsb" "${STAGE_DIR}/usr/local/bin/hsb"
install -m 0644 "${LINUX_DIR}/hashbrowny.desktop" "${STAGE_DIR}/usr/share/applications/hashbrowny.desktop"
install -m 0644 "${LINUX_DIR}/hashbrowny.svg" "${STAGE_DIR}/usr/share/icons/hicolor/scalable/apps/hashbrowny.svg"

OUT_DEB="${REPO_ROOT}/target/deb-pkg/hashbrowny_${VERSION}_${ARCH}.deb"
dpkg-deb --build --root-owner-group "${STAGE_DIR}" "${OUT_DEB}"
echo "==> Built Debian package: ${OUT_DEB}"
