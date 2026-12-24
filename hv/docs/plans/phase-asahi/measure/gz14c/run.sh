#!/bin/bash
# GZ14c of hv/docs/plans/phase-asahi/GS1-GPU.md: the tests of apple::agx
# (the dispatches of a compute job among them) on lavapipe and the render
# tests on RADV renderD129, through measure/gz6/run.sh, from a clone of the
# branch in the work folder b1789 on helios, with the shared virgl cache.
# Run as vmlab.
# Pass the virglrenderer cache directory containing lib/ as the first argument.
set -eu
virgl=$(realpath -e -- "${1:?give the virglrenderer cache directory}")
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=/home/vmlab/src/stc/b1789
mkdir -p $b
cd $b
if [ ! -d src/.git ]; then git clone -q /home/vmlab/src/stc/vmlab src; fi
cd src
git fetch -q https://github.com/VMLabDev/vmlab.git card-1789
git checkout -q --detach FETCH_HEAD
git log --oneline -1
VMLAB_TARGET_ROOT=$b/vt CARGO_BUILD_JOBS=8 \
VIRGL="$virgl" \
bash hv/docs/plans/phase-asahi/measure/gz6/run.sh $b/host
echo "host exit $?"
