#!/bin/bash
# GZ33m (#2242): the device test binary built with draw.rs before the fix (a97071158, the parent of the fix), in b2242/old, as b2242/dev/devices-tests-old.
set -eu
b=/home/vmlab/src/stc/b2242
[ -n "$b" ] && [ "$b" != / ] || exit 1
export PATH=$HOME/.cargo/bin:$PATH
cd "$b/src"
[ -d "$b/old" ] || git worktree add -q --detach "$b/old" HEAD
git -C "$b/old" checkout -q -f --detach "$1"
git -C "$b/old" checkout -q a97071158 -- hv/crates/vmlab-hv-devices/src/apple/agx/draw.rs
git -C "$b/old" diff --stat HEAD
virgl=$(cat "$b/dev/virgl.txt")
cd "$b/old/hv"
CARGO_TARGET_DIR=$b/dev-target PKG_CONFIG_PATH=$virgl/pkgconfig CARGO_BUILD_JOBS=8 \
	RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" \
	cargo test -q -p vmlab-hv-devices --lib --no-run --message-format=json > "$b/dev/build-old.json"
bin=$(python3 -c '
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "vmlab_hv_devices":
        print(m["executable"])
' "$b/dev/build-old.json" | tail -1)
[ -n "$bin" ] && [ -f "$bin" ] || exit 1
cp "$bin" "$b/dev/devices-tests-old"
echo built old
