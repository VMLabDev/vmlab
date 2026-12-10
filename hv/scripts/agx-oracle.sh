#!/usr/bin/env bash
# The harness of GD5 for asahi GZ6 (hv/docs/plans/phase-asahi/GS1-GPU.md):
# build Mesa's AGX compiler on the host from the pin of GW2 and compile the
# background and end-of-tile programs of every render target format that
# Mesa's GL driver makes. The result is the corpus that the translator's
# harness test reads (hv/crates/vmlab-hv-agx/tests/bg_eot.rs), one line for
# each distinct program with the keys that make it (agx-oracle/group.py).
# GZ8 adds the generated programs of arithmetic and control flow
# (agx-oracle/alu.c), written beside it as alu.jsonl
# (hv/crates/vmlab-hv-agx/tests/alu.rs). GZ9 adds the programs of
# varyings, blending, discard, depth and stencil (agx-oracle/vary.c),
# written as vary.jsonl (hv/crates/vmlab-hv-agx/tests/vary.rs). GZ7b adds
# the vertex and fragment shaders of a one-colour triangle as the GL driver
# links them (agx-oracle/tri.c), written as tri.jsonl
# (hv/crates/vmlab-hv-agx/tests/tri.rs).
# GZ10c adds the programs of every sampling mode (agx-oracle/sample.c),
# written as sample.jsonl (hv/crates/vmlab-hv-agx/tests/sample.rs).
# GZ14b adds the compute kernels of agx-oracle/cs/: GLSL compiled to
# SPIR-V by glslang (inlined by spirv-opt), and that SPIR-V compiled by
# Mesa's compiler through spirv_to_nir (agx-oracle/cs.c), written as
# cs.jsonl (hv/crates/vmlab-hv-agx/tests/cs.rs).
# GZ16 adds the image kernels of agx-oracle/img/, compiled the same way
# with their images bound as the GL driver binds them, written as
# img.jsonl (hv/crates/vmlab-hv-agx/tests/imgw.rs).
# GZ17 adds the subgroup kernels of agx-oracle/sg/, compiled as the
# compute kernels, written as sg.jsonl (hv/crates/vmlab-hv-agx/tests/cs.rs).
# GZ16b adds the image atomic kernels of agx-oracle/imga/, their atomics
# bindless through the texture table's uniform as the GL driver lowers
# them, written as imga.jsonl
# (hv/crates/vmlab-hv-devices/src/apple/agx/image_atomic_tests.rs).
# GZ16e adds the multisampled stores of agx-oracle/imgms/, their bounds
# check, sideband crawl and store bindless as the GL driver lowers them,
# written as imgms.jsonl
# (hv/crates/vmlab-hv-devices/src/apple/agx/image_ms_tests.rs).
# GZ17b adds Mesa's own kernels (GF26): every variant of libagx_g13g[]
# that the build precompiles for the M1, printed by agx-oracle/libagx.c and
# joined to the argument structures of libagx_shaders.h by
# agx-oracle/libagx.py, written as libagx.jsonl.gz, with the layouts of
# the structures they reach by pointer as libagx_layout.json
# (hv/crates/vmlab-hv-agx/tests/libagx.rs).
# GZ26b2b adds the background and end-of-tile programs of a layered render
# pass (corpus.c --layered), written as bg_eot_layered.jsonl
# (hv/crates/vmlab-hv-devices/src/apple/agx/render_tests.rs); GZ26b2d
# those of 2 and 4 samples beside them.
#
#   hv/scripts/agx-oracle.sh <work-dir> [<corpus-out>]
#
# Everything runs in an archlinux container (docker): the packages Mesa's
# build needs, the clone of Mesa at the pin, the build of its static
# libraries and its asahi drm-shim, and corpus.c linked against them. The
# drm-shim answers every device call, and the container is given no device
# of the host, so no GPU is opened. Nothing of Mesa enters the repo but the
# corpus, which is the output of Mesa's compiler as a running program.
set -eu

MESA_TAG=mesa-26.3.1
MESA_COMMIT=fec8830e
IMAGE=${AGX_ORACLE_IMAGE:-archlinux:latest}

work=${1:-}
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=${2:-$repo/hv/crates/vmlab-hv-agx/tests/corpus/bg_eot.jsonl}

