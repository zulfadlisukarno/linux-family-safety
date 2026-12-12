#!/usr/bin/env bash
# Install Linux Family Safety on a child's computer from this source tree:
# builds the .deb packages and installs the child's one.
#
#   sudo ./spike/install.sh --child kid [--no-boot-password]
#
# For a downloaded release, install the .deb instead:
#   sudo apt install ./linux-family-safety_<version>_amd64.deb
#   sudo lfs-setup add-child kid
# Undo with: sudo ./spike/uninstall.sh  (or sudo apt remove linux-family-safety)
set -euo pipefail
trap 'echo "install.sh: stopped at line $LINENO (exit $?)." >&2' ERR

CHILD=""
BOOT=yes
usage() { echo "usage: sudo $0 --child USER [--no-boot-password]"; exit 2; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --child) CHILD="${2:-}"; shift 2 ;;
    --no-boot-password) BOOT=no; shift ;;
    *) usage ;;
  esac
done
[[ -n "$CHILD" ]] || usage
[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }

root="$(cd "$(dirname "$0")/.." && pwd)"
owner="$(stat -c %U "$root")"
echo "==> Building the packages (as $owner)"
# A login shell, so the owner's cargo (~/.cargo/bin) is on PATH.
sudo -u "$owner" -H bash -lc "cd '$root' && packaging/build-deb.sh"
version="$(sed -n '/^\[workspace.package\]/,/^\[/ s/^version *= *"\(.*\)"/\1/p' "$root/Cargo.toml")"
deb="$root/dist/linux-family-safety_${version}_$(dpkg --print-architecture).deb"

echo "==> Installing $(basename "$deb")"
LFS_BOOT_PASSWORD="$BOOT" apt-get install -y --no-install-recommends "$deb"
lfs-setup add-child "$CHILD"
