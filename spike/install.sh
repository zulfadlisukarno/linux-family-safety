#!/usr/bin/env bash
# Install the Linux Family Safety agent on a child's Ubuntu computer.
#
#   sudo ./spike/install.sh --child kid [--no-boot-password]
#
# It installs the PAM module and the agent, adds the module to the GNOME login
# screen, text-console logins and su, makes CHILD a managed child, and closes
# other ways in: SSH, automatic login, and the boot menu's recovery mode
# (a password on the boot menu, which the hub keeps for parents).
# Only members of the "lfs-children" group are affected: admin accounts log in
# exactly as before. Undo everything with: sudo ./spike/uninstall.sh
set -euo pipefail
# Never stop without saying where: a silent stop half-way leaves a computer half set up.
trap 'echo "install.sh: stopped at line $LINENO (exit $?). Nothing after this was done; please report it." >&2' ERR

MARK="# added by linux-family-safety spike"
GROUP=lfs-children
CHILD=""
BOOT_PASSWORD=1

usage() { echo "usage: sudo $0 --child USER [--no-boot-password]"; exit 2; }
while [[ $# -gt 0 ]]; do
  case "$1" in
    --child) CHILD="${2:-}"; shift 2 ;;
    --no-boot-password) BOOT_PASSWORD=0; shift ;;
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
for svc in gdm-password gdm-fingerprint gdm-smartcard gdm-autologin login su; do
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

echo "==> Closing other ways in"
# SSH: children can't log in remotely at all (asking a parent needs a screen).
if [[ -d /etc/ssh/sshd_config.d ]]; then
  printf '%s\nDenyGroups %s\n' "$MARK" "$GROUP" > /etc/ssh/sshd_config.d/10-lfs.conf
  # Not "sshd -T | grep -q": grep stopping early can kill sshd with SIGPIPE under pipefail.
  if command -v sshd >/dev/null && grep -qi "^denygroups.*$GROUP" <<<"$(sshd -T 2>/dev/null || true)"; then
    systemctl reload ssh 2>/dev/null || systemctl reload sshd 2>/dev/null || true
    echo "    SSH: children are refused"
  elif command -v sshd >/dev/null; then
    echo "    SSH: WARNING: another setting comes first; check 'sudo sshd -T | grep -i denygroups'"
  else
    echo "    SSH: not installed (children will be refused if it is installed later)"
  fi
else
  echo "    SSH: not installed"
fi
# Automatic login would skip the password and start a session at boot.
gdm_conf=/etc/gdm3/custom.conf
if [[ -f "$gdm_conf" ]]; then
  for key in AutomaticLogin TimedLogin; do
    who="$(sed -n "s/^[[:space:]]*$key[[:space:]]*=[[:space:]]*//p" "$gdm_conf" | head -n1)"
    if [[ -n "$who" ]] && id -nG "$who" 2>/dev/null | tr ' ' '\n' | grep -qx "$GROUP"; then
      [[ -f /etc/lfs/backup/gdm-custom.conf ]] || cp -p "$gdm_conf" /etc/lfs/backup/gdm-custom.conf
      sed -i "s/^[[:space:]]*${key}Enable[[:space:]]*=.*/${key}Enable=false/" "$gdm_conf"
      echo "    $key: turned off for $who"
    fi
  done
fi
echo "    Guest sessions: Ubuntu's login screen has none"
if [[ -d /etc/lightdm ]] && grep -rqs '^[[:space:]]*allow-guest[[:space:]]*=[[:space:]]*true' /etc/lightdm; then
  echo "    WARNING: LightDM allows guest sessions. Family Safety only covers the GNOME login screen."
fi