if [ -z "$work" ] || [ "$work" = "/" ]; then
	echo "usage: $0 <work-dir> [<corpus-out>]" >&2
	exit 2
fi
mkdir -p "$work"
work=$(cd "$work" && pwd)
[ -n "$work" ] && [ -d "$work" ] || exit 1
[ -n "$here" ] && [ -d "$here" ] || exit 1
cp "$here/agx-oracle/corpus.c" "$work/corpus.c"
cp "$here/agx-oracle/alu.c" "$work/alu.c"
cp "$here/agx-oracle/vary.c" "$work/vary.c"
cp "$here/agx-oracle/sample.c" "$work/sample.c"
cp "$here/agx-oracle/tri.c" "$work/tri.c"
cp "$here/agx-oracle/cs.c" "$work/cs.c"
cp "$here/agx-oracle/libagx.c" "$work/libagx.c"
cp "$here/agx-oracle/libagx.py" "$work/libagx.py"
rm -rf "$work/cs" "$work/img" "$work/sg" "$work/imga" "$work/imgms"
cp -r "$here/agx-oracle/cs" "$work/cs"
cp -r "$here/agx-oracle/img" "$work/img"
cp -r "$here/agx-oracle/sg" "$work/sg"
cp -r "$here/agx-oracle/imga" "$work/imga"
cp -r "$here/agx-oracle/imgms" "$work/imgms"

docker run --rm --network host \
	-e MESA_TAG="$MESA_TAG" -e MESA_COMMIT="$MESA_COMMIT" \
	-e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
	-v "$work:/w" "$IMAGE" bash -euc '
trap "chown -R \"\$HOST_UID:\$HOST_GID\" /w" EXIT
pacman -Syu --noconfirm --needed >/w/pacman.log 2>&1 \
	base-devel git meson ninja python-mako python-yaml python-packaging \
	python-ply llvm clang libclc spirv-llvm-translator spirv-tools \
	spirv-headers libdrm glslang zstd expat
if [ ! -d /w/mesa ]; then
	git clone -q --depth 1 --branch "$MESA_TAG" \
		https://gitlab.freedesktop.org/mesa/mesa.git /w/mesa
fi
case "$(git -c safe.directory=/w/mesa -C /w/mesa rev-parse HEAD)" in
"$MESA_COMMIT"*) ;;
*) echo "mesa is not at $MESA_COMMIT" >&2; exit 1 ;;
esac
if [ ! -f /w/build/build.ninja ]; then
	rm -rf /w/build
	meson setup /w/build /w/mesa --buildtype=debugoptimized \
		-Dplatforms= -Dglx=disabled -Degl=disabled -Dgbm=disabled \
		-Dopengl=false -Dgles1=disabled -Dgles2=disabled \
		-Dgallium-drivers=asahi -Dvulkan-drivers= -Dtools=drm-shim \
		-Dvalgrind=disabled -Dlibunwind=disabled -Dlmsensors=disabled \
		-Dxmlconfig=disabled -Dzstd=disabled -Dllvm=enabled \
		-Dmesa-clc=enabled >/w/meson.log 2>&1
fi
# Every static library of this configuration: libasahi_lib links with
# its siblings (decode, layout, vdrm, poly) only when an executable does.
targets=$(ninja -C /w/build -t targets all | sed -n "s/^\(src\/[^:]*\.a\):.*/\1/p" |
	grep -v -e drm-shim -e gallium)
