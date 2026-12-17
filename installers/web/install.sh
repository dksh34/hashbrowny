#!/usr/bin/env bash
# Hashbrowny (hsb) Universal Unix Web Installer
# Usage: curl -fsSL https://raw.githubusercontent.com/dksh34/hashbrowny/main/installers/web/install.sh | sh

set -euo pipefail

REPO="${HSB_GITHUB_REPO:-dksh34/hashbrowny}"
VERSION="${HSB_VERSION:-latest}"
PREFIX="${HSB_INSTALL_DIR:-}"

detect_platform() {
    local os arch
    os="$(uname -s)"
    arch="$(uname -m)"

    case "$os" in
        Linux) os_slug="linux" ;;
        Darwin) os_slug="macos" ;;
        *)
            echo "hsb installer: unsupported OS '$os'" >&2
            exit 1
            ;;
    esac

    case "$arch" in
        x86_64|amd64) arch_slug="x86_64" ;;
        aarch64|arm64) arch_slug="aarch64" ;;
        *)
            echo "hsb installer: unsupported architecture '$arch'" >&2
            exit 1
            ;;
    esac

    if [ "$os_slug" = "macos" ]; then
        ASSET_NAME="hashbrowny-macos-universal.tar.gz"
    else
        ASSET_NAME="hashbrowny-linux-${arch_slug}.tar.gz"
    fi
}

verify_sha256() {
    local archive="$1"
    local sums_file="$2"
    local expected actual

    expected="$(grep " ${ASSET_NAME}\$" "$sums_file" | awk '{print $1}' | head -n 1)"
    if [ -z "$expected" ]; then
        echo "hsb installer: warning - ${ASSET_NAME} checksum not found in SHA256SUMS.txt" >&2
        return 0
    fi

    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
    else
        echo "hsb installer: warning - neither sha256sum nor shasum found, skipping checksum verify" >&2
        return 0
    fi

    if [ "$expected" != "$actual" ]; then
        echo "hsb installer: SHA256 checksum mismatch! expected=$expected actual=$actual" >&2
        exit 1
    fi
    echo "Verified SHA256 checksum for ${ASSET_NAME}"
}

main() {
    detect_platform

    if [ -z "$PREFIX" ]; then
        if [ -w "/usr/local/bin" ]; then
            PREFIX="/usr/local/bin"
        else
            PREFIX="${HOME}/.local/bin"
        fi
    fi

    if [ "$VERSION" = "latest" ]; then
        BASE_URL="https://github.com/${REPO}/releases/latest/download"
    else
        BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
    fi

    TMPDIR_HSB="$(mktemp -d)"
    trap 'rm -rf "$TMPDIR_HSB"' EXIT

    echo "Downloading ${ASSET_NAME} from ${BASE_URL}..."
    curl -fsSL "${BASE_URL}/${ASSET_NAME}" -o "${TMPDIR_HSB}/${ASSET_NAME}"
    if curl -fsSL "${BASE_URL}/SHA256SUMS.txt" -o "${TMPDIR_HSB}/SHA256SUMS.txt" 2>/dev/null; then
        verify_sha256 "${TMPDIR_HSB}/${ASSET_NAME}" "${TMPDIR_HSB}/SHA256SUMS.txt"
    fi

    tar -xzf "${TMPDIR_HSB}/${ASSET_NAME}" -C "${TMPDIR_HSB}"
    mkdir -p "$PREFIX"
    install -m 0755 "${TMPDIR_HSB}/hsb" "${PREFIX}/hsb"

    # Install Linux desktop entry if bundled
    if [ "$os_slug" = "linux" ] && [ -f "${TMPDIR_HSB}/hashbrowny.desktop" ]; then
        local app_dir="${HOME}/.local/share/applications"
        local icon_dir="${HOME}/.local/share/icons/hicolor/scalable/apps"
        mkdir -p "$app_dir" "$icon_dir"
        cp "${TMPDIR_HSB}/hashbrowny.desktop" "${app_dir}/hashbrowny.desktop"
        if [ -f "${TMPDIR_HSB}/hashbrowny.svg" ]; then
            cp "${TMPDIR_HSB}/hashbrowny.svg" "${icon_dir}/hashbrowny.svg"
        fi
    fi

    echo "Hashbrowny (hsb) installed to ${PREFIX}/hsb"
    case ":${PATH}:" in
        *":${PREFIX}:"*) ;;
        *)
            echo "Add '${PREFIX}' to your PATH:"
            echo "  export PATH=\"${PREFIX}:\$PATH\""
            ;;
    esac
}

main "$@"
