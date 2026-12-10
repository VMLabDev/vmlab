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
# and card GZ10d its texture program (asahi-mesa/gz10-tex.c, ours). Card
# GZ9c adds its blending and depth program (asahi-mesa/gz9-blend.c, ours),
# linked against libm too.
# Card GZ14c adds its GLES 3.1 compute program (asahi-mesa/gz14-cs.c, ours),
# linked against Mesa's EGL and GLES. Card GZ11 adds its scene program
# (asahi-mesa/gz11-scene.c, ours), linked against EGL, GLES 2 and GBM. Card
# GZ22 (GP-i of GS3) adds Mesa's Vulkan driver for the AGX (`hk`,
# `-Dvulkan-drivers=asahi`) and zink (`-Dgallium-drivers=asahi,zink`), the
# Vulkan loader of the distribution (libvulkan.so.1 of Debian's libvulkan1
# for arm64), the driver's ICD file under the fixed name
# /usr/share/vulkan/icd.d/asahi_icd.json, and its Vulkan program
# (asahi-mesa/gs3-vk.c, ours), built against the Vulkan headers of Mesa's
# tree with its two shaders compiled to SPIR-V by glslang. Card GZ23 adds
# the fragment shader of its textured frame (asahi-mesa/gs3-vk-tex.frag),
# compiled the same way into gs3-vk. Card GZ27c adds the shaders of its
# sparse frames (asahi-mesa/gs3-vk-pattern.frag, gs3-vk-sparse.frag and
# gs3-vk-sparse.comp), compiled the same way into gs3-vk, and card GZ24 the
# fragment shader of its picked frame (asahi-mesa/gs3-vk-pick.frag, the GLSL
# of the harness's pick.frag), and its GL program (asahi-mesa/gz24-pick.c,
# ours: an array of samplers indexed by a uniform). Card GZ26b2b adds
# the shaders of its layered frame (asahi-mesa/gs3-vk-layer.vert and
# gs3-vk-layer.frag) and of its frame of eight attachments
# (asahi-mesa/gs3-vk-eight.frag), compiled the same way, and card GZ26b2c
# the shaders of its multisampled frame (asahi-mesa/gs3-vk-samples-tri.frag
# and gs3-vk-samples-two.frag), and card GZ26b2d its read by local read
# (asahi-mesa/gs3-vk-samples.frag). Card GZ16d adds its image program
# (asahi-mesa/gz16-img.c, ours), linked against Mesa's EGL and GLES. Card
# GZ18b adds its GLES 3.0 transform feedback program (asahi-mesa/gz18-xfb.c,
# ours), linked against Mesa's EGL and GLES and libm. Card GZ19 adds its
# GLES 3.2 geometry shader and tessellation program (asahi-mesa/gz19-gst.c,
# ours), linked against Mesa's EGL and GLES. Card GZ25b adds its
# GLES 3.0 occlusion query program (asahi-mesa/gz25-oq.c, ours), linked
# against Mesa's EGL and GLES, and the occlusion frames of `gs3-vk oq`.
# Card GZ20 adds the proof scene of GS2, gz20-scene: gz11-scene.c built with
# -DGZ20 (a compute shader, transform feedback and tessellation in an
# OpenGL ES 3.2 context), linked as gz11-scene is. Card GZ25e adds its
# GLES 3.0 depth bias program (asahi-mesa/gz25e-bias.c, ours), linked
# against Mesa's EGL and GLES.
# Card GZ29 adds the known picture through Vulkan, gz29-scene
# (asahi-mesa/gz29-scene.c, ours, with its shaders gz29-scene.vert, .frag
# and .comp compiled the same way), linked as gs3-vk is.
# Card GZ30 adds its version program (asahi-mesa/gz30-version.c, ours),
# linked against Mesa's EGL alone: the OpenGL and OpenGL ES versions that
# the driver states, Mesa's GL driver or zink on the Vulkan driver.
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
cp "$here/asahi-mesa/gz24-pick.c" "$work/gz24-pick.c"
cp "$here/asahi-mesa/gz9-blend.c" "$work/gz9-blend.c"
cp "$here/asahi-mesa/gz14-cs.c" "$work/gz14-cs.c"
cp "$here/asahi-mesa/gz18-xfb.c" "$work/gz18-xfb.c"
cp "$here/asahi-mesa/gz19-gst.c" "$work/gz19-gst.c"
cp "$here/asahi-mesa/gz25-oq.c" "$work/gz25-oq.c"
cp "$here/asahi-mesa/gz25e-bias.c" "$work/gz25e-bias.c"
cp "$here/asahi-mesa/gz16-img.c" "$work/gz16-img.c"
cp "$here/asahi-mesa/gz11-scene.c" "$work/gz11-scene.c"
cp "$here/asahi-mesa/gs3-vk.c" "$work/gs3-vk.c"
cp "$here/asahi-mesa/gs3-vk.vert" "$work/gs3-vk.vert"
cp "$here/asahi-mesa/gs3-vk.frag" "$work/gs3-vk.frag"
cp "$here/asahi-mesa/gs3-vk-tex.frag" "$work/gs3-vk-tex.frag"
cp "$here/asahi-mesa/gs3-vk-pattern.frag" "$work/gs3-vk-pattern.frag"
cp "$here/asahi-mesa/gs3-vk-sparse.frag" "$work/gs3-vk-sparse.frag"
cp "$here/asahi-mesa/gs3-vk-sparse.comp" "$work/gs3-vk-sparse.comp"
cp "$here/asahi-mesa/gs3-vk-pick.frag" "$work/gs3-vk-pick.frag"
cp "$here/asahi-mesa/gs3-vk-layer.vert" "$work/gs3-vk-layer.vert"
cp "$here/asahi-mesa/gs3-vk-layer.frag" "$work/gs3-vk-layer.frag"
cp "$here/asahi-mesa/gs3-vk-eight.frag" "$work/gs3-vk-eight.frag"
cp "$here/asahi-mesa/gs3-vk-samples-tri.frag" "$work/gs3-vk-samples-tri.frag"
cp "$here/asahi-mesa/gs3-vk-samples-two.frag" "$work/gs3-vk-samples-two.frag"
cp "$here/asahi-mesa/gs3-vk-samples.frag" "$work/gs3-vk-samples.frag"
cp "$here/asahi-mesa/gz30-version.c" "$work/gz30-version.c"
for file in gz29-scene.c gz29-scene.vert gz29-scene.frag gz29-scene.comp; do
	cp "$here/asahi-mesa/$file" "$work/$file"
