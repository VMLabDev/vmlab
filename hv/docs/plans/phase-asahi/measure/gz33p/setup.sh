#!/bin/bash
# GZ33p (#2248): b2248-setup.sh <commit> [<patch>]: the work folder b2248: a clone of the code at <commit> in b2248/src with the measure patch <patch> applied, and the assets of gpu-assets.
set -eu
b=/home/vmlab/src/stc/b2248
[ -n "$b" ] && [ "$b" != "/" ] || exit 1
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "+refs/remotes/origin/*:refs/remotes/origin/*"
git -C "$b/src" checkout -q -f --detach "$1"
if [ -n "${2:-}" ]; then git -C "$b/src" apply "$2"; fi
git -C "$b/src" log --oneline -1
git -C "$b/src" diff --stat
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
# GZ33m built the image of deqp-vk again with the case list transform_feedback; gpu-assets had not got it yet.
if [ ! -s "$b/assets/deqp/root/caselists/transform_feedback.txt" ]; then rm -rf "$b/assets/deqp"; cp -a /home/vmlab/src/stc/b2242/assets/deqp "$b/assets/deqp"; fi
ls "$b/assets/deqp/root/caselists/" | grep -c txt
