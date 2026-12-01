#!/bin/bash
# card 1441: remove the labs and their disks, the compositor, the container and the volume
set -eu
for v in std w3d; do docker exec -w /labs/$v c1441 vmlab destroy 2>&1 | tail -1 || true; done
docker exec c1441 bash -c 'pkill -f "vkbd.py --serve"; pkill -x sway; pkill -f "vmlab __" ; sleep 2; ps -e -o pid=,comm=' || true
docker rm -f c1441
docker volume rm c1441-share
docker image rm vmlab-e2e-card-1441-wl >/dev/null
docker ps -a --format '{{.Names}}' | grep -c c1441 || true
docker volume ls --format '{{.Name}}' | grep -c c1441 || true
df -h /var/build | tail -1
