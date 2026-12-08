#!/bin/bash
# GZ11c of hv/docs/plans/phase-asahi/GS1-GPU.md: the packages that the pinned
# Fedora Asahi image lacks for a compositor and GL clients, for aarch64.
# Copies the image's RPM database and repository files out of the root of
# the hv-gate's Fedora disk (read-only, guestfish), and lets dnf of a
# fedora:44 container resolve the packages against that database, so it
# downloads only what the image does not have and keeps the image's Mesa.
# The default list adds what builds the GZ11 scene in the guest against
# Fedora's libraries (L7, scene.sh): gcc, pkg-config, libglvnd's headers and
# Wayland's. It leaves out Mesa's development packages, which would pull a
# newer Mesa than the image's. The scene's source is copied beside the
# packages. Writes $GZ11C_WORK/rpms/*.rpm, its list and gz11-scene.c
# (default b1834). Nothing of it enters the repo.
#
#   rpms.sh [package...]
set -eu
b=${GZ11C_WORK:-/home/vmlab/src/stc/b1834}
fedora=${FEDORA_DIR:-/var/build/cache/vmlab/stc/.ci-cache/asahi-g1/fedora}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
pkgs=${*:-weston mesa-demos glmark2 gcc pkgconf-pkg-config libglvnd-devel wayland-devel wayland-protocols-devel}
scene=$(cd "$(dirname "$0")" && pwd)/../../../../../scripts/asahi-mesa/gz11-scene.c
[ -f "$scene" ] || scene=${GZ11_SCENE:?give GZ11_SCENE, the path of gz11-scene.c}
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
dnf -q -y --installroot=/r --forcearch=aarch64 --releasever=44 \
	--setopt=reposdir=/r/etc/yum.repos.d --setopt=install_weak_deps=False \
	download --resolve --destdir=/out '"$pkgs"'
ls /out > /out/list
'
if grep -E -q '^mesa-(dri-drivers|filesystem|libEGL|libGL|libgbm|vulkan-drivers)-' "$b/rpms/list"; then
	echo "rpms: the list replaces the image's Mesa" >&2
	exit 1
fi
cp -- "$scene" "$b/rpms/gz11-scene.c"
echo "rpms: $(grep -c rpm "$b/rpms/list") in $b/rpms"
cat "$b/rpms/list"
