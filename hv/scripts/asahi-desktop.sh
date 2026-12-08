#!/usr/bin/env bash
# The guest userland of asahi Z30 (hv/docs/plans/phase-asahi/DESIGN.md, row
# Z30): the Wayland compositor and client of asahi-desktop/ (ours), built
# for aarch64 against libwayland and libdrm of the distribution, as a tree
# of files for the initramfs of the stage z30 of asahi-linux.sh (P7).
#
#   hv/scripts/asahi-desktop.sh <work-dir>
#
# Prints the path of the tree: /bin/z30-compositor, /bin/z30-client, and
# /lib with glibc's loader and every library the two need. Everything runs
# in a Debian container (docker) with the arm64 cross compiler and the arm64
# libraries of the distribution, given no device of the host. Nothing of it
# enters the repo.
set -euo pipefail

IMAGE=${ASAHI_DESKTOP_IMAGE:-debian:trixie}

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir>" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] && [ "$work" != "/" ] || exit 1
[ -n "$here" ] && [ -d "$here" ] || exit 1
cp "$here/asahi-desktop/z30-compositor.c" "$work/z30-compositor.c"
cp "$here/asahi-desktop/z30-client.c" "$work/z30-client.c"

docker run --rm --network host \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends \
	crossbuild-essential-arm64 pkgconf python3 \
	libwayland-dev:arm64 libdrm-dev:arm64 >>/w/apt.log 2>&1
rm -rf /w/root
mkdir -p /w/root/bin /w/root/lib
export PKG_CONFIG_LIBDIR=/usr/lib/aarch64-linux-gnu/pkgconfig:/usr/share/pkgconfig
aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror -o /w/root/bin/z30-compositor /w/z30-compositor.c \
	$(pkg-config --cflags --libs wayland-server libdrm)
aarch64-linux-gnu-gcc -O2 -Wall -Wextra -Werror -o /w/root/bin/z30-client /w/z30-client.c \
	$(pkg-config --cflags --libs wayland-client)
# glibc and every library that the two need, by their DT_NEEDED entries,
# from the arm64 libraries of the distribution.
python3 - <<"PY"
import os, shutil, subprocess
todo = ["/w/root/bin/z30-compositor", "/w/root/bin/z30-client"]
search = ["/usr/lib/aarch64-linux-gnu", "/lib/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/lib"]
seen = set()
while todo:
    path = todo.pop()
    out = subprocess.run(["aarch64-linux-gnu-readelf", "-d", path], capture_output=True, text=True).stdout
    for line in out.splitlines():
        if "(NEEDED)" not in line:
            continue
        name = line.split("[", 1)[1].split("]", 1)[0]
        if name in seen:
            continue
        seen.add(name)
        for d in search:
            src = os.path.join(d, name)
            if os.path.exists(src):
                shutil.copy2(os.path.realpath(src), os.path.join("/w/root/lib", name))
                todo.append(os.path.join("/w/root/lib", name))
                break
        else:
            raise SystemExit(f"no {name} for {path}")
PY
cp "$(realpath /usr/lib/aarch64-linux-gnu/ld-linux-aarch64.so.1)" /w/root/lib/ld-linux-aarch64.so.1
find /w/root -type f -exec aarch64-linux-gnu-strip --strip-unneeded {} + 2>/dev/null || true
'
[ -x "$work/root/bin/z30-compositor" ] && [ -x "$work/root/bin/z30-client" ] || exit 1
echo "$work/root"
