#!/usr/bin/env bash
# Wait for the hub to start, then say how to finish setting it up.
# Run by the package and by install.sh after installing or upgrading.
set -uo pipefail

state=/var/lib/private/lfs-hub
code_file=$state/setup-code

if command -v ufw >/dev/null && ufw status 2>/dev/null | grep -q "Status: active"; then
  ufw allow 8443/tcp >/dev/null && ufw allow 8080/tcp >/dev/null && ufw allow 5353/udp >/dev/null \
    && echo "==> Opened ports 8443, 8080 and 5353/udp in the firewall"
fi

[[ -d /run/systemd/system ]] || { echo "systemd is not running: start the hub with 'lfs-hub'."; exit 0; }
for _ in $(seq 1 20); do
  systemctl is-active --quiet lfs-hub.service && break
  sleep 0.5
done
# On first start the hub makes its certificates and setup code.
for _ in $(seq 1 10); do
  [[ -s "$state/ca.crt" ]] && break
  sleep 0.5
done
ip="$(hostname -I 2>/dev/null | awk '{print $1}')"
host="${ip:-THIS-MACHINE}"
fp=""
if [[ -s "$state/ca.crt" ]] && command -v openssl >/dev/null; then
  fp="$(openssl x509 -in "$state/ca.crt" -outform der | sha256sum | cut -c1-12 | tr a-f A-F | sed 's/..../& /g; s/ $//')"
fi
echo
systemctl is-active --quiet lfs-hub.service || { echo "The hub did not start: see 'journalctl -u lfs-hub'."; exit 0; }
echo "Linux Family Safety hub is running."
echo
echo "1. On each parent's phone or computer, open  http://$host:8080/  and install the hub certificate."
if [[ -s "$code_file" ]]; then
  echo "2. Then open  https://$host:8443/setup  and enter the setup code:  $(cat "$code_file")"
else
  echo "2. Then open  https://$host:8443/"
fi
[[ -n "$fp" ]] && echo "   The hub's fingerprint is $fp."
exit 0