done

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
	libdrm-dev:arm64 zlib1g-dev:arm64 libexpat1-dev:arm64 \
	libvulkan1:arm64 >>/w/apt.log 2>&1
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
# The cross build: the options of the build are kept beside it, and a build
# directory set up with others is set up again (GZ22 added the Vulkan
# driver and zink).
cross="$common -Dplatforms= -Degl=enabled -Dgbm=enabled -Dopengl=true \
	-Dgles2=enabled -Dllvm=disabled -Dmesa-clc=system -Dprecomp-compiler=system"
cross="$cross -Dgallium-drivers=asahi,zink -Dvulkan-drivers=asahi"
if [ ! -f /w/build/build.ninja ] || [ "$cross" != "$(cat /w/build/.options 2>/dev/null)" ]; then
	rm -rf /w/build
	meson setup /w/build /w/mesa --cross-file /w/aarch64.cross \
		--buildtype=release --prefix=/usr --libdir=lib \
		$cross >/w/meson.log 2>&1
	printf "%s" "$cross" >/w/build/.options
fi
ninja -C /w/build >/w/ninja.log 2>&1
rm -rf /w/root /w/install
DESTDIR=/w/install ninja -C /w/build install >>/w/ninja.log 2>&1
mkdir -p /w/root/bin /w/root/lib /w/root/usr
cp -a /w/install/usr/lib /w/root/usr/lib
rm -rf /w/root/usr/lib/pkgconfig
# The ICD file of the Vulkan driver, named after the cpu of the cross file
# by Mesa, under one fixed name where the loader looks by default.
icd=$(ls /w/install/usr/share/vulkan/icd.d/asahi_icd.*.json)
[ "$(echo "$icd" | wc -l)" = 1 ] || { echo "not one ICD file: $icd" >&2; exit 1; }
[ -n "$icd" ] && [ -f "$icd" ] || exit 1
grep -q "\"/usr/lib/libvulkan_asahi.so\"" "$icd" || { echo "the ICD file names another library" >&2; exit 1; }
mkdir -p /w/root/usr/share/vulkan/icd.d
cp "$icd" /w/root/usr/share/vulkan/icd.d/asahi_icd.json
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
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz24-pick /w/gz24-pick.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz9-blend /w/gz9-blend.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm -lm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz14-cs /w/gz14-cs.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz18-xfb /w/gz18-xfb.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 -lm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz19-gst /w/gz19-gst.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz25-oq /w/gz25-oq.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz25e-bias /w/gz25e-bias.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz16-img /w/gz16-img.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL -lGLESv2 \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz11-scene /w/gz11-scene.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -DGZ20 -o /w/root/bin/gz20-scene /w/gz11-scene.c \
	-I/w/install/usr/include -I/w/mesa/include -L/w/install/usr/lib -lEGL -lGLESv2 -lgbm \
	-Wl,-rpath-link,/w/install/usr/lib
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz30-version /w/gz30-version.c \
	-I/w/install/usr/include -L/w/install/usr/lib -lEGL \
	-Wl,-rpath-link,/w/install/usr/lib
