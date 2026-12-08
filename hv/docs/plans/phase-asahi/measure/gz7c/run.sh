#!/bin/bash
# GZ7c of hv/docs/plans/phase-asahi/GS1-GPU.md: the render tests of
# apple::agx (the draws of GZ7c among them) on lavapipe and on RADV
# renderD129, through measure/gz6/run.sh, from a clone of the branch in the
# work folder b1768 on helios, with the shared virgl cache. Run as vmlab.
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd /home/vmlab/src/stc/b1768/src
git log --oneline -1
VMLAB_TARGET_ROOT=/home/vmlab/src/stc/b1768/vt CARGO_BUILD_JOBS=8 \
VIRGL=/var/build/cache/vmlab/stc/.ci-cache/virglrenderer-1.3.0-065bc56e89e6f631f96101cd62eba0748e48eb888b434edc86e89d05395e76f3-99a61941a00c13b83182f46ac8301a8dfacf67830b30b19ad141580c1fe288a0-1b35079a6801e501 \
bash hv/docs/plans/phase-asahi/measure/gz6/run.sh /home/vmlab/src/stc/b1768/host
echo "host exit $?"
