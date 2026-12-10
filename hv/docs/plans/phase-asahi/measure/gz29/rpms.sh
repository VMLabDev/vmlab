#!/bin/bash
# GZ29 of hv/docs/plans/phase-asahi/GS1-GPU.md, GU20: the packages that the
# pinned Fedora Asahi image lacks for the Vulkan check. The image has
# neither Mesa's Vulkan drivers nor the Vulkan loader. measure/gz11c/rpms.sh
# resolves the loader, its headers, glslang, gcc and the libraries that
# Mesa's Vulkan drivers need against the image's RPM database; the
# repositories' mesa-vulkan-drivers is a newer Mesa than the image's
# (26.2.8 against 26.2.7), so mesa-vulkan-drivers of the image's own Mesa
# version comes from Fedora's build system, where every build stays. The
# scene's sources are copied beside the packages. Writes $GZ11C_WORK/rpms
# (default b1922). Nothing of it enters the repo.
set -eu
export GZ11C_WORK=${GZ11C_WORK:-/home/vmlab/src/stc/b1922}
[ -n "$GZ11C_WORK" ] && [ "$GZ11C_WORK" != / ] || exit 1
here=$(cd "$(dirname "$0")" && pwd)
bash "$here/../gz11c/rpms.sh" gcc pkgconf-pkg-config vulkan-loader-devel glslang vulkan-tools \
	libdisplay-info libxshmfence libxcb
r=$GZ11C_WORK/rpms
v=26.2.7-1.fc44
curl -fsSL -o "$r/mesa-vulkan-drivers-$v.aarch64.rpm" \
	"https://kojipkgs.fedoraproject.org/packages/mesa/26.2.7/1.fc44/aarch64/mesa-vulkan-drivers-$v.aarch64.rpm"
src=$here/../../../../../scripts/asahi-mesa
cp -- "$src/gz29-scene.c" "$src/gz29-scene.vert" "$src/gz29-scene.frag" "$src/gz29-scene.comp" "$r/"
ls "$r"
