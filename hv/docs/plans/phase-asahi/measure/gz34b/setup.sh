#!/bin/bash
# GZ34b (#2270): setup.sh [<commit>]: the work folder b2270: a clone of the code at the branch card-2270, the assets of gpu-assets, and the image of deqp-vk with the case lists of GZ33d (built again in the copy when they are missing).
set -eu
b=/home/vmlab/src/stc/b2270
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2270:refs/remotes/origin/card-2270"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2270"
git -C "$b/src" checkout -q -f --detach "${1:-FETCH_HEAD}"
git -C "$b/src" log --oneline -1
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
if [ ! -s "$b/assets/deqp/root/caselists/subgroups.txt" ]; then
	cd "$b/src/hv" && scripts/asahi-deqp-vk.sh "$b/assets/deqp"
fi
ls "$b/assets/deqp/root/caselists/" | grep -c txt
