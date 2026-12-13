#!/usr/bin/env bash
# card #2254: the work folder b2254: the branch's checkout in src, the assets copied, the release build and the test binaries.
set -eu
b=/home/vmlab/src/stc/b2254
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p $b
cd $b
[ -d src ] || git clone -q /home/vmlab/src/stc/vmlab src
cd src
git fetch -q https://github.com/VMLabDev/vmlab.git card-2254
git checkout -q -f --detach FETCH_HEAD
git log --oneline -1
[ -d $b/assets ] || cp -a /home/vmlab/src/stc/gpu-assets $b/assets
grep -c . $b/assets/deqp/root/caselists/rasterization.txt $b/assets/deqp/root/caselists/image.txt
grep -c 'astc_sample.sample_alias' $b/assets/deqp/root/caselists/image.txt || true
cd hv
export CARGO_TARGET_DIR=$b/target CARGO_BUILD_JOBS=8
cargo test -q --release -p vmlab-hv-agx --lib point_size 2>&1 | tail -5
cargo test -q --release -p vmlab-hv-tests --test s1_apple -- settled deqp_vk_binary_lacks read_in_order 2>&1 | tail -8
cargo test -q --release -p vmlab-hv-devices --lib --no-run 2>&1 | tail -3
cargo build -q --release -p vmlab-hv
echo setup done
