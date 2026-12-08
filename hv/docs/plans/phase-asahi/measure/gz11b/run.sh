#!/bin/bash
# GZ11b of hv/docs/plans/phase-asahi/GS1-GPU.md (L1 of GZ11-REPORT.md): the
# stage ci::hv-gate-gz11 of `just ci::hv-gate` run alone, as on helios as
# vmlab from a clone of the branch in b1821/src. It builds the --gz11 inputs
# of hv/scripts/asahi-g1.sh into the gate's cache under VMLAB_TARGET_ROOT and
# runs the GZ11 seam on lavapipe in an archlinux container
# (hv/scripts/asahi-gz11-lavapipe.sh). No host GPU and no lock: by MD15 the
# software Vulkan exists in the container only. The seam's log is
# $VMLAB_TARGET_ROOT/test-results/gz11/seam.log.
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
export VMLAB_SKIP_UPDATES=1 VMLAB_TARGET_ROOT=/home/vmlab/src/stc/b1821/tr CARGO_BUILD_JOBS=8
cd "$(git rev-parse --show-toplevel)"
git log --oneline -1
start=$(date +%s)
status=0
nice -n 19 just ci::hv-gate-gz11 || status=$?
echo "stage exit $status after $(( $(date +%s) - start )) s"
exit "$status"
