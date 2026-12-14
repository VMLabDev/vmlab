#!/bin/bash
# GZ34a (#2268): setup.sh [<commit>]: the work folder b2268, a clone of the code at the branch card-2268 (or <commit>), the assets copied from gpu-assets and the image of deqp-vk built again when it has no rasterization list. Run on helios as vmlab.
set -eu
b=/home/vmlab/src/stc/b2268
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2268:refs/remotes/origin/card-2268"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2268"
git -C "$b/src" checkout -q -f --detach "${1:-FETCH_HEAD}"
git -C "$b/src" log --oneline -1
[ -d "$b/assets" ] || cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"
[ -s "$b/assets/deqp/root/caselists/rasterization.txt" ] || "$b/src/hv/scripts/asahi-deqp-vk.sh" "$b/assets/deqp"
grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/rasterization.txt"
