#!/bin/bash
# GZ34d (#2274): the test binary of vmlab-hv-devices from b2274/src, built as measure/gz33m/devbuild.sh builds it, copied to b2274/dev/devices-tests; prints the virgl lib folder.
set -eu
b=/home/vmlab/src/stc/b2274
[ -n "$b" ] && [ "$b" != / ] || exit 1
co=$b/src
w=$b/dev
export PATH=$HOME/.cargo/bin:$PATH
mkdir -p "$w"
cd "$co"
key=$(python3 build/hv.py cache-key | cut -d= -f2)
virgl=$(ls -d /var/build/cache/vmlab/stc/*/.ci-cache/$key/lib/libvirglrenderer.so.1 2>/dev/null | head -1)
virgl=${virgl%/lib/libvirglrenderer.so.1}
[ -d "$virgl/lib" ] || { echo "no virgl cache at $virgl" >&2; exit 1; }
cd hv
CARGO_TARGET_DIR=$b/dev-target PKG_CONFIG_PATH=$virgl/lib/pkgconfig CARGO_BUILD_JOBS=8 \
	RUSTFLAGS="--cfg vmlab_ci_no_kvm --cfg vmlab_ci_no_host_assets" \
	cargo test -q -p vmlab-hv-devices --lib --no-run --message-format=json > "$w/build.json"
bin=$(python3 -c '
import json, sys
for line in open(sys.argv[1]):
    m = json.loads(line)
    if m.get("reason") == "compiler-artifact" and m.get("executable") and m["target"]["name"] == "vmlab_hv_devices":
        print(m["executable"])
' "$w/build.json" | tail -1)
[ -n "$bin" ] && [ -f "$bin" ] || exit 1
cp "$bin" "$w/devices-tests${2:-}"
echo "$virgl/lib" > "$w/virgl.txt"
echo built "$w/devices-tests"
