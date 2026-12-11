#!/usr/bin/env bash
# Remove the Linux Family Safety login spike.   sudo ./spike/uninstall.sh [--purge]
# --purge also deletes the lfs-children group and /etc/lfs (child accounts are kept).
set -euo pipefail
[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }

for f in /etc/pam.d/*; do
  grep -q -e "pam_lfs.so" -e "linux-family-safety spike" "$f" 2>/dev/null || continue
  sed -i -e '/pam_lfs\.so/d' -e '/linux-family-safety spike/d' "$f" && echo "cleaned $f"
done
rm -f /etc/ssh/sshd_config.d/10-lfs.conf
systemctl reload ssh 2>/dev/null || systemctl reload sshd 2>/dev/null || true
if [[ -f /etc/grub.d/01_lfs_password || -f /etc/grub.d/09_lfs_linux ]]; then
  rm -f /etc/grub.d/01_lfs_password /etc/grub.d/09_lfs_linux /etc/default/grub.d/lfs.cfg
  chmod +x /etc/grub.d/10_linux 2>/dev/null || true
  update-grub >/dev/null 2>&1 && echo "removed the boot menu password"
fi
rm -f /etc/lfs/recovery-password
if [[ -f /etc/lfs/backup/gdm-custom.conf ]]; then
  echo "Automatic login was turned off for a child; the original is in /etc/lfs/backup/gdm-custom.conf"
fi
systemctl disable --now lfs-agent.service 2>/dev/null || true
rm -f /etc/systemd/system/lfs-agent.service /usr/local/sbin/lfs-agent
rm -f /usr/local/bin/lfs-helper /etc/xdg/autostart/lfs-helper.desktop
find /usr/lib /lib -name pam_lfs.so -delete 2>/dev/null || true
rm -rf /run/lfs
systemctl daemon-reload
if [[ "${1:-}" == "--purge" ]]; then
  rm -rf /etc/lfs /var/lib/lfs-agent
  groupdel lfs-children 2>/dev/null || true
fi
echo "Linux Family Safety spike removed."
