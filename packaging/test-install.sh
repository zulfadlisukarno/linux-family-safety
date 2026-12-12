#!/usr/bin/env bash
# Install, use and remove the .deb packages on a throwaway machine with
# systemd (CI). It changes PAM, SSH and users: don't run it on your computer.
#
#   sudo packaging/test-install.sh dist
set -euo pipefail
trap 'echo "test-install.sh: FAILED at line $LINENO" >&2' ERR
[[ $EUID -eq 0 ]] || { echo "Run with sudo."; exit 1; }
dist="$(cd "${1:-dist}" && pwd)"
arch="$(dpkg --print-architecture)"
child_deb="$(ls "$dist"/linux-family-safety_*_"$arch".deb)"
hub_deb="$(ls "$dist"/lfs-hub_*_"$arch".deb)"
export DEBIAN_FRONTEND=noninteractive
# check "what" command...: fail the test unless the command succeeds.
check() { local what="$1"; shift; if "$@"; then echo "ok - $what"; else echo "FAIL - $what"; exit 1; fi; }
# refuse "what" command...: fail the test if the command succeeds.
refuse() { local what="$1"; shift; if "$@"; then echo "FAIL - $what"; exit 1; else echo "ok - $what"; fi; }

cp -a /etc/pam.d /tmp/pam.d.before

echo "# hub"
apt-get install -y -q --no-install-recommends "$hub_deb"
check "hub service running" systemctl is-active --quiet lfs-hub
check "certificate page" grep -q "BEGIN CERTIFICATE" <<<"$(curl -fsS http://127.0.0.1:8080/ca.pem)"
check "setup page over HTTPS" grep -qi "setup code" <<<"$(curl -fsSk https://127.0.0.1:8443/setup)"
check "setup code written" test -s /var/lib/private/lfs-hub/setup-code

echo "# child's computer"
LFS_BOOT_PASSWORD=no apt-get install -y -q --no-install-recommends "$child_deb"
check "agent service running" systemctl is-active --quiet lfs-agent
check "agent socket" test -S /run/lfs/agent.sock
check "su gated" grep -q '^account required pam_lfs.so' /etc/pam.d/su
useradd -m kidtest
useradd -m adulttest
lfs-setup add-child kidtest
lfs-setup status
# A child without time waits for a parent (and gives up here after 5 s).
refuse "child waits for a parent" timeout 5 su - kidtest -c true </dev/null
lfs-agent approve kidtest 5
check "child gets in once approved" su - kidtest -c true </dev/null
check "other accounts unaffected" su - adulttest -c true </dev/null
check "agent shows the child's time" grep -q kidtest <<<"$(lfs-agent status)"

echo "# upgrade in place"
apt-get install -y -q --reinstall --no-install-recommends "$child_deb" >/dev/null
check "reinstall keeps one PAM line" test "$(grep -c pam_lfs /etc/pam.d/su)" -eq 1

echo "# removal"
apt-get remove -y -q linux-family-safety
check "PAM back as it was" diff -r /tmp/pam.d.before /etc/pam.d
check "logins work after removal" su - adulttest -c true </dev/null
check "former child logs in freely" su - kidtest -c true </dev/null
apt-get purge -y -q linux-family-safety
refuse "group removed on purge" getent group lfs-children >/dev/null
apt-get purge -y -q lfs-hub
refuse "hub removed" systemctl is-active --quiet lfs-hub
echo "all passed"
