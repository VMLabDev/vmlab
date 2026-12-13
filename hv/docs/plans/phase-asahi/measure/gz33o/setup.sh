#!/usr/bin/env bash
# GZ33o (#2245): the work folder b2245: the branch's checkout in src, the assets copied, the image of deqp-vk built again with every case list of GZ31 and GZ33d.
set -eu
b=/home/vmlab/src/stc/b2245
export PATH=$HOME/.cargo/bin:$HOME/.local/bin:$PATH
mkdir -p $b
cd $b
[ -d src ] || git clone -q /home/vmlab/src/stc/vmlab src
cd src
git fetch -q origin card-2245 2>/dev/null || git fetch -q https://github.com/VMLabDev/vmlab.git card-2245
git checkout -q -f --detach FETCH_HEAD
git log --oneline -1
[ -d $b/assets ] || cp -a /home/vmlab/src/stc/gpu-assets $b/assets
hv/scripts/asahi-deqp-vk.sh $b/assets/deqp
wc -l $b/assets/deqp/root/caselists/*.txt