# The Vulkan program: its shaders as SPIR-V words in C arrays, the headers
# of the tree of Mesa, and the loader of the distribution.
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_vert -o /w/gs3-vk.vert.h /w/gs3-vk.vert >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_frag -o /w/gs3-vk.frag.h /w/gs3-vk.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_tex_frag -o /w/gs3-vk-tex.frag.h /w/gs3-vk-tex.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_pattern_frag -o /w/gs3-vk-pattern.frag.h /w/gs3-vk-pattern.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_sparse_frag -o /w/gs3-vk-sparse.frag.h /w/gs3-vk-sparse.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_sparse_comp -o /w/gs3-vk-sparse.comp.h /w/gs3-vk-sparse.comp >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_pick_frag -o /w/gs3-vk-pick.frag.h /w/gs3-vk-pick.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_layer_vert -o /w/gs3-vk-layer.vert.h /w/gs3-vk-layer.vert >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_layer_frag -o /w/gs3-vk-layer.frag.h /w/gs3-vk-layer.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_eight_frag -o /w/gs3-vk-eight.frag.h /w/gs3-vk-eight.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_samples_tri_frag -o /w/gs3-vk-samples-tri.frag.h /w/gs3-vk-samples-tri.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_samples_two_frag -o /w/gs3-vk-samples-two.frag.h /w/gs3-vk-samples-two.frag >/dev/null
glslangValidator -V --target-env vulkan1.1 --vn gs3_vk_samples_frag -o /w/gs3-vk-samples.frag.h /w/gs3-vk-samples.frag >/dev/null
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gs3-vk /w/gs3-vk.c \
	-I/w -I/w/mesa/include /usr/lib/aarch64-linux-gnu/libvulkan.so.1
for stage in vert frag comp; do
	glslangValidator -V --target-env vulkan1.1 --vn "gz29_scene_$stage" -o "/w/gz29-scene.$stage.h" "/w/gz29-scene.$stage" >/dev/null
done
aarch64-linux-gnu-gcc -O2 -Wall -Werror -o /w/root/bin/gz29-scene /w/gz29-scene.c \
	-I/w -I/w/mesa/include /usr/lib/aarch64-linux-gnu/libvulkan.so.1
# glibc and every library that the program and Mesa need, by their
# DT_NEEDED entries, from the arm64 libraries of the distribution.
python3 - <<"PY"
import os, shutil, subprocess
roots = ["/w/root/bin/gz3-gl", "/w/root/bin/gz4-fault", "/w/root/bin/gz6-clear", "/w/root/bin/gz7-tri", "/w/root/bin/gz10-tex", "/w/root/bin/gz24-pick", "/w/root/bin/gz9-blend", "/w/root/bin/gz14-cs", "/w/root/bin/gz18-xfb", "/w/root/bin/gz19-gst", "/w/root/bin/gz25-oq", "/w/root/bin/gz25e-bias", "/w/root/bin/gz16-img", "/w/root/bin/gz11-scene", "/w/root/bin/gz20-scene", "/w/root/bin/gs3-vk", "/w/root/bin/gz29-scene", "/w/root/bin/gz30-version"]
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
