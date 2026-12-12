#!/usr/bin/env bash
# Install the Linux Family Safety hub from the download (for systems without
# .deb packages; on Ubuntu, Debian and Raspberry Pi OS use the lfs-hub .deb).
#
#   sudo ./install.sh              install or upgrade
#   sudo ./install.sh --uninstall  remove (keeps the data)
#
# Works with a downloaded build (lfs-hub next to this script) or your own
# build (target/release/lfs-hub).
set -euo pipefail

[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }
here="$(cd "$(dirname "$0")" && pwd)"

if [[ "${1:-}" == "--uninstall" ]]; then
  systemctl disable --now lfs-hub.service 2>/dev/null || true
  rm -f /etc/systemd/system/lfs-hub.service /usr/local/bin/lfs-hub
  systemctl daemon-reload
  echo "Hub removed. Its data is kept in /var/lib/private/lfs-hub; delete that folder to remove it too."
  exit 0
fi

if dpkg -s lfs-hub >/dev/null 2>&1; then
  echo "The lfs-hub package is installed; upgrade it with apt instead."; exit 1
fi
bin=""
for f in "$here/lfs-hub" "$here/../../target/release/lfs-hub"; do
  [[ -f "$f" ]] && { bin="$f"; break; }
done
[[ -n "$bin" ]] || { echo "Cannot find lfs-hub. Run 'cargo build --release -p lfs-hub' or use the download from GitHub."; exit 1; }
unit="$here/lfs-hub.service"
[[ -f "$unit" ]] || { echo "Cannot find lfs-hub.service next to this script."; exit 1; }

echo "==> Installing $(file -b "$bin" 2>/dev/null | cut -d, -f1-2 || echo lfs-hub)"
install -m 0755 "$bin" /usr/local/bin/lfs-hub
sed 's|^ExecStart=/usr/bin/lfs-hub|ExecStart=/usr/local/bin/lfs-hub|' "$unit" > /etc/systemd/system/lfs-hub.service
chmod 0644 /etc/systemd/system/lfs-hub.service
systemctl daemon-reload
systemctl enable lfs-hub.service >/dev/null
systemctl restart lfs-hub.service
"$here/after-install.sh"