ninja -C /w/build $targets src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	>/w/ninja.log 2>&1
libs=$(find /w/build/src -name "*.a" -not -path "*drm-shim*" -not -path "*gallium*" | sort)
# corpus.c is compiled with the flags Mesa compiles agx_bg_eot.c with, so
# it sees the same configuration of Mesa headers.
flags=$(python3 - <<"PY"
import json, shlex
for e in json.load(open("/w/build/compile_commands.json")):
    if e["file"].endswith("asahi/lib/agx_bg_eot.c"):
        args, out, skip = shlex.split(e["command"])[1:], [], False
        for x in args:
            if skip:
                skip = False
            elif x in ("-o", "-c", "-MF", "-MQ"):
                skip = True
            elif not (x.endswith(".c") or x == "-MD"):
                out.append(x)
        print(" ".join(shlex.quote(x) for x in out))
        break
PY
)
cd /w/build
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/corpus.o /w/corpus.c"
cc -o /w/corpus /w/corpus.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/corpus >/w/bg_eot.jsonl 2>/w/corpus.log
# GZ26b2b: the programs of a layered render pass.
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/corpus --layered >/w/bg_eot_layered.jsonl 2>>/w/corpus.log
# The generated programs of GZ8: arithmetic and control flow.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/alu.o /w/alu.c"
cc -o /w/alu /w/alu.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/alu >/w/alu.jsonl 2>/w/alu.log
/w/alu --encodings >/w/encodings.jsonl 2>>/w/alu.log
# The generated programs of GZ9: varyings, blending, discard, depth and
# stencil, multisampling.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/vary.o /w/vary.c"
cc -o /w/vary /w/vary.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/vary >/w/vary.jsonl 2>/w/vary.log
# The generated programs of GZ10c: smpf and smpi in every mode.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/sample.o /w/sample.c"
cc -o /w/sample /w/sample.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/sample >/w/sample.jsonl 2>/w/sample.log
# The shaders of a one-colour triangle of GZ7b: VS prolog and main part,
# FS prolog, main part and epilog, fast-linked as the GL driver links them.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/tri.o /w/tri.c"
cc -o /w/tri /w/tri.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/tri >/w/tri.jsonl 2>/w/tri.log
# The compute kernels of GZ14b: GLSL, its SPIR-V, and the AGX code of it.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/cs.o /w/cs.c"
cc -o /w/cs-oracle /w/cs.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lSPIRV-Tools -lstdc++ -lm -lpthread -lexpat -lz -ldl
rm -rf /w/csout
mkdir -p /w/csout
set --
for f in /w/cs/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.2 -o "/w/csout/$n.raw.spv" "$f" >/w/csout/$n.log
	spirv-opt --inline-entry-points-exhaustive --eliminate-dead-functions \
		-o "/w/csout/$n.spv" "/w/csout/$n.raw.spv"
	set -- "$@" "$n" "$f" "/w/csout/$n.spv"
done
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/cs-oracle "$@" >/w/cs.jsonl 2>/w/cs.log
# The image kernels of GZ16.
set --
for f in /w/img/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.2 -o "/w/csout/$n.raw.spv" "$f" >/w/csout/$n.log
	spirv-opt --inline-entry-points-exhaustive --eliminate-dead-functions \
		-o "/w/csout/$n.spv" "/w/csout/$n.raw.spv"
	set -- "$@" "$n" "$f" "/w/csout/$n.spv"
done
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/cs-oracle "$@" >/w/img.jsonl 2>/w/img.log
# The subgroup kernels of GZ17.
set --
for f in /w/sg/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.2 -o "/w/csout/$n.raw.spv" "$f" >/w/csout/$n.log
	spirv-opt --inline-entry-points-exhaustive --eliminate-dead-functions \
		-o "/w/csout/$n.spv" "/w/csout/$n.raw.spv"
	set -- "$@" "$n" "$f" "/w/csout/$n.spv"
done
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/cs-oracle "$@" >/w/sg.jsonl 2>/w/sg.log
# The image atomic kernels of GZ16b.
set --
for f in /w/imga/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.2 -o "/w/csout/$n.raw.spv" "$f" >/w/csout/$n.log
	spirv-opt --inline-entry-points-exhaustive --eliminate-dead-functions \
		-o "/w/csout/$n.spv" "/w/csout/$n.raw.spv"
	set -- "$@" "$n" "$f" "/w/csout/$n.spv"
