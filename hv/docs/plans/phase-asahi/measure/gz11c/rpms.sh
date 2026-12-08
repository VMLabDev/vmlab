#!/bin/bash
# GZ11c of hv/docs/plans/phase-asahi/GS1-GPU.md: the packages that the pinned
# Fedora Asahi image lacks for a compositor and GL clients, for aarch64.
# Copies the image's RPM database and repository files out of the root of
# the hv-gate's Fedora disk (read-only, guestfish), and lets dnf of a
# fedora:44 container resolve the packages against that database, so it
# downloads only what the image does not have and keeps the image's Mesa.
# Writes b1822/rpms/*.rpm and b1822/rpms/list. Nothing of it enters the repo.
#
#   rpms.sh [package...]   (default: weston mesa-demos glmark2)
set -eu
b=/home/vmlab/src/stc/b1822
fedora=${FEDORA_DIR:-/var/build/cache/vmlab/stc/.ci-cache/asahi-g1/fedora}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
pkgs=${*:-weston mesa-demos glmark2}
r=$b/installroot
[ -d "$r" ] && chmod -R u+w "$r"
rm -rf "$r" "$b/rpms"
mkdir -p "$r/etc/pki" "$r/usr/lib/sysimage" "$b/rpms"
guestfish --ro -a "$fedora/root-agent.img" -m /dev/sda:/:subvol=root <<G
copy-out /usr/lib/sysimage/rpm $r/usr/lib/sysimage
copy-out /etc/yum.repos.d $r/etc
copy-out /etc/pki/rpm-gpg $r/etc/pki
copy-out /usr/lib/os-release $r/etc
copy-out /etc/dnf $r/etc
G
chmod -R u+w "$r"
docker run --rm --network host -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$r:/r" -v "$b/rpms:/out" fedora:44 bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /r /out" EXIT
dnf -q -y --installroot=/r --forcearch=aarch64 --releasever=44 --use-host-config=no \
	--setopt=reposdir=/r/etc/yum.repos.d --setopt=install_weak_deps=False \
	install --downloadonly --destdir=/out '"$pkgs"'
ls /out > /out/list
'
echo "rpms: $(grep -c rpm "$b/rpms/list") in $b/rpms"
cat "$b/rpms/list"
