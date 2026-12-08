#!/bin/bash
# GZ14c of hv/docs/plans/phase-asahi/GS1-GPU.md: the tests of apple::agx
# (the dispatches of a compute job among them) on lavapipe and the render
# tests on RADV renderD129, through measure/gz6/run.sh, from a clone of the
# branch in the work folder b1789 on helios, with the shared virgl cache.
# Run as vmlab.
set -eu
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
VIRGL=/var/build/cache/vmlab/stc/.ci-cache/virglrenderer-1.3.0-065bc56e89e6f631f96101cd62eba0748e48eb888b434edc86e89d05395e76f3-99a61941a00c13b83182f46ac8301a8dfacf67830b30b19ad141580c1fe288a0-1b35079a6801e501 \
bash hv/docs/plans/phase-asahi/measure/gz6/run.sh $b/host
echo "host exit $?"
