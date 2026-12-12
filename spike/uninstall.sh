#!/usr/bin/env bash
# Remove Linux Family Safety from a child's computer.   sudo ./spike/uninstall.sh [--purge]
# --purge also deletes the lfs-children group, /etc/lfs and saved time (child accounts are kept).
set -euo pipefail
[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }
if dpkg -s linux-family-safety >/dev/null 2>&1; then
  if [[ "${1:-}" == "--purge" ]]; then apt-get purge -y linux-family-safety; else apt-get remove -y linux-family-safety; fi
  exit 0
fi
# An install from before the .deb packages (files in /usr/local).
for f in /etc/pam.d/*; do
  grep -q -e "pam_lfs.so" -e "added by linux-family-safety" "$f" 2>/dev/null || continue
  sed -i -e '/pam_lfs\.so/d' -e '/added by linux-family-safety/d' "$f" && echo "cleaned $f"
done
rm -f /etc/ssh/sshd_config.d/10-lfs.conf
systemctl reload ssh 2>/dev/null || systemctl reload sshd 2>/dev/null || true
if [[ -f /etc/grub.d/01_lfs_password || -f /etc/grub.d/09_lfs_linux ]]; then
  rm -f /etc/grub.d/01_lfs_password /etc/grub.d/09_lfs_linux /etc/default/grub.d/lfs.cfg
  chmod +x /etc/grub.d/10_linux 2>/dev/null || true
  update-grub >/dev/null 2>&1 && echo "removed the boot menu password"
fi
systemctl disable --now lfs-agent.service 2>/dev/null || true
rm -f /etc/systemd/system/lfs-agent.service /usr/local/sbin/lfs-agent /usr/local/bin/lfs-helper
rm -f /etc/xdg/autostart/lfs-helper.desktop /etc/lfs/recovery-password
find /usr/lib /lib -name pam_lfs.so -delete 2>/dev/null || true
systemctl daemon-reload
if [[ "${1:-}" == "--purge" ]]; then
  rm -rf /etc/lfs /var/lib/lfs-agent
  groupdel lfs-children 2>/dev/null || true
fi
echo "Linux Family Safety removed."
