#!/usr/bin/env bash
# Install the Linux Family Safety hub on an always-on Linux machine at home
# (a mini PC, a Raspberry Pi, or any Ubuntu/Debian box with systemd).
#
#   sudo ./install.sh            # install or upgrade
#
# Works with a downloaded build (lfs-hub next to this script) or your own
# build (target/release/lfs-hub). Uninstall: sudo ./install.sh --uninstall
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

bin=""
for f in "$here/lfs-hub" "$here/../../target/release/lfs-hub"; do
  [[ -f "$f" ]] && { bin="$f"; break; }
done
[[ -n "$bin" ]] || { echo "Cannot find lfs-hub. Run 'cargo build --release -p lfs-hub' or use the download from GitHub."; exit 1; }
unit="$here/lfs-hub.service"
[[ -f "$unit" ]] || { echo "Cannot find lfs-hub.service next to this script."; exit 1; }

echo "==> Installing $(file -b "$bin" 2>/dev/null | cut -d, -f1-2 || echo lfs-hub)"
install -m 0755 "$bin" /usr/local/bin/lfs-hub
install -m 0644 "$unit" /etc/systemd/system/lfs-hub.service
systemctl daemon-reload
systemctl enable lfs-hub.service >/dev/null
systemctl restart lfs-hub.service

if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow 8443/tcp >/dev/null && ufw allow 8080/tcp >/dev/null && ufw allow 5353/udp >/dev/null \
    && echo "==> Opened ports 8443, 8080 and 5353/udp in the firewall"
fi

# Wait for the hub to start and, on first run, write its setup code.
state=/var/lib/private/lfs-hub
code_file=$state/setup-code
for _ in $(seq 1 20); do
  systemctl is-active --quiet lfs-hub.service && break
  sleep 0.5
done
sleep 1
ip="$(hostname -I 2>/dev/null | awk '{print $1}')"
host="${ip:-THIS-MACHINE}"
fp=""
if [[ -s "$state/ca.crt" ]] && command -v openssl >/dev/null; then
  fp="$(openssl x509 -in "$state/ca.crt" -outform der | sha256sum | cut -c1-12 | tr a-f A-F | sed 's/..../& /g; s/ $//')"
fi
echo
systemctl is-active --quiet lfs-hub.service || { echo "The hub did not start: see 'journalctl -u lfs-hub'."; exit 1; }
echo "Hub is running."
echo
echo "1. On each parent's phone or computer, open  http://$host:8080/  and install the hub certificate."
if [[ -s "$code_file" ]]; then
  echo "2. Then open  https://$host:8443/setup  and enter the setup code:  $(cat "$code_file")"
else
  echo "2. Then open  https://$host:8443/"
fi
[[ -n "$fp" ]] && echo "   The hub's fingerprint is $fp."
