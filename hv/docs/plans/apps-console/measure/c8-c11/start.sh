#!/bin/bash
# card 1441: the test container. Only /dev/kvm and renderD129 (AMD1) are given to it.
set -eu
W=/home/vmlab/src/stc/card-1441
mkdir -p "$W/out"
docker rm -f c1441 >/dev/null 2>&1 || true
docker run -d --name c1441 --init --device /dev/kvm --device /dev/dri/renderD129 --device /dev/net/tun \
  --cap-add NET_ADMIN --memory 40g --memory-swap 40g \
  -v c1441-share:/root/.local/share/vmlab -v /home/vmlab/src/stc/co/card-1441:/src:ro \
  -v "$W/c1441:/c1441:ro" -v "$W/out:/out" \
  -e XDG_RUNTIME_DIR=/run/user/0 -e VMLAB_SKIP_UPDATES=1 vmlab-e2e-card-1441-wl sleep infinity
docker exec c1441 bash -c 'mkdir -p /run/user/0 /root/.config/vmlab && chmod 700 /run/user/0 && cp /c1441/host.wcl /root/.config/vmlab/config.wcl && ls -l /dev/dri /dev/kvm && vmlab --version && ls /root/.local/share/vmlab/templates/x86_64/windows-11/'
