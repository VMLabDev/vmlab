#!/usr/bin/env bash
# The guest userland of asahi GZ3 (hv/docs/plans/phase-asahi/GS1-GPU.md):
# Mesa at the pin of GW2 (mesa-26.3.1, commit fec8830e) built for aarch64
# with its Gallium driver `asahi`, EGL and GLES 2, and the GL program of the
# card (asahi-mesa/gz3-gl.c, ours) linked against it, as a tree of files for
# the initramfs of the stage gz3 of asahi-linux.sh (P7). Card GZ4 adds its
# fault program (asahi-mesa/gz4-fault.c, ours), built against the UAPI
# header of Mesa's tree. Card GZ6 adds its clear program
# (asahi-mesa/gz6-clear.c, ours), linked against Mesa's EGL, GLES 2 and GBM,
# and card GZ7c its triangle program (asahi-mesa/gz7-tri.c, ours), the same,
# card GZ10d its texture program (asahi-mesa/gz10-tex.c, ours), and card
# GZ9c its blending and depth program (asahi-mesa/gz9-blend.c, ours), linked
# against libm too.
#
#   hv/scripts/asahi-mesa.sh <work-dir>
#
# Prints the path of the tree: /bin/gz3-gl, /lib with glibc's loader and
# every library the program needs, and Mesa's /usr/lib. Everything runs in a
# Debian container (docker) with the arm64 cross compiler and arm64
# libraries of the distribution: first Mesa's host tools of the build
# (mesa_clc, vtn_bindgen2 and asahi_clc, which compile libagx's OpenCL), then
# Mesa for aarch64 with those tools. The container is given no device of the
# host. Nothing of Mesa enters the repo.
set -euo pipefail

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
IMAGE=${ASAHI_MESA_IMAGE:-debian:trixie}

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
cp "$here/asahi-mesa/gz3-gl.c" "$work/gz3-gl.c"
cp "$here/asahi-mesa/gz4-fault.c" "$work/gz4-fault.c"
cp "$here/asahi-mesa/gz6-clear.c" "$work/gz6-clear.c"
cp "$here/asahi-mesa/gz7-tri.c" "$work/gz7-tri.c"
cp "$here/asahi-mesa/gz10-tex.c" "$work/gz10-tex.c"
cp "$here/asahi-mesa/gz9-blend.c" "$work/gz9-blend.c"

docker run --rm --network host \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
export DEBIAN_FRONTEND=noninteractive
dpkg --add-architecture arm64
apt-get update -q >/w/apt.log 2>&1
apt-get install -y -q --no-install-recommends \
	build-essential crossbuild-essential-arm64 ca-certificates git \
	meson ninja-build pkgconf python3-mako python3-yaml python3-ply \
	python3-packaging bison flex glslang-tools spirv-tools \
	llvm-19-dev clang-19 libclang-19-dev libclang-cpp19-dev libclc-19-dev \
	libllvmspirvlib-19-dev libpolly-19-dev \
	libdrm-dev zlib1g-dev libexpat1-dev libzstd-dev \
	libdrm-dev:arm64 zlib1g-dev:arm64 libexpat1-dev:arm64 >>/w/apt.log 2>&1
if [ ! -d /w/mesa ]; then
	git clone -q --depth 1 --branch "$MESA_TAG" \
		https://gitlab.freedesktop.org/mesa/mesa.git /w/mesa
fi
case "$(git -c safe.directory=/w/mesa -C /w/mesa rev-parse HEAD)" in
"$MESA_COMMIT"*) ;;
*) echo "mesa is not at $MESA_COMMIT" >&2; exit 1 ;;
esac
common="-Dvulkan-drivers= -Dglx=disabled -Dglvnd=disabled -Dgles1=disabled \
	-Dvalgrind=disabled -Dlibunwind=disabled -Dlmsensors=disabled \
	-Dxmlconfig=disabled -Dzstd=disabled"
