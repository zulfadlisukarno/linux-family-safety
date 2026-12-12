#!/usr/bin/env bash
# Build the .deb packages, and the hub download for systems without .deb.
#
#   packaging/build-deb.sh                  build for this machine
#   packaging/build-deb.sh --skip-build     package binaries already in target/release
#
# Output in dist/:
#   linux-family-safety_<version>_<arch>.deb   for a child's computer
#   lfs-hub_<version>_<arch>.deb               the parent hub
#   lfs-hub-<version>-<arch>.tar.gz            the hub with install.sh
#
# Needs dpkg-deb (any Debian or Ubuntu). Set LFS_MAINTAINER to change the
# Maintainer field.
set -euo pipefail
trap 'echo "build-deb.sh: stopped at line $LINENO (exit $?)" >&2' ERR

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"
skip_build=0
[[ "${1:-}" == "--skip-build" ]] && skip_build=1

version="$(sed -n '/^\[workspace.package\]/,/^\[/ s/^version *= *"\(.*\)"/\1/p' Cargo.toml)"
[[ -n "$version" ]] || { echo "No version in Cargo.toml"; exit 1; }
arch="$(dpkg --print-architecture)"
case "$arch" in
  amd64) multiarch=x86_64-linux-gnu ;;
  arm64) multiarch=aarch64-linux-gnu ;;
  *) echo "Unsupported architecture: $arch"; exit 1 ;;
esac
maintainer="${LFS_MAINTAINER:-Linux Family Safety <zulfadlisukarno@users.noreply.github.com>}"

if [[ $skip_build -eq 0 ]]; then
  cargo build --release --locked
fi
bin=target/release
for f in lfs-agent lfs-helper libpam_lfs.so lfs-hub; do
  [[ -f $bin/$f ]] || { echo "Missing $bin/$f"; exit 1; }
done

out="$root/dist"
stage="$out/stage"
rm -rf "$stage"
mkdir -p "$stage"

copyright() {
  cat <<COPY
Format: https://www.debian.org/doc/packaging-manuals/copyright-format/1.0/
Upstream-Name: linux-family-safety
Source: https://github.com/zulfadlisukarno/linux-family-safety

Files: *
Copyright: Linux Family Safety contributors
License: GPL-3+
 This program is free software: you can redistribute it and/or modify it
 under the terms of the GNU General Public License as published by the Free
 Software Foundation, either version 3 of the License, or (at your option)
 any later version.
 .
 On Debian and Ubuntu systems, the full text of the GNU General Public
 License version 3 can be found in /usr/share/common-licenses/GPL-3.
COPY
}

# fill_control <package dir> <template>
fill_control() {
  local dir="$1" tmpl="$2" size
  size="$(du -sk --exclude=DEBIAN "$dir" | cut -f1)"
  sed -e "s|@VERSION@|$version|" -e "s|@ARCH@|$arch|" -e "s|@MAINTAINER@|$maintainer|" -e "s|@SIZE@|$size|" \
    "$tmpl" > "$dir/DEBIAN/control"
}

build() {
  local dir="$1" name="$2"
  ( cd "$dir" && find . -type f ! -path './DEBIAN/*' -printf '%P\0' | xargs -0 md5sum > DEBIAN/md5sums )
  dpkg-deb --root-owner-group -Zxz --build "$dir" "$out/${name}_${version}_${arch}.deb" >/dev/null
  echo "built dist/${name}_${version}_${arch}.deb"
}

# ---------- child's computer ----------
c="$stage/linux-family-safety"
install -d "$c/DEBIAN"
install -D -m 0755 -s $bin/lfs-agent "$c/usr/sbin/lfs-agent"
install -D -m 0755 packaging/child/lfs-setup "$c/usr/sbin/lfs-setup"
install -D -m 0755 -s $bin/lfs-helper "$c/usr/bin/lfs-helper"
install -D -m 0644 -s $bin/libpam_lfs.so "$c/usr/lib/$multiarch/security/pam_lfs.so"
install -D -m 0644 packaging/child/lfs-agent.service "$c/usr/lib/systemd/system/lfs-agent.service"
install -D -m 0644 packaging/child/lfs-helper.desktop "$c/etc/xdg/autostart/lfs-helper.desktop"
install -D -m 0644 packaging/child/default "$c/etc/default/linux-family-safety"
install -d "$c/usr/share/doc/linux-family-safety"
copyright > "$c/usr/share/doc/linux-family-safety/copyright"
install -m 0644 README.md "$c/usr/share/doc/linux-family-safety/README.md"
for s in postinst prerm postrm; do install -m 0755 "packaging/child/debian/$s" "$c/DEBIAN/$s"; done
install -m 0644 packaging/child/debian/conffiles "$c/DEBIAN/conffiles"
fill_control "$c" packaging/child/debian/control
build "$c" linux-family-safety

# ---------- hub ----------
h="$stage/lfs-hub"
install -d "$h/DEBIAN"
install -D -m 0755 -s $bin/lfs-hub "$h/usr/bin/lfs-hub"
install -D -m 0644 packaging/hub/lfs-hub.service "$h/usr/lib/systemd/system/lfs-hub.service"
install -D -m 0755 packaging/hub/after-install.sh "$h/usr/share/lfs-hub/after-install.sh"
install -d "$h/usr/share/doc/lfs-hub"
copyright > "$h/usr/share/doc/lfs-hub/copyright"
install -m 0644 docs/hub.md "$h/usr/share/doc/lfs-hub/hub.md"
for s in postinst prerm postrm; do install -m 0755 "packaging/hub/debian/$s" "$h/DEBIAN/$s"; done
fill_control "$h" packaging/hub/debian/control
build "$h" lfs-hub

# ---------- hub download for other systems ----------
t="$stage/lfs-hub-$version-$arch"
install -d "$t"
install -m 0755 -s $bin/lfs-hub "$t/lfs-hub"
install -m 0755 packaging/hub/install.sh packaging/hub/after-install.sh "$t/"
install -m 0644 packaging/hub/lfs-hub.service LICENSE "$t/"
tar -C "$stage" -czf "$out/lfs-hub-$version-$arch.tar.gz" "lfs-hub-$version-$arch"
echo "built dist/lfs-hub-$version-$arch.tar.gz"

rm -rf "$stage"