done
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/cs-oracle "$@" >/w/imga.jsonl 2>/w/imga.log
# The multisampled stores of GZ16e.
set --
for f in /w/imgms/*.comp; do
	n=$(basename "$f" .comp)
	glslangValidator -V --target-env vulkan1.2 -o "/w/csout/$n.raw.spv" "$f" >/w/csout/$n.log
	spirv-opt --inline-entry-points-exhaustive --eliminate-dead-functions \
		-o "/w/csout/$n.spv" "/w/csout/$n.raw.spv"
	set -- "$@" "$n" "$f" "/w/csout/$n.spv"
done
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/cs-oracle "$@" >/w/imgms.jsonl 2>/w/imgms.log
# The kernels of Mesa of GZ17b: the table libagx_g13g[] of the build.
eval "cc $flags -I../mesa/src/asahi/libagx -c -o /w/libagx.o /w/libagx.c"
cc -o /w/libagx /w/libagx.o -Wl,--start-group $libs -Wl,--end-group \
	$(pkg-config --libs libdrm) -lstdc++ -lm -lpthread -lexpat -lz -ldl
LD_PRELOAD=/w/build/src/asahi/drm-shim/libasahi_noop_drm_shim.so \
	/w/libagx >/w/libagx-raw.jsonl 2>/w/libagx.log
/w/libagx --layout >/w/libagx_layout.json
python3 /w/libagx.py /w/build/src/asahi/lib/libagx_shaders.h \
	/w/libagx-raw.jsonl /w/libagx.jsonl 2>>/w/libagx.log
'
cat "$work/corpus.log" "$work/alu.log" "$work/vary.log" "$work/sample.log" \
	"$work/tri.log" "$work/cs.log" "$work/img.log" "$work/sg.log" "$work/imga.log" \
	"$work/imgms.log" "$work/libagx.log"
if [ -z "$out" ] || [ "$out" = "/" ]; then
	echo "refusing an empty corpus path" >&2
	exit 2
fi
mkdir -p "$(dirname "$out")"
python3 "$here/agx-oracle/group.py" "$work/bg_eot.jsonl" "$out"
echo "corpus: $out"
corpus_dir=$(dirname "$out")
[ -n "$corpus_dir" ] && [ -d "$corpus_dir" ] || exit 1
python3 "$here/agx-oracle/group.py" "$work/bg_eot_layered.jsonl" "$corpus_dir/bg_eot_layered.jsonl"
echo "corpus: $corpus_dir/bg_eot_layered.jsonl"
cp "$work/alu.jsonl" "$corpus_dir/alu.jsonl"
echo "corpus: $corpus_dir/alu.jsonl ($(wc -l <"$corpus_dir/alu.jsonl") programs)"
cp "$work/encodings.jsonl" "$corpus_dir/encodings.jsonl"
cp "$work/vary.jsonl" "$corpus_dir/vary.jsonl"
echo "corpus: $corpus_dir/vary.jsonl ($(wc -l <"$corpus_dir/vary.jsonl") programs)"
cp "$work/sample.jsonl" "$corpus_dir/sample.jsonl"
echo "corpus: $corpus_dir/sample.jsonl ($(wc -l <"$corpus_dir/sample.jsonl") programs)"
cp "$work/tri.jsonl" "$corpus_dir/tri.jsonl"
echo "corpus: $corpus_dir/tri.jsonl ($(wc -l <"$corpus_dir/tri.jsonl") programs)"
cp "$work/cs.jsonl" "$corpus_dir/cs.jsonl"
echo "corpus: $corpus_dir/cs.jsonl ($(wc -l <"$corpus_dir/cs.jsonl") kernels)"
cp "$work/img.jsonl" "$corpus_dir/img.jsonl"
echo "corpus: $corpus_dir/img.jsonl ($(wc -l <"$corpus_dir/img.jsonl") kernels)"
cp "$work/sg.jsonl" "$corpus_dir/sg.jsonl"
echo "corpus: $corpus_dir/sg.jsonl ($(wc -l <"$corpus_dir/sg.jsonl") kernels)"
cp "$work/imga.jsonl" "$corpus_dir/imga.jsonl"
echo "corpus: $corpus_dir/imga.jsonl ($(wc -l <"$corpus_dir/imga.jsonl") kernels)"
cp "$work/imgms.jsonl" "$corpus_dir/imgms.jsonl"
echo "corpus: $corpus_dir/imgms.jsonl ($(wc -l <"$corpus_dir/imgms.jsonl") kernels)"
gzip -9nc "$work/libagx.jsonl" >"$corpus_dir/libagx.jsonl.gz"
cp "$work/libagx_layout.json" "$corpus_dir/libagx_layout.json"
echo "corpus: $corpus_dir/libagx.jsonl.gz ($(wc -l <"$work/libagx.jsonl") variants)"