# The host tools of the build, installed into /w/tools.
if [ ! -x /w/tools/bin/asahi_clc ]; then
	rm -rf /w/build-host
	meson setup /w/build-host /w/mesa --buildtype=release --prefix=/w/tools \
		$common -Dplatforms= -Degl=disabled -Dgbm=disabled -Dopengl=false \
		-Dgles2=disabled -Dgallium-drivers=asahi -Dllvm=enabled \
		-Dmesa-clc=enabled -Dinstall-mesa-clc=true \
		-Dprecomp-compiler=enabled -Dinstall-precomp-compiler=true \
		>/w/meson-host.log 2>&1
	ninja -C /w/build-host install >/w/ninja-host.log 2>&1
fi
export PATH=/w/tools/bin:$PATH
cat >/w/aarch64.cross <<CROSS
[binaries]
c = '"'"'aarch64-linux-gnu-gcc'"'"'
cpp = '"'"'aarch64-linux-gnu-g++'"'"'
ar = '"'"'aarch64-linux-gnu-ar'"'"'
strip = '"'"'aarch64-linux-gnu-strip'"'"'
pkg-config = '"'"'pkg-config'"'"'
[properties]
pkg_config_libdir = ['"'"'/usr/lib/aarch64-linux-gnu/pkgconfig'"'"', '"'"'/usr/share/pkgconfig'"'"']
[host_machine]
system = '"'"'linux'"'"'
cpu_family = '"'"'aarch64'"'"'
cpu = '"'"'cortex-a72'"'"'
endian = '"'"'little'"'"'
CROSS
if [ ! -f /w/build/build.ninja ]; then
	rm -rf /w/build
	meson setup /w/build /w/mesa --cross-file /w/aarch64.cross \
		--buildtype=release --prefix=/usr --libdir=lib \
		$common -Dplatforms= -Degl=enabled -Dgbm=enabled -Dopengl=true \
		-Dgles2=enabled -Dgallium-drivers=asahi -Dllvm=disabled \
		-Dmesa-clc=system -Dprecomp-compiler=system \
		>/w/meson.log 2>&1
fi
ninja -C /w/build >/w/ninja.log 2>&1
rm -rf /w/root /w/install
DESTDIR=/w/install ninja -C /w/build install >>/w/ninja.log 2>&1
mkdir -p /w/root/bin /w/root/lib /w/root/usr
cp -a /w/install/usr/lib /w/root/usr/lib
rm -rf /w/root/usr/lib/pkgconfig
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz3-gl /w/gz3-gl.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz4-fault /w/gz4-fault.c \
	-I/w/mesa/include
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz6-clear /w/gz6-clear.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz7-tri /w/gz7-tri.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz10-tex /w/gz10-tex.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm -lm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz9-blend /w/gz9-blend.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm -lm \
	-Wl,-rpath-link,/w/install/usr/lib
# glibc and every library that the program and Mesa need, by their
# DT_NEEDED entries, from the arm64 libraries of the distribution.
python3 - <<"PY"
import os, shutil, subprocess
roots = ["/w/root/bin/gz3-gl", "/w/root/bin/gz4-fault", "/w/root/bin/gz6-clear", "/w/root/bin/gz7-tri", "/w/root/bin/gz10-tex", "/w/root/bin/gz9-blend"]
for d, _, files in os.walk("/w/root/usr/lib"):
    roots += [os.path.join(d, f) for f in files if ".so" in f and not os.path.islink(os.path.join(d, f))]
search = ["/w/root/usr/lib", "/usr/lib/aarch64-linux-gnu", "/lib/aarch64-linux-gnu", "/usr/aarch64-linux-gnu/lib"]
have = set(os.listdir("/w/root/usr/lib"))
seen, todo = set(), list(roots)
while todo:
    path = todo.pop()
    out = subprocess.run(["aarch64-linux-gnu-readelf", "-d", path], capture_output=True, text=True).stdout
    for line in out.splitlines():
        if "(NEEDED)" not in line:
            continue
        name = line.split("[", 1)[1].split("]", 1)[0]
        if name in seen or name in have:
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
find /w/root -type f \( -name "*.so*" -o -path "*/bin/*" \) -exec aarch64-linux-gnu-strip --strip-unneeded {} + 2>/dev/null || true
'
echo "$work/root"
