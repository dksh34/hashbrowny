#!/usr/bin/env bash
# Builds a native RPM (.rpm) package for Hashbrowny (`hsb`)
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
LINUX_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${LINUX_DIR}/.." && pwd)"

echo "==> Building release binary..."
(cd "${REPO_ROOT}" && cargo build --release)

RPM_TOP="${REPO_ROOT}/target/rpm-pkg"
rm -rf "${RPM_TOP}"
mkdir -p "${RPM_TOP}"/{BUILD,RPMS,SOURCES,SPECS,SRPMS}

cp "${REPO_ROOT}/target/release/hsb" "${RPM_TOP}/SOURCES/hsb"
cp "${LINUX_DIR}/hashbrowny.desktop" "${RPM_TOP}/SOURCES/hashbrowny.desktop"
cp "${LINUX_DIR}/hashbrowny.svg" "${RPM_TOP}/SOURCES/hashbrowny.svg"
cp "${SCRIPT_DIR}/hashbrowny.spec" "${RPM_TOP}/SPECS/hashbrowny.spec"

rpmbuild --define "_topdir ${RPM_TOP}" -bb "${RPM_TOP}/SPECS/hashbrowny.spec"
echo "==> Built RPM packages in: ${RPM_TOP}/RPMS/"
