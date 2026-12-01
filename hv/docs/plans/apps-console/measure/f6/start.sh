#!/bin/bash
# card 1449: the test container of F6, from ../c8-c11/start.sh with no GPU:
# /dev/kvm and /dev/net/tun only. The template windows-11@26100.1742.11 is
# copied (reflinked where the filesystem can) into the volume c1449-share.
set -eu
W=/home/vmlab/src/stc/card-1449
T=/home/vmlab/.local/share/vmlab/templates/x86_64/windows-11/26100.1742.11
mkdir -p "$W/out"
docker rm -f c1449 >/dev/null 2>&1 || true
docker run --rm -v c1449-share:/share -v "$T:/t:ro" --entrypoint bash vmlab-e2e-card-1449-wl -c \
  'd=/share/templates/x86_64/windows-11; [ -d $d/26100.1742.11 ] || { mkdir -p $d && cp -a --reflink=auto /t $d/26100.1742.11; }'
docker run -d --name c1449 --init --device /dev/kvm --device /dev/net/tun \
  --cap-add NET_ADMIN --memory 24g --memory-swap 24g \
  -v c1449-share:/root/.local/share/vmlab -v "$W/src:/src:ro" \
  -v "$W/measure/c8-c11:/c1441:ro" -v "$W/measure/f6:/f6:ro" -v "$W/out:/out" \
  -e XDG_RUNTIME_DIR=/run/user/0 -e VMLAB_SKIP_UPDATES=1 vmlab-e2e-card-1449-wl sleep infinity
docker exec c1449 bash -c 'mkdir -p /run/user/0 && chmod 700 /run/user/0 && vmlab --version && ls /root/.local/share/vmlab/templates/x86_64/windows-11/'
