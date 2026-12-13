#!/bin/bash
# GZ33g (#2226): setup.sh [<commit>]: the work folder b2226, a clone of the code at the branch card-2226 (or <commit>), the assets copied from gpu-assets and the image of deqp-vk built again with the case lists of GZ33d (memory_model). Run on helios as b2226-setup.sh.
set -eu
b=/home/vmlab/src/stc/b2226
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2226:refs/remotes/origin/card-2226"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2226"
git -C "$b/src" checkout -q -f --detach "${1:-FETCH_HEAD}"
git -C "$b/src" log --oneline -1
[ -d "$b/assets" ] || cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"
[ -s "$b/assets/deqp/root/caselists/memory_model.txt" ] || "$b/src/hv/scripts/asahi-deqp-vk.sh" "$b/assets/deqp"
grep -c '^dEQP-VK\.' "$b/assets/deqp/root/caselists/memory_model.txt"
