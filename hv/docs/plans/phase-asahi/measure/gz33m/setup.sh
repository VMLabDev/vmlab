#!/bin/bash
# GZ33m (#2242): the work folder b2242: a clone of the code at the branch card-2242, the assets of gpu-assets, and the image of deqp-vk built again with the case lists of GZ33d.
set -eu
b=/home/vmlab/src/stc/b2242
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2242:refs/remotes/origin/card-2242"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "refs/remotes/origin/card-2242"
git -C "$b/src" checkout -q -f --detach "${1:-FETCH_HEAD}"
git -C "$b/src" log --oneline -1
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
if [ ! -s "$b/assets/deqp/root/caselists/transform_feedback.txt" ]; then
	cd "$b/src/hv" && scripts/asahi-deqp-vk.sh "$b/assets/deqp"
fi
ls "$b/assets/deqp/root/caselists/" | grep -c txt
