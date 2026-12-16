#!/usr/bin/env bash
# Builds macOS .pkg installer and drag-and-drop .dmg disk image for Hashbrowny
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
VERSION="0.1.0"

if [[ "$(uname -s)" != "Darwin" ]]; then
    echo "Error: pkgbuild/productbuild/hdiutil must run on macOS." >&2
    exit 1
fi

"${SCRIPT_DIR}/build-macos-bundle.sh" "$@"

BUNDLE_PATH="${REPO_ROOT}/target/macos-bundle/Hashbrowny.app"
STAGE_ROOT="${REPO_ROOT}/target/macos-pkg-root"
SCRIPTS_DIR="${REPO_ROOT}/target/macos-pkg-scripts"
OUT_DIR="${REPO_ROOT}/target/macos-installer"

rm -rf "${STAGE_ROOT}" "${SCRIPTS_DIR}"
mkdir -p "${STAGE_ROOT}/Applications" "${STAGE_ROOT}/usr/local/bin" "${SCRIPTS_DIR}" "${OUT_DIR}"

cp -R "${BUNDLE_PATH}" "${STAGE_ROOT}/Applications/Hashbrowny.app"
ln -sf "/Applications/Hashbrowny.app/Contents/MacOS/hsb" "${STAGE_ROOT}/usr/local/bin/hsb"

cat > "${SCRIPTS_DIR}/postinstall" <<'EOF'
#!/bin/sh
if [ -f /etc/shells ] && ! grep -qx "/usr/local/bin/hsb" /etc/shells; then
    echo "/usr/local/bin/hsb" >> /etc/shells || true
fi
exit 0
EOF
chmod 0755 "${SCRIPTS_DIR}/postinstall"

COMPONENT_PKG="${OUT_DIR}/Hashbrowny-component-${VERSION}.pkg"
FINAL_PKG="${OUT_DIR}/Hashbrowny-${VERSION}.pkg"

pkgbuild \
    --root "${STAGE_ROOT}" \
    --scripts "${SCRIPTS_DIR}" \
    --identifier "sh.hashbrowny.hsb" \
    --version "${VERSION}" \
    --install-location "/" \
    "${COMPONENT_PKG}"

productbuild \
    --package "${COMPONENT_PKG}" \
    "${FINAL_PKG}"
rm -f "${COMPONENT_PKG}"

echo "==> Built macOS installer package: ${FINAL_PKG}"

DMG_STAGE="${REPO_ROOT}/target/macos-dmg-stage"
FINAL_DMG="${OUT_DIR}/Hashbrowny-${VERSION}.dmg"
rm -rf "${DMG_STAGE}" "${FINAL_DMG}"
mkdir -p "${DMG_STAGE}"
cp -R "${BUNDLE_PATH}" "${DMG_STAGE}/Hashbrowny.app"
ln -s /Applications "${DMG_STAGE}/Applications"

hdiutil create \
    -volname "Hashbrowny ${VERSION}" \
    -srcfolder "${DMG_STAGE}" \
    -ov \
    -format UDZO \
    "${FINAL_DMG}"

rm -rf "${DMG_STAGE}"
echo "==> Built macOS disk image: ${FINAL_DMG}"
