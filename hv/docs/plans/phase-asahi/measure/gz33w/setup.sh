#!/bin/bash
# GZ33w (#2265): setup.sh [<commit>]: the work folder b2265, a clone of the code at the branch card-2265, the assets of gpu-assets, and the 67 names of K1 to K3 of GZ33n (measure/gz33n/names-fail.txt, binding_model only) in b2265/names-67.txt.
set -eu
b=/home/vmlab/src/stc/b2265
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2265:refs/remotes/origin/card-2265"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2265"
git -C "$b/src" checkout -q -f --detach "${1:-FETCH_HEAD}"
git -C "$b/src" log --oneline -1
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
if [ ! -s "$b/assets/deqp/root/caselists/subgroups.txt" ]; then
	cd "$b/src/hv" && scripts/asahi-deqp-vk.sh "$b/assets/deqp"
fi
grep '^dEQP-VK\.binding_model\.' "$b/src/hv/docs/plans/phase-asahi/measure/gz33n/names-fail.txt" > "$b/names-67.txt"
wc -l < "$b/names-67.txt"
