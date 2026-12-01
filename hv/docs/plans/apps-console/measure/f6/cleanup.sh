#!/bin/bash
# card 1449: remove the lab and its disks, the compositor, the container, the volume and the images
set -eu
docker exec -w /labs/std c1449 vmlab destroy 2>&1 | tail -1 || true
docker exec c1449 bash -c 'pkill -f "vkbd.py --serve"; pkill -x sway; pkill -f "vmlab __"; sleep 2; ps -e -o pid=,comm=' || true
docker rm -f c1449
docker volume rm c1449-share
docker image rm vmlab-e2e-card-1449-wl vmlab-e2e-card-1449 vmlab-build-card-1449 >/dev/null
docker ps -a --format '{{.Names}}' | grep -c c1449 || true
df -h /var/build | tail -1
