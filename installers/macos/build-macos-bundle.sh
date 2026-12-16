#!/usr/bin/env bash
# Assembles Hashbrowny.app for macOS (single-arch or --universal Apple Silicon + Intel)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
OUT_DIR="${REPO_ROOT}/target/macos-bundle"
APP_DIR="${OUT_DIR}/Hashbrowny.app"

UNIVERSAL=0
if [[ "${1:-}" == "--universal" ]]; then
    UNIVERSAL=1
fi

rm -rf "${APP_DIR}"
mkdir -p "${APP_DIR}/Contents/MacOS"
mkdir -p "${APP_DIR}/Contents/Resources"

if [[ "${UNIVERSAL}" -eq 1 ]]; then
    echo "==> Building universal macOS binary (aarch64-apple-darwin + x86_64-apple-darwin)..."
    (cd "${REPO_ROOT}" && cargo build --release --target aarch64-apple-darwin)
    (cd "${REPO_ROOT}" && cargo build --release --target x86_64-apple-darwin)
    lipo -create \
        "${REPO_ROOT}/target/aarch64-apple-darwin/release/hsb" \
        "${REPO_ROOT}/target/x86_64-apple-darwin/release/hsb" \
        -output "${APP_DIR}/Contents/MacOS/hsb"
else
    echo "==> Building release binary..."
    (cd "${REPO_ROOT}" && cargo build --release)
    cp "${REPO_ROOT}/target/release/hsb" "${APP_DIR}/Contents/MacOS/hsb"
fi

chmod 0755 "${APP_DIR}/Contents/MacOS/hsb"
install -m 0755 "${SCRIPT_DIR}/hashbrowny-launcher.sh" "${APP_DIR}/Contents/MacOS/hashbrowny-launcher"
install -m 0644 "${SCRIPT_DIR}/Info.plist" "${APP_DIR}/Contents/Info.plist"

# Generate Hashbrowny.icns from SVG if macOS icon tools / rsvg-convert / qlmanage are available
SVG_SRC="${REPO_ROOT}/installers/linux/hashbrowny.svg"
ICONSET_DIR="${OUT_DIR}/Hashbrowny.iconset"
rm -rf "${ICONSET_DIR}"
mkdir -p "${ICONSET_DIR}"

if command -v rsvg-convert >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1; then
    for sz in 16 32 128 256 512; do
        rsvg-convert -w "${sz}" -h "${sz}" "${SVG_SRC}" -o "${ICONSET_DIR}/icon_${sz}x${sz}.png"
        sz2=$((sz * 2))
        rsvg-convert -w "${sz2}" -h "${sz2}" "${SVG_SRC}" -o "${ICONSET_DIR}/icon_${sz}x${sz}@2x.png"
    done
    iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/Hashbrowny.icns"
elif command -v sips >/dev/null 2>&1 && command -v iconutil >/dev/null 2>&1 && command -v qlmanage >/dev/null 2>&1; then
    qlmanage -t -s 1024 -o "${OUT_DIR}" "${SVG_SRC}" >/dev/null 2>&1 || true
    PNG_BASE="${OUT_DIR}/hashbrowny.svg.png"
    if [[ -f "${PNG_BASE}" ]]; then
        for sz in 16 32 128 256 512; do
            sips -z "${sz}" "${sz}" "${PNG_BASE}" --out "${ICONSET_DIR}/icon_${sz}x${sz}.png" >/dev/null
            sz2=$((sz * 2))
            sips -z "${sz2}" "${sz2}" "${PNG_BASE}" --out "${ICONSET_DIR}/icon_${sz}x${sz}@2x.png" >/dev/null
        done
        iconutil -c icns "${ICONSET_DIR}" -o "${APP_DIR}/Contents/Resources/Hashbrowny.icns"
    fi
fi

# Also keep SVG fallback resource
cp "${SVG_SRC}" "${APP_DIR}/Contents/Resources/hashbrowny.svg"
rm -rf "${ICONSET_DIR}"

echo "==> Built macOS app bundle: ${APP_DIR}"
