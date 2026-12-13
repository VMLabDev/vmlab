#!/bin/bash
# GZ33q (#2252): setup.sh <commit> [<patch>]: the work folder b2252: the code at <commit> in b2252/src, the patch applied, and a copy of gpu-assets.
set -eu
b=/home/vmlab/src/stc/b2252
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p "$b"
[ -d "$b/src/.git" ] || git clone -q --no-checkout /home/vmlab/src/stc/vmlab "$b/src"
git -C /home/vmlab/src/stc/vmlab fetch -q origin "+refs/heads/card-2252:refs/remotes/origin/card-2252" || true
git -C "$b/src" fetch -q /home/vmlab/src/stc/vmlab "+refs/remotes/origin/*:refs/remotes/origin/*"
git -C "$b/src" checkout -q -f --detach "$1"
if [ -n "${2:-}" ]; then git -C "$b/src" apply "$2"; fi
git -C "$b/src" log --oneline -1
git -C "$b/src" diff --stat
if [ ! -d "$b/assets" ]; then cp -a /home/vmlab/src/stc/gpu-assets "$b/assets"; fi
