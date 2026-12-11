#!/usr/bin/env bash
# Install the Linux Family Safety agent on a child's Ubuntu computer.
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
  if [[ -f "$d/lfs-agent" && -f "$d/lfs-helper" && -f "$d/libpam_lfs.so" ]]; then bin_dir="$(cd "$d" && pwd)"; break; fi
done
[[ -n "$bin_dir" ]] || { echo "Cannot find lfs-agent, lfs-helper and libpam_lfs.so. Run 'cargo build --release' first, or use the CI download."; exit 1; }
desktop="$here/lfs-helper.desktop"
[[ -f "$desktop" ]] || desktop="$here/../packaging/child/lfs-helper.desktop"

pam_dir="$(dirname "$(find /usr/lib /lib -name pam_unix.so -print -quit 2>/dev/null)")"
[[ -d "$pam_dir" && "$pam_dir" != "." ]] || { echo "Cannot find the PAM module directory."; exit 1; }

echo "==> Installing files from $bin_dir"
install -m 0755 "$bin_dir/lfs-agent" /usr/local/sbin/lfs-agent
install -m 0644 "$bin_dir/libpam_lfs.so" "$pam_dir/pam_lfs.so"
install -m 0644 "$here/lfs-agent.service" /etc/systemd/system/lfs-agent.service
# The time-left icon with "Ask for more time", started in every desktop session
# (it quits by itself for accounts Family Safety doesn't manage).
install -m 0755 "$bin_dir/lfs-helper" /usr/local/bin/lfs-helper
install -m 0644 "$desktop" /etc/xdg/autostart/lfs-helper.desktop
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

install -d -m 0755 /etc/lfs /etc/lfs/backup

echo "==> Adding the module to login services"
# The lines must go BEFORE "@include common-account": on Ubuntu desktops that file
# ends with "account sufficient pam_localuser.so", which stops the account stack
# for every local user, so anything after the include is never reached.
# pam_unix runs first so expired accounts are refused before a parent is asked.
check_order() {
  # Fail if a line that can end the account stack comes before pam_lfs.
  awk '/pam_lfs\.so/ { found=1; exit }
       /^[[:space:]]*account/ && /sufficient|done/ { bad=1 }
       /^@include[[:space:]]+common-account/ { bad=1 }
       END { exit !(found && !bad) }' "$1"
}
patched=0
for svc in gdm-password gdm-fingerprint gdm-smartcard gdm-autologin login; do
  f="/etc/pam.d/$svc"
  [[ -f "$f" ]] || continue
  [[ -f "/etc/lfs/backup/$svc" ]] || cp -p "$f" "/etc/lfs/backup/$svc"
  sed -i '/linux-family-safety spike/d' "$f"     # re-running the installer replaces old lines
  args=""
  # login(1) gives up after LOGIN_TIMEOUT (60 s); stop waiting first so the child sees why.
  [[ "$svc" == login ]] && args=" timeout=55"
  # At the GNOME login screen, offer "Press Enter to ask again" after "not now"
  # or no answer, so the child keeps reading our message instead of GDM's
  # "Sorry, password authentication didn't work".
  [[ "$svc" == gdm-password ]] && args=" ask_again=3"
  pre="account requisite pam_unix.so $MARK"
  line="account required pam_lfs.so$args $MARK"
  if grep -q '^@include common-account' "$f"; then
    sed -i -e "/^@include common-account/i $pre" -e "/^@include common-account/i $line" "$f"
  else
    printf '%s\n%s\n' "$pre" "$line" >> "$f"
  fi
  if check_order "$f"; then
    echo "    $svc: done"
    patched=$((patched + 1))
  else
    cp -p "/etc/lfs/backup/$svc" "$f"
    echo "    $svc: NOT patched: something before our line would skip it. Restored the original; please report this."
  fi
done
[[ $patched -gt 0 ]] || { echo "No login service could be patched."; exit 1; }

echo "==> Starting the agent"
systemctl daemon-reload
systemctl enable --now lfs-agent.service
systemctl restart lfs-agent.service
echo
echo "Done. '$CHILD' now needs a parent's approval to log in."
echo
if [[ -s /etc/lfs/agent.json ]]; then
  echo "This computer is already paired with a hub."
else
  echo "Next, connect this computer to your Family Safety hub:"
  echo "  1. On the hub's Computers page, press \"Get a pairing code\"."
  echo "  2. Here, run:  sudo lfs-agent pair"
  echo "Until then, a parent can approve on this computer with:  sudo lfs-agent approve $CHILD 30"
fi
