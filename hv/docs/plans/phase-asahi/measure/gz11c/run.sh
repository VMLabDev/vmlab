#!/bin/bash
# GZ11c of hv/docs/plans/phase-asahi/GS1-GPU.md: the manual checklist of
# GZ11 on the pinned Fedora image with a compositor. Builds vmlab-hv and
# starts the test `fedora_asahi_gz11c_by_hand` of s1_apple_acceptance.rs in
# the background (the user unit gz11c-<card>), on renderD129 through RADV's
# ICD alone, under C2's lock for at most 30 minutes. The steps are given by
# hand as files in $GZ11C_WORK/cmd (see the test). Run as vmlab from the checkout
# of the branch. $1 is the Mach-O to boot (default: fedora-gpu.macho, which
# hv/scripts/asahi-fedora.sh writes beside the disk with the fork's tree:
# GZ11c's L8).
set -eu
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
b=${GZ11C_WORK:-/home/vmlab/src/stc/b1834}
unit=gz11c-${b##*/b}
fedora=${FEDORA_DIR:-/var/build/cache/vmlab/stc/.ci-cache/asahi-g1/fedora}
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
cd "$(git rev-parse --show-toplevel)/hv"
git log --oneline -1
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo build -q --release -p vmlab-hv
cargo test -q --release -p vmlab-hv-tests --test s1_apple_acceptance --no-run 2>&1 | tail -3
rm -rf "$b/cmd" && mkdir -p "$b/cmd"
systemd-run --user -q --collect --unit "$unit" -p MemoryMax=24G \
	-E PATH="$PATH" -E CARGO_TARGET_DIR -E CARGO_BUILD_JOBS \
	-E VMLAB_HV_BIN="$b/target/release/vmlab-hv" \
	-E VMLAB_HV_TEST_RASPI_HV_BIN="$b/target/release/vmlab-hv" \
	-E VMLAB_HV_TEST_APPLE_FEDORA="$fedora" \
	-E VMLAB_HV_TEST_APPLE_GZ11C_DIR="$b" \
	-E VMLAB_HV_TEST_APPLE_GZ11C_MACHO="${1:-$fedora/fedora-gpu.macho}" \
	-E VMLAB_HV_LOG="${VMLAB_HV_LOG:-warn,vmlab_hv_vmm::apple=info,vmlab_hv_devices::apple::agx=info}" \
	-E VK_DRIVER_FILES=/usr/share/vulkan/icd.d/radeon_icd.json \
	--working-directory "$PWD" \
	bash -c "flock -w 3600 /home/vmlab/src/stc/win3d-gpu-AMD1.lock timeout 1800 \
		cargo test -q --release -p vmlab-hv-tests --test s1_apple_acceptance -- \
		--ignored --nocapture --exact fedora_asahi_gz11c_by_hand > $b/test.log 2>&1; echo exit \$? >> $b/test.log"
echo "started $unit: $b/test.log"
