#!/usr/bin/env bash
# Install the Linux Family Safety login spike on an Ubuntu TEST machine (a VM).
#
#   sudo ./spike/install.sh --child kid
#
# It installs the PAM module and the agent, adds the module to the GNOME login
# screen and text-console logins, and makes CHILD a managed child.
# Only members of the "lfs-children" group are affected: admin accounts log in
# exactly as before. Undo everything with: sudo ./spike/uninstall.sh
set -euo pipefail

MARK="# added by linux-family-safety spike"
GROUP=lfs-children
CHILD=""

usage() { echo "usage: sudo $0 --child USER"; exit 2; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --child) CHILD="${2:-}"; shift 2 ;;
    *) usage ;;
  esac
done
[[ -n "$CHILD" ]] || usage
[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }
[[ "$CHILD" =~ ^[a-z_][a-z0-9_-]{0,31}$ ]] || { echo "Invalid user name: $CHILD"; exit 1; }

# Find the binaries: next to this script (downloaded build) or in target/release (own build).
here="$(cd "$(dirname "$0")" && pwd)"
bin_dir=""
for d in "$here" "$here/../target/release"; do
  if [[ -f "$d/lfs-agent" && -f "$d/libpam_lfs.so" ]]; then bin_dir="$(cd "$d" && pwd)"; break; fi
done
[[ -n "$bin_dir" ]] || { echo "Cannot find lfs-agent and libpam_lfs.so. Run 'cargo build --release' first, or use the CI download."; exit 1; }

pam_dir="$(dirname "$(find /usr/lib /lib -name pam_unix.so -print -quit 2>/dev/null)")"
[[ -d "$pam_dir" && "$pam_dir" != "." ]] || { echo "Cannot find the PAM module directory."; exit 1; }

echo "==> Installing files from $bin_dir"
install -m 0755 "$bin_dir/lfs-agent" /usr/local/sbin/lfs-agent
install -m 0644 "$bin_dir/libpam_lfs.so" "$pam_dir/pam_lfs.so"
install -m 0644 "$here/lfs-agent.service" /etc/systemd/system/lfs-agent.service
command -v notify-send >/dev/null || apt-get install -y -q libnotify-bin >/dev/null

echo "==> Setting up the child account"
getent group "$GROUP" >/dev/null || groupadd --system "$GROUP"
if ! id "$CHILD" >/dev/null 2>&1; then
  adduser --gecos "" "$CHILD"
fi
if id -nG "$CHILD" | tr ' ' '\n' | grep -qxE 'sudo|admin|root'; then
  echo "WARNING: $CHILD is an administrator and could remove Family Safety. Use a standard account for children."
fi
usermod -aG "$GROUP" "$CHILD"

echo "==> Creating the parent key"
install -d -m 0755 /etc/lfs /etc/lfs/backup
if [[ ! -s /etc/lfs/parent.key ]]; then
  (umask 077; head -c 18 /dev/urandom | base64 | tr '+/' '-_' > /etc/lfs/parent.key)
fi
chmod 0600 /etc/lfs/parent.key

echo "==> Adding the module to login services"
for svc in gdm-password gdm-fingerprint gdm-smartcard gdm-autologin login; do
  f="/etc/pam.d/$svc"
  [[ -f "$f" ]] || continue
  grep -q "pam_lfs.so" "$f" && { echo "    $svc: already set up"; continue; }
  cp -p "$f" "/etc/lfs/backup/$svc"
  if grep -q '^@include common-account' "$f"; then
    sed -i "/^@include common-account/a account required pam_lfs.so $MARK" "$f"
  else
    echo "account required pam_lfs.so $MARK" >> "$f"
  fi
  echo "    $svc: done"
done

echo "==> Starting the agent"
systemctl daemon-reload
systemctl enable --now lfs-agent.service
systemctl restart lfs-agent.service
if command -v ufw >/dev/null && ufw status | grep -q "Status: active"; then
  ufw allow 8080/tcp >/dev/null && echo "    opened port 8080 in the firewall"
fi

ip="$(hostname -I | awk '{print $1}')"
echo
echo "Done. Open this on your phone or another computer on the same network:"
echo
echo "    http://${ip:-THIS-MACHINE-IP}:8080/?key=$(cat /etc/lfs/parent.key)"
echo
echo "Then log out and sign in as '$CHILD'. Follow docs/spike-login-gate.md for the tests."