# Boot menu: a password on editing entries, the GRUB command line and other
# systems, and no recovery-mode entries, so the computer can't be started
# into a root shell. Normal starts need no password: our copy of Ubuntu's
# entry script marks them --unrestricted.
boot_password=""
setup_boot_password() {
  local linux=/etc/grub.d/10_linux ours=/etc/grub.d/09_lfs_linux pwfile=/etc/lfs/recovery-password
  if [[ $BOOT_PASSWORD -eq 0 ]]; then echo "    Boot menu: left alone (--no-boot-password)"; return; fi
  if [[ ! -f $linux ]] || ! command -v grub-mkpasswd-pbkdf2 >/dev/null || ! command -v update-grub >/dev/null; then
    echo "    Boot menu: not GRUB, left alone. Set a firmware (BIOS/UEFI) password instead."
    return
  fi
  if [[ ! -s $pwfile ]]; then
    # Every command here reads all of its input: with pipefail, one that stops
    # early (head on an endless stream) would kill the one before it with SIGPIPE.
    local raw
    raw="$(head -c 1024 /dev/urandom | tr -dc 'a-z0-9' | cut -c1-16)"
    [[ ${#raw} -eq 16 ]] || { echo "    Boot menu: WARNING: could not make a password; left alone."; return; }
    ( umask 077; printf '%s\n' "$raw" | sed 's/.\{4\}/&-/g; s/-$//' > "$pwfile" )
  fi
  chmod 0600 "$pwfile"
  boot_password="$(cat "$pwfile")"
  local hash
  hash="$(printf '%s\n%s\n' "$boot_password" "$boot_password" | grub-mkpasswd-pbkdf2 | awk '/grub\.pbkdf2/ { print $NF }')"
  [[ $hash == grub.pbkdf2.* ]] || { echo "    Boot menu: WARNING: could not make the password hash; left alone."; boot_password=""; return; }
  undo_boot() {
    rm -f /etc/grub.d/01_lfs_password "$ours" /etc/default/grub.d/lfs.cfg
    chmod +x "$linux"
    update-grub >/dev/null 2>&1 || true
  }
  sed 's/^CLASS="--class gnu-linux --class gnu --class os"$/CLASS="--class gnu-linux --class gnu --class os --unrestricted"/' "$linux" > "$ours"
  if ! grep -q -- '--unrestricted"$' "$ours"; then
    rm -f "$ours"
    echo "    Boot menu: WARNING: this GRUB version looks different; left alone. Please report this."
    boot_password=""; return
  fi
  chmod 0755 "$ours"
  printf '#!/bin/sh\n%s\ncat <<EOF\nset superusers="parent"\npassword_pbkdf2 parent %s\nEOF\n' "$MARK" "$hash" > /etc/grub.d/01_lfs_password
  chmod 0755 /etc/grub.d/01_lfs_password
  install -d /etc/default/grub.d
  printf '%s\nGRUB_DISABLE_RECOVERY=true\n' "$MARK" > /etc/default/grub.d/lfs.cfg
  # Ubuntu's own script would make the same entries without --unrestricted.
  # If an upgrade turns it back on, its entries come after ours, so starting
  # normally still needs no password.
  chmod -x "$linux"
  if ! update-grub >/dev/null 2>&1; then
    undo_boot; echo "    Boot menu: WARNING: update-grub failed; changes undone."; boot_password=""; return
  fi
  # Never leave a computer that needs the password just to start.
  local first
  first="$(grep -m1 '^menuentry ' /boot/grub/grub.cfg || true)"
  if [[ "$first" != *--unrestricted* ]]; then
    undo_boot; echo "    Boot menu: WARNING: the first entry would need the password; changes undone. Please report this."; boot_password=""; return
  fi
  echo "    Boot menu: password set, recovery mode removed"
}
setup_boot_password

echo "==> Starting the agent"
systemctl daemon-reload
systemctl enable --now lfs-agent.service
systemctl restart lfs-agent.service
echo
echo "Done. '$CHILD' now needs a parent's approval to log in."
echo
if [[ -n "$boot_password" ]]; then
  echo "Boot menu password (user 'parent'): $boot_password"
  echo "Only needed to change how the computer starts. Once paired, the hub keeps it"
  echo "under Computers > Boot password."
  echo
fi
if [[ -s /etc/lfs/agent.json ]]; then
  echo "This computer is already paired with a hub."
else
  echo "Next, connect this computer to your Family Safety hub:"
  echo "  1. On the hub's Computers page, press \"Get a pairing code\"."
  echo "  2. Here, run:  sudo lfs-agent pair"
  echo "Until then, a parent can approve on this computer with:  sudo lfs-agent approve $CHILD 30"
fi
