#!/usr/bin/env bash
# GZ33d (#2217): the work folder b2217: the branch's checkout in src, the assets copied, the image of deqp-vk built again with the lists of GZ33d.
set -eu
b=/home/vmlab/src/stc/b2217
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
cd $b
git -C /home/vmlab/src/stc/vmlab fetch -q origin card-2217 || true
[ -d src ] || git clone -q /home/vmlab/src/stc/vmlab src
cd src
git fetch -q origin card-2217 2>/dev/null || git fetch -q https://github.com/VMLabDev/vmlab.git card-2217
git checkout -q -f --detach FETCH_HEAD
git log --oneline -1
[ -d $b/assets ] || cp -a /home/vmlab/src/stc/gpu-assets $b/assets
hv/scripts/asahi-deqp-vk.sh $b/assets/deqp
wc -l $b/assets/deqp/root/caselists/*.txt
