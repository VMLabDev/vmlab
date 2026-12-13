#!/bin/bash
# GZ33i (#2228): b2228-c10.sh <tag>: the case of C10 alone on lavapipe in the container, its output and the end of its .qpa log printed (GZ28_PRINT=1).
# check-shell-paths: no-errexit each run's exit status is recorded, the next run goes on
set -u
b=/home/vmlab/src/stc/b2228
echo dEQP-VK.ycbcr.conversion.g8_b8_r8_3plane_420_unorm.chroma_reconstruction.linear.default_linear_midpoint_cosited_tiling_linear > $b/names-c10.txt
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd "$b/src" || exit 1
GZ28_PRINT=${GZ28_PRINT-1} GZ28_LAVAPIPE=1 GZ28_BATCH=1 GZ28_TIMEOUT=3600 GZ28_DIR=$b GZ28_NAMES=$b/names-c10.txt \
	hv/docs/plans/phase-asahi/measure/gz28/run.sh ycbcr 0 '' 1 > "$b/c10-$1.out" 2>&1
echo "exit $?" >> "$b/c10-$1.out"
