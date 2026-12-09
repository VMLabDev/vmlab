#!/bin/bash
# GZ20 of hv/docs/plans/phase-asahi/GS1-GPU.md: the stage ci::hv-gate-gz11
# of `just ci::hv-gate` run alone, as on helios as vmlab from a copy of the
# branch in b1805/src. It builds the --gz11 inputs of hv/scripts/asahi-g1.sh
# (with gz20-scene in the userland and the GZ20 reference) into the gate's
# cache under VMLAB_TARGET_ROOT and runs the seams of GZ11 and GZ20 on
# lavapipe in an archlinux container (hv/scripts/asahi-gz11-lavapipe.sh).
# No host GPU and no lock: by MD15 the software Vulkan exists in the
# container only. The seams' log is $VMLAB_TARGET_ROOT/test-results/gz11/seam.log.
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
export VMLAB_SKIP_UPDATES=1 VMLAB_TARGET_ROOT=${VMLAB_TARGET_ROOT:-/home/vmlab/src/stc/b1805/tr} CARGO_BUILD_JOBS=8
[ -n "$VMLAB_TARGET_ROOT" ] && [ "$VMLAB_TARGET_ROOT" != / ] || exit 1
cd "$(git rev-parse --show-toplevel)"
git log --oneline -1
start=$(date +%s)
status=0
nice -n 19 just ci::hv-gate-gz11 || status=$?
echo "stage exit $status after $(( $(date +%s) - start )) s"
exit "$status"
