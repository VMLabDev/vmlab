#!/bin/bash
# GZ33u (#2259): setup.sh <commit>: the work folder b2259: the code at <commit> in b2259/src and a copy of gpu-assets.
set -eu
b=/home/vmlab/src/stc/b2259
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2259:refs/remotes/origin/card-2259" || true
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "+refs/remotes/origin/*:refs/remotes/origin/*"
git -C "$b/src" checkout -q -f --detach "$1"
git -C "$b/src" log --oneline -1
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
