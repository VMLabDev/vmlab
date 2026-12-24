#!/bin/bash
# GZ7c of hv/docs/plans/phase-asahi/GS1-GPU.md: the render tests of
# apple::agx (the draws of GZ7c among them) on lavapipe and on RADV
# renderD129, through measure/gz6/run.sh, from a clone of the branch in the
# work folder b1768 on helios, with the shared virgl cache. Run as vmlab.
# Pass the virglrenderer cache directory containing lib/ as the first argument.
set -eu
virgl=$(realpath -e -- "${1:?give the virglrenderer cache directory}")
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd /home/vmlab/src/stc/b1768/src
git log --oneline -1
VMLAB_TARGET_ROOT=/home/vmlab/src/stc/b1768/vt CARGO_BUILD_JOBS=8 \
VIRGL="$virgl" \
bash hv/docs/plans/phase-asahi/measure/gz6/run.sh /home/vmlab/src/stc/b1768/host
echo "host exit $?"
